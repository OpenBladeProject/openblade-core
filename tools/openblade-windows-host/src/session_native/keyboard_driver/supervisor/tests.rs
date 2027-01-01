//! The supervisor against the managed vectors, and whole runs over a
//! simulated machine, worker process and store.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io,
};

use openblade_platform_windows::snap_tap::driver::protocol::{self, HookRecord, Purpose};

use super::{
    evidence,
    files::Store,
    journal,
    policy::{self, RearmBudget, Refusal, StopOutcome, Wait},
};
use crate::session_native::{
    driver_journal::{self, Features, OwnershipJournal},
    keyboard_driver::admission::Failure as AdmissionFailure,
    snap_tap::status::{Failure, State, Status, WORKER},
    time::{self, Ticks},
};

mod runs;

const VECTORS: &str = include_str!("../../../../tests/data/snap-tap-driver-supervisor-vectors.txt");
const BOOT: &str = "2026-01-01T00:00:00.0000000Z";
/// 2026-01-01T00:05:00Z.
const STARTED: Ticks = Ticks(639_028_227_000_000_000);

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    VECTORS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split(' ').collect::<Vec<_>>())
        .filter(move |fields| fields[0] == kind)
}

fn flag(text: &str) -> bool {
    text == "1"
}

fn number<T: std::str::FromStr>(text: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    text.parse().unwrap()
}

/// Files in memory, with injected failures.
#[derive(Default)]
pub(super) struct Memory {
    pub(super) files: BTreeMap<String, Vec<u8>>,
    /// Names whose reads, writes or deletes fail. As `Directory`, a
    /// missing file deletes even when it is undeletable.
    pub(super) unreadable: BTreeSet<String>,
    pub(super) unwritable: BTreeSet<String>,
    pub(super) undeletable: BTreeSet<String>,
    /// Writes that fail this many more times before they succeed.
    pub(super) failing_writes: BTreeMap<String, u32>,
    /// Every successful write and delete, in order.
    pub(super) log: Vec<String>,
}

impl Memory {
    fn fault() -> io::Error {
        io::Error::from_raw_os_error(5)
    }

    pub(super) fn text(&self, name: &str) -> Option<String> {
        self.files
            .get(name)
            .map(|bytes| String::from_utf8(bytes.clone()).unwrap())
    }
}

impl Store for Memory {
    fn read(&mut self, name: &str, limit: u64) -> io::Result<Option<Vec<u8>>> {
        if self.unreadable.contains(name) {
            return Err(Self::fault());
        }
        match self.files.get(name) {
            Some(bytes) if bytes.len() as u64 > limit => Err(Self::fault()),
            bytes => Ok(bytes.cloned()),
        }
    }

    fn create_new(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.unwritable.contains(name) || self.files.contains_key(name) {
            return Err(Self::fault());
        }
        self.files.insert(name.to_owned(), bytes.to_vec());
        self.log.push(format!("create {name}"));
        Ok(())
    }

    fn replace(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.unwritable.contains(name) {
            return Err(Self::fault());
        }
        if let Some(remaining) = self.failing_writes.get_mut(name)
            && *remaining > 0
        {
            *remaining -= 1;
            return Err(Self::fault());
        }
        self.files.insert(name.to_owned(), bytes.to_vec());
        self.log.push(format!("replace {name}"));
        Ok(())
    }

    fn delete(&mut self, name: &str) -> io::Result<()> {
        if self.undeletable.contains(name) && self.files.contains_key(name) {
            return Err(Self::fault());
        }
        if self.files.remove(name).is_some() {
            self.log.push(format!("delete {name}"));
        }
        Ok(())
    }
}

pub(super) fn hook(scan: u16, purpose: Purpose) -> HookRecord {
    protocol::encode_hook(scan, purpose).unwrap()
}

pub(super) fn foreign() -> Vec<u8> {
    let mut record = vec![0; protocol::HOOK_RECORD_LENGTH];
    record[0] = 1;
    record[40] = 7;
    record
}

