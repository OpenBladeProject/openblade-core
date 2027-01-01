//! The shared Fn observer over scripted events and a scripted subscription.
//! No test registers Raw Input or reaches a keyboard.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst},
};

use openblade_domain::function_row::Device;
use openblade_platform_windows::{
    agent_diagnostics::FunctionKeyNotice as Notice,
    reactive_input::{Event, Hid, Key, Report, Reset},
};
use tokio::sync::watch;

use super::{FunctionKey, RETRY, Reader, Source, classify, supervise};

mod vectors;

const FN_DOWN: [u8; 3] = [0x04, 0x0A, 0x00];
const FN_UP: [u8; 3] = [0x04, 0x00, 0x00];

fn hid(device: Device, bytes: &[u8]) -> Event<Device> {
    Event::Hid(Hid {
        device,
        handle: 1,
        report: Report::new(bytes),
    })
}

/// A key that has started its one subscription.
fn started() -> (FunctionKey, u64) {
    let key = FunctionKey::default();
    let generation = key.started();
    (key, generation)
}

// What each event says about Fn. Managed `FunctionKeyObservation`.

#[test]
fn nothing_is_known_before_a_subscription_and_a_start_assumes_released() {
    let key = FunctionKey::default();
    assert_eq!(key.read(), None);
    assert!(!key.pressed());
    key.started();
    assert_eq!(key.read(), Some(false));
}

#[test]
fn a_function_report_presses_and_releases_fn_on_both_models() {
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        let (key, generation) = started();
        key.observe(generation, &hid(device, &FN_DOWN));
        assert_eq!(key.read(), Some(true), "{device:?}");
        assert!(key.pressed());
        // A longer report and an Fn-layer key with Fn held keep it held.
        key.observe(generation, &hid(device, &[0x04, 0x0A, 0x03, 0x00, 0x00]));
        assert_eq!(key.read(), Some(true), "{device:?}");
        key.observe(generation, &hid(device, &FN_UP));
        assert_eq!(key.read(), Some(false), "{device:?}");
        // Report 4 is an unordered snapshot: 0x0A or 0x0B in any slot is
        // held, and a snapshot without either is released.
        key.observe(generation, &hid(device, &[0x04, 0x03, 0x0B]));
        assert_eq!(key.read(), Some(true), "{device:?}");
        key.observe(generation, &hid(device, &[0x04, 0x09, 0x03]));
        assert_eq!(key.read(), Some(false), "{device:?}");
    }
}

#[test]
fn a_short_function_report_makes_fn_unknown_until_a_readable_one() {
    for short in [&[0x04][..], &[0x04, 0x0A]] {
        let (key, generation) = started();
        key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
        key.observe(generation, &hid(Device::Rz09_0581, short));
        assert_eq!(key.read(), None, "{short:?}");
        // A keyboard report does not resolve it; a function report does.
        key.observe(generation, &hid(Device::Rz09_0581, &[0x01, 0x00, 0x4B]));
        assert_eq!(key.read(), None, "{short:?}");
        key.observe(generation, &hid(Device::Rz09_0581, &FN_UP));
        assert_eq!(key.read(), Some(false), "{short:?}");
    }
}

#[test]
fn another_report_id_an_empty_report_and_a_key_change_nothing() {
    for held in [false, true] {
        let (key, generation) = started();
        if held {
            key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
        }
        for other in [
            &[][..],
            &[0x01],
            &[0x01, 0x0A],
            &[0x01, 0x00, 0x4B],
            &[0x02, 0x0A, 0x00],
            &[0x05, 0x0A, 0x00],
        ] {
            key.observe(generation, &hid(Device::Rz09_0581, other));
            assert_eq!(key.read(), Some(held), "{other:?}");
        }
        key.observe(
            generation,
            &Event::Key(Key {
                device: Device::Rz09_0581,
                make_code: 0x3B,
                flags: 0,
                virtual_key: 0x70,
                message_time: 1,
                observed: 0,
            }),
        );
        assert_eq!(key.read(), Some(held));
    }
}

