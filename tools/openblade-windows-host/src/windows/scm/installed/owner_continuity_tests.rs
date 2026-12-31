//! Restart continuity on real files in an owner directory: successive
//! processes of one generation through the real history loader, activation,
//! journal and retirement, and every ending that leaves the next process
//! recovery-only. Only the security verifier is injected (`OwnerRoot`).
use super::super::fixture::{Ends, OwnerRoot};
use super::*;
use crate::native_owner_record::digest;
use crate::native_package::Undrained;

const EPOCH: char = '2';

/// The reservation of process `pid` of generation `epoch`, as
/// `Store::activate_first` makes it from the loaded origin.
fn reservation(epoch: char, pid: u64) -> Record {
    Record {
        phase: Phase::Reserved,
        sequence: 1,
        predecessor: "0".repeat(64),
        installation: "1".repeat(32),
        epoch: epoch.to_string().repeat(32),
        artifact: format!("{}-service", "3".repeat(64)),
        process: format!("{pid}:{}", pid + 1000),
        nonce: nonce(epoch, pid),
    }
}

/// Why the process holding `store` stays recovery-only, `None` when it may
/// open the next run. Without `launches_drained`, none of the first nine
/// processes left its drain record.
fn found(launches_drained: bool, store: &mut Store) -> Option<Unclean> {
    let undrained: &[u64] = if launches_drained {
        &[]
    } else {
        &[1, 2, 3, 4, 5, 6, 7, 8, 9]
    };
    left(undrained, store)
}

/// `found` after the processes `undrained` left no drain record.
fn left(undrained: &[u64], store: &mut Store) -> Option<Unclean> {
    let processes: Vec<String> = undrained
        .iter()
        .map(|pid| reservation(EPOCH, *pid).process)
        .collect();
    let processes: Vec<&str> = processes.iter().map(String::as_str).collect();
    clean_end(&Undrained::of(&processes), store).err()
}

fn nonce(epoch: char, pid: u64) -> String {
    format!("{epoch}{pid:063x}")
}

/// One journal request of owner `nonce` through `steps`.
fn request(nonce: &str, number: u64, steps: &[u8]) -> Vec<u8> {
    let intent = digest(b"null");
    steps
        .iter()
        .flat_map(|progress| {
            format!(
                "{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-{number:012}\",\"owner\":\"{nonce}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":1,\"intent\":\"{intent}\",\"progress\":{progress}}}\n"
            )
            .into_bytes()
        })
        .collect()
}

/// A request that reached no submission and was retired.
const RETIRED: &[u8] = &[0, 6];
/// A confirmed pair.
const CONFIRMED: &[u8] = &[0, 1, 2, 3, 4, 5];

/// Appends `rows` to the journal as the process holding `store`.
fn append(store: &Store, rows: &[u8]) {
    let before = store.journal_read(false).unwrap();
    let mut after = before.clone().unwrap_or_default();
    after.extend_from_slice(rows);
    store.journal_replace(before.as_deref(), &after).unwrap();
}

/// The owner records of `root`, by file name.
fn records(root: &OwnerRoot) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.path(""))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("owner-"))
        .collect();
    names.sort();
    names
}

/// Writes whole runs straight to `root`: each is its process and the phases
/// it published. Returns the last record.
fn history(root: &OwnerRoot, runs: &[(char, u64, &[Phase])]) -> Option<Record> {
    let mut last: Option<Record> = None;
    for (epoch, pid, phases) in runs {
        for phase in *phases {
            let record = Record {
                phase: phase.clone(),
                sequence: last.as_ref().map_or(1, |prior| prior.sequence + 1),
                predecessor: last
                    .as_ref()
                    .map_or("0".repeat(64), |prior| digest(&prior.bytes())),
                ..reservation(*epoch, *pid)
            };
            std::fs::write(
                root.path(&format!("owner-{:020}.bin", record.sequence)),
                record.bytes(),
            )
            .unwrap();
            last = Some(record);
        }
    }
    last
}

const RUN: &[Phase] = &[
    Phase::Reserved,
    Phase::Active,
    Phase::Retiring,
    Phase::Retired,
];

/// The whole point: a generation's Service process ends cleanly and a later
/// process of the same generation takes the next owner run and writes, any
/// number of times. Every step is the production path over real files; a new
/// `Store` is a new process, which knows only what the files hold.
#[test]
fn a_restarted_service_writes_again_after_every_clean_end() {
    let root = OwnerRoot::new("continuity-restarts");
    let mut journal = Vec::new();
    for pid in 1..=6 {
        let mut store = root.store().unwrap();
        assert_eq!(found(true, &mut store), None, "process {pid}");
        // The earlier owners' rows are still joined to their own records.
        assert_eq!(
            store
                .journal_read_release(false)
                .unwrap()
                .unwrap_or_default(),
            journal
        );
        store.activate_injected(reservation(EPOCH, pid)).unwrap();
        let rows = request(
            &nonce(EPOCH, pid),
            pid,
            if pid % 2 == 0 { RETIRED } else { CONFIRMED },
        );
        append(&store, &rows);
        journal.extend_from_slice(&rows);
        store.retire_unhurried().unwrap();
        assert_eq!(records(&root).len() as u64, pid * RUN_RECORDS);
    }
    let mut last = root.store().unwrap();
    assert_eq!(last.last.as_ref().unwrap().phase, Phase::Retired);
    assert_eq!(last.runs.owners(), 6);
    assert_eq!(found(true, &mut last), None);
}

