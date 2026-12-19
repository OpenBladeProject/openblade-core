//! The worker parts against the managed vectors recorded by
//! `SnapTapDriverWorkerNativeVectorTests`, and the guardian's restoration.
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use super::{
    delivery::{FEED_CAPACITY, Integrity, Lost, Message, Monitor, Sink, Tracker, feed},
    output::{Decision, DriverOutput, FunctionRowFault, Submit, Submitted},
    priority::{Batch, Output, OutputFailure, Processor, Route, Sent, Uncertain},
    progress::{Progress, SIZE},
    protocol::{self, HookRecord, Purpose, Stroke},
    restore::{Guardian, Refusal, Unrestored, reconcile_hooks},
    session::RecordFailed,
    transport::{Error, Fault},
};
use crate::snap_tap::repeat_cadence;

const VECTORS: &str = include_str!(
    "../../../../../../tools/openblade-windows-host/tests/data/snap-tap-driver-worker-vectors.txt"
);
const TICKS_PER_MS: u64 = 10_000;

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    VECTORS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split(' ').collect::<Vec<_>>())
        .filter(move |fields| fields[0] == kind)
}

fn bit(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn stroke(token: &str) -> Stroke {
    Stroke {
        scan: u16::from_str_radix(&token[..2], 16).unwrap(),
        down: &token[2..3] == "+",
    }
}

fn text(stroke: Stroke) -> String {
    format!("{:02X}{}", stroke.scan, if stroke.down { '+' } else { '-' })
}

fn batch_text(batch: Batch) -> String {
    batch.strokes().map(text).collect::<Vec<_>>().join(",")
}

/// Answers each send with the managed result, checking route and strokes.
struct Recorded {
    expected: VecDeque<&'static str>,
    log: Vec<String>,
}

impl Output for Recorded {
    fn send(&mut self, batch: Batch, route: Route) -> Sent {
        let route = match route {
            Route::Priority => 'P',
            Route::PassThrough => 'T',
        };
        let expected = self.expected.pop_front().expect("a recorded send");
        let (call, result) = expected.split_once('=').unwrap();
        assert_eq!(call, format!("{route}:{}", batch_text(batch)));
        self.log.push(expected.to_owned());
        match result {
            "!" => Err(Uncertain),
            count => Ok(count.parse().unwrap()),
        }
    }
}

fn failure(failure: Option<OutputFailure>) -> String {
    match failure {
        None => "-".to_owned(),
        Some(OutputFailure::CountMismatch { any_submitted }) => {
            format!("OutputCountMismatch:{}", bit(any_submitted))
        }
        Some(OutputFailure::SubmissionFailed) => "OutputSubmissionFailed:1".to_owned(),
    }
}

#[test]
fn every_recorded_processor_sequence_runs_as_managed() {
    let mut count = 0;
    for fields in rows("processor") {
        let cadence = match (fields[1], fields[2]) {
            ("default", "-") => None,
            (speed, ticks) => {
                let ticks: u64 = ticks.parse().unwrap();
                assert_eq!(repeat_cadence(speed.parse().unwrap()), ticks, "{fields:?}");
                Some(ticks)
            }
        };
        let mut processor = Processor::new(cadence);
        let mut output = Recorded {
            expected: fields[4]
                .split(';')
                .filter(|entry| entry.starts_with("P:") || entry.starts_with("T:"))
                .collect(),
            log: Vec::new(),
        };
        let mut now = 0;
        for op in fields[3].split(';') {
            match &op[..1] {
                "e" => {
                    let enabled = processor.enable();
                    output.log.push(format!("e{}", bit(enabled)));
                }
                "x" => {
                    processor.disable(&mut output);
                    output.log.push("x".to_owned());
                }
                "p" => {
                    processor.poison();
                    output.log.push("p".to_owned());
                }
                "r" => {
                    processor.repeat_restored_winner(now, &mut output);
                    output.log.push("r".to_owned());
                }
                "t" => {
                    now += op[1..].parse::<u64>().unwrap() * TICKS_PER_MS;
                    output.log.push(op.to_owned());
                }
                _ => {
                    let key = Stroke {
                        scan: match &op[..1] {
                            "A" => 0x1E,
                            "D" => 0x20,
                            _ => 0x3B,
                        },
                        down: &op[1..] == "+",
                    };
                    let handled = processor.handle(key, now, &mut output);
                    output.log.push(format!("h{}={}", text(key), bit(handled)));
                }
            }
        }
        assert_eq!(output.log.join(";"), fields[4], "{fields:?}");
        let state = format!(
            "en={},fa={},re={},wi={:02X},fl={},su={},dp={}",
            bit(processor.enabled()),
            bit(processor.faulted()),
            bit(processor.physically_released()),
            processor.winner(),
            failure(processor.failure()),
            bit(processor.should_suspend_priority()),
            bit(processor.can_pause_for_desktop_loss()),
        );
        assert_eq!(state, fields[5], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 248);
}

fn lost(lost: Lost) -> String {
    format!(
        "Sent={}|Delivered={}|Pending={}|OldestAgeMs={}|Pumps={}|Overflow={}",
        lost.sent,
        lost.delivered,
        lost.pending,
        lost.oldest_age_ms,
        lost.pumps,
        if lost.overflow { "True" } else { "False" }
    )
}

#[test]
fn every_recorded_delivery_sequence_tracks_as_managed() {
    let mut count = 0;
    for fields in rows("delivery") {
        let mut tracker = Tracker::default();
        let (sender, mut feed) = feed();
        let mut now = 0;
        let mut log = Vec::new();
        for op in fields[1].split(';') {
            match &op[..1] {
                "x" => tracker.expect(stroke(&op[1..]), now),
                "o" => {
                    tracker.observe(u16::from_str_radix(&op[1..3], 16).unwrap(), &op[3..] == "-")
                }
                "u" => tracker.pumped(),
                "t" => now += op[1..].parse::<u64>().unwrap() * TICKS_PER_MS,
                "b" => tracker.rebase(now),
                "c" => tracker.clear(),
                "k" => log.push(tracker.check(now).map_or_else(|| "ok".to_owned(), lost)),
                "f" => {
                    let (scan, flags) = op[1..].split_once(',').unwrap();
                    sender.post(
                        u16::from_str_radix(scan, 16).unwrap(),
                        flags.parse().unwrap(),
                    );
                }
                "F" => {
                    for _ in 0..op[1..].parse::<usize>().unwrap() {
                        sender.post(0x1E, 0);
                    }
                }
                "m" => sender.mark_caught_up(),
                "d" => feed.drain(&mut tracker),
                "n" => log.push(format!("n{}", tracker.pending())),
                _ => panic!("{op}"),
            }
        }
        let log = if log.is_empty() {
            "-".to_owned()
        } else {
            log.join(";")
        };
        assert_eq!(log, fields[2], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 307);
}

/// The output's scripted decisions and submissions.
struct Script {
    priority: Decision,
    focus_free: Decision,
    submission: &'static str,
    log: Vec<String>,
}

impl Submit for Script {
    fn decide(&mut self, focus_free: bool) -> Decision {
        if focus_free {
            self.focus_free
        } else {
            self.priority
        }
    }

    fn submit(&mut self, stroke: Stroke, focus_free: bool) -> Result<Submitted, Uncertain> {
        let route = if focus_free { 'Q' } else { 'P' };
        self.log.push(format!("s{route}{}", text(stroke)));
        match self.submission {
            "def" => Ok(Submitted::Deferred),
            "err" => Err(Uncertain),
            _ => Ok(Submitted::Sent),
        }
    }
}

fn decision(code: &str) -> Decision {
    match code {
        "A" => Decision::Allowed,
        "T" => Decision::TargetChanged,
        _ => Decision::StopRequested,
    }
}

#[test]
fn every_recorded_output_sequence_delivers_as_managed() {
    let mut count = 0;
    for fields in rows("output") {
        let mut output = DriverOutput::default();
        let mut script = Script {
            priority: Decision::Allowed,
            focus_free: Decision::Allowed,
            submission: "ok",
            log: Vec::new(),
        };
        for op in fields[1].split(';') {
            match &op[..1] {
                "P" => script.priority = decision(&op[1..]),
                "Q" => script.focus_free = decision(&op[1..]),
                "s" => {
                    script.submission = match &op[1..] {
                        "def" => "def",
                        "err" => "err",
                        _ => "ok",
                    }
                }
                "b" | "t" => {
                    let strokes: Vec<Stroke> = op[1..].split(',').map(stroke).collect();
                    let batch = match strokes[..] {
                        [first] => Batch::one(first),
                        [first, second] => Batch::pair(first, second),
                        _ => panic!("{op}"),
                    };
                    let sent = output.send_batch(batch, &op[..1] == "t", &mut script);
                    script.log.push(match sent {
                        Ok(count) => format!("={count}"),
                        Err(Uncertain) => "=!".to_owned(),
                    });
                }
                "f" => {
                    let result = output.send_function_row(stroke(&op[1..]), &mut script);
                    script.log.push(
                        match result {
                            Ok(()) => "=ok",
                            Err(FunctionRowFault::Refused(_)) => "=refused",
                            Err(FunctionRowFault::Uncertain) => "=!",
                        }
                        .to_owned(),
                    );
                }
                "r" => {
                    let released = output.try_release_delivered(&mut script);
                    script.log.push(format!("r{}", bit(released)));
                }
                _ => panic!("{op}"),
            }
        }
        let log = if script.log.is_empty() {
            "-".to_owned()
        } else {
            script.log.join(";")
        };
        assert_eq!(log, fields[2], "{fields:?}");
        let delivered: Vec<String> = [0x1E, 0x20, 0x3B, 0x3C]
            .into_iter()
            .filter(|scan| output.is_delivered(*scan))
            .map(|scan| format!("{scan:02X}"))
            .collect();
        let state = format!(
            "dc={},del={},ru={},ss={},fs={},fd={}",
            output.delivered_count(),
            if delivered.is_empty() {
                "-".to_owned()
            } else {
                delivered.join(",")
            },
            bit(output.release_uncertain()),
            bit(output.snap_stop_refused()),
            bit(output.function_stop_refused()),
            output
                .function_refused_down()
                .map_or_else(|| "-".to_owned(), |scan| format!("{scan:02X}")),
        );
        assert_eq!(state, fields[3], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 246);
}

#[test]
fn every_recorded_progress_record_matches_managed_bytes() {
    let mut count = 0;
    for fields in rows("progress") {
        let mut progress = Progress::new([0u8; SIZE]);
        let mut clock = 0;
        let mut log = Vec::new();
        for op in fields[1].split(';') {
            match &op[..1] {
                "c" => clock = op[1..].parse().unwrap(),
                "E" => progress.enter(&op[1..], clock),
                "H" => progress.hooks_set(op[1..].parse().unwrap()),
                "A" => progress.admission(op[1..].parse().unwrap()),
                "Z" => progress.reset(),
                "R" => log.push(progress.read(clock).to_string().replace("; ", "|")),
                "B" => log.push(
                    progress
                        .region()
                        .iter()
                        .map(|byte| format!("{byte:02X}"))
                        .collect(),
                ),
                _ => panic!("{op}"),
            }
        }
        assert_eq!(log.join(";"), fields[2], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 5);
}

/// A guardian over an in-memory hook table.
struct Table {
    hooks: Vec<HookRecord>,
    calls: Vec<String>,
    /// Records added by the next clear, as another writer would.
    on_clear: Vec<HookRecord>,
    ignore_clear: bool,
    fail_read_after_clear: bool,
}

impl Table {
    fn new(hooks: Vec<HookRecord>) -> Self {
        Self {
            hooks,
            calls: Vec::new(),
            on_clear: Vec::new(),
            ignore_clear: false,
            fail_read_after_clear: false,
        }
    }
}

impl Guardian for Table {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        self.calls.push("read".to_owned());
        if self.fail_read_after_clear && self.calls.iter().any(|call| call.starts_with("clear")) {
            return Err(Error::Io(Fault::TimedOut));
        }
        Ok(self.hooks.clone())
    }

    fn clear_hook(&mut self, record: &[u8; protocol::CLEAR_HOOK_LENGTH]) -> Result<(), Error> {
        let scan = u16::from_le_bytes([record[10], record[11]]);
        self.calls.push(format!("clear {scan:02X}"));
        if !self.ignore_clear {
            self.hooks
                .retain(|hook| hook[..protocol::CLEAR_HOOK_LENGTH] != record[..]);
        }
        self.hooks.append(&mut self.on_clear);
        Ok(())
    }
}

fn hook(scan: u16, purpose: Purpose) -> HookRecord {
    protocol::encode_hook(scan, purpose).unwrap()
}

/// A SnapTap A hook with a foreign tag: purpose-shaped, never canonical.
fn lookalike() -> HookRecord {
    let mut record = hook(0x1E, Purpose::SnapTap);
    record[40] = 7;
    record
}

/// An unrelated mouse hook another program owns.
fn foreign(tag: u8) -> HookRecord {
    let mut record = [0; protocol::HOOK_RECORD_LENGTH];
    record[4] = 2;
    record[40] = tag;
    record
}

struct Restored {
    result: Result<(), Unrestored>,
    remaining: Vec<usize>,
    pending: Vec<bool>,
}

fn restore(
    table: &mut Table,
    baseline: &[HookRecord],
    purpose: Purpose,
    confirmed: Option<&[HookRecord]>,
) -> Restored {
    let mut remaining = Vec::new();
    let mut pending = Vec::new();
    let result = reconcile_hooks(
        table,
        baseline,
        purpose,
        confirmed,
        || Ok(()),
        |records| {
            remaining.push(records.len());
            Ok(())
        },
        |value| pending.push(value),
    );
    Restored {
        result,
        remaining,
        pending,
    }
}

#[test]
fn restoration_clears_only_the_owned_hooks_and_reads_each_back() {
    let baseline = [foreign(1)];
    let mut table = Table::new(vec![
        foreign(1),
        hook(0x1E, Purpose::SnapTap),
        hook(0x20, Purpose::SnapTap),
    ]);
    let restored = restore(&mut table, &baseline, Purpose::SnapTap, None);
    assert_eq!(restored.result, Ok(()));
    assert_eq!(table.hooks, vec![foreign(1)]);
    assert_eq!(
        table.calls,
        ["read", "clear 1E", "read", "clear 20", "read"]
    );
    // The evidence shrinks before each submission, never after it.
    assert_eq!(restored.remaining, [1, 0]);
    assert_eq!(restored.pending, [true, false, true, false]);
}

#[test]
fn restoration_keeps_a_changed_unrelated_record_and_the_other_feature() {
    // Another writer's record that appeared since setup is preserved, as is
    // the other feature's canonical hook.
    let mut table = Table::new(vec![
        foreign(2),
        hook(0x3B, Purpose::FunctionRow),
        hook(0x1E, Purpose::SnapTap),
    ]);
    let restored = restore(&mut table, &[foreign(2)], Purpose::SnapTap, None);
    assert_eq!(restored.result, Ok(()));
    assert_eq!(
        table.hooks,
        vec![foreign(2), hook(0x3B, Purpose::FunctionRow)]
    );
}

#[test]
fn restoration_refuses_a_table_this_worker_cannot_have_left() {
    let owned = hook(0x1E, Purpose::SnapTap);
    for (hooks, baseline, confirmed) in [
        // The baseline already held a purpose hook.
        (vec![owned], vec![owned], None),
        // The baseline already held a record shaped like a purpose hook,
        // which no comparison of unowned records would catch.
        (
            vec![lookalike(), hook(0x20, Purpose::SnapTap)],
            vec![lookalike()],
            None,
        ),
        // An unrelated record vanished.
        (vec![owned], vec![foreign(1)], None),
        // A duplicate owned record.
        (vec![owned, owned], vec![], None),
        // A purpose record the journal never confirmed.
        (
            vec![owned, hook(0x20, Purpose::SnapTap)],
            vec![],
            Some(vec![owned]),
        ),
    ] {
        let mut table = Table::new(hooks);
        let restored = restore(
            &mut table,
            &baseline,
            Purpose::SnapTap,
            confirmed.as_deref(),
        );
        assert_eq!(
            restored.result,
            Err(Unrestored::Refused(Refusal::HookOwnershipChanged))
        );
        assert_eq!(table.calls, ["read"], "nothing is cleared");
    }
}

#[test]
fn an_unconfirmed_clear_stops_before_the_next_one() {
    let mut table = Table::new(vec![
        hook(0x1E, Purpose::SnapTap),
        hook(0x20, Purpose::SnapTap),
    ]);
    table.ignore_clear = true;
    let restored = restore(&mut table, &[], Purpose::SnapTap, None);
    assert_eq!(
        restored.result,
        Err(Unrestored::Refused(Refusal::HookCleanupUnconfirmed))
    );
    assert_eq!(table.calls, ["read", "clear 1E", "read"]);

    // A record that appears during a clear is not this worker's to judge.
    let mut table = Table::new(vec![hook(0x1E, Purpose::SnapTap)]);
    table.on_clear = vec![foreign(9)];
    let restored = restore(&mut table, &[], Purpose::SnapTap, None);
    assert_eq!(
        restored.result,
        Err(Unrestored::Refused(Refusal::HookCleanupUnconfirmed))
    );

    // Nor is a purpose-shaped record that appears during a clear.
    let mut table = Table::new(vec![hook(0x20, Purpose::SnapTap)]);
    table.on_clear = vec![lookalike()];
    let restored = restore(&mut table, &[], Purpose::SnapTap, None);
    assert_eq!(
        restored.result,
        Err(Unrestored::Refused(Refusal::HookCleanupUnconfirmed))
    );
}

#[test]
fn a_failed_read_after_a_clear_is_never_retried() {
    let mut table = Table::new(vec![hook(0x1E, Purpose::SnapTap)]);
    table.fail_read_after_clear = true;
    let restored = restore(&mut table, &[], Purpose::SnapTap, None);
    assert_eq!(
        restored.result,
        Err(Unrestored::Transport(Error::Io(Fault::TimedOut)))
    );
    assert_eq!(table.calls, ["read", "clear 1E", "read"]);
    // The submission stays pending: the clear may have run.
    assert_eq!(restored.pending, [true]);
}

#[test]
fn a_failed_evidence_record_stops_before_its_clear() {
    let mut table = Table::new(vec![
        hook(0x1E, Purpose::SnapTap),
        hook(0x20, Purpose::SnapTap),
    ]);
    let mut records = 0;
    let result = reconcile_hooks(
        &mut table,
        &[] as &[HookRecord],
        Purpose::SnapTap,
        None,
        || Ok::<(), ()>(()),
        |_| {
            records += 1;
            if records == 2 {
                Err(RecordFailed)
            } else {
                Ok(())
            }
        },
        |_| {},
    );
    assert_eq!(result, Err(Unrestored::Record));
    // The first clear ran; the second, whose record failed, did not.
    assert_eq!(table.hooks, vec![hook(0x20, Purpose::SnapTap)]);
}

#[test]
fn a_gate_that_cannot_be_entered_reads_nothing() {
    let mut table = Table::new(vec![hook(0x1E, Purpose::SnapTap)]);
    let result = reconcile_hooks(
        &mut table,
        &[] as &[HookRecord],
        Purpose::SnapTap,
        None,
        || Err::<(), ()>(()),
        |_| Ok(()),
        |_| {},
    );
    assert_eq!(result, Err(Unrestored::Gate));
    assert!(table.calls.is_empty());
}

/// A guardian that logs into one sequence shared with the gate, evidence
/// and pending callbacks.
struct Logged<'a> {
    table: &'a mut Table,
    log: Rc<RefCell<Vec<String>>>,
}

impl Guardian for Logged<'_> {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        self.log.borrow_mut().push("read".to_owned());
        self.table.read_hooks()
    }

    fn clear_hook(&mut self, record: &[u8; protocol::CLEAR_HOOK_LENGTH]) -> Result<(), Error> {
        let scan = u16::from_le_bytes([record[10], record[11]]);
        self.log.borrow_mut().push(format!("clear {scan:02X}"));
        self.table.clear_hook(record)
    }
}

/// Leaves the gate when dropped.
struct Gate(Rc<RefCell<Vec<String>>>);

impl Drop for Gate {
    fn drop(&mut self) {
        self.0.borrow_mut().push("gate out".to_owned());
    }
}

/// One restoration of `hooks` as a single ordered log.
fn logged_restore(hooks: Vec<HookRecord>) -> Vec<String> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut table = Table::new(hooks);
    let mut guardian = Logged {
        table: &mut table,
        log: log.clone(),
    };
    let result = reconcile_hooks(
        &mut guardian,
        &[] as &[HookRecord],
        Purpose::SnapTap,
        None,
        || {
            log.borrow_mut().push("gate in".to_owned());
            Ok::<_, ()>(Gate(log.clone()))
        },
        |records| {
            log.borrow_mut().push(format!("record {}", records.len()));
            Ok(())
        },
        |value| log.borrow_mut().push(format!("pending {value}")),
    );
    assert_eq!(result, Ok(()));
    log.take()
}

