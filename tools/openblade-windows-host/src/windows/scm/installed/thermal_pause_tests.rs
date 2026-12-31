//! The pause after an unanswered thermal read, over the real ReadSource,
//! Worker and Reader with a fake keyboard behind the Port. `Rig::observe` is
//! one of the Service's own reads; `poll` and `check` are ObserveStates.
use super::super::device_verification::RETRY;
use super::super::driver_mode_rig::{DRIVER, Rig, status};
use super::super::*;
use super::*;
use serde_json::json;
use std::time::Duration;

const FIRST: Duration = Duration::from_secs(15);
const LONGEST: Duration = Duration::from_secs(300);
const MILLISECOND: Duration = Duration::from_millis(1);

/// The ObserveState the tray and the Session Agent send for `mask`: a check
/// for none.
fn request(mask: u8) -> crate::service_status::StatusRequest {
    serde_json::from_value(json!({
        "operation": "observeState",
        "version": crate::service_frame::PROTOCOL_VERSION,
        "requestId": "11111111-2222-4333-8444-555555555555",
        "includeLiveReadings": mask != 0,
        "requestedLiveReadings": mask,
        "effectiveLiveReadings": mask,
    }))
    .unwrap()
}

fn admission(lifecycle: u64) -> Option<ReadAdmission> {
    Some(ReadAdmission {
        lifecycle,
        generation: [7; 32],
    })
}

fn sent(rig: &Rig) -> usize {
    rig.io.sent.lock().unwrap().len()
}

fn silent(rig: &Rig, silent: bool) {
    rig.io.silent.store(silent, Ordering::Release);
}

async fn serve(rig: &Rig, mask: u8) -> Option<Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let publisher = rig.publisher.clone();
    #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
    let observe = || {
        rig.source
            .observe_at(status(0), deadline, publisher, rig.clock.get())
    };
    #[cfg(not(feature = "service-keyboard-driver-mode-read-v1"))]
    let observe = || rig.source.observe(status(0), deadline, publisher);
    let observation = request(mask).scope_observe_state(observe);
    observation.await.unwrap()
}

/// "Check current state".
async fn check(rig: &Rig) -> Option<Snapshot> {
    serve(rig, 0).await
}

/// One read the keyboard does not answer.
async fn missed(rig: &Rig) {
    silent(rig, true);
    assert!(check(rig).await.is_none());
    silent(rig, false);
}

/// Two in a row, which start the pause.
async fn unanswered(rig: &Rig) {
    missed(rig).await;
    missed(rig).await;
    assert!(rig.source.thermal_pause_holds_for_tests());
}

/// One missed reply pauses nothing: the next poll reads again.
#[tokio::test]
async fn one_unanswered_read_starts_no_pause() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    for _ in 0..3 {
        missed(&rig).await;
        assert!(!rig.source.thermal_pause_holds_for_tests());
        assert!(serve(&rig, 2).await.is_some());
    }
}

/// None after one unanswered read, then 15 s, doubling with each further one
/// in a row up to 5 minutes; a confirmed read ends it, and starts over.
#[test]
fn the_pause_doubles_to_its_bound_and_a_confirmed_read_ends_it() {
    let pause = ThermalPause::default();
    let mut now = Instant::now();
    assert!(!pause.holds(now));
    pause.ended(false, admission(1), now);
    assert!(!pause.holds(now));
    for seconds in [15, 30, 60, 120, 240, 300, 300] {
        pause.ended(false, admission(1), now);
        let until = now + Duration::from_secs(seconds);
        assert!(pause.holds(until - MILLISECOND), "{seconds}");
        assert!(!pause.holds(until), "{seconds}");
        now = until;
    }
    pause.ended(false, admission(1), now);
    assert!(pause.holds(now));
    pause.ended(true, admission(1), now);
    assert!(!pause.holds(now));
    pause.ended(false, admission(1), now);
    assert!(!pause.holds(now));
    pause.ended(false, admission(1), now);
    assert!(pause.holds(now + FIRST - MILLISECOND));
    assert!(!pause.holds(now + FIRST));
}