/// Two processes never both hold the writer, in any start order: the owner
/// writer handle is exclusive from the moment a process opens the history
/// until the process lets go of it, activated or not, retired or not.
#[test]
fn a_second_process_cannot_open_the_history_while_the_first_holds_it() {
    let root = OwnerRoot::new("continuity-exclusion");
    // Two processes start together: one wins the history.
    let mut first = root.store().unwrap();
    assert!(root.store().is_err());
    first.activate_injected(reservation(EPOCH, 1)).unwrap();
    assert!(root.store().is_err());
    append(&first, &request(&nonce(EPOCH, 1), 1, CONFIRMED));
    // A Stop that has retired but not yet ended: still held.
    first.retire_unhurried().unwrap();
    assert!(root.store().is_err());
    let before = records(&root);
    drop(first);
    // Only now does the successor see the history, and it is clean.
    let mut second = root.store().unwrap();
    assert_eq!(records(&root), before);
    assert_eq!(found(true, &mut second), None);
    second.activate_injected(reservation(EPOCH, 2)).unwrap();
    assert!(root.store().is_err());
}

/// A process that ended without opening a run leaves nothing to retire.
#[test]
fn a_process_that_never_wrote_leaves_a_clean_end() {
    let root = OwnerRoot::new("continuity-never-wrote");
    drop(root.store().unwrap());
    let mut second = root.store().unwrap();
    assert_eq!(found(true, &mut second), None);
    second.activate_injected(reservation(EPOCH, 2)).unwrap();
    second.retire_unhurried().unwrap();
    drop(second);
    // Nor does one after a run that did.
    drop(root.store().unwrap());
    let mut third = root.store().unwrap();
    assert_eq!(found(true, &mut third), None);
    assert_eq!(records(&root).len(), 4);
}

/// A launch without its drain record does not end native control. A process
/// that opened no run or only reserved one sent no firmware setter, and one
/// whose run is Retired had let go of the laptop: the next process writes.
/// While its own run is open, which refuses the next process anyway, it names
/// the reason.
#[test]
fn an_undrained_launch_counts_only_with_its_own_open_run() {
    // No run at all: a first start that ended before it took the laptop.
    let root = OwnerRoot::new("continuity-undrained");
    assert_eq!(found(false, &mut root.store().unwrap()), None);
    // Its run is Retired, and the next process opens the next one.
    history(&root, &[(EPOCH, 1, RUN)]);
    let mut second = root.store().unwrap();
    assert_eq!(found(false, &mut second), None);
    second.activate_injected(reservation(EPOCH, 2)).unwrap();
    drop(second);
    // Its run was only reserved.
    let root = OwnerRoot::new("continuity-undrained-reserved");
    history(&root, &[(EPOCH, 1, RUN), (EPOCH, 2, &RUN[..1])]);
    assert_eq!(left(&[2], &mut root.store().unwrap()), None);
    // Its run is open: the launch is why the next process never writes.
    for (tag, phases) in [("active", &RUN[..2]), ("retiring", &RUN[..3])] {
        let root = OwnerRoot::new(&format!("continuity-undrained-{tag}"));
        history(&root, &[(EPOCH, 1, RUN), (EPOCH, 2, phases)]);
        let mut store = root.store().unwrap();
        assert_eq!(
            left(&[2], &mut store),
            Some(Unclean::UndrainedLaunch),
            "{tag}"
        );
        assert_eq!(found(false, &mut store), Some(Unclean::UndrainedLaunch));
        // Another process's undrained launch is not: the history's end is.
        assert_eq!(
            left(&[1], &mut store),
            Some(Unclean::UnretiredOwner),
            "{tag}"
        );
        assert_eq!(found(true, &mut store), Some(Unclean::UnretiredOwner));
    }
}