#[test]
fn each_clear_is_bracketed_by_its_evidence_its_pending_mark_and_the_gate() {
    assert_eq!(
        logged_restore(vec![
            hook(0x1E, Purpose::SnapTap),
            hook(0x20, Purpose::SnapTap),
        ]),
        [
            "gate in",
            "read",
            "record 1",
            "pending true",
            "clear 1E",
            "read",
            "pending false",
            "record 0",
            "pending true",
            "clear 20",
            "read",
            "pending false",
            "gate out",
        ]
    );
    // Only a hook still present is cleared.
    assert_eq!(
        logged_restore(vec![hook(0x20, Purpose::SnapTap)]),
        [
            "gate in",
            "read",
            "record 0",
            "pending true",
            "clear 20",
            "read",
            "pending false",
            "gate out",
        ]
    );
}

#[test]
fn an_owned_hook_that_reappears_behind_a_clear_needs_recovery() {
    let mut table = Table::new(vec![hook(0x20, Purpose::SnapTap)]);
    table.on_clear = vec![hook(0x1E, Purpose::SnapTap)];
    let restored = restore(&mut table, &[], Purpose::SnapTap, None);
    assert_eq!(
        restored.result,
        Err(Unrestored::Refused(Refusal::RecoveryRequired))
    );
    assert_eq!(table.calls, ["read", "clear 20", "read"]);
}

