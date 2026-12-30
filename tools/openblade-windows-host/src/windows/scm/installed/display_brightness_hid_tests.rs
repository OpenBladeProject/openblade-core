//! Managed parity for the display-brightness HID input: the control buffer,
//! the transport's path cache, the controller's replies, the lane's
//! submission outcomes and the runtime's held-usage state machine. Managed's
//! own replies are replayed from `tests/data/display-brightness-hid-vectors.json`.
//! No Windows call is reached.

use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use tokio::time::Instant;

use super::fake::{self, Shared};
use super::*;

const VECTORS: &str = include_str!("../../../../tests/data/display-brightness-hid-vectors.json");

fn later() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn applied(message: &str) -> Outcome {
    Outcome {
        status: 1,
        message: message.to_owned(),
    }
}

fn failed(message: &str) -> Outcome {
    Outcome {
        status: 3,
        message: message.to_owned(),
    }
}

fn verified() -> io::Result<Option<fn() -> bool>> {
    Ok(Some(|| true))
}

fn unverified() -> io::Result<Option<fn() -> bool>> {
    Ok(None)
}

/// This process may write, which only a release nobody owes asks.
fn may_write() -> bool {
    true
}

fn usages(script: &Shared) -> Vec<Usage> {
    script.lock().unwrap().usages.clone()
}

fn push(script: &Shared, write: WriteResult) {
    script.lock().unwrap().writes.push_back(write);
}

/// Waits, without holding the runtime, until the lane has taken `count`
/// submissions.
async fn taken(script: &Shared, count: usize) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while script.lock().unwrap().usages.len() < count {
        assert!(std::time::Instant::now() < deadline, "the lane takes it");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[test]
fn control_buffer_is_managed_type_ten_consumer_control() {
    for usage in [Usage::Released, Usage::Increment, Usage::Decrement] {
        let buffer = control_buffer(usage);
        let mut expected = [0_u8; 32];
        expected[4] = 10;
        expected[8..10].copy_from_slice(&usage.wire().to_le_bytes());
        assert_eq!(buffer, expected);
    }
    assert_eq!(SUBMIT_INPUT_IOCTL, 0x8888_3020);
}

#[derive(Default)]
struct Scripted {
    resolutions: VecDeque<io::Result<(Option<String>, WriteResult)>>,
    writes: VecDeque<io::Result<WriteResult>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Device for Scripted {
    fn resolve(&mut self) -> io::Result<(Option<String>, WriteResult)> {
        self.calls.lock().unwrap().push("resolve".into());
        self.resolutions
            .pop_front()
            .unwrap_or_else(|| Ok((Some("path-a".into()), WriteResult::applied())))
    }

    fn write(&mut self, path: &str, usage: Usage) -> io::Result<WriteResult> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("write {path} {}", usage.wire()));
        self.writes
            .pop_front()
            .unwrap_or_else(|| Ok(WriteResult::applied()))
    }
}

fn transport(script: impl FnOnce(&mut Scripted)) -> (Transport<Scripted>, Arc<Mutex<Vec<String>>>) {
    let mut device = Scripted::default();
    script(&mut device);
    let calls = device.calls.clone();
    (Transport::new(device), calls)
}

fn calls(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    std::mem::take(&mut *log.lock().unwrap())
}

#[test]
fn transport_caches_a_written_path_until_it_reports_unavailable() {
    let (mut transport, log) = transport(|device| {
        device.writes = VecDeque::from([
            Ok(WriteResult::applied()),
            Ok(WriteResult::applied()),
            Ok(WriteResult::unavailable(Some("gone".into()))),
            Ok(WriteResult::applied()),
        ]);
        device.resolutions = VecDeque::from([
            Ok((Some("path-a".into()), WriteResult::applied())),
            Ok((Some("path-b".into()), WriteResult::applied())),
        ]);
    });
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::applied()
    );
    assert_eq!(calls(&log), ["resolve", "write path-a 111"]);
    assert_eq!(transport.set_usage(Usage::Released), WriteResult::applied());
    assert_eq!(calls(&log), ["write path-a 0"]);
    // Unavailable comes before an IOCTL, so the press is resolved once more.
    assert_eq!(
        transport.set_usage(Usage::Decrement),
        WriteResult::applied()
    );
    assert_eq!(
        calls(&log),
        ["write path-a 112", "resolve", "write path-b 112"]
    );
}

#[test]
fn transport_never_retries_a_failed_write_or_caches_an_unwritten_path() {
    let (mut transport, log) = transport(|device| {
        device.writes = VecDeque::from([
            Ok(WriteResult::failed(Some("IOCTL failed".into()))),
            Ok(WriteResult::applied()),
            Ok(WriteResult::failed(None)),
        ]);
    });
    // A failed first write may have submitted: it is reported, not retried,
    // and its path is not cached.
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::failed(Some("IOCTL failed".into()))
    );
    assert_eq!(calls(&log), ["resolve", "write path-a 111"]);
    assert_eq!(transport.set_usage(Usage::Released), WriteResult::applied());
    assert_eq!(calls(&log), ["resolve", "write path-a 0"]);
    // A failed cached write is not retried through a new resolution.
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::failed(None)
    );
    assert_eq!(calls(&log), ["write path-a 111"]);
}

