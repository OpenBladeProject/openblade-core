//! What a journal row costs over real files as sealed segments accumulate.
//! It measures and asserts nothing, so it is ignored: run it alone from a
//! release build with `--ignored --nocapture` (docs/windows-rust-thermal-history.md).
//! Only the security verdict is injected: each file's descriptor is still
//! read and judged, as production's is.
#![allow(unsafe_code)]
use super::super::fixture::{OwnerRoot, reservation};
use super::*;
use crate::{
    installed::readiness::{
        mailbox_read::CleanupScope,
        thermal_storage::{Files, Storage},
    },
    native_package::Undrained,
};
use openblade_domain::thermal_mutation::{Preset, Progress};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentThread, GetThreadTimes},
};

const OWNER: char = '7';

/// The Service's storage files over the real owner store. The user's own
/// files are absent.
/// The journal of a store. The next change that makes room fails while the flag
/// is set, as where another program holds the file.
pub(super) struct Journal(pub(super) Arc<Mutex<Store>>, pub(super) Arc<AtomicBool>);
impl Files for Journal {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let store = self.0.lock().unwrap();
        match name {
            ACTIVE => store.journal_read(false),
            "thermal-mutation.journal.pending" => store.journal_read(true),
            _ => Ok(None),
        }
    }
    fn reserve(&self, expected: Option<&[u8]>, needed: usize) -> io::Result<Option<Vec<u8>>> {
        self.0.lock().unwrap().journal_reserve(expected, needed)
    }
    fn reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        let store = self.0.lock().unwrap();
        store.journal_reserve_again(expected, needed, until)
    }
    fn room(
        &self,
        expected: Option<&[u8]>,
        want: Room,
        again: Option<Instant>,
    ) -> io::Result<Option<Vec<u8>>> {
        if self.1.swap(false, Ordering::Relaxed) {
            return Err(io::Error::from_raw_os_error(32));
        }
        self.0.lock().unwrap().journal_room(expected, want, again)
    }
    fn replace(&self, _: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().journal_replace(expected, bytes)
    }
}

fn thread_cpu() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the pseudo handle and four live, writable outputs.
    assert_ne!(
        unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) },
        0
    );
    let ticks = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(&times[2]) + ticks(&times[3])) * 100)
}

/// The mean CPU and median wall time of `run`, repeated until its CPU time
/// is well above the clock's 15.6 ms step.
pub(super) fn cost(mut run: impl FnMut()) -> String {
    let (mut wall, before) = (Vec::new(), thread_cpu());
    while wall.len() < 3 || wall.len() < 25 && thread_cpu() - before < Duration::from_secs(1) {
        let started = Instant::now();
        run();
        wall.push(started.elapsed());
    }
    let cpu = (thread_cpu() - before) / wall.len() as u32;
    wall.sort();
    format!(
        "{:.1}/{:.1}",
        cpu.as_secs_f64() * 1000.0,
        wall[wall.len() / 2].as_secs_f64() * 1000.0
    )
}

/// One confirmed preset of six rows, request `number`.
pub(super) fn preset(number: u64) -> Vec<u8> {
    let intent = history::digest(b"null");
    let owner = OWNER.to_string().repeat(64);
    (0..=5)
        .flat_map(|progress| {
            format!("{{\"request\":\"aaaaaaaa-bbbb-cccc-dddd-{number:012}\",\"owner\":\"{owner}\",\"user_sid\":\"S-1-5-21-111-222-333-1002\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":1,\"intent\":\"{intent}\",\"progress\":{progress}}}\n").into_bytes()
        })
        .collect()
}

