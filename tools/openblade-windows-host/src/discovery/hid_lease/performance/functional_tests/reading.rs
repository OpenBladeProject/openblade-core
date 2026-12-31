//! The ordinary read of a source-reviewed laptop (`functional::read`), against
//! the managed port's recorded reads for all 38 models. `QueryStateAsync` of
//! `WindowsModelCommandTraceTests` records them.
use super::{
    kept::Kept,
    managed_replay::{Entry, entries},
    *,
};
use crate::discovery::hid_lease::performance::{functional::read, worker::Job};
use openblade_domain::model::{
    observation::ModelObservation,
    thermal::{Mode, Preset},
};
use std::collections::{BTreeMap, BTreeSet};

const TRACES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/OpenBlade.Protocol.Tests/Fixtures/WindowsModelCommandTraces/state.txt"
));

/// The fixture's cases of the reads that this one leaves out, by prefix.
const LEFT_OUT: [&str; 15] = [
    "full adapter",
    "limited adapter",
    "unclassified adapter",
    "rejected adapter",
    "battery adapter",
    "disagreeing adapter",
    "adapter register",
    "manual register",
    "battery r",
    "full-charge ",
    "local-dimming ",
    "startup",
    "logo ",
    "lighting ",
    "independent ",
];

/// The managed text of what a read confirmed.
fn text(observation: &ModelObservation) -> String {
    let (performance, fans, hyper_boost) = observation.projection();
    let mode = match observation.reading.mode {
        Mode::Preset(preset) => {
            assert_eq!(performance, Some(preset as i32));
            format!("{preset:?}")
        }
        Mode::HyperBoost => {
            assert_eq!(performance, None);
            "HyperBoost+unknown".into()
        }
        Mode::Unreported => {
            assert_eq!(performance, None);
            "unknown".into()
        }
    };
    assert_eq!(hyper_boost, observation.reading.mode == Mode::HyperBoost);
    let fans = ["Automatic", "Fixed"][usize::try_from(fans).unwrap()];
    assert_eq!(
        observation.custom.is_some(),
        observation.reading.mode == Mode::Preset(Preset::Custom)
    );
    let custom = observation
        .offered_levels()
        .map_or(String::new(), |levels| {
            const NAMES: [&str; 4] = ["Low", "Medium", "High", "Boost"];
            let [cpu, gpu] = [levels.cpu, levels.gpu].map(|level| NAMES[usize::from(level)]);
            let maximum = if levels.maximum_fans {
                " maximum-fans"
            } else {
                ""
            };
            format!(" cpu={cpu} gpu={gpu}{maximum}")
        });
    format!("ok {mode}/{fans}{custom}")
}

fn outcome(read: &Result<ModelObservation, Refusal>) -> String {
    match read {
        Ok(observation) => text(observation),
        Err(Refusal::Rejected) => "protocol-failed PayloadValidator".into(),
        Err(Refusal::NoAnswer) => {
            "read-failed ProtocolFailure/ProtocolValidation/Status session-ended".into()
        }
        Err(other) => format!("{other:?}"),
    }
}

/// The scripted laptop that answers as in this trace.
fn scripted(contract: &'static ModelContract, trace: &[&str]) -> Laptop {
    let laptop = Laptop::new(contract, &[Answer::Scripted]);
    let script = trace.iter().map(|line| {
        let (request, reply) = line.strip_prefix("G ").unwrap().split_once(" > ").unwrap();
        (request.to_string(), reply.to_string())
    });
    laptop.script.replace(script.collect());
    laptop
}

fn traced() -> (Vec<Entry>, BTreeMap<&'static str, Vec<&'static str>>) {
    let entries = entries(TRACES, "state");
    let bodies = entries
        .iter()
        .filter(|entry| !entry.lines.is_empty())
        .map(|entry| (entry.trace.unwrap(), entry.lines.clone()))
        .collect();
    (entries, bodies)
}