fn expect_a(tracker: &mut Tracker) {
    tracker.expect(
        Stroke {
            scan: 0x1E,
            down: true,
        },
        0,
    );
}

#[test]
fn a_feed_overflow_drops_the_pending_keys_instead_of_judging_them() {
    let (sender, mut feed) = feed();
    let mut tracker = Tracker::default();
    expect_a(&mut tracker);
    for _ in 0..=FEED_CAPACITY {
        sender.post(0x01, 0);
    }
    feed.drain(&mut tracker);
    assert_eq!(tracker.pending(), 0);

    // Without an overflow an unrelated packet confirms nothing.
    let (sender, mut feed) = super::delivery::feed();
    let mut tracker = Tracker::default();
    expect_a(&mut tracker);
    sender.post(0x01, 0);
    feed.drain(&mut tracker);
    assert_eq!(tracker.pending(), 1);
}

#[test]
fn the_monitor_counts_device_keys_and_never_observes_a_higher_integrity_target() {
    struct Queue(VecDeque<Message>);
    impl Sink for Queue {
        fn next(&mut self) -> Option<Message> {
            self.0.pop_front()
        }
    }
    struct Level(Option<u32>);
    impl Integrity for Level {
        fn of_window(&mut self, _window: usize) -> Option<u32> {
            self.0
        }
    }
    let a_down = |device| {
        Queue(VecDeque::from([Message::Keyboard {
            make_code: 0x1E,
            flags: 0,
            device,
        }]))
    };
    let mut tracker = Tracker::default();
    expect_a(&mut tracker);
    // Injected input, OpenBlade's own media keys included, confirms nothing.
    Monitor::own(Level(Some(1)), 1, a_down(false)).pump(&mut tracker);
    assert_eq!(tracker.pending(), 1);
    Monitor::own(Level(Some(1)), 1, a_down(true)).pump(&mut tracker);
    assert_eq!(tracker.pending(), 0);

    let observable = |level| Monitor::own(Level(level), 1, a_down(true)).can_observe(0x100);
    assert!(!observable(Some(2)));
    assert!(observable(Some(1)));
    assert!(observable(Some(0)));
    assert!(!observable(None));
    assert!(!Monitor::own(Level(Some(1)), 1, a_down(true)).can_observe(0));
}