/// A start that never owned the laptop cannot be taken for one that did,
/// although neither drained: activation returns only with Active on disk, so
/// a record that refuses the next process comes before every setter. Losing
/// that record does not turn the one into the other either, because the
/// journal's rows name the owner that is gone.
#[test]
fn a_start_that_owned_the_laptop_is_not_taken_for_one_that_never_did() {
    let root = OwnerRoot::new("continuity-owned");
    let next = || left(&[1], &mut root.store().unwrap());
    // It opened the history and ended.
    drop(root.store().unwrap());
    assert_eq!(next(), None);
    // It owned the laptop, wrote and let go.
    let mut owned = root.store().unwrap();
    owned.activate_injected(reservation(EPOCH, 1)).unwrap();
    assert_eq!(records(&root).len(), 2);
    append(&owned, &request(&nonce(EPOCH, 1), 1, CONFIRMED));
    owned.retire_unhurried().unwrap();
    drop(owned);
    assert_eq!(next(), None);
    // The same process with its records gone from the last one back.
    let open = Some(Unclean::UndrainedLaunch);
    for (kept, found) in [
        (3, open),
        (2, open),
        (1, Some(Unclean::ThermalHistory)),
        (0, Some(Unclean::ThermalHistory)),
    ] {
        std::fs::remove_file(root.path(&records(&root)[kept])).unwrap();
        assert_eq!(next(), found, "{kept} records left");
    }
}

/// A run that was only reserved wrote nothing: any later process goes on
/// after it, of this generation or another.
#[test]
fn a_run_that_was_only_reserved_is_followed_by_the_next_process() {
    let root = OwnerRoot::new("continuity-reserved");
    history(
        &root,
        &[
            (EPOCH, 1, RUN),
            (EPOCH, 2, &RUN[..1]),
            (EPOCH, 3, &RUN[..1]),
        ],
    );
    let mut store = root.store().unwrap();
    assert_eq!(found(true, &mut store), None);
    // Its process and nonce are used up all the same.
    assert!(store.activate_injected(reservation(EPOCH, 2)).is_err());
    store.activate_injected(reservation(EPOCH, 4)).unwrap();
    store.retire_unhurried().unwrap();
    drop(store);
    let mut store = root.store().unwrap();
    assert_eq!(found(true, &mut store), None);
    assert_eq!(store.last.as_ref().unwrap().sequence, 10);
}

/// The journal, or the stage beside it, that another program has open as the
/// process starts is read once they let go. One that stays open keeps the
/// process recovery-only, as a journal that cannot be read does.
#[test]
fn a_start_reads_a_journal_that_was_held_for_a_moment() {
    const JOURNAL: &str = "thermal-mutation.journal";
    let hold = |root: &OwnerRoot, for_a_moment: bool| {
        let holder = File::open(root.path(JOURNAL)).unwrap();
        let time = START_TIME.mul_f32(if for_a_moment { 0.1 } else { 2.0 });
        std::thread::spawn(move || {
            std::thread::sleep(time);
            drop(holder);
        })
    };
    let root = OwnerRoot::new("continuity-held");
    let mut first = root.store().unwrap();
    first.activate_injected(reservation(EPOCH, 1)).unwrap();
    append(&first, &request(&nonce(EPOCH, 1), 1, CONFIRMED));
    first.retire_unhurried().unwrap();
    drop(first);
    for (for_a_moment, expected) in [(true, None), (false, Some(Unclean::ThermalHistory))] {
        let mut store = root.store().unwrap();
        let holder = hold(&root, for_a_moment);
        let started = Instant::now();
        assert_eq!(found(true, &mut store), expected);
        assert!(for_a_moment || started.elapsed() >= START_TIME);
        drop(store);
        holder.join().unwrap();
    }
}

/// A run that became Active and did not reach Retired is never continued:
/// not by the next process, and not by any process after it. The refused
/// activation publishes nothing.
#[test]
fn an_unretired_run_keeps_every_later_process_recovery_only() {
    for (tag, phases) in [("active", &RUN[..2]), ("retiring", &RUN[..3])] {
        let root = OwnerRoot::new(&format!("continuity-unretired-{tag}"));
        history(&root, &[(EPOCH, 1, RUN), (EPOCH, 2, phases)]);
        let before = records(&root);
        for pid in 3..=5 {
            let mut store = root.store().unwrap();
            assert_eq!(
                found(true, &mut store),
                Some(Unclean::UnretiredOwner),
                "{tag}"
            );
            assert!(store.activate_injected(reservation(EPOCH, pid)).is_err());
            // Another generation's process is refused the same way.
            assert!(store.activate_injected(reservation('5', pid)).is_err());
            // Nor can it retire the run for the process that left it.
            store.retire_unhurried().unwrap();
            assert_eq!(records(&root), before, "{tag}");
        }
    }
}

/// A process killed while it owned the laptop: the real path, not written
/// files. Its successor reads and never writes.
#[test]
fn a_process_that_ended_while_active_is_not_continued() {
    let root = OwnerRoot::new("continuity-killed");
    let mut first = root.store().unwrap();
    first.activate_injected(reservation(EPOCH, 1)).unwrap();
    append(&first, &request(&nonce(EPOCH, 1), 1, CONFIRMED));
    drop(first);
    let mut second = root.store().unwrap();
    assert_eq!(found(true, &mut second), Some(Unclean::UnretiredOwner));
    assert!(second.activate_injected(reservation(EPOCH, 2)).is_err());
    // It still reads what the first process recorded.
    assert_eq!(
        second.journal_read_release(false).unwrap().unwrap(),
        request(&nonce(EPOCH, 1), 1, CONFIRMED)
    );
    assert_eq!(records(&root).len(), 2);
}