#[test]
#[ignore = "a measurement: run it alone from a release build"]
fn the_cost_of_a_row_by_sealed_segments() {
    let root = OwnerRoot::new("history-cost");
    let open = || {
        root.store_verified(Arc::new(|file| {
            let _ = std::hint::black_box(paths::verify_security(file, Policy::Record));
            Ok(())
        }))
        .unwrap()
    };
    let mut number = 0u64;
    let mut next = || {
        number += 1;
        number
    };
    let mut full = Vec::new();
    loop {
        let rows = preset(next());
        if full.len() + rows.len() > SEGMENT {
            break;
        }
        full.extend(rows);
    }
    // An installation that started 65 times before, whose first 64 owner runs
    // this start folds.
    for run in 1..=65 {
        let mut store = open();
        let earlier = Record {
            process: format!("{run}:2"),
            nonce: format!("{run:064x}"),
            ..reservation('1')
        };
        store.activate_injected(earlier).unwrap();
        store.retire_unhurried().unwrap();
    }
    let mut store = open();
    continuity::clean_end(&Undrained::of(&[]), &mut store).unwrap();
    assert_eq!(store.files.sealed, 1);
    store.activate_injected(reservation(OWNER)).unwrap();
    println!(
        "sealed | start | read again | one row | preset request | fixed fan | Stop handback \
         (CPU/wall ms)"
    );
    let mut sealed = 0;
    for target in [0, 1, 2, 4, 16] {
        while sealed < target {
            // The numbers differ, so no request repeats at a boundary.
            let last = format!("dddd-{:012}", next());
            let mut segment = full.clone();
            let first = segment.len() - preset(0).len();
            let text = String::from_utf8(segment.split_off(first)).unwrap();
            let old = &text[text.find("dddd-").unwrap()..][..17];
            segment.extend(text.replace(old, &last).into_bytes());
            let tail = store.journal_read(false).unwrap();
            if tail.as_ref().is_some_and(|tail| !tail.is_empty()) {
                store.journal_reserve(tail.as_deref(), SEGMENT).unwrap();
                sealed += 1;
                continue;
            }
            store.journal_replace(tail.as_deref(), &segment).unwrap();
            store.journal_reserve(Some(&segment), SEGMENT).unwrap();
            sealed += 1;
        }
        drop(store);
        let start = cost(|| {
            open().journal_read_release(false).unwrap();
        });
        store = open();
        store.journal_read_release(false).unwrap();
        let again = cost(|| {
            store.journal_read_release(false).unwrap();
        });
        let row = cost(|| {
            let tail = store.journal_read_release(false).unwrap();
            let mut bytes = tail.clone().unwrap_or_default();
            // One settled request in one append.
            bytes.extend(preset(next()));
            let started = std::hint::black_box(bytes);
            store.journal_replace(tail.as_deref(), &started).unwrap();
        });
        let shared = Arc::new(Mutex::new(store));
        let storage = Storage::open(
            Box::new(Journal(shared.clone(), Arc::default())),
            "S-1-5-21-111-222-333-1002",
        )
        .unwrap();
        let intent = history::digest(b"null");
        let request = cost(|| {
            let id = format!("bbbbbbbb-cccc-dddd-eeee-{:012}", next());
            for progress in [
                Progress::Prepared,
                Progress::FirstIntent,
                Progress::FirstAcknowledged,
                Progress::SecondIntent,
                Progress::SecondAcknowledged,
                Progress::Confirmed,
            ] {
                storage
                    .record(
                        &id,
                        &OWNER.to_string().repeat(64),
                        Preset::Balanced.into(),
                        &intent,
                        &None,
                        42,
                        7,
                        progress,
                        tokio::time::Instant::now(),
                    )
                    .unwrap();
            }
        });
        let vector: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/data/fan-history-v3.json"))
                .unwrap();
        let rows: Vec<Entry> = vector["released"]
            .as_str()
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let (mut fan, mut stop) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            let id = format!("cccccccc-dddd-eeee-ffff-{:012}", next());
            for (costs, cleanup) in [(&mut fan, false), (&mut stop, true)] {
                let (cpu, started) = (thread_cpu(), Instant::now());
                for row in rows.iter().filter(|row| (row.progress > 30) == cleanup) {
                    let mut row = row.clone();
                    row.request = id.clone();
                    storage
                        .record_fan(
                            row,
                            cleanup.then_some(CleanupScope::OwnedStop),
                            tokio::time::Instant::now(),
                        )
                        .unwrap();
                }
                costs.push((started.elapsed(), thread_cpu() - cpu));
            }
        }
        let median = |costs: &mut Vec<(Duration, Duration)>| {
            costs.sort();
            format!(
                "{:.0}/{:.1}",
                costs.iter().map(|c| c.1.as_secs_f64()).sum::<f64>() * 1000.0 / 3.0,
                costs[1].0.as_secs_f64() * 1000.0
            )
        };
        println!(
            "{target} | {start} | {again} | {row} | {request} | {} | {}",
            median(&mut fan),
            median(&mut stop)
        );
        drop(storage);
        store = Arc::into_inner(shared).unwrap().into_inner().unwrap();
    }
    // The active tail a row reads and rewrites is at most one segment.
    let tail = store.journal_read(false).unwrap().unwrap();
    store.journal_reserve(Some(&tail), SEGMENT).unwrap();
    let mut bytes = full[..full.len() - 100 * preset(0).len()].to_vec();
    store.journal_replace(Some(&[]), &bytes).unwrap();
    println!(
        "one row over a full tail: {}",
        cost(|| {
            let tail = bytes.clone();
            bytes.extend(preset(next()));
            store.journal_replace(Some(&tail), &bytes).unwrap();
        })
    );
}