#[test]
fn a_model_without_this_fn_report_says_nothing() {
    // RZ09-0484 reports its Fn differently (managed `Rz090484FnInputState`).
    let (key, generation) = started();
    for report in [&FN_DOWN[..], &[0x04, 0x0A]] {
        key.observe(generation, &hid(Device::Rz09_0484, report));
        assert_eq!(key.read(), Some(false), "{report:?}");
    }
    key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
    key.observe(generation, &hid(Device::Rz09_0484, &FN_UP));
    assert_eq!(key.read(), Some(true));
}

#[test]
fn a_source_reset_assumes_released_and_a_failed_packet_makes_fn_unknown() {
    for (reset, after) in [
        (Reset::DeviceChanged, Some(false)),
        (Reset::Session, Some(false)),
        (Reset::PacketFailed, None),
    ] {
        let (key, generation) = started();
        key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
        key.observe(generation, &Event::Reset(reset));
        assert_eq!(key.read(), after, "{reset:?}");
        key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
        assert_eq!(key.read(), Some(true), "{reset:?}");
    }
}

#[test]
fn an_outside_reset_releases_fn_only_while_a_subscription_runs() {
    let key = FunctionKey::default();
    key.assume_released();
    assert_eq!(key.read(), None);
    let generation = key.started();
    for before in [&FN_DOWN[..], &[0x04]] {
        key.observe(generation, &hid(Device::Rz09_0581, before));
        key.assume_released();
        assert_eq!(key.read(), Some(false), "{before:?}");
    }
    key.gone();
    key.assume_released();
    assert_eq!(key.read(), None);
}

#[test]
fn a_replaced_subscription_changes_nothing() {
    let (key, old) = started();
    key.gone();
    assert_eq!(key.read(), None);
    key.observe(old, &hid(Device::Rz09_0581, &FN_DOWN));
    assert_eq!(key.read(), None);
    let new = key.started();
    key.observe(old, &hid(Device::Rz09_0581, &FN_DOWN));
    key.observe(old, &Event::Reset(Reset::PacketFailed));
    assert_eq!(key.read(), Some(false));
    key.observe(new, &hid(Device::Rz09_0581, &FN_DOWN));
    assert_eq!(key.read(), Some(true));
}

#[test]
fn the_listener_hears_the_current_state_and_then_each_change_once() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let key = FunctionKey::default();
    let sink = Arc::clone(&heard);
    key.listen(Box::new(move |state| sink.lock().unwrap().push(state)));
    let generation = key.started();
    key.observe(generation, &hid(Device::Rz09_0581, &FN_DOWN));
    // A repeat of the same state is not a change.
    key.observe(generation, &hid(Device::Rz09_0581, &[0x04, 0x0A, 0x03]));
    key.observe(generation, &hid(Device::Rz09_0581, &[0x04, 0x0A]));
    key.observe(generation, &hid(Device::Rz09_0581, &FN_UP));
    key.gone();
    assert_eq!(
        *heard.lock().unwrap(),
        [None, Some(false), Some(true), None, Some(false), None]
    );
}

#[test]
fn both_internal_keyboards_are_named_and_nothing_else() {
    for (path, device) in [
        (
            r"\\?\HID#VID_1532&PID_02E0&MI_01&Col01#8&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
            Some(Device::Rz09_0581),
        ),
        (
            r"\\?\HID#VID_1532&PID_02C6&MI_01&Col01#8&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
            Some(Device::Rz09_0528),
        ),
        // Another collection of the same keyboard, and another Razer laptop.
        (
            r"\\?\HID#VID_1532&PID_02C6&MI_02&Col01#8&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
            None,
        ),
        (
            r"\\?\HID#VID_1532&PID_02A0&MI_01&Col01#8&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
            None,
        ),
        ("", None),
    ] {
        assert_eq!(classify(path), device, "{path}");
    }
}

#[test]
fn readers_are_counted_apart() {
    let key = FunctionKey::default();
    let readers = |key: &FunctionKey| *key.readers.borrow();
    key.want(Reader::FunctionRow, true);
    key.want(Reader::SpecialKeys, true);
    key.want(Reader::FunctionRow, false);
    assert_ne!(readers(&key), 0);
    key.want(Reader::SpecialKeys, false);
    assert_eq!(readers(&key), 0);
}