/// The reservation itself is checked before anything is published: the same
/// process or nonce again, another artifact or installation, and a process
/// that already opened a run of this generation earlier in the history.
#[test]
fn a_successor_must_be_a_new_process_of_the_same_installation() {
    let root = OwnerRoot::new("continuity-identity");
    history(
        &root,
        &[
            (EPOCH, 1, RUN),
            ('5', 1, RUN),
            (EPOCH, 2, RUN),
            ('5', 2, RUN),
        ],
    );
    let before = records(&root);
    let mut store = root.store().unwrap();
    assert_eq!(found(true, &mut store), None);
    let refused = |store: &mut Store, edit: fn(&mut Record)| {
        let mut record = reservation('5', 3);
        edit(&mut record);
        assert!(store.activate_injected(record).is_err());
    };
    // The process of the run before it, with a new nonce.
    refused(&mut store, |r| r.process = reservation('5', 2).process);
    // The nonce of the run before it, and of an older Active owner.
    refused(&mut store, |r| r.nonce = nonce('5', 2));
    refused(&mut store, |r| r.nonce = nonce(EPOCH, 1));
    // A process that opened an older run of this generation.
    refused(&mut store, |r| r.process = reservation('5', 1).process);
    refused(&mut store, |r| {
        r.artifact = format!("{}-service", "7".repeat(64))
    });
    refused(&mut store, |r| r.installation = "8".repeat(32));
    refused(&mut store, |r| r.phase = Phase::Active);
    refused(&mut store, |r| r.nonce = "not a nonce".into());
    assert_eq!(records(&root), before);
    // The same identities are admitted where they are new.
    store.activate_injected(reservation('5', 3)).unwrap();
    // One process opens one run.
    assert!(store.activate_injected(reservation('5', 4)).is_err());
}

/// The history's bound ends in a refusal that leaves it loadable: the last
/// run that fits is admitted, the next is refused before it publishes, and
/// both the process and Setup can still read what is there. One record past
/// the bound is refused whole, as Setup refuses it.
#[test]
fn the_history_bound_refuses_the_run_that_would_not_fit() {
    let root = OwnerRoot::new("continuity-budget");
    let fitting = MAXIMUM_RECORDS / RUN_RECORDS;
    let runs: Vec<(char, u64, &[Phase])> = (1..fitting).map(|pid| (EPOCH, pid, RUN)).collect();
    let last = history(&root, &runs).unwrap();
    assert_eq!(last.sequence, MAXIMUM_RECORDS - RUN_RECORDS);
    // Every seal fails, so the record files reach their bound.
    let full_disk = || Some(Arc::new(|_: &str| Err(io::ErrorKind::StorageFull.into())) as _);
    let mut store = root.store().unwrap();
    store.history_boundary = full_disk();
    assert_eq!(found(true, &mut store), None);
    store.history_boundary = None;
    store
        .activate_injected(reservation(EPOCH, fitting))
        .unwrap();
    store.retire_unhurried().unwrap();
    drop(store);
    assert_eq!(records(&root).len() as u64, MAXIMUM_RECORDS);
    // The full history loads, and no generation gets a run past it.
    let mut store = root.store().unwrap();
    store.history_boundary = full_disk();
    assert_eq!(found(true, &mut store), Some(Unclean::OwnerBudget));
    for epoch in [EPOCH, '5'] {
        assert!(
            store
                .activate_injected(reservation(epoch, fitting + 1))
                .is_err()
        );
    }
    let last = store.last.clone().unwrap();
    drop(store);
    assert_eq!(records(&root).len() as u64, MAXIMUM_RECORDS);
    let over = Record {
        sequence: last.sequence + 1,
        predecessor: digest(&last.bytes()),
        ..reservation(EPOCH, fitting + 1)
    };
    std::fs::write(
        root.path(&format!("owner-{:020}.bin", over.sequence)),
        over.bytes(),
    )
    .unwrap();
    assert!(root.store().is_err());
    // Once a seal succeeds, the next run fits again.
    std::fs::remove_file(root.path(&format!("owner-{:020}.bin", over.sequence))).unwrap();
    let mut store = root.store().unwrap();
    assert_eq!(found(true, &mut store), None);
    store
        .activate_injected(reservation(EPOCH, fitting + 1))
        .unwrap();
}

#[derive(serde::Deserialize)]
struct ChainVectors {
    runs: std::collections::BTreeMap<String, RunIdentity>,
    cases: Vec<ChainCase>,
}

#[derive(serde::Deserialize)]
struct RunIdentity {
    installation: String,
    epoch: String,
    artifact: String,
    process: String,
    nonce: String,
}