#[test]
fn transport_reports_resolution_refusals_and_errors_as_managed_does() {
    let (mut transport, log) = transport(|device| {
        device.resolutions = VecDeque::from([
            Ok((None, WriteResult::unavailable(Some("absent".into())))),
            Ok((None, WriteResult::failed(Some("untrusted control".into())))),
            Err(io::Error::other("enumeration failed")),
        ]);
        device.writes = VecDeque::from([Err(io::Error::other("open failed"))]);
    });
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::unavailable(Some("absent".into()))
    );
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::failed(Some("untrusted control".into()))
    );
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::failed(Some("enumeration failed".into()))
    );
    assert_eq!(
        transport.set_usage(Usage::Increment),
        WriteResult::failed(Some("open failed".into()))
    );
    assert_eq!(
        calls(&log),
        [
            "resolve",
            "resolve",
            "resolve",
            "resolve",
            "write path-a 111"
        ]
    );
}

#[test]
fn transport_availability_resolves_without_seeding_the_cache() {
    let (mut transport, log) = transport(|device| {
        device.resolutions = VecDeque::from([
            Ok((Some("path-a".into()), WriteResult::applied())),
            Ok((None, WriteResult::unavailable(None))),
            Ok((None, WriteResult::failed(Some("untrusted".into())))),
            Err(io::Error::other("enumeration failed")),
        ]);
    });
    assert_eq!(transport.availability(), AVAILABILITY_AVAILABLE);
    assert_eq!(transport.availability(), AVAILABILITY_UNAVAILABLE);
    assert_eq!(transport.availability(), AVAILABILITY_UNKNOWN);
    assert_eq!(transport.availability(), AVAILABILITY_UNKNOWN);
    assert_eq!(calls(&log), ["resolve"; 4]);
    transport.set_usage(Usage::Released);
    assert_eq!(calls(&log), ["resolve", "write path-a 0"]);
    // A panicked call leaves nothing cached.
    Hid::recover_from_panic(&mut transport);
    transport.set_usage(Usage::Released);
    assert_eq!(calls(&log), ["resolve", "write path-a 0"]);
}

#[test]
fn reply_is_managed_controller_mapping() {
    assert_eq!(reply(&WriteResult::applied()), applied(SUBMITTED));
    assert_eq!(
        reply(&WriteResult::unavailable(Some("absent".into()))),
        Outcome::blocked(PATH_UNAVAILABLE)
    );
    assert_eq!(reply(&WriteResult::failed(None)), failed(UNCONFIRMED));
    assert_eq!(
        reply(&WriteResult::failed(Some(" \t".into()))),
        failed(UNCONFIRMED)
    );
    assert_eq!(
        reply(&WriteResult::failed(Some("IOCTL failed".into()))),
        failed("The display-brightness HID state could not be confirmed: IOCTL failed")
    );
}

#[tokio::test]
async fn lane_submits_on_its_own_thread_and_answers() {
    let (lane, script) = fake::lane();
    push(&script, WriteResult::failed(Some("x".into())));
    assert_eq!(
        lane.submit(Usage::Increment, Duration::from_secs(1)).await,
        Called::Done(WriteResult::failed(Some("x".into())))
    );
    assert_eq!(
        lane.submit(Usage::Released, Duration::from_secs(1)).await,
        Called::Done(WriteResult::applied())
    );
    assert_eq!(usages(&script), [Usage::Increment, Usage::Released]);
}

#[tokio::test]
async fn lane_abandons_a_started_call_and_never_starts_a_withdrawn_one() {
    let (lane, script) = fake::lane();
    let release = fake::hold(&script);
    // Started well within its budget, it is abandoned at the budget's end.
    let (started, ()) = tokio::join!(
        lane.submit(Usage::Increment, Duration::from_secs(1)),
        taken(&script, 1)
    );
    assert_eq!(started, Called::Abandoned);
    // Queued behind the held call, it times out before starting.
    assert_eq!(
        lane.submit(Usage::Decrement, Duration::from_millis(50))
            .await,
        Called::NotStarted
    );
    script.lock().unwrap().hold = None;
    release();
    assert_eq!(
        lane.submit(Usage::Released, Duration::from_secs(1)).await,
        Called::Done(WriteResult::applied())
    );
    assert_eq!(usages(&script), [Usage::Increment, Usage::Released]);
}