/// After a notice the first unanswered read waits 15 s, however long the
/// pause was, and the next one goes on where it was. Each notice does so.
#[test]
fn the_first_unanswered_read_after_a_notice_waits_fifteen_seconds() {
    let waits = |pause: &ThermalPause, seconds: u64, now: Instant| {
        let until = now + Duration::from_secs(seconds);
        assert!(pause.holds(until - MILLISECOND), "{seconds}");
        assert!(!pause.holds(until), "{seconds}");
        until
    };
    let pause = ThermalPause::default();
    let mut now = Instant::now();
    pause.ended(false, admission(1), now);
    for seconds in [15, 30, 60, 120] {
        pause.ended(false, admission(1), now);
        now = waits(&pause, seconds, now);
    }
    for (lifecycle, seconds) in [(2, 15), (3, 15), (3, 240), (4, 15), (4, 300), (4, 300)] {
        pause.ended(false, admission(lifecycle), now);
        now = waits(&pause, seconds, now);
    }
}

/// How long `failures` unanswered reads take while a client polls every 2 s
/// and the Service's own tick asks every second, all under one pause.
fn endured(failures: u32) -> Duration {
    let pause = ThermalPause::default();
    let start = Instant::now();
    let mut now = start;
    let mut spent = 0;
    loop {
        for asks in [true, now.duration_since(start).as_secs().is_multiple_of(2)] {
            if asks && !pause.holds(now) {
                spent += 1;
                if spent == failures {
                    return now - start;
                }
                pause.ended(false, admission(1), now);
            }
        }
        now += Duration::from_secs(1);
    }
}

/// With nothing answered, the 254 IDs of this reader last over 20 hours and
/// the 31 of the small models 1 hour and 52 minutes, however many ask.
#[test]
fn unanswered_reads_leave_ids_for_hours() {
    // The first costs no wait, then 5 pauses of 465 s together, then one ID
    // per 300 s.
    let hours = |seconds: u64| Duration::from_secs(seconds);
    assert_eq!(endured(253), hours(465 + 246 * 300));
    assert_eq!(endured(28), hours(465 + 21 * 300));
}

/// Any number of failures is one pause of at most 5 minutes, and the first
/// answer after it ends the pause.
#[test]
fn a_thousand_failures_recover_at_the_next_answer() {
    let pause = ThermalPause::default();
    let now = Instant::now();
    for _ in 0..1000 {
        pause.ended(false, admission(1), now);
    }
    assert!(pause.holds(now + LONGEST - MILLISECOND));
    assert!(!pause.holds(now + LONGEST));
    pause.ended(true, admission(1), now + LONGEST);
    assert!(!pause.holds(now + LONGEST));
}

/// One pause covers a client's polls and the Service's own read: neither
/// sends anything before it ends, however often each asks.
#[tokio::test]
async fn a_poll_and_the_owed_read_share_one_pause() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    rig.source.probed(true);
    unanswered(&rig).await;
    let before = sent(&rig);
    rig.source.age_verification_for_tests(RETRY * 4);
    for _ in 0..5 {
        assert!(rig.source.verification_read(&rig.publisher).is_none());
        assert!(rig.observe().await.is_none());
        assert!(serve(&rig, 2).await.is_none());
    }
    assert_eq!(sent(&rig), before);
    rig.source.end_thermal_pause_for_tests();
    let (_, owed) = rig.source.verification_read(&rig.publisher).unwrap();
    assert!(owed.await.unwrap().is_some());
    assert!(sent(&rig) > before);
    assert!(!rig.source.thermal_pause_holds_for_tests());
    assert!(rig.observe().await.is_some());
    rig.assert_reads_only();
}

/// A paused poll leaves the last confirmed state presented and never fresh,
/// and is no read failure: the reason managed publishes for one keeps its
/// count.
#[tokio::test]
async fn a_paused_poll_keeps_the_confirmed_state_and_counts_no_failure() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert!(check(&rig).await.is_some());
    unanswered(&rig).await;
    let published = rig.published();
    assert_eq!(published[0]["observationReason"], 2);
    assert_eq!(published[0]["deviceVerified"], true);
    assert_eq!(published[0]["confirmedState"]["performance"], 1);
    for _ in 0..5 {
        assert!(serve(&rig, 2).await.is_none());
        assert!(rig.observe().await.is_none());
        rig.source.decorate(&rig.publisher, None).unwrap();
        assert_eq!(rig.published(), published);
        assert!(!rig.publisher.borrow().active.has_fresh_mailbox_read());
    }
    // One more failure ends the reason, managed's third.
    missed(&rig).await;
    assert_eq!(rig.published()[0]["observationReason"], 0);
    assert_eq!(rig.published()[0]["deviceVerified"], true);
}