#[derive(serde::Deserialize)]
struct ChainCase {
    name: String,
    history: Vec<(String, String)>,
    fault: Option<ChainFault>,
    loads: bool,
    retired: bool,
}

#[derive(serde::Deserialize)]
struct ChainFault {
    at: usize,
    kind: String,
}

/// The histories NativeOwnerCustody.cs judges from the same file
/// (`NativeOwnerChainTests`): what loads here loads there, and a later
/// process finds a clean end exactly where Setup finds a retired owner.
#[test]
fn both_readers_judge_the_shared_owner_histories_alike() {
    let vectors: ChainVectors = serde_json::from_str(include_str!(
        "../../../../tests/data/native-owner-chain-v1.json"
    ))
    .unwrap();
    for (index, case) in vectors.cases.iter().enumerate() {
        let root = OwnerRoot::new(&format!("continuity-vector-{index}"));
        let mut written: Vec<Vec<u8>> = Vec::new();
        for (run, phases) in &case.history {
            let identity = &vectors.runs[run];
            for phase in phases.split(' ') {
                let at = written.len();
                let fault = case.fault.as_ref().filter(|fault| fault.at <= at);
                let kind = fault.map(|fault| fault.kind.as_str());
                let gap = u64::from(kind == Some("gap"));
                let prior = match (kind, fault) {
                    (Some("fork"), Some(fault)) if fault.at == at => at.checked_sub(2),
                    _ => at.checked_sub(1),
                };
                let record = Record {
                    phase: RUN
                        .iter()
                        .find(|known| format!("{known:?}") == phase)
                        .unwrap()
                        .clone(),
                    sequence: at as u64 + 1 + gap,
                    predecessor: prior.map_or("0".repeat(64), |prior| digest(&written[prior])),
                    installation: identity.installation.clone(),
                    epoch: identity.epoch.clone(),
                    artifact: identity.artifact.clone(),
                    process: identity.process.clone(),
                    nonce: identity.nonce.clone(),
                };
                let bytes = record.bytes();
                let torn = matches!((kind, fault), (Some("torn"), Some(fault)) if fault.at == at);
                std::fs::write(
                    root.path(&format!("owner-{:020}.bin", record.sequence)),
                    if torn {
                        &bytes[..bytes.len() / 2]
                    } else {
                        &bytes
                    },
                )
                .unwrap();
                written.push(bytes);
            }
        }
        assert!(
            case.fault
                .as_ref()
                .is_none_or(|fault| fault.at < written.len()),
            "{}",
            case.name
        );
        let store = root.store();
        assert_eq!(store.is_ok(), case.loads, "{}", case.name);
        assert_eq!(
            store.is_ok_and(|mut store| found(true, &mut store).is_none()),
            case.retired,
            "{}",
            case.name
        );
    }
}

/// The ends NativeHandbackTests.UncleanEnds.cs judges from the same file: what a later
/// start finds, whose reason is the journal's own before any other.
/// `sealed_launches_tests` reads the launches of each.
#[test]
fn a_later_start_finds_what_an_end_left() {
    let ends = Ends::read();
    for (index, end) in ends.cases.iter().enumerate() {
        let root = OwnerRoot::new(&format!("continuity-end-{index}"));
        ends.write(end, &root);
        let store = root.store();
        assert_eq!(store.is_err(), end.unreadable("owner"), "{}", end.name);
        if let Ok(mut store) = store
            && !end.unreadable("attempts")
        {
            let undrained: Vec<&str> = end
                .launches
                .iter()
                .filter(|(_, drained)| !drained)
                .map(|(process, _)| process.as_str())
                .collect();
            let found = clean_end(&Undrained::of(&undrained), &mut store).err();
            assert_eq!(
                found.map(|reason| format!("{reason:?}")),
                end.next,
                "{}",
                end.name
            );
            // No drain ever decides whether that start may write.
            assert_eq!(
                clean_end(&Undrained::of(&[]), &mut store).is_ok(),
                end.next.is_none(),
                "{}",
                end.name
            );
        }
    }
}