#[tokio::test]
async fn lane_refuses_a_submission_beyond_its_queue_at_once() {
    let (lane, script) = fake::lane();
    let release = fake::hold(&script);
    let first = tokio::spawn({
        let lane = lane.clone();
        async move { lane.submit(Usage::Increment, Duration::from_secs(5)).await }
    });
    taken(&script, 1).await;
    let queued: Vec<_> = [Usage::Released, Usage::Decrement]
        .into_iter()
        .map(|usage| {
            let lane = lane.clone();
            tokio::spawn(async move { lane.submit(usage, Duration::from_secs(5)).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let started = std::time::Instant::now();
    assert_eq!(
        lane.submit(Usage::Increment, Duration::from_secs(5)).await,
        Called::NotStarted
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    script.lock().unwrap().hold = None;
    release();
    assert_eq!(first.await.unwrap(), Called::Done(WriteResult::applied()));
    for queued in queued {
        assert_eq!(queued.await.unwrap(), Called::Done(WriteResult::applied()));
    }
    assert_eq!(
        usages(&script),
        [Usage::Increment, Usage::Released, Usage::Decrement]
    );
}

#[tokio::test]
async fn lane_survives_a_panicking_call_as_abandoned() {
    let (lane, script) = fake::lane();
    script.lock().unwrap().panic_next = true;
    assert_eq!(
        lane.submit(Usage::Increment, Duration::from_secs(1)).await,
        Called::Abandoned
    );
    assert_eq!(
        lane.submit(Usage::Released, Duration::from_secs(1)).await,
        Called::Done(WriteResult::applied())
    );
    assert_eq!(usages(&script), [Usage::Increment, Usage::Released]);
}

#[tokio::test]
async fn lane_publishes_availability_without_waiting_for_windows() {
    let (lane, script) = fake::lane();
    script.lock().unwrap().availability = AVAILABILITY_AVAILABLE;
    assert_eq!(lane.availability(), AVAILABILITY_UNKNOWN);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while lane.availability() != AVAILABILITY_AVAILABLE {
        assert!(std::time::Instant::now() < deadline, "the probe publishes");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    // A fresh resolution stands for its lifetime: no further probe.
    script.lock().unwrap().availability = AVAILABILITY_UNAVAILABLE;
    for _ in 0..10 {
        assert_eq!(lane.availability(), AVAILABILITY_AVAILABLE);
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(script.lock().unwrap().probes, 1);
    assert!(usages(&script).is_empty());
}

#[tokio::test]
async fn held_usage_is_submitted_once_then_released() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane = Some(&*lane);
    for (usage, expected) in [
        (Usage::Decrement, applied(SUBMITTED)),
        (Usage::Decrement, applied(REMAINS_ASSERTED)),
        (Usage::Released, applied(SUBMITTED)),
    ] {
        assert_eq!(
            set_usage(&held, lane, usage, later(), may_write, verified)
                .await
                .unwrap(),
            expected
        );
    }
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Decrement, Usage::Released]
    );
    assert_eq!(
        *held.borrow(),
        Held {
            asserted: Usage::Released,
            release_required: false,
            neutralization_pending: false,
            owed: None,
        }
    );
}

#[tokio::test]
async fn a_restarted_service_neutralizes_before_its_first_press() {
    let (lane, script) = fake::lane();
    // The state a restart starts from: nothing persisted, neutralization
    // pending.
    let held = RefCell::new(Held::default());
    assert!(held.borrow().neutralization_pending);
    set_usage(
        &held,
        Some(&lane),
        Usage::Increment,
        later(),
        may_write,
        verified,
    )
    .await
    .unwrap();
    assert_eq!(usages(&script), [Usage::Released, Usage::Increment]);
}

#[tokio::test]
async fn an_unverified_device_blocks_before_the_transport() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    assert_eq!(
        set_usage(
            &held,
            Some(&lane),
            Usage::Increment,
            later(),
            may_write,
            unverified
        )
        .await
        .unwrap(),
        Outcome::blocked(DEVICE_REQUIRED)
    );
    assert!(usages(&script).is_empty());
    assert_eq!(*held.borrow(), Held::default());
}

/// A release that no press of this process owes, such as the key-up of a
/// press an earlier Service process sent, goes whatever a press would be
/// refused for, as managed's does, but not while this process may not write.
/// The release this process's own press owes asks nothing.
#[tokio::test]
async fn a_release_asks_only_whether_the_process_may_write() {
    fn unasked() -> io::Result<Option<fn() -> bool>> {
        panic!("a release takes no press admission")
    }
    let (lane, script) = fake::lane();
    let lane = Some(&*lane);
    let restarted = Held::default();
    let released = Held {
        neutralization_pending: false,
        ..restarted
    };
    for prior in [restarted, released] {
        let held = RefCell::new(prior);
        let may_not = || false;
        assert_eq!(
            set_usage(&held, lane, Usage::Released, later(), may_not, unasked)
                .await
                .unwrap(),
            Outcome::blocked(DEVICE_REQUIRED)
        );
        assert!(usages(&script).is_empty());
        assert_eq!(*held.borrow(), prior);
        assert_eq!(
            set_usage(&held, lane, Usage::Released, later(), may_write, unasked)
                .await
                .unwrap(),
            applied(SUBMITTED)
        );
        assert_eq!(*held.borrow(), Held::RELEASED);
        assert_eq!(
            std::mem::take(&mut script.lock().unwrap().usages),
            [Usage::Released]
        );
    }
    let held = RefCell::default();
    set_usage(&held, lane, Usage::Increment, later(), may_write, verified)
        .await
        .unwrap();
    let not_asked = || panic!("an owed release asks nothing");
    assert_eq!(
        set_usage(&held, lane, Usage::Released, later(), not_asked, unasked)
            .await
            .unwrap(),
        applied(SUBMITTED)
    );
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Increment, Usage::Released]
    );
}

#[tokio::test]
async fn admission_refused_again_before_the_press_submits_nothing_more() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let refused = || -> io::Result<Option<fn() -> bool>> { Ok(Some(|| false)) };
    assert_eq!(
        set_usage(
            &held,
            Some(&lane),
            Usage::Increment,
            later(),
            may_write,
            refused
        )
        .await
        .unwrap(),
        Outcome::blocked(DEVICE_REQUIRED)
    );
    // Only the neutralizing release reached the transport.
    assert_eq!(usages(&script), [Usage::Released]);
    assert!(!held.borrow().release_required);
}

#[tokio::test]
async fn fatal_admission_fails_closed_without_submitting() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let fatal = || -> io::Result<Option<fn() -> bool>> { Err(io::Error::other("fatal")) };
    let error = set_usage(
        &held,
        Some(&lane),
        Usage::Increment,
        later(),
        may_write,
        fatal,
    )
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "fatal");
    assert!(usages(&script).is_empty());
}

