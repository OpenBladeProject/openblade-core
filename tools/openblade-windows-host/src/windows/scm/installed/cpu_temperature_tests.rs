//! The CPU temperature reader over in-memory helpers: the real supervisor,
//! task, request bounds and Stop, with no process or sensor.
use super::Host;
use super::fake::{Children, Helper, READY, TERMINAL, UNAVAILABLE, VALUE, child, frame, serving};
use std::{io, time::Duration};
use tokio::{
    task::yield_now,
    time::{Instant, advance, sleep},
};

/// The deadline of an observation that has 2 s left.
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

/// One observation's sample, answered or given up on.
async fn read(host: &Host) -> Option<i32> {
    host.request(deadline())?.temperature().await
}

/// Lets the reader task and the helpers run without moving the clock.
async fn settle() {
    for _ in 0..16 {
        yield_now().await;
    }
}

/// A helper the test drives, after its Ready exchange (sequence 1) and a
/// first reading (sequence 2) taken in the same sample, as managed's.
async fn ready(children: &Children, host: &Host) -> Helper {
    let (attached, mut helper) = child();
    children.push(Ok(attached));
    let pending = host.request(deadline()).unwrap();
    assert_eq!(helper.answer(READY, 0).await, 1);
    assert_eq!(helper.answer(VALUE, 50_000).await, 2);
    assert_eq!(pending.temperature().await, Some(50));
    helper
}

/// The first request starts the helper, which confirms readiness without a
/// temperature; each later sample is fresh and rounds up, as managed's.
#[tokio::test(start_paused = true)]
async fn readiness_then_fresh_readings_rounded_up() {
    let children = Children::default();
    children.push(Ok(serving(vec![47_001, 52_000])));
    let host = children.host();
    assert_eq!(read(&host).await, Some(48));
    assert_eq!(read(&host).await, Some(52));
    // Unavailable after the scripted readings: null, never the last value.
    assert_eq!(read(&host).await, None);
    assert_eq!(children.attached(), 1);
}

/// A helper that cannot start publishes null; the second consecutive
/// failure backs off for 1 s before another launch, as managed's.
#[tokio::test(start_paused = true)]
async fn a_helper_start_failure_backs_off_before_the_next_launch() {
    let children = Children::default();
    children.push(Err(io::ErrorKind::PermissionDenied.into()));
    children.push(Err(io::ErrorKind::PermissionDenied.into()));
    children.push(Ok(serving(vec![45_000])));
    let host = children.host();
    assert_eq!(read(&host).await, None);
    assert_eq!(read(&host).await, None);
    assert_eq!(children.attached(), 2);
    assert_eq!(read(&host).await, None);
    assert_eq!(children.attached(), 2, "launched during the back-off");
    advance(Duration::from_secs(1)).await;
    assert_eq!(read(&host).await, Some(45));
    assert_eq!(children.attached(), 3);
}

/// Readiness that never arrives: the observation stops waiting, the sample
/// ends at 1 s, initialization keeps its own 10 s, then the late child is
/// stopped and fences any replacement until its exit is confirmed.
#[tokio::test(start_paused = true)]
async fn a_startup_timeout_fences_the_late_child_until_it_exits() {
    let children = Children::default();
    let (late, mut helper) = child();
    children.push(Ok(late));
    children.push(Ok(serving(vec![44_000])));
    let host = children.host();
    assert_eq!(read(&host).await, None);
    // The Ready request reached the helper; it never answers.
    assert_eq!(helper.request().await, Some(1));
    sleep(Duration::from_secs(9)).await;
    settle().await;
    assert!(
        !helper.stop_requested(),
        "stopped before the startup deadline"
    );
    sleep(Duration::from_secs(1)).await;
    settle().await;
    assert!(
        helper.stop_requested(),
        "the startup deadline did not stop it"
    );
    for _ in 0..3 {
        assert_eq!(read(&host).await, None);
        advance(Duration::from_secs(1)).await;
    }
    assert_eq!(children.attached(), 1, "replaced before its exit");
    helper.exit();
    assert_eq!(read(&host).await, Some(44));
    assert_eq!(children.attached(), 2);
}