/// The journal decides too, whatever the owner records and the drains say. A
/// Stop never retires over these states (`owner_retirement`), so they are
/// written as files here.
#[test]
fn a_journal_in_doubt_is_an_unclean_end() {
    let owner = nonce(EPOCH, 1);
    let left = |tag: &str, rows: &[u8]| {
        let root = OwnerRoot::new(&format!("continuity-journal-{tag}"));
        history(&root, &[(EPOCH, 1, RUN)]);
        std::fs::write(root.path("thermal-mutation.journal"), rows).unwrap();
        root
    };
    let settled = request(&owner, 1, CONFIRMED);
    // A settled journal, with and without a stage or a roll left beside it.
    let root = left("settled", &settled);
    assert_eq!(found(true, &mut root.store().unwrap()), None);
    std::fs::write(root.path("thermal-mutation.journal.pending"), &settled).unwrap();
    assert_eq!(
        found(true, &mut root.store().unwrap()),
        Some(Unclean::ThermalStage)
    );
    std::fs::remove_file(root.path("thermal-mutation.journal.pending")).unwrap();
    // A stage that cannot be read is a stage.
    std::fs::create_dir(root.path("thermal-mutation.journal.pending")).unwrap();
    assert_eq!(
        found(true, &mut root.store().unwrap()),
        Some(Unclean::ThermalStage)
    );
    std::fs::remove_dir(root.path("thermal-mutation.journal.pending")).unwrap();
    std::fs::write(root.path("thermal-mutation.journal.rollover"), &settled).unwrap();
    assert_eq!(
        found(true, &mut root.store().unwrap()),
        Some(Unclean::ThermalHistory)
    );
    std::fs::remove_file(root.path("thermal-mutation.journal.rollover")).unwrap();
    assert_eq!(found(true, &mut root.store().unwrap()), None);
    // Rows of an owner this history never made Active, and torn rows.
    for (tag, bytes) in [
        ("foreign", request(&nonce(EPOCH, 9), 1, CONFIRMED)),
        ("torn", settled[..settled.len() - 2].to_vec()),
        ("empty", Vec::new()),
    ] {
        std::fs::write(root.path("thermal-mutation.journal"), bytes).unwrap();
        assert_eq!(
            found(true, &mut root.store().unwrap()),
            Some(Unclean::ThermalHistory),
            "{tag}"
        );
    }
    // A request that stopped at any step before it settled.
    for steps in 1..CONFIRMED.len() {
        let mut rows = settled.clone();
        rows.extend(request(&owner, 2, &CONFIRMED[..steps]));
        let root = left(&format!("unsettled-{steps}"), &rows);
        let mut second = root.store().unwrap();
        assert_eq!(
            found(true, &mut second),
            Some(Unclean::ThermalUnsettled),
            "{steps}"
        );
    }
}

/// What the journal holds in doubt is the reason, not the open run beside
/// it, whether or not that run's process drained.
#[test]
fn the_journals_doubt_is_named_before_the_open_run() {
    for (tag, steps, drained, undrained) in [
        (
            "settled",
            CONFIRMED,
            Unclean::UnretiredOwner,
            Unclean::UndrainedLaunch,
        ),
        (
            "unsettled",
            &CONFIRMED[..3],
            Unclean::ThermalUnsettled,
            Unclean::ThermalUnsettled,
        ),
    ] {
        let root = OwnerRoot::new(&format!("continuity-first-{tag}"));
        let mut killed = root.store().unwrap();
        killed.activate_injected(reservation(EPOCH, 1)).unwrap();
        append(&killed, &request(&nonce(EPOCH, 1), 1, steps));
        drop(killed);
        let mut next = root.store().unwrap();
        assert_eq!(left(&[], &mut next), Some(drained), "{tag}");
        assert_eq!(left(&[1], &mut next), Some(undrained), "{tag}");
    }
}

/// Manual fans a process never handed back to Automatic stay with its run.
#[test]
fn an_owned_fan_is_an_unclean_end() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/data/fan-caller-scope-chains.json"
    ))
    .unwrap();
    let journal = vectors["cases"][0]["journal"].as_str().unwrap();
    // The rows through the fan claim (30), which settles and owns the fans.
    let claim = journal
        .split_inclusive('\n')
        .position(|row| row.contains("\"progress\":30"))
        .unwrap();
    let rows: String = journal.split_inclusive('\n').take(claim + 1).collect();
    let owner = "7".repeat(64);
    assert!(rows.contains(&owner));
    let root = OwnerRoot::new("continuity-fan-owned");
    let mut first = root.store().unwrap();
    first
        .activate_injected(Record {
            nonce: owner,
            ..reservation(EPOCH, 1)
        })
        .unwrap();
    first.retire_unhurried().unwrap();
    drop(first);
    std::fs::write(root.path("thermal-mutation.journal"), rows).unwrap();
    assert_eq!(
        found(true, &mut root.store().unwrap()),
        Some(Unclean::FanOwned)
    );
    // The whole chain, which hands the fans back, is a clean end.
    let root = OwnerRoot::new("continuity-fan-returned");
    let mut first = root.store().unwrap();
    first
        .activate_injected(Record {
            nonce: "7".repeat(64),
            ..reservation(EPOCH, 1)
        })
        .unwrap();
    append(&first, journal.as_bytes());
    first.retire_unhurried().unwrap();
    drop(first);
    assert_eq!(found(true, &mut root.store().unwrap()), None);
}