fn hook_set(code: &str) -> Vec<Vec<u8>> {
    match code {
        "none" => Vec::new(),
        "foreign" => vec![foreign()],
        "snap" => vec![hook(0x1E, Purpose::SnapTap).to_vec()],
        "row" => vec![hook(0x3B, Purpose::FunctionRow).to_vec()],
        "combined" => vec![hook(0x20, Purpose::Combined).to_vec()],
        "foreign-snap" => vec![foreign(), hook(0x20, Purpose::SnapTap).to_vec()],
        _ => panic!("hook set {code}"),
    }
}

fn observed(code: &str) -> Option<Failure> {
    match code {
        "-" => None,
        "startup" => Some(policy::heartbeat_timeout(false)),
        "input" => Some(policy::heartbeat_timeout(true)),
        "unrequested" => Some(policy::failure(
            "SuperviseWorker",
            "WorkerExit",
            "UnrequestedExit",
            false,
            None,
            Some(0),
        )),
        "unexpected" => Some(policy::failure(
            "SuperviseWorker",
            "WorkerExit",
            "UnexpectedExit",
            false,
            None,
            Some(1),
        )),
        "worker" => Some(Failure::new(
            WORKER,
            "Run",
            "InputLoop",
            "SendTimedOut",
            true,
        )),
        "certain" => Some(Failure::new(
            WORKER,
            "Run",
            "InputLoop",
            "FocusChanged",
            false,
        )),
        "context" => Some(policy::heartbeat_timeout(true).with_context("Seen=1".to_owned())),
        "native" => {
            let mut cause =
                Failure::new("SnapTapDriverTransport", "Set", "Request", "Failed", false);
            cause.native_error_code = Some(31);
            let mut failure = Failure::new(WORKER, "Run", "HookSetup", "HookSetupFailed", false)
                .with_context("Hooks=2".to_owned());
            failure.cause = Some(Box::new(cause));
            Some(failure)
        }
        _ => panic!("failure {code}"),
    }
}

/// A failure spec: component:operation:stage:reason:may:cause.
fn spec(text: &str) -> Option<Failure> {
    if text == "-" {
        return None;
    }
    let parts: Vec<&str> = text.split(':').collect();
    let mut failure = Failure::new(
        if parts[0] == "W" {
            WORKER
        } else {
            policy::SUPERVISOR
        },
        "",
        "",
        "",
        flag(parts[4]),
    );
    failure.operation = Cow::Owned(parts[1].to_owned());
    failure.stage = Cow::Owned(parts[2].to_owned());
    failure.reason = Cow::Owned(parts[3].to_owned());
    if flag(parts[5]) {
        failure.cause = Some(Box::new(Failure::new(
            "SnapTapDriverTransport",
            "Send",
            "Request",
            "Failed",
            false,
        )));
    }
    Some(failure)
}

fn refusal(text: &str) -> Option<Refusal> {
    match text {
        "-" => None,
        "BudgetExhausted" => Some(Refusal::BudgetExhausted),
        "Stopped" => Some(Refusal::Stopped),
        "JournalUnavailable" => Some(Refusal::JournalUnavailable),
        _ => panic!("refusal {text}"),
    }
}

fn describe(failure: &Failure) -> String {
    format!(
        "{} {} {} {} {} {} {} {}",
        failure.component,
        failure.operation,
        failure.stage,
        failure.reason,
        u8::from(failure.may_have_submitted),
        failure
            .process_exit_code
            .map_or_else(|| "~".to_owned(), |code| code.to_string()),
        failure
            .cause
            .as_ref()
            .map_or("~", |cause| cause.reason.as_ref()),
        failure
            .context
            .as_deref()
            .map_or_else(|| "~".to_owned(), |context| context.replace("; ", "|")),
    )
}

