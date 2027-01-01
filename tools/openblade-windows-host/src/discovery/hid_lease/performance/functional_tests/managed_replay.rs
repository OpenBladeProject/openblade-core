//! Replays the managed discovery traces through native functional discovery
//! for every functionally probed model. `DiscoverAsync` of
//! `WindowsModelCommandTraceTests` records them.
//!
//! Compared are the outcome and the open, `0D/82` and close lines up to a
//! second open. Native sends none of the metadata getters and opens no second
//! session, and transaction IDs differ by design.
use super::{kept::Kept, *};
use std::collections::{BTreeMap, BTreeSet};

const TRACES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/OpenBlade.Protocol.Tests/Fixtures/WindowsModelCommandTraces/discovery.txt"
));

enum Case {
    /// The scripted laptop in the starting state the case name describes.
    Replay(fn(&'static ModelContract) -> Laptop),
    /// Why native discovery has nothing to compare.
    Skip(&'static str),
}
use Case::{Replay, Skip};

/// Every case of the fixture, by name.
const CASES: &[(&str, Case)] = &[
    ("one collection", Replay(coherent)),
    ("no collection", Replay(|row| Laptop::new(row, &[]))),
    (
        "two collections, second answers",
        Replay(|row| Laptop::new(row, &[SILENT, COHERENT])),
    ),
    (
        "two collections, first answers",
        Replay(|row| Laptop::new(row, &[COHERENT, SILENT])),
    ),
    (
        "two collections, both answer",
        Replay(|row| Laptop::new(row, &[COHERENT, COHERENT])),
    ),
    (
        "three collections, none answers",
        Replay(|row| Laptop::new(row, &[SILENT, SILENT, SILENT])),
    ),
    (
        "collection with a lost reply",
        Replay(|row| Laptop::new(row, &[Answer::Silence])),
    ),
    (
        "collection with a refused request",
        Replay(|row| Laptop::new(row, &[Answer::Refused])),
    ),
    (
        "collection answering the wrong selector",
        Replay(|row| Laptop::new(row, &[Answer::Channel(0)])),
    ),
    (
        "collection answering the wrong profile",
        Replay(|row| {
            let other = row.wire.query_profiles.selector ^ 1;
            Laptop::new(row, &[Answer::Profile(other)])
        }),
    ),
    (
        "collection with an unknown mode",
        Replay(|row| Laptop::new(row, &[Answer::Selectors(0x5A, 0x7F)])),
    ),
    (
        "foreign vendor, product and report length",
        Replay(|row| {
            Laptop::new(row, &[COHERENT; 4])
                .with(0, |c| c.device.0 = 0x1533)
                .with(1, |c| c.device.1 = 0x0F43)
                .with(2, |c| c.feature_bytes = 65)
        }),
    ),
    // The zero-access retry is inside `ProbeSource::open`, below this fake.
    ("operational open denied", Replay(coherent)),
    (
        "every open denied",
        Replay(|row| coherent(row).with(0, |c| c.open_denied = true)),
    ),
    (
        "descriptor changed before probing",
        Replay(|row| coherent(row).with(0, |c| c.stable_reads = 1)),
    ),
    (
        "host identity unverified",
        Replay(|row| {
            let laptop = coherent(row);
            laptop.host_unavailable.set(true);
            laptop
        }),
    ),
    (
        "command gate held elsewhere",
        Skip("the caller takes the process guard before `discover`"),
    ),
    (
        "canceled before open",
        Replay(|row| {
            let laptop = coherent(row);
            laptop.cancelled.store(true, Ordering::Relaxed);
            laptop
        }),
    ),
    (
        "canceled during the first probe",
        Replay(|row| {
            let first = match row.wire.query_profiles.selector {
                0 => "c0 G 0D/82 00010000 > lost",
                _ => "c0 G 0D/82 01010000 > lost",
            };
            Laptop::new(row, &[Answer::Silence]).when(first, |laptop| {
                laptop.cancelled.store(true, Ordering::Relaxed);
            })
        }),
    ),
    // The metadata faults and the second open follow the compared lines.
    ("optional metadata not supported", Replay(coherent)),
    ("optional metadata reply lost", Replay(coherent)),
    ("optional metadata value unknown", Replay(coherent)),
    ("opened twice", Replay(coherent)),
    (
        "transaction cycle",
        Skip("it records a session's IDs, which native draws from the process pool"),
    ),
];

/// The managed `Silent` collection rejects the selector getter.
const SILENT: Answer = Answer::Status(REJECTED);

fn coherent(row: &'static ModelContract) -> Laptop {
    Laptop::new(row, &[COHERENT])
}

/// One `for` entry: the products that share an outcome and a trace.
pub(super) struct Entry {
    pub(super) case: &'static str,
    pub(super) products: Vec<u16>,
    pub(super) outcome: &'static str,
    /// Names the trace, which only its first entry prints.
    pub(super) trace: Option<&'static str>,
    pub(super) lines: Vec<&'static str>,
}

/// The entries of one of the managed trace files.
pub(super) fn entries(traces: &'static str, area: &str) -> Vec<Entry> {
    let mut text = traces.lines();
    assert_eq!(text.next(), Some("openblade-model-command-traces 1"));
    assert_eq!(
        text.next().and_then(|line| line.strip_prefix("area ")),
        Some(area)
    );
    let mut case = "";
    let mut entries = Vec::<Entry>::new();
    for line in text.filter(|line| !line.is_empty()) {
        if let Some(name) = line.strip_prefix("case ") {
            case = name;
        } else if let Some(step) = line.strip_prefix("  ") {
            entries.last_mut().expect("an entry").lines.push(step);
        } else {
            let (products, result) = line
                .strip_prefix("for ")
                .and_then(|entry| entry.split_once(" = "))
                .unwrap_or_else(|| panic!("unknown line: {line}"));
            let (result, trace) = match result.split_once(" #") {
                Some((result, trace)) => (result, Some(trace)),
                None => (result, None),
            };
            entries.push(Entry {
                case,
                products: products
                    .split(' ')
                    .map(|id| u16::from_str_radix(id, 16).unwrap())
                    .collect(),
                outcome: result.split_once(" @").map_or(result, |(text, _)| text),
                trace,
                lines: Vec::new(),
            });
        }
    }
    entries
}

/// The compared lines of a managed trace, as the native log writes them.
fn compared(trace: &[&str]) -> Vec<String> {
    let mut opened = BTreeSet::new();
    let mut lines = Vec::new();
    for step in trace.iter().take_while(|step| !step.starts_with("do ")) {
        let (collection, event) = step.split_once(' ').expect("a collection");
        match event {
            // `open metadata` follows, which is the native open's own retry.
            "open operational denied" => {}
            "open operational" | "open metadata" => {
                if !opened.insert(collection) {
                    break;
                }
                lines.push(format!("{collection} open"));
            }
            "open metadata denied" => lines.push(format!("{collection} open denied")),
            "close" | "release" => lines.push(format!("{collection} release")),
            _ => {
                let (kind, request) = event.split_once(' ').expect("a request");
                assert!(kind == "G" || kind.starts_with("G@"), "unknown: {step}");
                if request.starts_with("0D/82 ") {
                    // `.` is a reply that managed code never read.
                    let request = request.replace("> .", "> lost");
                    lines.push(format!("{collection} G {request}"));
                }
            }
        }
    }
    lines
}

/// The managed outcome that stands for what native discovery decided. The
/// caller's deadline and an empty ID pool have none here.
fn managed_outcome(result: Result<(), Refusal>) -> &'static str {
    match result {
        Ok(()) => "ok",
        Err(Refusal::Canceled) => "failed Canceled",
        Err(
            Refusal::Host
            | Refusal::Unreadable
            | Refusal::NoAnswer
            | Refusal::SeveralAnswers
            | Refusal::Changed
            | Refusal::Rejected,
        ) => "failed IdentityBlocked",
        Err(Refusal::Exhausted) => "exhausted",
        Err(Refusal::TimedOut) => "timed out",
        Err(Refusal::Replaced | Refusal::Paused) => "kept",
    }
}

#[tokio::test(start_paused = true)]
async fn native_discovery_replays_the_managed_traces_of_every_probed_model() {
    let entries = entries(TRACES, "discovery");
    let named = entries.iter().map(|entry| entry.case);
    assert_eq!(
        named.collect::<BTreeSet<_>>(),
        CASES.iter().map(|(name, _)| *name).collect(),
        "the fixture's cases are not the listed ones"
    );
    let bodies = entries
        .iter()
        .filter(|entry| !entry.lines.is_empty())
        .filter_map(|entry| Some((entry.trace?, &entry.lines)))
        .collect::<BTreeMap<_, _>>();
    let every_model = probed().map(|row| row.product_id).collect::<BTreeSet<_>>();
    assert_eq!(every_model.len(), 38);

    let mut disagreements = Vec::new();
    for (name, case) in CASES {
        let laptop = match case {
            Replay(laptop) => laptop,
            Skip(reason) => {
                assert!(!reason.is_empty(), "{name}");
                continue;
            }
        };
        let mut replayed = BTreeSet::new();
        for entry in entries.iter().filter(|entry| entry.case == *name) {
            let managed = entry.trace.map_or_else(Vec::new, |id| compared(bodies[id]));
            for product in &entry.products {
                assert!(replayed.insert(*product), "{name} {product:04X} twice");
                let contract = probed().find(|row| row.product_id == *product).unwrap();
                let laptop = Rc::new(laptop(contract));
                // The installed job, with nothing kept yet.
                let outcome = managed_outcome(laptop.found(&Kept::new()).await);
                let native = laptop.log();
                if (outcome, &native) != (entry.outcome, &managed) {
                    disagreements.push(format!(
                        "{name} {product:04X}\n managed {} {managed:?}\n native {outcome} {native:?}",
                        entry.outcome
                    ));
                }
            }
        }
        assert_eq!(replayed, every_model, "{name}");
    }
    assert!(
        disagreements.is_empty(),
        "{} replays disagree:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}