/// The folds of earlier records run after a clean end and after no other, and
/// one that fails neither ends the next nor changes the decision.
#[test]
fn earlier_records_are_folded_after_a_clean_end_only() {
    let root = OwnerRoot::new("folds");
    let mut store = root.store().unwrap();
    let ran = std::cell::RefCell::new(Vec::new());
    let first = |_: &CleanEnd| {
        ran.borrow_mut().push(1);
        Err(io::Error::other("held"))
    };
    let second = |_: &CleanEnd| {
        ran.borrow_mut().push(2);
        Ok(())
    };
    let folds: [Fold<'_>; 2] = [("The first", &first), ("The second", &second)];
    let unclean = Err(Unclean::UnretiredOwner);
    assert!(fold_earlier(&unclean, &store, &folds).is_empty());
    assert!(ran.borrow().is_empty());
    let clean = clean_end(&Undrained::of(&[]), &mut store);
    assert_eq!(
        fold_earlier(&clean, &store, &folds),
        ["The first failed: held"]
    );
    assert_eq!(*ran.borrow(), [1, 2]);
    // Sealing the owner runs is reported with them, whatever the end.
    store.seal_failure = Some(io::Error::other("open elsewhere"));
    for end in [clean, unclean] {
        assert_eq!(
            fold_earlier(&end, &store, &[]),
            ["Sealing closed owner runs failed: open elsewhere"]
        );
    }
}

/// Each reason says its own cause, that the controls are off and what to do.
/// Only a cause that a failed read gives as well asks for a restart. The match
/// names the reason after each, so a new one does not compile without a row.
#[test]
fn every_reason_says_what_is_off_and_what_to_do() {
    const LASTING: &str = " Restarting the laptop will not turn them back on. Report this message to the OpenBlade project.";
    const READ: &str =
        " Restart the laptop. If they stay off, report this message to the OpenBlade project.";
    let mut following = Some(Unclean::UndrainedLaunch);
    while let Some(reason) = following {
        let (why, action, next) = match reason {
            Unclean::UndrainedLaunch => (
                "closed unexpectedly",
                LASTING,
                Some(Unclean::UnretiredOwner),
            ),
            Unclean::UnretiredOwner => (
                "did not shut down completely",
                LASTING,
                Some(Unclean::OwnerSeal),
            ),
            Unclean::OwnerSeal => (
                "could not read its record of earlier sessions",
                READ,
                Some(Unclean::OwnerBudget),
            ),
            Unclean::OwnerBudget => (
                "record of earlier sessions on this laptop is full",
                LASTING,
                Some(Unclean::ThermalStage),
            ),
            Unclean::ThermalStage => (
                "interrupted while it saved a change",
                READ,
                Some(Unclean::ThermalHistory),
            ),
            Unclean::ThermalHistory => (
                "could not read its record of earlier changes",
                READ,
                Some(Unclean::ThermalUnsettled),
            ),
            Unclean::ThermalUnsettled => (
                "never confirmed whether an earlier change took effect",
                LASTING,
                Some(Unclean::FanOwned),
            ),
            Unclean::FanOwned => (
                "without returning the fans to automatic control",
                LASTING,
                None,
            ),
        };
        following = next;
        let text = reason.message();
        let cause = text
            .strip_prefix("Laptop controls are off because ")
            .and_then(|text| text.strip_suffix(action))
            .unwrap_or_else(|| panic!("{reason:?}: {text}"));
        assert!(cause.contains(why), "{reason:?}: {text}");
    }
}

/// An entry of HyperBoost stays OpenBlade's for the next process only when the
/// one right before it held the write lease and retired it: that one would
/// have settled the entry if it had read HyperBoost off. After any other start
/// nothing says what was read, and the entry is not taken over.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
#[test]
fn hyperboost_passes_only_from_a_process_that_held_the_lease() {
    let entered = |pid| {
        let row = String::from_utf8(request(&nonce(EPOCH, pid), 1, CONFIRMED)).unwrap();
        row.replace("\"destination\":1", "\"destination\":100")
    };
    /// The process whose run stays open.
    const OPEN: u64 = 4;
    /// The process whose Stop succeeded and left its drain record.
    const DRAINED: (u64, bool) = (5, true);
    /// The process that ended between the records of its activation.
    const RESERVED: u64 = 6;
    for (name, later, epoch, named, disowned) in [
        (
            "the entering process right before",
            &[][..],
            EPOCH,
            true,
            false,
        ),
        (
            "one that ended with its Stop",
            &[DRAINED],
            EPOCH,
            true,
            true,
        ),
        (
            "one that held the lease between",
            &[(2, true)],
            EPOCH,
            true,
            false,
        ),
        (
            "one without the lease between",
            &[(2, false)],
            EPOCH,
            true,
            true,
        ),
        (
            "the last of two without the lease",
            &[(2, true), (3, false)],
            EPOCH,
            true,
            true,
        ),
        (
            "one that never retired",
            &[(OPEN, true)],
            EPOCH,
            true,
            false,
        ),
        (
            "one that only reserved its run",
            &[(RESERVED, true)],
            EPOCH,
            true,
            true,
        ),
        ("another generation", &[], '5', true, true),
        ("a clock that went back", &[], EPOCH, false, true),
    ] {
        let root = OwnerRoot::new("hyperboost-passes");
        let entry = entered(1);
        let run = |pid, journal: Option<&str>| {
            let mut store = root.store().unwrap();
            if pid == RESERVED {
                let record = store.admit_reservation(reservation(EPOCH, pid)).unwrap();
                store.publish(record, record_end(), Holder::Leave).unwrap();
                return;
            }
            store.activate_injected(reservation(EPOCH, pid)).unwrap();
            if let Some(journal) = journal {
                store.journal_replace(None, journal.as_bytes()).unwrap();
            }
            if pid != OPEN {
                store.retire_unhurried().unwrap();
            }
        };
        run(1, Some(&entry));
        let mut latest = 1;
        for (pid, leased) in later {
            if *leased {
                run(*pid, None);
            }
            latest = *pid;
        }
        let latest = named.then(|| reservation(EPOCH, latest).process);
        let mut store = root.store().unwrap();
        let undrained: Vec<_> = (1..=RESERVED)
            .filter(|pid| *pid != DRAINED.0)
            .map(|pid| reservation(EPOCH, pid).process)
            .collect();
        let undrained: Vec<_> = undrained.iter().map(String::as_str).collect();
        let undrained = Undrained::of(&undrained);
        let clean = clean_end(&undrained, &mut store);
        assert_eq!(clean.is_ok(), !later.contains(&(OPEN, true)), "{name}");
        let epoch = epoch.to_string().repeat(32);
        let found = || hyperboost_disowned(&clean, (latest.as_deref(), &undrained), &epoch, &store);
        assert_eq!(found(), disowned, "{name}");
        // One that somebody has open for a moment is read once they let go.
        let holder = File::open(root.path("thermal-mutation.journal")).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(START_TIME.mul_f32(0.1));
                drop(holder);
            });
            assert_eq!(found(), disowned, "{name}");
        });
        // An unread journal passes nothing on, whoever was there before.
        std::fs::write(root.path("thermal-mutation.journal"), b"not a journal").unwrap();
        assert_eq!(found(), clean.is_ok(), "{name}");
    }
    // Nothing entered, nothing to take over.
    let root = OwnerRoot::new("hyperboost-none");
    let mut store = root.store().unwrap();
    let clean = clean_end(&Undrained::of(&[]), &mut store);
    assert!(!hyperboost_disowned(
        &clean,
        (None, &Undrained::of(&[])),
        &EPOCH.to_string().repeat(32),
        &store
    ));
}