#[tokio::test(start_paused = true)]
async fn the_ordinary_read_replays_managed_s_on_every_model() {
    let (entries, bodies) = traced();
    let mut replayed = BTreeMap::<&str, BTreeSet<u16>>::new();
    let mut disagreements = Vec::new();
    for entry in entries {
        if LEFT_OUT.iter().any(|prefix| entry.case.starts_with(prefix)) {
            continue;
        }
        let trace = &bodies[entry.trace.unwrap()];
        for product in entry.products {
            assert!(replayed.entry(entry.case).or_default().insert(product));
            let contract = probed().find(|row| row.product_id == product).unwrap();
            let laptop = Rc::new(scripted(contract, trace));
            let on_battery: fn() -> bool = if entry.case.starts_with("battery ") {
                || true
            } else {
                || false
            };
            let read = laptop.read(&Kept::new(), on_battery).await;
            let native = outcome(&read);
            let mut expected = vec!["c0 open".to_string()];
            expected.extend(trace.iter().map(|line| format!("c0 {line}")));
            expected.push("c0 release".into());
            if native != entry.outcome || laptop.log() != expected {
                disagreements.push(format!(
                    "{} {product:04X}\n managed {} {expected:?}\n native {native} {:?}",
                    entry.case,
                    entry.outcome,
                    laptop.log()
                ));
            }
        }
    }
    assert!(
        disagreements.is_empty(),
        "{} replays disagree:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
    // Eighteen starting modes on each power source, sixteen level pairs and
    // four overclocked ones, eight Power Mode Control bytes, three incoherent
    // states, the manual targets and three refused registers.
    assert_eq!(replayed.len(), 2 * 18 + 16 + 4 + 8 + 3 + 1 + 3);
    for (case, products) in &replayed {
        assert_eq!(products.len(), 38, "{case}");
    }
}

/// The replies of a laptop in Custom, for the models with the profile 1.
const CUSTOM: [&str; 4] = [
    "G 0D/82 01010000 > 01010400",
    "G 0D/82 01020000 > 01020400",
    "G 0D/87 010100 > 010101",
    "G 0D/87 010200 > 010201",
];

/// A getter whose reply never comes costs its ID and ends the read there, and
/// the pause covers it as it covers the selectors. An answer the model does
/// not define costs nothing, so the next read may follow at once.
#[tokio::test(start_paused = true)]
async fn an_unanswered_level_pauses_the_next_read_and_a_rejected_one_does_not() {
    let contract = row("RZ09-0529");
    let laptop = Rc::new(scripted(contract, &CUSTOM));
    let kept = Kept::new();
    let external = || false;
    assert!(laptop.read(&kept, external).await.is_ok());
    let held = laptop.transactions.free();

    for (index, sent) in [(2, 3), (3, 4)] {
        let good = laptop.script.borrow()[index].1.clone();
        laptop.script.borrow_mut()[index].1 = "lost".into();
        let before = laptop.sent_ids().len();
        // The selectors used some of the caller's 3 s, so its limit ends first.
        assert_eq!(laptop.read(&kept, external).await, Err(Refusal::TimedOut));
        assert_eq!(laptop.sent_ids().len(), before + sent);
        assert_eq!(laptop.read(&kept, external).await, Err(Refusal::Paused));
        assert_eq!(laptop.sent_ids().len(), before + sent);
        tokio::time::sleep(Duration::from_secs(15)).await;
        laptop.script.borrow_mut()[index].1 = good;
        assert!(laptop.read(&kept, external).await.is_ok());
    }
    assert_eq!(laptop.transactions.free(), held - 2);

    for (index, unknown) in [(2, "010105"), (2, "010201"), (0, "01010500")] {
        let good = laptop.script.borrow()[index].1.clone();
        laptop.script.borrow_mut()[index].1 = unknown.into();
        for _ in 0..3 {
            assert_eq!(laptop.read(&kept, external).await, Err(Refusal::Rejected));
        }
        laptop.script.borrow_mut()[index].1 = good;
        assert!(laptop.read(&kept, external).await.is_ok());
    }
    assert_eq!(laptop.transactions.free(), held - 2);
    assert_closed(&laptop.log());
}

/// Managed checks the profile of a level reply on the models where it checks
/// that of a selector reply.
#[tokio::test(start_paused = true)]
async fn a_level_of_another_profile_is_rejected_where_managed_checks_it() {
    let mut checked = 0;
    for contract in probed().filter(|row| row.thermal.custom.is_some()) {
        let profiles = &contract.wire.query_profiles;
        let (own, asked) = (profiles.selector, profiles.custom_level.unwrap());
        let selectors = [1, 2].map(|channel| {
            format!("G 0D/82 {own:02X}{channel:02X}0000 > {own:02X}{channel:02X}0400")
        });
        let levels = [1, 2]
            .map(|component| format!("G 0D/87 {asked:02X}{component:02X}00 > 07{component:02X}01"));
        let lines = selectors.iter().chain(&levels);
        let mut trace = lines.map(String::as_str).collect::<Vec<_>>();
        trace.push("G 07/8F 00 > 00");
        let laptop = Rc::new(scripted(contract, &trace));
        let read = laptop.read(&Kept::new(), || false).await.map(|_| ());
        let expected = match profiles.selector_echo {
            true => Err(Refusal::Rejected),
            false => Ok(()),
        };
        assert_eq!(read, expected, "{}", contract.model);
        checked += usize::from(profiles.selector_echo);
    }
    assert!(checked > 0);
}

/// Failures count up through every getter of the read, not only the first.
#[tokio::test(start_paused = true)]
async fn a_level_that_never_answers_makes_the_pause_grow() {
    let laptop = Rc::new(scripted(row("RZ09-0529"), &CUSTOM));
    laptop.script.borrow_mut()[2].1 = "lost".into();
    let kept = Kept::new();
    for pause in [15, 30, 60] {
        assert_eq!(laptop.read(&kept, || false).await, Err(Refusal::TimedOut));
        tokio::time::sleep(Duration::from_secs(pause - 1)).await;
        assert_eq!(laptop.read(&kept, || false).await, Err(Refusal::Paused));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The budget the guide states for the 31-ID models: an answered read gives
/// back every ID but one per command, however often it repeats.
#[tokio::test(start_paused = true)]
async fn an_answered_read_repeats_without_using_up_the_ids() {
    for contract in probed() {
        let custom = contract.thermal.custom;
        let profile = |channel: u8, byte: u8, tail: &str| {
            let selector = contract.wire.query_profiles.selector;
            let level = contract.wire.query_profiles.custom_level.unwrap_or(0);
            let profile = if byte == 0x82 { selector } else { level };
            format!("{profile:02X}{channel:02X}{tail}")
        };
        let mode = if custom.is_some() { "0400" } else { "0000" };
        let trace = [
            (1, 0x82, "0000", mode),
            (2, 0x82, "0000", mode),
            (1, 0x87, "00", "01"),
            (2, 0x87, "00", "01"),
        ]
        .map(|(channel, command, asked, answer)| {
            format!(
                "G 0D/{command:02X} {} > {}",
                profile(channel, command, asked),
                profile(channel, command, answer)
            )
        });
        let mut trace = trace.iter().map(String::as_str).collect::<Vec<_>>();
        trace.push("G 07/8F 00 > 00");
        let laptop = Rc::new(scripted(contract, &trace));
        let kept = Kept::new();
        let maximum_fans = custom.is_some_and(|custom| custom.maximum_fans);
        let (sent, held) = match (custom.is_some(), maximum_fans) {
            (true, true) => (5, 3),
            (true, false) => (4, 2),
            (false, _) => (2, 1),
        };
        for round in 1..=20 {
            assert!(laptop.read(&kept, || false).await.is_ok(), "{round}");
            assert_eq!(laptop.sent_ids().len(), sent * round);
            assert_eq!(laptop.transactions.free(), 254 - held, "{}", contract.model);
        }
        let last = contract.wire.last_transaction;
        assert!(laptop.sent_ids().iter().all(|id| (1..=last).contains(id)));
    }
}

/// How long every scan of this host takes, in milliseconds.
fn slow(laptop: &Laptop, scan: u64) {
    laptop.stall.set((0, Duration::from_millis(scan)));
}

/// The Custom replies of a row with maximum fans, the largest read of all.
pub(super) fn maximum_fans(model: &str) -> Laptop {
    let mut trace = CUSTOM.to_vec();
    trace.push("G 07/8F 00 > 00");
    scripted(row(model), &trace)
}

/// A read of the kept collection makes three scans, and four in Custom, so it
/// completes on every model at the scan time that a discovery is given.
#[tokio::test(start_paused = true)]
async fn an_ordinary_read_completes_on_a_host_with_slow_scans() {
    for contract in probed() {
        for custom in [false, true] {
            let custom = custom && contract.thermal.custom.is_some();
            let own = contract.wire.query_profiles.selector;
            let level = contract.wire.query_profiles.custom_level.unwrap_or(0);
            let mode = if custom { 4 } else { 0 };
            let trace = [
                format!("G 0D/82 {own:02X}010000 > {own:02X}01{mode:02X}00"),
                format!("G 0D/82 {own:02X}020000 > {own:02X}02{mode:02X}00"),
                format!("G 0D/87 {level:02X}0100 > {level:02X}0101"),
                format!("G 0D/87 {level:02X}0200 > {level:02X}0201"),
                "G 07/8F 00 > 00".into(),
            ];
            let trace = trace.iter().map(String::as_str).collect::<Vec<_>>();
            let laptop = Rc::new(scripted(contract, &trace));
            let kept = Kept::new();
            assert!(laptop.read(&kept, || false).await.is_ok());
            slow(&laptop, 375);
            let scans = laptop.scans.get();
            let read = laptop.read(&kept, || false).await;
            assert_eq!(read.map(|read| read.custom.is_some()), Ok(custom));
            let made = laptop.scans.get() - scans;
            assert_eq!(made, 3 + usize::from(custom), "{}", contract.model);
        }
    }
}

/// A getter goes out only while its settle, its exchange and the scan after it
/// fit in the caller's time. Whatever a scan takes, a read that runs out of
/// time has left no getter unanswered.
#[tokio::test(start_paused = true)]
async fn no_getter_is_sent_that_the_callers_time_does_not_cover() {
    let laptop = Rc::new(maximum_fans("RZ09-0510"));
    let kept = Kept::new();
    assert!(laptop.read(&kept, || false).await.is_ok());
    let free = laptop.transactions.free();
    let mut sent = BTreeMap::<usize, u64>::new();
    for scan in 375..1500 {
        slow(&laptop, scan);
        let before = laptop.sent_ids().len();
        let read = laptop.read(&kept, || false).await.map(|_| ());
        let getters = laptop.sent_ids().len() - before;
        let expected = match getters {
            5 => Ok(()),
            _ => Err(Refusal::TimedOut),
        };
        assert_eq!(read, expected, "{scan} {getters}");
        assert_eq!(laptop.transactions.free(), free, "{scan}");
        sent.entry(getters).or_insert(scan);
        // The next read of a host that is fast again is whole.
        slow(&laptop, 0);
        tokio::time::sleep(Duration::from_secs(15)).await;
        assert!(laptop.read(&kept, || false).await.is_ok(), "{scan}");
    }
    // The first scan time at which so many getters go out. Up to 687 ms the 3 s
    // hold four scans, four settles and the 130 ms that the last getter needs.
    // The installed job's fifth scan, for the refused RZ09-0581 open, is not in
    // these: with it the limit is 550 ms.
    assert_eq!(
        sent,
        BTreeMap::from([(5, 375), (4, 688), (3, 696), (2, 703), (1, 947), (0, 957)])
    );
}

/// The estimate is the last scan. A slower one after an answered getter ends
/// the read, and still costs no ID.
#[tokio::test(start_paused = true)]
async fn a_scan_that_outlasts_the_caller_costs_no_id() {
    let laptop = Rc::new(maximum_fans("RZ09-0510"));
    let kept = Kept::new();
    assert!(laptop.read(&kept, || false).await.is_ok());
    let free = laptop.transactions.free();
    for (scan, getters) in [(1, 0), (2, 0), (3, 2), (4, 5)] {
        laptop
            .stall
            .set((laptop.scans.get() + scan, MAX_OBSERVATION));
        let before = laptop.sent_ids().len();
        let read = laptop.read(&kept, || false).await;
        assert_eq!(read, Err(Refusal::TimedOut), "{scan}");
        assert_eq!(laptop.sent_ids().len() - before, getters, "{scan}");
        assert_eq!(laptop.transactions.free(), free, "{scan}");
        tokio::time::sleep(Duration::from_secs(300)).await;
    }
}

/// Between its scans a read checks its admission and its handle at every
/// getter, and the last scan still refuses other candidates.
#[tokio::test(start_paused = true)]
async fn a_change_between_two_scans_publishes_nothing() {
    type Change = fn(&Laptop);
    let last = "c0 G 07/8F 00 > 00";
    let first = "c0 G 0D/87 010100 > 010101";
    let changes: [(&str, Change, usize); 4] = [
        // The handle is another collection's: nothing more is sent.
        (first, |laptop| laptop.collections[0].version.set(7), 3),
        (first, |laptop| laptop.admitted.set(false), 3),
        // Another collection came: the rest is read, and refused at the end.
        (first, |laptop| laptop.listed.borrow_mut().push(1), 5),
        (last, |laptop| laptop.listed.borrow_mut().push(1), 5),
    ];
    for (at, change, getters) in changes {
        let mut laptop = maximum_fans("RZ09-0510");
        let spare = Laptop::new(row("RZ09-0510"), &[COHERENT, COHERENT]);
        laptop
            .collections
            .extend(spare.collections.into_iter().skip(1));
        let laptop = Rc::new(laptop);
        let kept = Kept::new();
        assert!(laptop.read(&kept, || false).await.is_ok());
        let before = laptop.sent_ids().len();
        laptop.end_at(at, change);
        let read = laptop.read(&kept, || false).await;
        assert_eq!(read, Err(Refusal::Changed), "{at} {getters}");
        assert_eq!(laptop.sent_ids().len() - before, getters, "{at}");
        assert_closed(&laptop.log());
    }
}

/// The same holds for a discovery, whose getters each need two scans.
#[tokio::test(start_paused = true)]
async fn a_discovery_sends_no_getter_that_its_limit_does_not_cover() {
    let contract = row("RZ09-0510");
    let mut sent = BTreeMap::<usize, u64>::new();
    for scan in (0..3000).step_by(5) {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        slow(&laptop, scan);
        let outcome = laptop.found(&Kept::new()).await;
        assert!(matches!(outcome, Ok(()) | Err(Refusal::TimedOut)));
        // At most the ID that waits for a newer answer to its command.
        assert!(laptop.transactions.free() >= 254 - 1, "{scan}");
        sent.entry(laptop.sent_ids().len()).or_insert(scan);
    }
    // One candidate's limit is 6535 ms. The first getter goes out while it holds
    // three scans and 130 ms, the second while it holds five and 160 ms.
    assert_eq!(sent, BTreeMap::from([(2, 0), (1, 1280), (0, 2140)]));
}

/// The reading is the caller's: once that has left, a discovery still keeps
/// its collection, but sends no getter for a reading nobody takes.
#[tokio::test(start_paused = true)]
async fn a_discovery_that_outlasts_its_caller_reads_nothing_more() {
    let laptop = Laptop::new(row("RZ09-0529"), &[Answer::Silence, Answer::Scripted]);
    laptop
        .script
        .replace(scripted(row("RZ09-0529"), &CUSTOM).script.take());
    laptop.stall.set((0, Duration::from_millis(375)));
    let laptop = Rc::new(laptop);
    let kept = Kept::new();
    let read = laptop.read(&kept, || false).await;
    assert_eq!(read, Err(Refusal::TimedOut));
    assert_eq!(laptop.sent_ids().len(), 3);
    assert_closed(&laptop.log());
    // The next read asks that collection alone, without a pause.
    laptop.stall.set((usize::MAX, Duration::ZERO));
    assert!(laptop.read(&kept, || false).await.is_ok());
    assert_eq!(laptop.sent_ids().len(), 7);
}

/// A reading is good only under the admission it started with. Losing it is
/// not the laptop's failure, so the next read may follow at once.
#[tokio::test(start_paused = true)]
async fn an_admission_lost_during_the_read_publishes_nothing() {
    for at in [
        "c0 G 0D/82 01020000 > 01020400",
        "c0 G 0D/87 010100 > 010101",
        "c0 G 0D/87 010200 > 010201",
        "c0 release",
    ] {
        let laptop = scripted(row("RZ09-0529"), &CUSTOM).when(at, |laptop| {
            laptop.admitted.set(false);
        });
        let laptop = Rc::new(laptop);
        let kept = Kept::new();
        let read = laptop.read(&kept, || false).await;
        assert!(read.is_err(), "{at}: {read:?}");
        assert_closed(&laptop.log());
        // Nothing follows the loss but the close.
        assert!(laptop.log().iter().rev().take(2).any(|line| line == at));
        laptop.hook.replace(None);
        laptop.admitted.set(true);
        assert!(laptop.read(&kept, || false).await.is_ok(), "{at}");
    }
}

/// A stop while a level is out is not the laptop's failure. A caller that
/// leaves at its own deadline cancels its job as well, and a level that kept it
/// waiting until then does start the pause.
#[tokio::test(start_paused = true)]
async fn only_a_level_that_outlasts_the_caller_starts_the_pause() {
    for (after, next) in [
        (Duration::from_secs(1), Ok(())),
        (MAX_OBSERVATION, Err(Refusal::Paused)),
    ] {
        let laptop = Rc::new(scripted(row("RZ09-0529"), &CUSTOM));
        let kept = Kept::new();
        assert!(laptop.read(&kept, || false).await.is_ok());
        laptop.script.borrow_mut()[2].1 = "lost".into();
        let job = Job::for_tests(Instant::now() + MAX_OBSERVATION);
        let authorize = &mut || Some(ADMITTED);
        let (outcome, ()) = tokio::join!(
            read(&laptop, &kept, || false, authorize, ADMITTED, &job),
            async {
                tokio::time::sleep(after).await;
                job.cancel_for_tests();
            }
        );
        assert_eq!(outcome.unwrap(), Err(Refusal::Canceled));
        laptop.script.borrow_mut()[2].1 = "010101".into();
        assert_eq!(laptop.read(&kept, || false).await.map(|_| ()), next);
    }
}

/// The guide's last ID of a 31-ID model: the largest read has three answered
/// IDs held and two in hand, so it still runs with 26 IDs quarantined. With
/// one more it is refused before its first getter.
#[tokio::test(start_paused = true)]
async fn the_largest_read_runs_until_its_last_five_ids() {
    let mut trace = CUSTOM.to_vec();
    trace.push("G 07/8F 00 > 00");
    let laptop = Rc::new(scripted(row("RZ09-0508"), &trace));
    let kept = Kept::new();
    assert!(laptop.read(&kept, || false).await.is_ok());
    for _ in 0..13 {
        let pair = laptop.transactions.reserve_session_pair(0x1F).unwrap();
        assert!(pair.iter().all(|id| laptop.transactions.sent(*id)));
    }
    for _ in 0..40 {
        assert!(laptop.read(&kept, || false).await.is_ok());
    }
    let [lost, unsent] = laptop.transactions.reserve_session_pair(0x1F).unwrap();
    assert!(laptop.transactions.sent(lost) && laptop.transactions.unsent(&[unsent]));
    laptop.transactions.release(unsent);
    let sent = laptop.sent_ids().len();
    assert_eq!(laptop.read(&kept, || false).await, Err(Refusal::Exhausted));
    assert_eq!(laptop.sent_ids().len(), sent);
}