#[test]
fn heartbeat_budgets_match_managed() {
    let mut count = 0;
    for row in rows("heartbeat") {
        assert_eq!(
            policy::heartbeat_expired(number(row[1]), flag(row[2]), flag(row[3])),
            flag(row[4]),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 28);
}

#[test]
fn rearm_budget_and_backoff_match_managed() {
    let mut count = 0;
    for row in rows("delay") {
        let attempt: i64 = number(row[1]);
        // A count is never negative natively; managed treats one as the first.
        let attempt = usize::try_from(attempt).unwrap_or(0);
        assert_eq!(
            policy::recovery_delay_ms(attempt),
            number::<u32>(row[2]),
            "{row:?}"
        );
        count += 1;
    }
    for row in rows("rearm") {
        let mut budget = RearmBudget::default();
        let outcomes: Vec<String> = row[1]
            .split(';')
            .map(|time| {
                let admitted = budget.try_admit(number(time));
                format!(
                    "{}:{}:{}",
                    u8::from(admitted),
                    budget.admitted(),
                    policy::recovery_delay_ms(budget.admitted())
                )
            })
            .collect();
        assert_eq!(outcomes.join(";"), row[2], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 26);
}

struct Scripted {
    stop_after: i32,
    ready_after: i32,
    sleeps: i32,
    slept: u32,
    checks: i32,
}

impl Wait for Scripted {
    fn should_stop(&mut self) -> bool {
        self.stop_after >= 0 && self.sleeps >= self.stop_after
    }

    fn ready(&mut self) -> bool {
        let checked = self.checks;
        self.checks += 1;
        self.ready_after >= 0 && checked >= self.ready_after
    }

    fn sleep(&mut self, milliseconds: u32) {
        self.sleeps += 1;
        self.slept += milliseconds;
    }
}

#[test]
fn recovery_wait_matches_managed() {
    let mut count = 0;
    for row in rows("await") {
        let mut budget = RearmBudget::default();
        if row[1] != "-" {
            for time in row[1].split(';') {
                assert!(budget.try_admit(number(time)));
            }
        }
        let mut wait = Scripted {
            stop_after: number(row[4]),
            ready_after: number(row[5]),
            sleeps: 0,
            slept: 0,
            checks: 0,
        };
        let mut announced = 0;
        let result = policy::await_recovery(
            &mut budget,
            number(row[2]),
            &mut wait,
            number(row[3]),
            || {
                announced += 1;
            },
        );
        assert_eq!(
            (
                result.map_or("-", Refusal::name),
                wait.slept,
                wait.checks,
                announced
            ),
            (row[6], number(row[7]), number(row[8]), number(row[9])),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 16);
}

#[test]
fn display_wait_matches_managed() {
    let mut count = 0;
    for row in rows("display") {
        let mut wait = Scripted {
            stop_after: number(row[1]),
            ready_after: number(row[2]),
            sleeps: 0,
            slept: 0,
            checks: 0,
        };
        let mut paused = 0;
        let launch = policy::wait_for_display(&mut wait, || paused += 1);
        assert_eq!(
            (u8::from(launch), wait.slept, wait.checks, paused),
            (
                number(row[3]),
                number(row[4]),
                number(row[5]),
                number(row[6])
            ),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 11);
}

#[test]
fn killed_worker_exit_matches_managed() {
    let mut count = 0;
    for row in rows("killed") {
        let (exit_after, stop_after): (i32, i32) = (number(row[1]), number(row[2]));
        let waits = std::cell::RefCell::new(Vec::<u32>::new());
        let ran = |count: i32| count >= 0 && waits.borrow().len() >= count as usize;
        let proven = policy::confirm_killed_exit(
            |milliseconds| {
                waits.borrow_mut().push(milliseconds);
                ran(exit_after)
            },
            || ran(stop_after),
            flag(row[3]),
        );
        let waits = waits.borrow();
        assert_eq!(
            (
                u8::from(proven),
                waits.len(),
                waits[0],
                waits.iter().sum::<u32>()
            ),
            (
                number(row[4]),
                number(row[5]),
                number(row[6]),
                number(row[7])
            ),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 48);
}

#[test]
fn stop_outcome_matches_managed() {
    let mut count = 0;
    for row in rows("stop") {
        let outcome = policy::decide_stop(
            flag(row[1]),
            number(row[2]),
            observed(row[3]).as_ref(),
            observed(row[4]).as_ref(),
            flag(row[5]),
            flag(row[6]),
        );
        let name = match outcome {
            StopOutcome::Close => "Close",
            StopOutcome::Report => "Report",
            StopOutcome::Latch => "Latch",
        };
        assert_eq!(name, row[7], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 840);
}

#[test]
fn clean_pauses_and_matching_failures_match_managed() {
    let mut count = 0;
    for row in rows("pause") {
        let code: i32 = number(row[1]);
        let status = (row[5] != "none").then(|| Status {
            state: State::number(number(row[2])).unwrap(),
            updated_at: if flag(row[4]) {
                STARTED
            } else {
                Ticks(STARTED.0 - 1)
            },
            process_id: if flag(row[3]) { 4321 } else { 4322 },
            failure: spec(row[5]),
            driver: Some(Default::default()),
        });
        let status = status.as_ref();
        // The recorded row for no status asks the context pause with its
        // own exit code.
        let context_code = if status.is_none() { 9 } else { code };
        assert_eq!(
            (
                policy::is_clean_pause(code, status, 4321, STARTED),
                policy::is_function_row_context_pause(context_code, status, 4321, STARTED),
                policy::matching_terminal_failure(status, 4321, STARTED)
                    .map_or("-", |failure| failure.reason.as_ref()),
                policy::matching_worker_failure(status, 4321, STARTED)
                    .map_or("-", |failure| failure.reason.as_ref()),
            ),
            (flag(row[6]), flag(row[7]), row[8], row[9]),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 705);
}

#[test]
fn journal_rules_match_managed() {
    let now = time::now();
    let mut count = 0;
    for row in rows("rules") {
        let hooks = hook_set(row[3]);
        assert_eq!(
            (
                policy::can_discard_journal(row[1], row[2], &hooks, now),
                policy::can_retry_same_boot_journal(
                    flag(row[4]),
                    row[1],
                    row[2],
                    &hooks,
                    flag(row[5])
                ),
                policy::can_start_with_hooks(&hooks),
            ),
            (flag(row[6]), flag(row[7]), flag(row[8])),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 192);
}

#[test]
fn published_failures_match_managed() {
    let mut count = 0;
    for row in rows("recovery") {
        let failure = policy::recovery_required(
            "Reconciliation",
            observed(row[1]).as_ref(),
            number(row[2]),
            observed(row[3]).as_ref(),
            refusal(row[4]),
        );
        assert_eq!(describe(&failure), row[5..].join(" "), "{row:?}");
        count += 1;
    }
    for row in rows("summary") {
        let failure = policy::with_recovery(
            policy::with_worker_summary(observed(row[1]).unwrap(), observed(row[2]).as_ref()),
            refusal(row[3]),
        );
        assert_eq!(describe(&failure), row[4..].join(" "), "{row:?}");
        count += 1;
    }
    assert_eq!(count, 368);
}

#[test]
fn admission_exit_codes_match_managed() {
    use AdmissionFailure as F;
    let all = [
        F::UnsupportedModel,
        F::InactiveConsoleSession,
        F::IncompleteControllerObservation,
        F::CompetingController,
        F::DriverSetupRequired,
        F::ManualDriverSetupRequired,
        F::DriverPackageUntrusted,
        F::DriverFilesUnavailable,
        F::ControlIdentityMismatch,
        F::KeyboardIdentityMismatch,
        F::DiscoveryFailed,
    ];
    let mut count = 0;
    for row in rows("admission") {
        let failure = all
            .into_iter()
            .find(|failure| failure.name() == row[1])
            .unwrap();
        let code = policy::admission_exit_code(failure);
        assert_eq!(
            (code, policy::admission_state(code) as i32),
            (number(row[2]), number(row[3])),
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, all.len());
}

#[test]
fn journal_bytes_and_latch_match_managed() {
    let now = time::now();
    let mut count = 0;
    for row in rows("journal") {
        let journal = OwnershipJournal {
            boot_identity: BOOT.to_owned(),
            baseline_hooks: hook_set(row[4]),
            features: Features(number(row[1])),
            supervisor_process_id: (row[2] != "~").then(|| number(row[2])),
            created_at: (row[3] != "~").then(|| Ticks(number(row[3]))),
            latched: flag(row[5]),
        };
        assert_eq!(
            String::from_utf8(journal::encode(&journal)).unwrap(),
            row[6],
            "{row:?}"
        );
        assert_eq!(
            driver_journal::bind(journal::name(journal.features), row[6].as_bytes(), now),
            Ok(journal),
            "{row:?}"
        );
        count += 1;
    }
    for row in rows("latch") {
        let mut store = Memory::default();
        if row[2] != "-" {
            store
                .files
                .insert(row[1].to_owned(), row[2].as_bytes().to_vec());
        }
        let mut slept = 0;
        let result = if row[3] == "mark" {
            journal::mark_latched(&mut store, row[1], "evidence.json", now, &mut |ms| {
                slept += ms
            })
        } else {
            journal::clear_latch(&mut store, row[1], now, &mut |ms| slept += ms)
        };
        assert_eq!(
            (result, store.text(row[1]).as_deref().unwrap_or("-"), slept),
            (flag(row[4]), row[5], 0),
            "{row:?}"
        );
        assert!(!store.files.contains_key("evidence.json"), "{row:?}");
        count += 1;
    }
    for row in rows("evidence-bytes") {
        let hooks = match row[3] {
            "snap" => vec![hook(0x1E, Purpose::SnapTap)],
            _ => Vec::new(),
        };
        assert_eq!(
            String::from_utf8(evidence::encode(
                number(row[1]),
                Ticks(number(row[2])),
                &hooks
            ))
            .unwrap(),
            row[4],
            "{row:?}"
        );
        count += 1;
    }
    assert_eq!(count, 17);
}

fn purpose(text: &str) -> Purpose {
    match text {
        "SnapTap" => Purpose::SnapTap,
        "FunctionRow" => Purpose::FunctionRow,
        "Combined" => Purpose::Combined,
        _ => panic!("purpose {text}"),
    }
}

#[test]
fn evidence_validation_matches_managed() {
    let a = || hook(0x1E, Purpose::SnapTap).to_vec();
    let d = || hook(0x20, Purpose::SnapTap).to_vec();
    let mut count = 0;
    for row in rows("valid") {
        let hooks: Vec<Vec<u8>> = match row[3] {
            "none" => Vec::new(),
            "a" => vec![a()],
            "a-d" => vec![a(), d()],
            "a-a" => vec![a(), a()],
            "a-d-a" => vec![a(), d(), a()],
            "f1" => vec![hook(0x3B, Purpose::FunctionRow).to_vec()],
            "combined-a" => vec![hook(0x1E, Purpose::Combined).to_vec()],
            "foreign" => vec![foreign()],
            "short" => vec![vec![0; 4]],
            other => panic!("hooks {other}"),
        };
        let encoded: Vec<String> = hooks
            .iter()
            .map(|hook| format!("\"{}\"", driver_journal::encode_base64(hook)))
            .collect();
        let updated_at = Ticks(STARTED.0 + number::<i64>(row[2]));
        let mut store = Memory::default();
        store.files.insert(
            evidence::name(9),
            format!(
                r#"{{"ProcessId":{},"UpdatedAt":"{}","Hooks":[{}]}}"#,
                row[1],
                updated_at.offset_text(),
                encoded.join(",")
            )
            .into_bytes(),
        );
        let valid = evidence::read(&mut store, 9, number(row[4]), STARTED, purpose(row[5])).is_ok();
        assert_eq!(valid, flag(row[6]), "{row:?}");
        count += 1;
    }
    for row in rows("terminated-evidence") {
        let mut store = Memory::default();
        let name = "keyboard-driver-owned-1.json";
        if row[1] != "missing" {
            store
                .files
                .insert(name.to_owned(), row[2].as_bytes().to_vec());
        }
        let outcome =
            match evidence::read_terminated_owner(&mut store, name, STARTED, Purpose::SnapTap) {
                Ok(None) => "none".to_owned(),
                Ok(Some(evidence)) => {
                    format!("ok:{}:{}", evidence.process_id, evidence.hooks.len())
                }
                Err(evidence::Invalid) => "error".to_owned(),
            };
        assert_eq!(outcome, row[3], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 119);
}

#[test]
fn terminated_owner_read_matches_managed() {
    let snap = driver_journal::encode_base64(&hook(0x1E, Purpose::SnapTap));
    let valid =
        format!(r#"{{"ProcessId":77,"UpdatedAt":"2026-01-01T00:05:01+00:00","Hooks":["{snap}"]}}"#);
    let refusal = r#"{"ProcessId":0,"UpdatedAt":"2026-01-01T00:05:01+00:00","Hooks":[]}"#;
    let journal = |owner: Option<i32>| OwnershipJournal {
        boot_identity: BOOT.to_owned(),
        baseline_hooks: Vec::new(),
        features: Features::SNAP_TAP,
        supervisor_process_id: owner,
        created_at: owner.map(|_| STARTED),
        latched: false,
    };
    let mut count = 0;
    for row in rows("owner") {
        let valid = Some(valid.as_str());
        let (previous, document, owner_live, worker_live) = match row[1] {
            "evidence" => (journal(Some(50)), valid, false, false),
            "no-evidence" => (journal(Some(50)), None, false, false),
            "latched" => (
                OwnershipJournal {
                    latched: true,
                    ..journal(Some(50))
                },
                valid,
                false,
                false,
            ),
            "legacy" => (journal(None), valid, false, false),
            "own-pid" => (journal(Some(9)), valid, false, false),
            "zero-pid" => (journal(Some(0)), valid, false, false),
            "owner-live" => (journal(Some(50)), valid, true, false),
            "worker-live" => (journal(Some(50)), valid, false, true),
            "bad-evidence" => (journal(Some(50)), Some("garbage"), false, false),
            "refusal" => (journal(Some(50)), Some(refusal), false, false),
            "row-journal" => (
                OwnershipJournal {
                    features: Features::FUNCTION_ROW,
                    ..journal(Some(50))
                },
                valid,
                false,
                false,
            ),
            other => panic!("owner case {other}"),
        };
        let mut store = Memory::default();
        if let Some(document) = document {
            store
                .files
                .insert(evidence::name(50), document.as_bytes().to_vec());
        }
        let owner =
            journal::terminated_owner(&mut store, &previous, BOOT, 9, |process, not_after| {
                if process == 50 {
                    owner_live && not_after == STARTED
                } else {
                    process == 77 && worker_live
                }
            });
        let outcome = owner.map_or_else(
            || "-".to_owned(),
            |owner| {
                format!(
                    "ok:{}:{}:{}",
                    owner.worker,
                    owner.hooks.len(),
                    owner.evidence
                )
            },
        );
        assert_eq!(outcome, row[2], "{row:?}");
        // Only a journal of this boot has a terminated owner.
        if previous.boot_identity == BOOT {
            let other = "2026-01-02T00:00:00.0000000Z";
            assert_eq!(
                journal::terminated_owner(&mut store, &previous, other, 9, |_, _| false),
                None,
                "{row:?}"
            );
        }
        count += 1;
    }
    assert_eq!(count, 11);
}

#[test]
fn the_latch_write_retries_then_fails_closed() {
    let now = time::now();
    let created = OwnershipJournal {
        boot_identity: BOOT.to_owned(),
        baseline_hooks: Vec::new(),
        features: Features::SNAP_TAP,
        supervisor_process_id: Some(9),
        created_at: Some(STARTED),
        latched: false,
    };
    let fresh = || {
        let mut store = Memory::default();
        store.files.insert(
            journal::name(Features::SNAP_TAP).to_owned(),
            journal::encode(&created),
        );
        store
            .files
            .insert("e.json".to_owned(), b"evidence".to_vec());
        store
            .files
            .insert("e.json.tmp".to_owned(), b"partial".to_vec());
        store
    };
    let name = journal::name(Features::SNAP_TAP);
    let latched = |store: &Memory| {
        driver_journal::bind(name, &store.files[name], now)
            .unwrap()
            .latched
    };

    // Two failed rewrites, 50 ms apart, then the third lands.
    let mut store = fresh();
    store.failing_writes.insert(name.to_owned(), 2);
    let mut slept = Vec::new();
    assert!(journal::mark_latched(
        &mut store,
        name,
        "e.json",
        now,
        &mut |ms| slept.push(ms)
    ));
    assert_eq!(slept, [50, 50]);
    assert!(latched(&store));
    assert_eq!(store.text("e.json").as_deref(), Some("evidence"));

    // Three fail: the owner's evidence becomes a refusal record.
    let mut store = fresh();
    store.failing_writes.insert(name.to_owned(), 3);
    assert!(!journal::mark_latched(
        &mut store,
        name,
        "e.json",
        now,
        &mut |_| {}
    ));
    assert!(!latched(&store));
    assert!(
        store
            .text("e.json")
            .unwrap()
            .starts_with(r#"{"ProcessId":0,"#)
    );

    // Nor can the refusal be written: the evidence is deleted, partial
    // write included, so no hook can be attributed to this owner.
    let mut store = fresh();
    store.unwritable.insert(name.to_owned());
    store.unwritable.insert("e.json".to_owned());
    assert!(!journal::mark_latched(
        &mut store,
        name,
        "e.json",
        now,
        &mut |_| {}
    ));
    assert!(!store.files.contains_key("e.json"));
    assert!(!store.files.contains_key("e.json.tmp"));

    // Clearing retries the same way and never touches the evidence.
    let mut store = fresh();
    store.failing_writes.insert(name.to_owned(), 2);
    assert!(journal::mark_latched(
        &mut store,
        name,
        "e.json",
        now,
        &mut |_| {}
    ));
    store.failing_writes.insert(name.to_owned(), 3);
    assert!(!journal::clear_latch(&mut store, name, now, &mut |_| {}));
    assert!(latched(&store));
    assert_eq!(store.text("e.json").as_deref(), Some("evidence"));
}

#[test]
fn the_journal_escapes_its_boot_identity() {
    let journal = OwnershipJournal {
        boot_identity: "a\"b\\c".to_owned(),
        baseline_hooks: Vec::new(),
        features: Features::SNAP_TAP,
        supervisor_process_id: None,
        created_at: None,
        latched: false,
    };
    // The reader admits only a round-trip date; the writer still keeps any
    // text a valid JSON string.
    let document: serde_json::Value = serde_json::from_slice(&journal::encode(&journal)).unwrap();
    assert_eq!(document["BootIdentity"], "a\"b\\c");
}

#[test]
fn the_directory_store_keeps_managed_file_semantics() {
    use super::files::Directory;
    let path = std::env::temp_dir().join(format!(
        "openblade-driver-supervisor-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let mut store = Directory::new(path.clone());
    assert_eq!(store.read("a.json", 8).unwrap(), None);
    // A missing file is not an error to delete; an existing one refuses a
    // second creation.
    store.delete("a.json").unwrap();
    store.create_new("a.json", b"one").unwrap();
    assert!(store.create_new("a.json", b"two").is_err());
    store.replace("a.json", b"three").unwrap();
    assert_eq!(
        store.read("a.json", 5).unwrap().as_deref(),
        Some(&b"three"[..])
    );
    assert!(!path.join("a.json.tmp").exists());
    // An oversized file is an observation failure, not a short read.
    assert!(store.read("a.json", 4).is_err());
    // Only absence deletes silently.
    std::fs::create_dir(path.join("d.json")).unwrap();
    assert!(store.delete("d.json").is_err());
    store.delete("a.json").unwrap();
    assert_eq!(store.read("a.json", 8).unwrap(), None);
    std::fs::remove_dir_all(&path).unwrap();
}