/// Every unclean end has its reason, and with nothing lasting there is none.
/// What went wrong in this process comes before what the last one left, and
/// that before a row this one left open. The saved settings come next, then a
/// record that was not stored, and a laptop without a writer last.
#[test]
fn every_lasting_cause_has_one_reason() {
    let reason = |unclean| {
        Lasting {
            unclean: Some(unclean),
            row_open: true,
            settings_held: true,
            record_unstored: true,
            no_writer: true,
            ..Lasting::default()
        }
        .reason()
    };
    for (unclean, expected) in [
        (Unclean::UndrainedLaunch, ControlsOff::SessionInterrupted),
        (Unclean::UnretiredOwner, ControlsOff::SessionInterrupted),
        (Unclean::OwnerSeal, ControlsOff::SessionRecordUnreadable),
        (Unclean::ThermalStage, ControlsOff::SessionRecordUnreadable),
        (
            Unclean::ThermalHistory,
            ControlsOff::SessionRecordUnreadable,
        ),
        (Unclean::OwnerBudget, ControlsOff::SessionRecordFull),
        (Unclean::ThermalUnsettled, ControlsOff::ChangeUnconfirmed),
        (Unclean::FanOwned, ControlsOff::FansNotReturned),
    ] {
        assert_eq!(reason(unclean), Some(expected), "{unclean:?}");
    }
    assert_eq!(Lasting::default().reason(), None);
    let mut lasting = Lasting {
        no_writer: true,
        ..Lasting::default()
    };
    assert_eq!(lasting.reason(), Some(ControlsOff::ChangesNotSupported));
    lasting.record_unstored = true;
    assert_eq!(lasting.reason(), Some(ControlsOff::ChangeNotRecorded));
    lasting.settings_held = true;
    assert_eq!(lasting.reason(), Some(ControlsOff::SavedSettingsUnreadable));
    lasting.row_open = true;
    assert_eq!(lasting.reason(), Some(ControlsOff::ChangeUnconfirmed));
    lasting.unclean = Some(Unclean::FanOwned);
    lasting.reader_lost = true;
    assert_eq!(lasting.reason(), Some(ControlsOff::LaptopReadUnavailable));
    lasting.installation_lost = true;
    assert_eq!(lasting.reason(), Some(ControlsOff::InstallationUnverified));
}