// The subscription.

type Opened = Box<dyn FnOnce(Result<(), u32>) + Send>;

struct Run {
    publish: Box<dyn Fn(Event<Device>) + Send>,
    opened: Option<Opened>,
}

#[derive(Default)]
struct Script {
    runs: Mutex<Vec<Run>>,
    live: AtomicUsize,
    failure: AtomicU32,
}

impl Script {
    fn starts(&self) -> usize {
        self.runs.lock().unwrap().len()
    }

    fn live(&self) -> usize {
        self.live.load(SeqCst)
    }

    fn publish(&self, index: usize, event: Event<Device>) {
        (self.runs.lock().unwrap()[index].publish)(event);
    }

    fn open(&self, index: usize, result: Result<(), u32>) {
        let opened = self.runs.lock().unwrap()[index].opened.take().unwrap();
        opened(result);
    }
}

struct Handle(Arc<Script>);

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, SeqCst);
    }
}

struct Fake(Arc<Script>);

impl Source for Fake {
    type Watch = Handle;

    fn start(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Opened,
    ) -> Result<Handle, u32> {
        let failure = self.0.failure.load(SeqCst);
        if failure != 0 {
            return Err(failure);
        }
        self.0.runs.lock().unwrap().push(Run {
            publish,
            opened: Some(opened),
        });
        self.0.live.fetch_add(1, SeqCst);
        Ok(Handle(Arc::clone(&self.0)))
    }
}

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// Run the observer beside `driver`, then stop it.
async fn run<R>(
    key: &Arc<FunctionKey>,
    script: &Arc<Script>,
    notices: &Arc<Mutex<Vec<Notice>>>,
    driver: impl Future<Output = R>,
) -> R {
    let (stop_tx, mut stop) = watch::channel(false);
    let sink = Arc::clone(notices);
    let observer = supervise(key, Fake(Arc::clone(script)), &mut stop, move |notice| {
        sink.lock().unwrap().push(notice);
    });
    let driver = async {
        let result = driver.await;
        stop_tx.send(true).unwrap();
        result
    };
    let (done, result) = tokio::join!(observer, driver);
    done.unwrap();
    result
}

#[tokio::test(start_paused = true)]
async fn both_readers_share_one_subscription_that_runs_while_either_wants_it() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    run(&key, &script, &notices, async {
        settle().await;
        assert_eq!(script.starts(), 0);
        assert_eq!(key.read(), None);

        key.want(Reader::FunctionRow, true);
        settle().await;
        assert_eq!((script.starts(), script.live()), (1, 1));
        assert_eq!(key.read(), Some(false));
        script.open(0, Ok(()));
        // The second reader joins the running subscription.
        key.want(Reader::SpecialKeys, true);
        settle().await;
        assert_eq!((script.starts(), script.live()), (1, 1));
        script.publish(0, hid(Device::Rz09_0581, &FN_DOWN));
        assert_eq!(key.read(), Some(true));

        // One reader leaving keeps it; the last one ends it, and Fn is unknown.
        key.want(Reader::FunctionRow, false);
        settle().await;
        assert_eq!(script.live(), 1);
        assert_eq!(key.read(), Some(true));
        key.want(Reader::SpecialKeys, false);
        settle().await;
        assert_eq!(script.live(), 0);
        assert_eq!(key.read(), None);
        // Its late report changes nothing.
        script.publish(0, hid(Device::Rz09_0581, &FN_UP));
        assert_eq!(key.read(), None);

        // A reader returns: a fresh subscription, released again.
        key.want(Reader::SpecialKeys, true);
        settle().await;
        assert_eq!((script.starts(), script.live()), (2, 1));
        assert_eq!(key.read(), Some(false));
    })
    .await;
    // The stop ends it and Fn is unknown.
    assert_eq!(script.live(), 0);
    assert_eq!(key.read(), None);
    assert!(notices.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_subscription_that_cannot_start_is_reported_once_and_tried_again() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    script.failure.store(5, SeqCst);
    key.want(Reader::FunctionRow, true);
    run(&key, &script, &notices, async {
        for _ in 0..3 {
            settle().await;
            assert_eq!(key.read(), None);
            tokio::time::advance(RETRY).await;
        }
        assert_eq!(script.starts(), 0);
        script.failure.store(0, SeqCst);
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), 1);
        assert_eq!(key.read(), Some(false));
    })
    .await;
    assert_eq!(*notices.lock().unwrap(), [Notice::InputFailed(5)]);
}