/// Polls as a tray does, every 2 s from now for `seconds`, and gives each
/// second at which the published reason or write block changed. The clocks
/// stand still while what they are compared with ages: the worker has its own,
/// which each unanswered read moves on by its deadline.
#[cfg(feature = "service-thermal-mutation-v1")]
async fn polled(rig: &Rig, seconds: u64) -> Vec<(u64, u64, bool)> {
    let shown = || {
        let [status, _] = rig.published();
        assert_eq!(status["deviceVerified"], true, "{status}");
        assert_eq!(status["controlsOffReason"], 0, "{status}");
        let reason = status["observationReason"].as_u64().unwrap();
        (reason, status["writesBlocked"].as_bool().unwrap())
    };
    let mut changes = Vec::new();
    let mut last = shown();
    for second in (0..=seconds).step_by(2) {
        if second > 0 {
            let passed = Duration::from_secs(2);
            rig.source.age_thermal_pause_for_tests(passed);
            rig.source.age_verification_for_tests(passed);
            rig.source.age_retained_for_tests(passed);
        }
        serve(rig, 2).await;
        if shown() != last {
            last = shown();
            changes.push((second, last.0, last.1));
        }
    }
    changes
}

/// What a client that polls every 2 s sees. A laptop that stops answering has
/// its first two polls read and fail, which name the reason and block nothing.
/// The pause then skips the polls for 15 s from the end of the second, and a
/// skipped one is no third failure. The first poll after it is, and blocks writes until a reading
/// succeeds, however long the pauses grow. Managed blocks at its third poll,
/// second 4.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test]
async fn a_silent_laptop_is_blocked_at_the_third_read_it_was_sent() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert!(check(&rig).await.is_some());
    assert_eq!(rig.published()[0]["writesBlocked"], false);
    silent(&rig, true);
    let changes = polled(&rig, 120).await;
    assert!(
        matches!(changes[..], [(0, 2, false), (18..=26, 0, true)]),
        "{changes:?}"
    );
    // The laptop answers again: no poll reads it before the pause ends, and an
    // explicit check does at once.
    silent(&rig, false);
    assert_eq!(polled(&rig, 4).await, []);
    assert!(check(&rig).await.is_some());
    assert_eq!(rig.published()[0]["writesBlocked"], false);
    rig.assert_reads_only();
}

/// Change requests the laptop leaves unanswered hold back no block: each one
/// that sent a request is a failed reading, like the polls it starts a longer
/// pause for. With none to four of them after the first poll the block comes no
/// later than without them.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test]
async fn unanswered_change_requests_postpone_no_block() {
    let mut without = None;
    for requests in 0..=4u64 {
        let rig = Rig::new();
        rig.reply(DRIVER);
        assert!(check(&rig).await.is_some());
        silent(&rig, true);
        assert_eq!(polled(&rig, 0).await, [(0, 2, false)]);
        for total in 1..=requests {
            // What a write job that ended unanswered leaves (`mutation_ended`,
            // `drain_mutation`).
            let now = Instant::now();
            rig.source.thermal_pause.ended(false, admission(1), now);
            rig.source.verification.mutations_unanswered(total);
        }
        let changes = polled(&rig, 60).await;
        let blocked = match changes[..] {
            // The status a poll publishes shows what the requests counted.
            [.., (second, 0, true)] => second,
            _ => panic!("{requests} {changes:?}"),
        };
        let bound = *without.get_or_insert(blocked);
        assert!(blocked <= bound, "{requests}: {blocked} after {bound}");
    }
}

/// One or two missed replies block nothing at any second. After one the next
/// poll reads; after two the first poll past the 15 s pause does.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test]
async fn one_or_two_missed_replies_block_no_write() {
    for misses in [1, 2] {
        let rig = Rig::new();
        rig.reply(DRIVER);
        assert!(check(&rig).await.is_some());
        silent(&rig, true);
        assert_eq!(polled(&rig, 2 * (misses - 1)).await, [(0, 2, false)]);
        silent(&rig, false);
        // Counted from the last miss, after which the laptop answers.
        let changes = polled(&rig, 30).await;
        let answered = if misses == 1 { 0..=0 } else { 16..=24 };
        assert!(
            matches!(changes[..], [(at, 0, false)] if answered.contains(&at)),
            "{misses} {changes:?}"
        );
    }
}