/// A sample with no reply within its 1 s budget retires the helper. The
/// observation stops waiting after 250 ms; that does not cancel the sample.
#[tokio::test(start_paused = true)]
async fn a_read_timeout_retires_the_helper() {
    let children = Children::default();
    let host = children.host();
    let mut helper = ready(&children, &host).await;
    let pending = host.request(deadline()).unwrap();
    let sequence = helper.request().await.unwrap();
    assert_eq!(pending.temperature().await, None);
    settle().await;
    assert!(
        !helper.stop_requested(),
        "the observation's wait cancelled the sample"
    );
    sleep(Duration::from_secs(1)).await;
    settle().await;
    assert!(helper.stop_requested());
    // A late reply is never published.
    helper.reply(sequence, VALUE, 50_000).await;
    assert_eq!(read(&host).await, None);
    assert_eq!(children.attached(), 1);
}

/// A malformed or terminal reply, or a helper that exits mid-read, retires
/// the helper and publishes null until a replacement reads.
#[tokio::test(start_paused = true)]
async fn malformed_terminal_and_broken_replies_retire_the_helper() {
    for fault in ["magic", "sequence", "ready", "terminal", "range", "exit"] {
        let children = Children::default();
        let host = children.host();
        let mut helper = ready(&children, &host).await;
        let pending = host.request(deadline()).unwrap();
        let sequence = helper.request().await.unwrap();
        match fault {
            "magic" => {
                let mut reply = frame(sequence, VALUE, 50_000);
                reply[0] ^= 1;
                helper.send(reply).await;
            }
            "sequence" => helper.reply(sequence + 1, VALUE, 50_000).await,
            "ready" => helper.reply(sequence, READY, 0).await,
            "terminal" => helper.reply(sequence, TERMINAL, 0).await,
            "range" => helper.reply(sequence, VALUE, 125_001).await,
            _ => helper.close(),
        }
        assert_eq!(pending.temperature().await, None, "{fault}");
        settle().await;
        assert!(helper.stop_requested(), "{fault}");
        assert_eq!(read(&host).await, None, "{fault}");
        assert_eq!(children.attached(), 1, "{fault}");
        helper.exit();
        children.push(Ok(serving(vec![55_000])));
        assert_eq!(read(&host).await, Some(55), "{fault}");
        assert_eq!(children.attached(), 2, "{fault}");
    }
}

/// An unavailable sensor publishes null and keeps the healthy helper.
#[tokio::test(start_paused = true)]
async fn an_unavailable_reading_keeps_the_helper() {
    let children = Children::default();
    let host = children.host();
    let mut helper = ready(&children, &host).await;
    let pending = host.request(deadline()).unwrap();
    helper.answer(UNAVAILABLE, 0).await;
    assert_eq!(pending.temperature().await, None);
    let pending = host.request(deadline()).unwrap();
    helper.answer(VALUE, 61_000).await;
    assert_eq!(pending.temperature().await, Some(61));
    assert!(!helper.stop_requested());
    assert_eq!(children.attached(), 1);
}

/// Two consecutive retired helpers: the second replacement waits for its
/// predecessor's exit and the 1 s back-off, then reads again.
#[tokio::test(start_paused = true)]
async fn a_poisoned_helper_recovers_after_its_exit_and_the_back_off() {
    let children = Children::default();
    let host = children.host();
    let mut first = ready(&children, &host).await;
    let pending = host.request(deadline()).unwrap();
    first.answer(TERMINAL, 0).await;
    assert_eq!(pending.temperature().await, None);
    first.stopped().await;
    first.exit();

    let (attached, mut second) = child();
    children.push(Ok(attached));
    let pending = host.request(deadline()).unwrap();
    assert_eq!(second.answer(READY, 0).await, 4);
    second.answer(TERMINAL, 0).await;
    assert_eq!(pending.temperature().await, None);
    second.stopped().await;
    second.exit();

    children.push(Ok(serving(vec![58_000])));
    assert_eq!(read(&host).await, None, "launched during the back-off");
    assert_eq!(children.attached(), 2);
    advance(Duration::from_secs(1)).await;
    assert_eq!(read(&host).await, Some(58));
    assert_eq!(children.attached(), 3);
}

