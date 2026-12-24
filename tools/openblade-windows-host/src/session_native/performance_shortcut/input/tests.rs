//! The input stage over scripted packets and a scripted sink. No test
//! registers Raw Input or reaches a keyboard. The decoders' own edges are
//! pinned against managed by the domain's recorded vectors; these tests pin
//! the routing, the RZ09-0581's own Fn, the resets and the sink's lifetime.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst},
};

use openblade_domain::{function_row::Device, performance_shortcut::input::Source as Shortcut};
use openblade_platform_windows::{
    agent_diagnostics::PerformanceShortcutNotice as Notice,
    reactive_input::{Event, Hid, Key, Report, Reset},
};
use tokio::sync::watch;

use super::{Decoders, M4Override, decode, supervise};
use crate::session_native::function_key::{RETRY, Source};

const FN_DOWN: [u8; 3] = [0x04, 0x0A, 0x00];
const FN_UP: [u8; 3] = [0x04, 0x00, 0x00];
/// The RZ09-0581 performance button, alone and with Fn (which is M4).
const BUTTON: [u8; 3] = [0x04, 0xD3, 0x00];
const FN_BUTTON: [u8; 3] = [0x04, 0x0A, 0xD3];
/// P on the Fn-layer keyboard report.
const P_REPORT: [u8; 3] = [0x01, 0x00, 0x13];

fn hid(device: Device, bytes: &[u8]) -> Event<Device> {
    Event::Hid(Hid {
        device,
        handle: 1,
        report: Report::new(bytes),
    })
}

/// P, pressed (`flags` 0) or released (1).
fn key(device: Device, flags: u16) -> Event<Device> {
    Event::Key(Key {
        device,
        make_code: 0x19,
        flags,
        virtual_key: 0x50,
        message_time: 0,
        observed: 0,
    })
}

/// The special keys override no M4.
fn no_override() -> M4Override {
    Arc::new(|_| false)
}

struct Stage {
    decoders: Decoders,
    m4: M4Override,
}

impl Stage {
    fn new() -> Self {
        Self {
            decoders: Decoders::default(),
            m4: no_override(),
        }
    }

    fn feed(&mut self, event: Event<Device>) -> Option<Shortcut> {
        decode(&mut self.decoders, &self.m4, &event)
    }
}

/// Managed's decoder no longer reads keys or the Fn-layer keyboard report:
/// Fn+P is the shared default Fn layer's on every model, which the Agent
/// does not port.
#[test]
fn only_the_rz09_0581_button_triggers() {
    let mut stage = Stage::new();
    assert_eq!(
        stage.feed(hid(Device::Rz09_0581, &BUTTON)),
        Some(Shortcut::DedicatedButton)
    );
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &FN_UP)), None);
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        assert_eq!(stage.feed(hid(device, &FN_DOWN)), None, "{device:?}");
        assert_eq!(stage.feed(hid(device, &P_REPORT)), None, "{device:?}");
        assert_eq!(stage.feed(key(device, 0)), None, "{device:?}");
        assert_eq!(stage.feed(key(device, 1)), None, "{device:?}");
        assert_eq!(stage.feed(hid(device, &FN_UP)), None, "{device:?}");
    }
    // The RZ09-0528 has no performance button.
    assert_eq!(stage.feed(hid(Device::Rz09_0528, &BUTTON)), None);
}

/// The RZ09-0581's Fn is its function reports': a short report keeps it, a
/// readable one without Fn releases it, and no reset clears it, as managed's
/// `performanceFunctionKeyPressed`. Fn with the button is M4.
#[test]
fn the_rz09_0581_fn_is_its_function_report_s_and_survives_every_reset() {
    let mut stage = Stage::new();
    stage.m4 = Arc::new(|device| device == Device::Rz09_0581);
    stage.feed(hid(Device::Rz09_0581, &FN_DOWN));
    stage.feed(hid(Device::Rz09_0581, &[0x04]));
    stage.feed(hid(Device::Rz09_0581, &[0x04, 0x00]));
    for reset in [Reset::PacketFailed, Reset::DeviceChanged, Reset::Session] {
        stage.feed(Event::Reset(reset));
    }
    assert!(stage.decoders.function_key);
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &FN_BUTTON)), None);
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &FN_UP)), None);
    assert!(!stage.decoders.function_key);
    assert_eq!(
        stage.feed(hid(Device::Rz09_0581, &BUTTON)),
        Some(Shortcut::DedicatedButton)
    );
}