/// A paused poll asks for no Driver mode, however old the cached one is, so
/// the next read asks for it at once. One that was asked for and not read
/// stays unknown for an interval.
#[cfg(feature = "service-keyboard-driver-mode-read-v1")]
#[tokio::test]
async fn a_paused_poll_leaves_the_driver_mode_due() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    unanswered(&rig).await;
    rig.advance(FIRST * 2);
    assert!(serve(&rig, 2).await.is_none());
    let read = serde_json::to_value(check(&rig).await.unwrap()).unwrap();
    assert_eq!(read["keyboardDriverModeActive"], true);
}

/// An explicit check reads through the pause. Unanswered, it lengthens the
/// pause; answered, it ends it.
#[tokio::test]
async fn an_explicit_check_reads_at_once_and_still_counts() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    unanswered(&rig).await;
    let before = sent(&rig);
    missed(&rig).await;
    assert!(sent(&rig) > before);
    // The second pause is 30 s.
    assert!(rig.source.thermal_pause.holds(Instant::now() + FIRST));
    assert!(check(&rig).await.is_some());
    assert!(!rig.source.thermal_pause_holds_for_tests());
}

/// Only an explicit check asks at once (`Queries::at_once`): a poll and the
/// Service's own reads wait for `functional::kept`'s pause.
#[tokio::test]
async fn only_an_explicit_check_asks_at_once() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    assert!(check(&rig).await.is_some());
    assert!(rig.observe().await.is_some());
    let (_, owed) = {
        rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
        rig.source.verification_read(&rig.publisher).unwrap()
    };
    owed.await.unwrap();
    assert!(serve(&rig, 2).await.is_some());
    assert_eq!(*rig.io.at_once.lock().unwrap(), [true, false, false, false]);
}

/// A live-reading mask is what makes an ObserveState a poll.
#[test]
fn only_an_observe_state_without_live_readings_is_an_explicit_check() {
    use crate::service_status::serving_explicit_check;
    assert!(!serving_explicit_check());
    request(0).scope_observe_state(|| assert!(serving_explicit_check()));
    for mask in [1, 2, 4, 8, 15] {
        request(mask).scope_observe_state(|| {
            assert!(crate::service_status::serving_observe_state());
            assert!(!serving_explicit_check(), "{mask}");
        });
    }
}

/// The first read under a new read admission is made at once, whatever the
/// pause, and only that one. Unanswered, it leaves 15 s to wait.
#[tokio::test]
async fn a_new_read_admission_reads_once_through_the_pause() {
    let rig = Rig::new();
    rig.reply(DRIVER);
    for _ in 0..2 {
        unanswered(&rig).await;
    }
    rig.source.probed(true);
    rig.custody.lifecycle.fetch_add(1, Ordering::AcqRel);
    silent(&rig, true);
    let before = sent(&rig);
    let (_, owed) = rig.source.verification_read(&rig.publisher).unwrap();
    assert!(owed.await.unwrap().is_none());
    let after = sent(&rig);
    assert!(after > before);
    assert!(rig.source.thermal_pause_holds_for_tests());
    // The worker runs on its own paused clock, somewhat ahead of this one. The
    // pause had grown well past that.
    assert!(!rig.source.thermal_pause.holds(Instant::now() + FIRST * 2));
    rig.source.age_verification_for_tests(RETRY * 4);
    assert!(rig.source.verification_read(&rig.publisher).is_none());
    assert!(rig.observe().await.is_none());
    assert_eq!(sent(&rig), after);
}

/// A job that sent nothing says nothing about the device
/// (`transaction_tests::thermal_reads_report_what_spent_an_id` has the rest).
#[tokio::test]
async fn a_read_that_sent_nothing_starts_no_pause() {
    // Each check before the first request, in turn.
    for at in 1.. {
        let rig = Rig::new();
        rig.reply(DRIVER);
        rig.io.fail_verify.store(at, Ordering::Release);
        assert!(check(&rig).await.is_none(), "{at}");
        if sent(&rig) > 0 {
            assert!(at > 2, "no check came before the first request");
            break;
        }
        assert!(!rig.source.thermal_pause_holds_for_tests(), "{at}");
    }
}