#[tokio::test]
async fn an_absent_lane_refuses_as_the_unavailable_path() {
    let held = RefCell::default();
    assert_eq!(
        set_usage(&held, None, Usage::Increment, later(), may_write, verified)
            .await
            .unwrap(),
        Outcome::blocked(PATH_UNAVAILABLE)
    );
    assert_eq!(
        release(&held, None, later()).await,
        Outcome::blocked(PATH_UNAVAILABLE)
    );
    assert_eq!(*held.borrow(), Held::default());
}

#[tokio::test]
async fn a_press_that_outlives_its_budget_is_held_and_never_replayed() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane = Some(&*lane);
    set_usage(&held, lane, Usage::Released, later(), may_write, verified)
        .await
        .unwrap();
    let release_hold = fake::hold(&script);
    // The lane is idle, so the press starts at once; the budget is generous.
    let deadline = Instant::now() + ANSWER_MARGIN + Duration::from_secs(1);
    assert_eq!(
        set_usage(&held, lane, Usage::Increment, deadline, may_write, verified)
            .await
            .unwrap(),
        failed(
            "The display-brightness HID state could not be confirmed: \
             the submission did not finish within its budget"
        )
    );
    assert_eq!(
        *held.borrow(),
        Held {
            asserted: Usage::Increment,
            release_required: true,
            neutralization_pending: false,
            owed: None,
        }
    );
    script.lock().unwrap().hold = None;
    release_hold();
    // The same press is already held; the next one owes a release first.
    assert_eq!(
        set_usage(&held, lane, Usage::Increment, later(), may_write, verified)
            .await
            .unwrap(),
        applied(REMAINS_ASSERTED)
    );
    set_usage(&held, lane, Usage::Decrement, later(), may_write, verified)
        .await
        .unwrap();
    assert_eq!(
        usages(&script),
        [
            Usage::Released,
            Usage::Increment,
            Usage::Released,
            Usage::Decrement
        ]
    );
}

#[tokio::test]
async fn a_dropped_request_after_the_press_started_still_owes_its_release() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane = Some(&*lane);
    set_usage(&held, lane, Usage::Released, later(), may_write, verified)
        .await
        .unwrap();
    let release_hold = fake::hold(&script);
    tokio::select! {
        _ = set_usage(&held, lane, Usage::Decrement, later(), may_write, verified) => {
            panic!("the press is held on the lane");
        }
        () = taken(&script, 2) => {}
    }
    assert!(held.borrow().release_required);
    assert_eq!(held.borrow().asserted, Usage::Decrement);
    script.lock().unwrap().hold = None;
    release_hold();
    assert_eq!(release(&held, lane, later()).await, applied(SUBMITTED));
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Decrement, Usage::Released]
    );
    assert!(!held.borrow().release_required);
}

#[tokio::test]
async fn a_request_dropped_before_its_press_started_submits_nothing() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane_ref = Some(&*lane);
    set_usage(
        &held,
        lane_ref,
        Usage::Released,
        later(),
        may_write,
        verified,
    )
    .await
    .unwrap();
    // Hold the lane on another call, so the press stays queued.
    let release_hold = fake::hold(&script);
    let busy = tokio::spawn({
        let lane = lane.clone();
        async move { lane.submit(Usage::Released, Duration::from_secs(5)).await }
    });
    taken(&script, 2).await;
    tokio::select! {
        _ = set_usage(&held, lane_ref, Usage::Increment, later(), may_write, verified) => {
            panic!("the press waits behind the busy lane");
        }
        () = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    script.lock().unwrap().hold = None;
    release_hold();
    busy.await.unwrap();
    // The withdrawn press never reached the transport, so the dropped
    // request left the state it found: nothing held, nothing owed.
    assert_eq!(usages(&script), [Usage::Released, Usage::Released]);
    assert_eq!(
        *held.borrow(),
        Held {
            asserted: Usage::Released,
            release_required: false,
            neutralization_pending: false,
            owed: None,
        }
    );
    // The same press is therefore sent, not answered as already held.
    assert_eq!(
        set_usage(
            &held,
            lane_ref,
            Usage::Increment,
            later(),
            may_write,
            verified
        )
        .await
        .unwrap(),
        applied(SUBMITTED)
    );
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Released, Usage::Increment]
    );
}

fn write_result(value: &Value) -> WriteResult {
    let error = value["error"].as_str().map(str::to_owned);
    match value["status"].as_str() {
        Some("Applied") => WriteResult::applied(),
        Some("Unavailable") => WriteResult::unavailable(error),
        Some("Failed") => WriteResult::failed(error),
        other => panic!("unknown write status {other:?}"),
    }
}

fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .unwrap_or_else(|| panic!("{value} is a number"))
}

/// A recorded wire usage, which managed recorded only for defined usages.
fn wire(value: &Value) -> Usage {
    Usage::from_wire(u16::try_from(number(value)).unwrap()).expect("a defined usage")
}

#[test]
fn managed_buffers_replay() {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    assert_eq!(number(&root["ioctl"]), u64::from(SUBMIT_INPUT_IOCTL));
    let buffers = root["buffers"].as_array().unwrap();
    assert_eq!(buffers.len(), 3);
    for row in buffers {
        let usage = wire(&row["usage"]);
        let hex: String = control_buffer(usage)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(row["buffer"].as_str().unwrap(), hex, "usage {usage:?}");
    }
}