#[tokio::test(start_paused = true)]
async fn a_subscription_that_fails_its_setup_or_ends_leaves_fn_unknown_until_the_next() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    key.want(Reader::FunctionRow, true);
    run(&key, &script, &notices, async {
        settle().await;
        script.open(0, Err(7));
        settle().await;
        assert_eq!((script.starts(), script.live()), (1, 0));
        assert_eq!(key.read(), None);
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), 2);
        script.open(1, Ok(()));
        script.publish(1, hid(Device::Rz09_0528, &FN_DOWN));
        assert_eq!(key.read(), Some(true));
        // It ends alone.
        script.publish(1, Event::Ended);
        settle().await;
        assert_eq!(script.live(), 0);
        assert_eq!(key.read(), None);
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!(script.starts(), 3);
        assert_eq!(key.read(), Some(false));
    })
    .await;
    assert_eq!(
        *notices.lock().unwrap(),
        [Notice::InputFailed(7), Notice::InputEnded]
    );
}

#[tokio::test(start_paused = true)]
async fn what_a_replaced_subscription_says_late_changes_nothing() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    key.want(Reader::FunctionRow, true);
    run(&key, &script, &notices, async {
        settle().await;
        // The first ends before its setup reported; the second takes its place.
        script.publish(0, Event::Ended);
        settle().await;
        tokio::time::advance(RETRY).await;
        settle().await;
        assert_eq!((script.starts(), script.live()), (2, 1));
        script.open(1, Ok(()));
        script.publish(1, hid(Device::Rz09_0581, &FN_DOWN));
        // The first one's setup fails late, and it ends again: the second is
        // not hurt.
        script.open(0, Err(9));
        script.publish(0, Event::Ended);
        settle().await;
        assert_eq!((script.starts(), script.live()), (2, 1));
        assert_eq!(key.read(), Some(true));
    })
    .await;
    assert_eq!(*notices.lock().unwrap(), [Notice::InputEnded]);
}

#[tokio::test(start_paused = true)]
async fn a_notice_is_reported_again_after_a_successful_open() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    key.want(Reader::FunctionRow, true);
    run(&key, &script, &notices, async {
        for run in 0..2 {
            settle().await;
            script.open(run, Ok(()));
            script.publish(run, Event::Ended);
            settle().await;
            tokio::time::advance(RETRY).await;
        }
        settle().await;
    })
    .await;
    assert_eq!(
        *notices.lock().unwrap(),
        [Notice::InputEnded, Notice::InputEnded]
    );
}

#[tokio::test(start_paused = true)]
async fn a_reader_returning_starts_at_once_and_reports_afresh() {
    let key = Arc::new(FunctionKey::default());
    let (script, notices) = (Arc::<Script>::default(), Arc::default());
    script.failure.store(5, SeqCst);
    key.want(Reader::SpecialKeys, true);
    run(&key, &script, &notices, async {
        settle().await;
        assert_eq!(*notices.lock().unwrap(), [Notice::InputFailed(5)]);
        // Unwanted and wanted again within the retry delay: no stale delay
        // holds the new start back, and its failure is a new report.
        key.want(Reader::SpecialKeys, false);
        settle().await;
        key.want(Reader::SpecialKeys, true);
        settle().await;
        assert_eq!(
            *notices.lock().unwrap(),
            [Notice::InputFailed(5), Notice::InputFailed(5)]
        );
        key.want(Reader::SpecialKeys, false);
        settle().await;
        script.failure.store(0, SeqCst);
        key.want(Reader::SpecialKeys, true);
        settle().await;
        assert_eq!(script.starts(), 1);
        assert_eq!(key.read(), Some(false));
    })
    .await;
}