/// Stop drops a sample in flight, which asks the helper to stop, and waits
/// for nothing; no request is served after it.
#[tokio::test(start_paused = true)]
async fn stop_while_a_read_is_in_flight_retires_the_helper_without_waiting() {
    let children = Children::default();
    let host = children.host();
    let mut helper = ready(&children, &host).await;
    let pending = host.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(3));
    host.stop();
    settle().await;
    assert!(helper.stop_requested());
    assert_eq!(pending.temperature().await, None);
    assert!(host.request(deadline()).is_none());
    assert_eq!(children.attached(), 1);
}

/// One request may wait behind a running sample and any further one gets
/// none; a waiting request whose time ran out is never sent to the helper.
#[tokio::test(start_paused = true)]
async fn one_request_waits_and_an_expired_one_is_skipped() {
    let children = Children::default();
    let host = children.host();
    let mut helper = ready(&children, &host).await;
    let running = host.request(deadline()).unwrap();
    assert_eq!(helper.request().await, Some(3));
    // Its time ends 100 ms from now, 500 ms before its deadline.
    let waiting = host
        .request(Instant::now() + Duration::from_millis(600))
        .unwrap();
    assert!(
        host.request(deadline()).is_none(),
        "a second request waited"
    );
    assert!(
        host.request(Instant::now() + Duration::from_millis(500))
            .is_none(),
        "a request without time was accepted"
    );
    advance(Duration::from_millis(200)).await;
    helper.reply(3, VALUE, 40_000).await;
    assert_eq!(running.temperature().await, Some(40));
    assert_eq!(waiting.temperature().await, None);
    // The expired request was skipped: the next request is the next sample.
    let pending = host.request(deadline()).unwrap();
    assert_eq!(helper.answer(VALUE, 41_000).await, 4);
    assert_eq!(pending.temperature().await, Some(41));
}

/// A reading the managed codec refuses (above 115 C) is published as null.
#[tokio::test(start_paused = true)]
async fn a_reading_above_the_codec_bound_is_null() {
    let children = Children::default();
    children.push(Ok(serving(vec![115_000, 115_001])));
    let host = children.host();
    assert_eq!(read(&host).await, Some(115));
    assert_eq!(read(&host).await, None);
}

/// No source reads nothing.
#[tokio::test(start_paused = true)]
async fn no_source_reads_nothing() {
    assert!(Host::none().request(deadline()).is_none());
}