#[tokio::test]
async fn managed_sequences_replay() {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let sequences = root["sequences"].as_array().unwrap();
    assert!(sequences.len() >= 10);
    for row in sequences {
        let name = row["name"].as_str().unwrap();
        let (lane, script) = fake::lane();
        for write in row["writes"].as_array().unwrap() {
            push(&script, write_result(write));
        }
        let admitted = row["verified"].as_bool().unwrap();
        let held = RefCell::default();
        let steps = row["steps"].as_array().unwrap();
        let requests = row["requests"].as_array().unwrap();
        assert_eq!(steps.len(), requests.len(), "{name}");
        for (request, step) in requests.iter().zip(steps) {
            let usage = wire(request);
            let admit = || -> io::Result<Option<fn() -> bool>> {
                Ok(admitted.then_some((|| true) as fn() -> bool))
            };
            let outcome = set_usage(&held, Some(&lane), usage, later(), may_write, admit)
                .await
                .unwrap();
            let expected = Outcome {
                status: u8::try_from(number(&step["status"])).unwrap(),
                message: step["message"].as_str().unwrap().to_owned(),
            };
            assert_eq!(outcome, expected, "{name} usage {usage:?}");
        }
        let expected: Vec<Usage> = row["usages"].as_array().unwrap().iter().map(wire).collect();
        assert_eq!(usages(&script), expected, "{name}");
    }
}

#[tokio::test]
async fn an_owed_release_queued_behind_a_running_press_runs_after_it() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane_ref = Some(&*lane);
    set_usage(
        &held,
        lane_ref,
        Usage::Released,
        later(),
        may_write,
        verified,
    )
    .await
    .unwrap();
    // The press starts and its request is dropped while it runs, as Stop
    // drops every connection first.
    let unblock = fake::hold(&script);
    tokio::select! {
        _ = set_usage(&held, lane_ref, Usage::Increment, later(), may_write, verified) => {
            panic!("the press is held on the lane");
        }
        () = taken(&script, 2) => {}
    }
    assert!(held.borrow().release_required);
    // Stop's release waits its whole share behind the press; it is not
    // withdrawn when the share ends, and stays owed.
    let owed = |held: &Held| held.release_required;
    let outcome = release_owed(
        &held,
        lane_ref,
        Instant::now() + Duration::from_millis(50),
        owed,
    )
    .await;
    assert_eq!(outcome, Some(failed(UNFINISHED_REPLY)));
    assert_eq!(usages(&script), [Usage::Released, Usage::Increment]);
    // The driver sees Released next, so a same-direction press is sent
    // again rather than answered as still asserted.
    assert_eq!(held.borrow().asserted, Usage::Released);
    assert!(held.borrow().owed.is_some());
    // A boundary while it is queued queues no other.
    assert_eq!(
        release_owed(&held, lane_ref, Instant::now(), owed).await,
        Some(failed(UNFINISHED_REPLY))
    );
    script.lock().unwrap().hold = None;
    unblock();
    // The press finishes, then the queued release runs: the usage the
    // driver saw last is Released, and its late Applied answer settles the
    // held state.
    taken(&script, 3).await;
    settled(&held, lane_ref).await;
    assert_eq!(*held.borrow(), Held::RELEASED);
    assert_eq!(release_owed(&held, lane_ref, later(), owed).await, None);
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Increment, Usage::Released]
    );
}

const UNFINISHED_REPLY: &str = "The display-brightness HID state could not be confirmed: \
                                the submission did not finish within its budget";

/// Waits, without holding the runtime, until an owed release has answered
/// and its answer is settled.
async fn settled(held: &RefCell<Held>, lane: Option<&Lane>) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        reconcile(held, lane);
        if held.borrow().owed.is_none() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the release answers");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// A boundary with no time left still queues the release it owes. It is
/// owed until it answers: a same-direction press meanwhile releases first
/// and is then sent, and one that fails leaves the release required.
#[tokio::test]
async fn an_owed_release_with_no_share_stays_owed_until_it_answers() {
    for applies in [true, false] {
        let (lane, script) = fake::lane();
        let lane_ref = Some(&*lane);
        let held = RefCell::new(Held {
            asserted: Usage::Increment,
            release_required: true,
            neutralization_pending: false,
            owed: None,
        });
        let unblock = fake::hold(&script);
        if !applies {
            push(&script, WriteResult::failed(Some("IOCTL failed".into())));
        }
        let outcome = release_owed(&held, lane_ref, Instant::now(), |held| {
            held.release_required
        })
        .await;
        assert_eq!(outcome, Some(failed(UNFINISHED_REPLY)), "{applies}");
        taken(&script, 1).await;
        unblock();
        settled(&held, lane_ref).await;
        let expected = if applies {
            Held::RELEASED
        } else {
            Held {
                asserted: Usage::Released,
                release_required: true,
                neutralization_pending: false,
                owed: None,
            }
        };
        assert_eq!(*held.borrow(), expected, "{applies}");
        assert_eq!(
            set_usage(
                &held,
                lane_ref,
                Usage::Increment,
                later(),
                may_write,
                verified
            )
            .await
            .unwrap(),
            applied(SUBMITTED),
            "{applies}"
        );
        let mut sent = vec![Usage::Released];
        if !applies {
            sent.push(Usage::Released);
        }
        sent.push(Usage::Increment);
        assert_eq!(usages(&script), sent, "{applies}");
    }
}