#[test]
fn an_overridden_m4_press_is_the_special_keys_and_not_a_shortcut() {
    let overridden = Arc::new(AtomicUsize::new(1));
    let mut stage = Stage::new();
    stage.m4 = {
        let overridden = Arc::clone(&overridden);
        Arc::new(move |device| device == Device::Rz09_0581 && overridden.load(SeqCst) != 0)
    };
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &FN_BUTTON)), None);
    // Managed's special-key decoder sets Fn before the M4 check ends the
    // packet.
    assert!(stage.decoders.function_key);
    stage.feed(hid(Device::Rz09_0581, &FN_UP));
    // Without the override the same press is the performance button.
    overridden.store(0, SeqCst);
    assert_eq!(
        stage.feed(hid(Device::Rz09_0581, &FN_BUTTON)),
        Some(Shortcut::DedicatedButton)
    );
    // Only the M4 edge ends a packet, as in managed `ProcessHid`: a repeated
    // snapshot of the same press reaches the performance decoder, whose latch
    // the ended packet never set.
    overridden.store(1, SeqCst);
    stage.feed(hid(Device::Rz09_0581, &FN_UP));
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &FN_BUTTON)), None);
    assert_eq!(
        stage.feed(hid(Device::Rz09_0581, &FN_BUTTON)),
        Some(Shortcut::DedicatedButton)
    );
    // A button without Fn is no M4.
    stage.feed(hid(Device::Rz09_0581, &FN_UP));
    assert_eq!(
        stage.feed(hid(Device::Rz09_0581, &BUTTON)),
        Some(Shortcut::DedicatedButton)
    );
}

#[test]
fn a_reset_keeps_the_rz09_0581_latches_as_managed_does() {
    let mut stage = Stage::new();
    stage.feed(hid(Device::Rz09_0581, &BUTTON));
    for reset in [Reset::PacketFailed, Reset::DeviceChanged, Reset::Session] {
        stage.feed(Event::Reset(reset));
    }
    // Still held: the next snapshot with the button is no new press.
    assert_eq!(stage.feed(hid(Device::Rz09_0581, &BUTTON)), None);
}

// The sink's lifetime.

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

#[tokio::test(start_paused = true)]
async fn the_sink_runs_for_the_role_and_restarts_fresh() {
    let script = Arc::new(Script::default());
    script.failure.store(5, SeqCst);
    let published = Arc::new(Mutex::new(Vec::new()));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let (stop_tx, mut stop) = watch::channel(false);
    let task = {
        let (script, published, notices) = (
            Arc::clone(&script),
            Arc::clone(&published),
            Arc::clone(&notices),
        );
        tokio::spawn(async move {
            supervise(
                Fake(script),
                &no_override(),
                Arc::new(move |shortcut| published.lock().unwrap().push(shortcut)),
                &mut stop,
                |notice| notices.lock().unwrap().push(notice),
            )
            .await
        })
    };
    settle().await;
    // A sink that cannot start is reported once and retried.
    tokio::time::advance(RETRY).await;
    settle().await;
    assert_eq!(*notices.lock().unwrap(), [Notice::InputFailed(5)]);
    script.failure.store(0, SeqCst);
    tokio::time::advance(RETRY).await;
    settle().await;
    assert_eq!(script.runs.lock().unwrap().len(), 1);
    {
        let runs = script.runs.lock().unwrap();
        (runs[0].publish)(hid(Device::Rz09_0581, &BUTTON));
    }
    assert_eq!(*published.lock().unwrap(), [Shortcut::DedicatedButton]);
    // A sink that ends starts again with fresh decoders: the held button of
    // the old one is a new press to the new one.
    script.runs.lock().unwrap()[0].opened.take().unwrap()(Ok(()));
    (script.runs.lock().unwrap()[0].publish)(Event::Ended);
    settle().await;
    assert_eq!(script.live.load(SeqCst), 0);
    assert_eq!(notices.lock().unwrap().last(), Some(&Notice::InputEnded));
    tokio::time::advance(RETRY).await;
    settle().await;
    assert_eq!(script.live.load(SeqCst), 1);
    (script.runs.lock().unwrap()[1].publish)(hid(Device::Rz09_0581, &BUTTON));
    assert_eq!(
        *published.lock().unwrap(),
        [Shortcut::DedicatedButton, Shortcut::DedicatedButton]
    );
    stop_tx.send(true).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(script.live.load(SeqCst), 0);
}