/// The installed reader's launcher is given the PawnIO admission over the
/// machine, run afresh for each launch: an absent PawnIO refuses it.
#[cfg(windows)]
#[test]
fn the_installed_reader_is_admitted_by_pawnio() {
    use super::pawnio::{Binding, Configuration, Machine, Service};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct NoService;
    impl Service for NoService {
        fn configuration(&self) -> io::Result<Configuration> {
            unreachable!("no service")
        }
        fn state(&self) -> io::Result<u32> {
            unreachable!("no service")
        }
    }
    /// No PawnIO service, registration or device.
    struct Absent(Arc<AtomicUsize>);
    impl Machine for Absent {
        type Service = NoService;
        fn windows(&self) -> io::Result<String> {
            Ok(r"C:\Windows".into())
        }
        fn program_files(&self) -> io::Result<String> {
            Ok(r"C:\Program Files".into())
        }
        fn service(&self) -> io::Result<Option<NoService>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
        fn uninstall_registered(&self) -> io::Result<bool> {
            Ok(false)
        }
        fn instances(&self) -> io::Result<Vec<String>> {
            Ok(Vec::new())
        }
        fn locate(&self, _: &str) -> (u32, u32) {
            (0x0D, 0)
        }
        fn binding(&self, _: &str) -> io::Result<Option<Binding>> {
            Ok(None)
        }
        fn device_status(&self, _: u32) -> u32 {
            0
        }
        fn verify_catalog(&self, _: &str, _: &str) -> io::Result<String> {
            unreachable!("no service")
        }
        fn file_exists(&self, _: &str) -> bool {
            unreachable!("no service")
        }
        fn verify_embedded_signature(&self, _: &str) -> io::Result<String> {
            unreachable!("no service")
        }
    }

    let inspected = Arc::new(AtomicUsize::new(0));
    let mut given = None;
    let host = Host::admitted_by(Absent(inspected.clone()), |admission| {
        given = Some(admission);
        Host::none()
    });
    let admission = given.expect("the launcher was given no admission");
    for launches in 1..=2 {
        assert_eq!(
            admission().unwrap_err().to_string(),
            "PawnIO is not installed."
        );
        assert_eq!(inspected.load(Ordering::SeqCst), launches);
    }
    drop(host);
}

/// The automatic Fan Stop sample's CPU half (`Host::request_until`).
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
mod fan_stop_temperatures {
    use super::*;

    /// The request keeps no reply reserve and is waited for until its own
    /// time, past an observation's 250 ms; a reply after that time is none,
    /// and a request whose time has passed is refused.
    #[tokio::test(start_paused = true)]
    async fn a_sample_is_waited_for_until_its_own_time() {
        let children = Children::default();
        let host = children.host();
        let mut helper = ready(&children, &host).await;
        assert!(host.request_until(Instant::now()).is_none());
        let short = Duration::from_millis(400);
        assert!(host.request(Instant::now() + short).is_none());
        let pending = host.request_until(Instant::now() + short).unwrap();
        let (answer, ()) = tokio::join!(pending.answer(), async {
            let sequence = helper.request().await.unwrap();
            sleep(Duration::from_millis(300)).await;
            helper.reply(sequence, VALUE, 40_000).await;
        });
        assert_eq!(answer, Some(Some(40)));

        let pending = host.request_until(Instant::now() + short).unwrap();
        let asked = Instant::now();
        let ((answer, waited), ()) =
            tokio::join!(async { (pending.answer().await, asked.elapsed()) }, async {
                let sequence = helper.request().await.unwrap();
                sleep(short + Duration::from_millis(100)).await;
                helper.reply(sequence, VALUE, 41_000).await;
            });
        assert_eq!((answer, waited), (None, short));
        // The late reply kept the helper healthy.
        assert_eq!(
            tokio::join!(read(&host), helper.answer(VALUE, 42_000)),
            (Some(42), 5)
        );
    }

    /// While a sample runs and another waits, the Fan Stop request is
    /// refused rather than queued.
    #[tokio::test(start_paused = true)]
    async fn a_request_behind_a_running_and_a_waiting_sample_is_refused() {
        let children = Children::default();
        let host = children.host();
        let mut helper = ready(&children, &host).await;
        let running = host.request(deadline()).unwrap();
        assert_eq!(helper.request().await, Some(3));
        let waiting = host.request(deadline()).unwrap();
        assert!(host.request_until(deadline()).is_none());
        helper.reply(3, VALUE, 40_000).await;
        assert_eq!(running.temperature().await, Some(40));
        let (published, sequence) =
            tokio::join!(waiting.temperature(), helper.answer(VALUE, 41_000));
        assert_eq!((published, sequence), (Some(41), 4));
        let pending = host.request_until(deadline()).unwrap();
        let (answer, _) = tokio::join!(pending.answer(), helper.answer(VALUE, 42_000));
        assert_eq!(answer, Some(Some(42)));
    }
}