/// A key-up while a boundary's release is still on the lane is owed, though
/// the usage no longer counts as asserted, so it goes at once. Once that
/// release was applied nothing is owed, even before anyone settled it, and
/// the key-up asks whether the process may write.
#[tokio::test]
async fn a_key_up_is_judged_by_what_the_boundary_s_release_left_owed() {
    for answered in [false, true] {
        let (lane, script) = fake::lane();
        let lane_ref = Some(&*lane);
        let held = RefCell::new(Held {
            asserted: Usage::Increment,
            release_required: true,
            ..Held::RELEASED
        });
        let unblock = fake::hold(&script);
        release_owed(&held, lane_ref, Instant::now(), |held| {
            held.release_required
        })
        .await;
        let queued = *held.borrow();
        assert!(queued.asserted == Usage::Released && queued.release_required);
        if answered {
            unblock();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while lane.owed_end(queued.owed.unwrap()).is_none() {
                assert!(std::time::Instant::now() < deadline, "the release answers");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(*held.borrow(), queued);
        }
        let may_not = || false;
        let up = set_usage(
            &held,
            lane_ref,
            Usage::Released,
            later(),
            may_not,
            unverified,
        );
        let (up, ()) = tokio::join!(up, async { unblock() });
        let (outcome, sent) = if answered {
            (Outcome::blocked(DEVICE_REQUIRED), 1)
        } else {
            (applied(SUBMITTED), 2)
        };
        assert_eq!(up.unwrap(), outcome, "{answered}");
        assert_eq!(usages(&script), vec![Usage::Released; sent], "{answered}");
        assert_eq!(*held.borrow(), Held::RELEASED, "{answered}");
    }
}

/// A boundary's release queued for a press that then never started is still
/// on the lane when the next press goes. Its answer does not settle that
/// press: the press's own release is still owed. If the next press never
/// starts either, the queued release is owed as before.
#[tokio::test]
async fn an_owed_release_queued_before_a_press_never_settles_it() {
    for starts in [true, false] {
        let (lane, script) = fake::lane();
        let lane_ref = Some(&*lane);
        let held = RefCell::new(Held::RELEASED);
        let unblock = fake::hold(&script);
        tokio::select! {
            _ = release(&held, lane_ref, later()) => panic!("it is held on the lane"),
            () = taken(&script, 1) => {}
        }
        tokio::select! {
            _ = set_usage(&held, lane_ref, Usage::Increment, later(), may_write, verified) => {
                panic!("the press waits behind the busy lane");
            }
            () = async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let until = Instant::now() + Duration::from_millis(20);
                release_owed(&held, lane_ref, until, |held| held.release_required).await;
            } => {}
        }
        // The first call ends and the lane drops the withdrawn press, so the
        // next press has a place behind the owed release.
        let first = unblock;
        let unblock = fake::hold(&script);
        first();
        taken(&script, 2).await;
        let queued = *held.borrow();
        assert!(!queued.release_required && queued.owed.is_some());
        let deadline = if starts {
            later()
        } else {
            Instant::now() + ANSWER_MARGIN + Duration::from_millis(20)
        };
        let press = set_usage(
            &held,
            lane_ref,
            Usage::Decrement,
            deadline,
            may_write,
            verified,
        );
        if !starts {
            assert_eq!(press.await.unwrap(), Outcome::blocked(PATH_UNAVAILABLE));
            assert_eq!(*held.borrow(), queued);
            unblock();
            settled(&held, lane_ref).await;
            assert_eq!(*held.borrow(), Held::RELEASED);
            continue;
        }
        let (pressed, ()) = tokio::join!(press, async { unblock() });
        assert_eq!(pressed.unwrap(), applied(SUBMITTED));
        // Owed by that press, so it goes whatever this process may write now.
        let may_not = || false;
        let up = set_usage(
            &held,
            lane_ref,
            Usage::Released,
            later(),
            may_not,
            unverified,
        );
        assert_eq!(up.await.unwrap(), applied(SUBMITTED));
        assert_eq!(
            usages(&script),
            [
                Usage::Released,
                Usage::Released,
                Usage::Decrement,
                Usage::Released
            ]
        );
    }
}

/// A boundary's release keeps all its share; a request's keeps back the
/// answer margin. Both stop at the longest one call may take.
#[test]
fn budgets_keep_back_the_answer_margin_only_for_a_request() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    assert_eq!(owed_budget(now + ms(400), now), ms(400));
    assert_eq!(request_budget(now + ms(400), now), ms(150));
    assert_eq!(owed_budget(now, now), Duration::ZERO);
    assert_eq!(request_budget(now + ANSWER_MARGIN, now), Duration::ZERO);
    assert_eq!(owed_budget(now + ms(100), now + ms(200)), Duration::ZERO);
    assert_eq!(owed_budget(now + ms(9000), now), CALL_BUDGET);
    assert_eq!(request_budget(now + ms(9000), now), CALL_BUDGET);
}

/// A hung press and two request releases withdrawn behind it, which the
/// lane has not yet dropped, fill the requests' places; the boundary's
/// release still finds its own and runs after the press.
#[tokio::test]
async fn an_owed_release_is_queued_when_withdrawn_requests_fill_the_queue() {
    let (lane, script) = fake::lane();
    let held = RefCell::default();
    let lane_ref = Some(&*lane);
    set_usage(
        &held,
        lane_ref,
        Usage::Released,
        later(),
        may_write,
        verified,
    )
    .await
    .unwrap();
    let unblock = fake::hold(&script);
    tokio::select! {
        _ = set_usage(&held, lane_ref, Usage::Increment, later(), may_write, verified) => {
            panic!("the press is held on the lane");
        }
        () = taken(&script, 2) => {}
    }
    for _ in 0..2 {
        let deadline = Instant::now() + ANSWER_MARGIN + Duration::from_millis(20);
        assert_eq!(
            release(&held, lane_ref, deadline).await,
            Outcome::blocked(PATH_UNAVAILABLE)
        );
    }
    // The requests' places are full.
    assert_eq!(
        release(&held, lane_ref, later()).await,
        Outcome::blocked(PATH_UNAVAILABLE)
    );
    let outcome = release_owed(
        &held,
        lane_ref,
        Instant::now() + Duration::from_millis(20),
        |held| held.release_required,
    )
    .await;
    assert_eq!(outcome, Some(failed(UNFINISHED_REPLY)));
    unblock();
    taken(&script, 3).await;
    settled(&held, lane_ref).await;
    assert_eq!(
        usages(&script),
        [Usage::Released, Usage::Increment, Usage::Released]
    );
    assert_eq!(*held.borrow(), Held::RELEASED);
}

#[tokio::test]
async fn a_release_never_waits_behind_an_availability_probe() {
    let (lane, script) = fake::lane();
    script.lock().unwrap().availability = AVAILABILITY_AVAILABLE;
    let unblock = fake::hold_probe(&script);
    // A stale availability starts a probe, which Windows now holds.
    assert_eq!(lane.availability(), AVAILABILITY_UNKNOWN);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while script.lock().unwrap().probes == 0 {
        assert!(std::time::Instant::now() < deadline, "the probe starts");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let held = RefCell::new(Held {
        asserted: Usage::Decrement,
        release_required: true,
        neutralization_pending: false,
        owed: None,
    });
    assert_eq!(
        set_usage(
            &held,
            Some(&lane),
            Usage::Released,
            later(),
            may_write,
            verified
        )
        .await
        .unwrap(),
        applied(SUBMITTED)
    );
    assert_eq!(usages(&script), [Usage::Released]);
    // The probe is still where Windows held it.
    assert_eq!(lane.availability(), AVAILABILITY_UNKNOWN);
    script.lock().unwrap().hold_probe = None;
    unblock();
}

#[tokio::test]
async fn availability_is_resolved_again_once_its_lifetime_has_passed() {
    let (lane, script) = fake::lane();
    script.lock().unwrap().availability = AVAILABILITY_AVAILABLE;
    let resolved = |expected: u8| {
        let lane = lane.clone();
        async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while lane.availability() != expected {
                assert!(std::time::Instant::now() < deadline, "the probe publishes");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    };
    resolved(AVAILABILITY_AVAILABLE).await;
    assert_eq!(script.lock().unwrap().probes, 1);
    script.lock().unwrap().availability = AVAILABILITY_UNAVAILABLE;
    // Within its lifetime it stands. The lifetime runs on the real clock, so
    // the margin is half of it: a loaded host can stall the test for more
    // than a second, which would start the next probe early.
    lane.age_availability_for_tests(AVAILABILITY_LIFETIME / 2);
    assert_eq!(lane.availability(), AVAILABILITY_AVAILABLE);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(script.lock().unwrap().probes, 1);
    // At its lifetime the last answer is published once more while the
    // next is resolved, and that one is published after.
    lane.age_availability_for_tests(AVAILABILITY_LIFETIME / 2);
    assert_eq!(lane.availability(), AVAILABILITY_AVAILABLE);
    resolved(AVAILABILITY_UNAVAILABLE).await;
    assert_eq!(script.lock().unwrap().probes, 2);
    assert!(usages(&script).is_empty());
}

#[tokio::test]
async fn an_unavailable_write_with_an_error_is_logged_as_managed_warns() {
    let (lane, script) = fake::lane();
    push(&script, WriteResult::unavailable(Some("gone".into())));
    push(&script, WriteResult::unavailable(None));
    push(&script, WriteResult::unavailable(Some(" ".into())));
    push(&script, WriteResult::failed(Some("IOCTL failed".into())));
    for _ in 0..4 {
        lane.submit(Usage::Increment, Duration::from_secs(1)).await;
    }
    // The reply is unchanged; only the diagnostic carries the error.
    assert_eq!(
        script.lock().unwrap().warnings,
        ["OpenBlade.Service.DisplayBrightnessHidController: \
          Display-brightness HID access is unavailable: gone"]
    );
}

#[test]
fn a_package_rejection_is_logged_once_until_it_changes_or_is_trusted() {
    use crate::driver_trust::package::Package;
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log = Log::new(Box::new(move |category, message| {
        sink.lock().unwrap().push(format!("{category}: {message}"));
    }));
    let rejected = |stage, installed| Package::Rejected {
        installed,
        stage,
        reason: "ServiceMissing",
        message: "The selected Razer API service is not installed.".into(),
    };
    log.package("RzCommon", &rejected("ServiceBinding", false));
    log.package("RzCommon", &rejected("ServiceBinding", false));
    log.package("RzDev_02e0", &rejected("ServiceBinding", false));
    log.package("RzCommon", &rejected("EndpointBinding", true));
    log.package(
        "RzCommon",
        &Package::Trusted {
            identity: "x".into(),
        },
    );
    log.package("RzCommon", &rejected("EndpointBinding", true));
    let line = |service: &str, stage: &str, installed: bool| {
        format!(
            "OpenBlade.DiagnosticTrace: Driver package {service} was rejected at {stage} \
             (ServiceMissing, installed: {installed}): \
             The selected Razer API service is not installed."
        )
    };
    assert_eq!(
        *lines.lock().unwrap(),
        [
            line("RzCommon", "ServiceBinding", false),
            line("RzDev_02e0", "ServiceBinding", false),
            line("RzCommon", "EndpointBinding", true),
            line("RzCommon", "EndpointBinding", true),
        ]
    );
    // Without a sink nothing is recorded, and nothing fails.
    Log::default().unavailable("gone");
}

#[test]
fn a_windows_error_message_is_managed_win32_exception_text() {
    let error = io::Error::from_raw_os_error(2);
    let text = message(&error);
    assert!(!text.contains("(os error"), "{text}");
    assert_eq!(format!("{text} (os error 2)"), error.to_string());
    // Any other error keeps its text.
    assert_eq!(
        message(&io::Error::other("enumeration failed")),
        "enumeration failed"
    );
    // The transport's caught exception reads the same.
    let (mut transport, _) = transport(|device| {
        device.resolutions = VecDeque::from([Err(io::Error::from_raw_os_error(5))]);
    });
    let failed = transport.set_usage(Usage::Increment);
    assert_eq!(failed.status, WriteStatus::Failed);
    assert!(!failed.error.unwrap().contains("(os error"));
}

#[test]
fn a_write_is_unavailable_only_before_its_ioctl() {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_GEN_FAILURE};
    let open = |error| {
        written(Reached::Open {
            error,
            message: "open".into(),
        })
    };
    for absent in [
        ERROR_FILE_NOT_FOUND,
        ERROR_PATH_NOT_FOUND,
        ERROR_INVALID_HANDLE,
        ERROR_DEVICE_NOT_CONNECTED,
    ] {
        assert_eq!(open(absent), WriteResult::unavailable(Some("open".into())));
    }
    assert_eq!(
        open(ERROR_ACCESS_DENIED),
        WriteResult::failed(Some("open".into()))
    );
    assert_eq!(
        written(Reached::Path("moved".into())),
        WriteResult::unavailable(Some("moved".into()))
    );
    for validation in [
        WriteResult::unavailable(Some("untrusted".into())),
        WriteResult::failed(Some("misbound".into())),
    ] {
        assert_eq!(written(Reached::Consumer(validation.clone())), validation);
    }
    // An IOCTL that ran and failed may have submitted: never Unavailable,
    // whatever its error, so the transport never resolves and sends again.
    for error in [
        ERROR_FILE_NOT_FOUND,
        ERROR_DEVICE_NOT_CONNECTED,
        ERROR_GEN_FAILURE,
    ] {
        let text = message(&io::Error::from_raw_os_error(error as i32));
        assert_eq!(
            written(Reached::Ioctl(Some(text.clone()))),
            WriteResult::failed(Some(text))
        );
    }
    assert_eq!(written(Reached::Ioctl(None)), WriteResult::applied());
}

/// Managed's search ends: the exact control interface's own failure wins
/// over any inspection failure, a failed inspection fails rather than reads
/// as absent, and only a search that saw nothing is Unavailable. The
/// consumer search fails with the inspection's reason when it has one.
#[test]
fn a_search_fails_once_it_saw_the_exact_device_or_could_not_inspect() {
    let seen = |exact: Option<Option<&str>>, inspection: Option<&str>| {
        let mut search = Search::default();
        if let Some(inspection) = inspection {
            search.inspection_failed(inspection.to_owned());
        }
        if let Some(exact) = exact {
            search.exact_seen(exact.map(str::to_owned));
        }
        search
    };
    let failed = |reason: &str| WriteResult::failed(Some(reason.to_owned()));
    const CONTROL: &str = "The exact Razer control interface failed identity validation.";
    const CONSUMER: &str =
        "The exact Razer virtual Consumer Control device failed identity validation.";
    assert_eq!(
        seen(None, None).control_verdict(),
        WriteResult::unavailable(None)
    );
    assert_eq!(
        seen(None, Some("access denied")).control_verdict(),
        failed("access denied")
    );
    assert_eq!(seen(Some(None), None).control_verdict(), failed(CONTROL));
    assert_eq!(
        seen(Some(Some("untrusted")), Some("access denied")).control_verdict(),
        failed("untrusted")
    );
    assert_eq!(
        seen(Some(None), Some("access denied")).control_verdict(),
        failed(CONTROL)
    );
    assert_eq!(
        seen(None, None).consumer_verdict(),
        WriteResult::unavailable(None)
    );
    assert_eq!(seen(Some(None), None).consumer_verdict(), failed(CONSUMER));
    assert_eq!(
        seen(None, Some("access denied")).consumer_verdict(),
        failed("access denied")
    );
    assert_eq!(
        seen(Some(Some("ignored")), Some("access denied")).consumer_verdict(),
        failed("access denied")
    );
    // The last inspection failure is the one reported.
    let mut search = Search::default();
    search.inspection_failed("first".into());
    search.inspection_failed("last".into());
    assert_eq!(search.control_verdict(), failed("last"));
}
