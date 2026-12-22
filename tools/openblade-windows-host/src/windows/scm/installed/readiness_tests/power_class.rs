//! The periodic adapter classification composed into the origin tick
//! (`Runtime::observe_power_class`, `mailbox_read::power_observation`):
//! managed's recorded sequences, a change applied once whoever read it, and
//! every state that must read or write nothing. No hardware or
//! operating-system supplier is reached.
use super::*;
use crate::installed::readiness::mailbox_read::{
    fan_stop_supply::Power,
    power_observation::{INTERVAL, Observer},
};

const VECTORS: &str = include_str!("../../../../../tests/data/status-observation-vectors.json");
/// Raw 07/8C levels: the full adapter and a USB-C one.
const FULL: u8 = 15;
const USB_C: u8 = 10;
/// A correlated rejection, which managed decodes as an unknown adapter.
const REJECTED: u8 = 3;

/// Windows power as the rig's custody reads it (`NativePower` in production).
struct CustodyPower(Arc<Custody>);
impl Power for CustodyPower {
    fn on_battery(&self) -> Option<bool> {
        Fresh::on_battery(self.0.as_ref())
    }
    fn generation(&self) -> Option<u64> {
        Fresh::power_generation(self.0.as_ref())
    }
}

/// A rig on the full adapter with Balanced saved for it and Silent for a
/// USB-C one, its user activated and its first round ended.
async fn observed() -> Rig {
    let rig = unobserved().await;
    compose(&rig);
    round(&rig).await;
    assert_eq!(status(&rig)["activePowerSource"], 0);
    rig
}
/// `observed` before Windows power is composed, so no round has run.
async fn unobserved() -> Rig {
    let files = MemoryFiles::default();
    files.profiles_with(1, Some(0));
    let rig = rig_at(files, 0);
    wired(&rig).await;
    assert_eq!(rig.get().await["success"], true);
    tick(&rig).await;
    rig
}
fn compose(rig: &Rig) {
    let power = Arc::new(CustodyPower(rig.custody.clone()));
    assert!(observer(rig).power_for_tests(power));
}
fn observer(rig: &Rig) -> Rc<Observer> {
    rig.reader.power_observer()
}
/// The adapter's reply from now on, `None` for one that classifies nothing.
fn adapter(rig: &Rig, actual: Option<u8>) {
    let mut port = rig.port.state.lock().unwrap();
    port.power_status = if actual.is_some() { 0 } else { REJECTED };
    // The rig reports Windows AC by a level other than 0.
    port.actual = actual.unwrap_or(FULL);
}
/// One origin tick on a held clock (`Rig::held`), so a loaded host spends none of
/// its jobs' budgets.
async fn tick(rig: &Rig) {
    rig.held(HeldClock::CatchUp, Box::pin(super::tick(rig)))
        .await;
}
/// The ticks of one whole round, `INTERVAL` after the last one ended, and
/// some that must find nothing owed.
async fn round(rig: &Rig) {
    observer(rig).age_for_tests(INTERVAL, false);
    for _ in 0..8 {
        tick(rig).await;
    }
}
/// The status an ObserveState answers with, which alone carries a fresh read
/// (every publication projects a retained one, whose writes are blocked).
async fn replied(rig: &Rig) -> Value {
    let reply = fresh_observe(rig).await;
    assert_eq!(reply["success"], true, "{reply}");
    reply["status"].clone()
}
/// The published status, for the active client and for another session.
fn statuses(rig: &Rig) -> (Value, Value) {
    let source = rig.source.try_lock().unwrap();
    let publication = source.publications().unwrap().borrow().clone();
    let wire = |status: &_| serde_json::to_value(status).unwrap();
    (wire(&publication.active), wire(&publication.inactive))
}
fn status(rig: &Rig) -> Value {
    statuses(rig).0
}
fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}
fn samples(rig: &Rig) -> u64 {
    observer(rig).sends_for_tests()
}

/// Every classification managed recorded gives the same status, and starts a
/// reconciliation exactly where managed's did.
#[tokio::test]
async fn classifications_publish_and_apply_as_managed_recorded() {
    let recorded: Value = serde_json::from_str(VECTORS).unwrap();
    let mut replayed = 0;
    for sequence in recorded["sequences"].as_array().unwrap() {
        let steps = sequence["steps"].as_array().unwrap();
        if steps.iter().any(|step| step["step"] != "classify") {
            continue;
        }
        let rig = observed().await;
        for step in steps {
            replayed += 1;
            // Managed's AdapterPowerState: 0 unknown, 1 USB-C, 2 full.
            let replies: Vec<_> = step["adapter"]
                .as_array()
                .unwrap()
                .iter()
                .map(|state| match state.as_i64().unwrap() {
                    1 => Some(USB_C),
                    2 => Some(FULL),
                    _ => None,
                })
                .collect();
            adapter(&rig, replies[0]);
            if let [_, Some(second)] = replies[..] {
                let mut port = rig.port.state.lock().unwrap();
                port.change_power = Some((port.power_reads + 2, second));
            }
            let before = writes(&rig);
            round(&rig).await;
            rig.port.state.lock().unwrap().change_power = None;
            let applied = writes(&rig) > before;
            let (published, inactive) = statuses(&rig);
            let active = replied(&rig).await;
            for member in [
                "deviceVerified",
                "writesBlocked",
                "activePowerSource",
                "observationReason",
                "externalPowerPresent",
            ] {
                assert_eq!(active[member], step[member], "{member} {sequence}\n{step}");
                if member != "writesBlocked" {
                    assert_eq!(published[member], step[member], "{member} {step}");
                }
            }
            assert_eq!(
                inactive["externalPowerPresent"],
                step["inactiveExternalPowerPresent"]
            );
            assert_eq!(
                active["desiredState"]["performance"]["value"], step["desiredPerformance"],
                "{step}"
            );
            assert_eq!(applied, step["setters"] != 0, "{step}");
        }
        rig.stop().await;
    }
    assert_eq!(replayed, 11);
}

/// An unchanged adapter costs two samples a round and no write, and the
/// class is what the status, and not only the round, goes by.
#[tokio::test]
async fn an_unchanged_adapter_is_sampled_twice_a_round_and_writes_nothing() {
    let rig = observed().await;
    let (before, sent) = (writes(&rig), samples(&rig));
    for rounds in 1..=3 {
        round(&rig).await;
        assert_eq!(samples(&rig), sent + 2 * rounds);
    }
    assert_eq!(writes(&rig), before);
    // No round reads the fans' speeds or another live reading.
    let sent = rig.port.state.lock().unwrap().sent.clone();
    assert!(
        sent.iter()
            .all(|(class, command, ..)| { !matches!((*class, *command), (13, 0x88) | (0, 0x81)) })
    );
    rig.stop().await;
}

/// A request's own step reads a swapped adapter before the round does: the
/// round still applies that adapter's profile, once.
#[tokio::test]
async fn a_swap_a_request_read_first_is_applied_once_by_the_next_round() {
    let rig = observed().await;
    adapter(&rig, Some(USB_C));
    // A fan request, which leaves the performance preset alone.
    let stored = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(stored["result"]["status"], 1, "{stored}");
    let swapped = writes(&rig);
    assert_eq!(rig.get().await["status"]["activePowerSource"], 2);
    round(&rig).await;
    let applied = writes(&rig);
    assert!(applied > swapped);
    round(&rig).await;
    assert_eq!(writes(&rig), applied);
    rig.stop().await;
}

/// AC returns on an adapter that classifies nothing: the change's own
/// retries are spent, and the round that classifies it applies the profile
/// once, with no notice in between.
#[tokio::test]
async fn an_adapter_classified_after_the_retries_are_spent_is_applied_once() {
    // The cause is parked while the write epoch stands, and settled without
    // an apply once it has moved past the retries.
    for moved in [false, true] {
        classified_late(moved).await;
    }
}
async fn classified_late(moved: bool) {
    let rig = observed().await;
    unclassified(&rig, moved).await;
    rig.get().await;
    let active = status(&rig);
    assert_eq!(active["activePowerSource"], 3);
    assert_eq!(active["observationReason"], 0);
    assert_eq!(active["externalPowerPresent"], true);
    let unclassified = writes(&rig);
    round(&rig).await;
    assert_eq!(writes(&rig), unclassified);
    adapter(&rig, Some(USB_C));
    round(&rig).await;
    let applied = writes(&rig);
    assert!(applied > unclassified);
    assert_eq!(status(&rig)["activePowerSource"], 2);
    assert_eq!(performance(&rig.get().await), 0);
    round(&rig).await;
    assert_eq!(writes(&rig), applied);
    rig.stop().await;
}
/// AC returns on an adapter that classifies nothing, and the change's own
/// attempts end: parked under one write epoch, or spent as it moves.
async fn unclassified(rig: &Rig, moved: bool) {
    unplug(rig);
    tick(rig).await;
    assert_eq!(
        performance(&rig.get().await),
        &saved_battery_performance(rig)
    );
    adapter(rig, None);
    rig.metadata.store(0, Ordering::Release);
    power_notice(rig);
    for _ in 0..4 {
        round(rig).await;
        age(rig, pace());
        if moved {
            power_notice(rig);
        }
    }
    assert_eq!(owed(rig), (!moved).then_some(1));
}

/// The parked cause runs again once the adapter is recognized, also when its
/// class is the one last applied.
#[tokio::test]
async fn a_parked_cause_runs_once_the_class_is_confirmed_again() {
    let rig = observed().await;
    unclassified(&rig, false).await;
    rig.runtime
        .applied_power_for_tests(true, true, true, &stored(&rig, Some(2)));
    let before = writes(&rig);
    adapter(&rig, Some(USB_C));
    round(&rig).await;
    assert!(writes(&rig) > before);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// A store whose last class at this Windows power generation is `class`.
fn stored(rig: &Rig, class: Option<i32>) -> Arc<Storage> {
    let files = MemoryFiles::default();
    files.profiles_with(1, Some(0));
    let storage = Storage::open(Box::new(files), SID).unwrap();
    if let Some(class) = class {
        let generation = Fresh::power_generation(rig.custody.as_ref()).unwrap();
        storage.observe_power(class, generation).unwrap();
    }
    storage
}

/// Only a settled reconciliation at every class applied the class its steps
/// read, or any class when it found nothing to change: the round that then
/// classifies USB-C applies its profile wherever that is still owed.
#[tokio::test]
async fn a_class_counts_as_applied_only_after_a_settled_reconciliation_at_every_class() {
    for (every, settled, unchanged, class, applies) in [
        (true, true, false, Some(2), false),
        (false, true, false, Some(2), true),
        (true, false, false, Some(2), true),
        (true, true, true, None, false),
        (true, true, false, None, true),
    ] {
        let rig = observed().await;
        rig.runtime
            .applied_power_for_tests(every, settled, unchanged, &stored(&rig, class));
        adapter(&rig, Some(USB_C));
        let before = writes(&rig);
        round(&rig).await;
        assert_eq!(status(&rig)["activePowerSource"], 2);
        assert_eq!(
            writes(&rig) > before,
            applies,
            "{every} {settled} {unchanged} {class:?}"
        );
        rig.stop().await;
    }
}

/// An ObserveState that arrives while a sample holds the read lane waits for
/// it, as for the Fan Stop maintenance read, and is answered with a reading.
#[tokio::test]
async fn an_observe_state_waits_for_a_sample() {
    let rig = observed().await;
    rig.get().await;
    observer(&rig).age_for_tests(INTERVAL, false);
    let held = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut port = rig.port.state.lock().unwrap();
        port.held_read = Some(held.clone());
        port.holding.clone()
    };
    let pass = super::tick(&rig);
    tokio::pin!(pass);
    tokio::select! {
        () = &mut pass => panic!("the held sample completed"),
        () = holding.notified() => {}
    }
    let request = fresh_observe(&rig);
    tokio::pin!(request);
    tokio::select! {
        reply = &mut request => panic!("answered while the sample is held: {reply}"),
        () = &mut pass => panic!("the held sample completed"),
        () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
    }
    held.store(true, Ordering::Release);
    rig.port.state.lock().unwrap().held_read = None;
    let (reply, ()) = tokio::join!(request, pass);
    assert_eq!(reply["success"], true, "{reply}");
    assert_eq!(reply["status"]["writesBlocked"], false, "{reply}");
    rig.stop().await;
}

/// A query that is sent and not answered ends the round unclassified, keeps
/// the class as retained and is not sent again until the back-off ends.
#[tokio::test]
async fn an_unanswered_query_retains_the_class_and_backs_off() {
    let rig = observed().await;
    let (before, sent) = (writes(&rig), samples(&rig));
    {
        let mut port = rig.port.state.lock().unwrap();
        port.power_timeout = Some(port.power_reads + 1);
    }
    round(&rig).await;
    round(&rig).await;
    assert_eq!(samples(&rig), sent + 1);
    let active = replied(&rig).await;
    assert_eq!(active["activePowerSource"], 0);
    assert_eq!(active["observationReason"], 3);
    assert_eq!(active["writesBlocked"], false);
    observer(&rig).age_for_tests(INTERVAL, true);
    round(&rig).await;
    assert_eq!(samples(&rig), sent + 3);
    assert_eq!(status(&rig)["observationReason"], 0);
    assert_eq!(writes(&rig), before);
    rig.stop().await;
}

/// Low power, battery, an unknown Windows source, a held operation gate, a
/// refused capture and an unverified device take no sample; a dark display
/// does not stop the rounds.
#[tokio::test]
async fn rounds_are_skipped_only_where_managed_skips_them() {
    for case in ["low power", "gate", "controller", "battery", "unknown"] {
        let rig = observed().await;
        adapter(&rig, Some(USB_C));
        let (before, exchanges) = (samples(&rig), sent(&rig));
        match case {
            "low power" => {
                suspend(&rig);
                round(&rig).await;
                assert!(observer(&rig).due(tokio::time::Instant::now()).is_some());
            }
            "gate" => {
                let _held = rig.runtime.hold_mutation_gate();
                round(&rig).await;
                assert!(observer(&rig).due(tokio::time::Instant::now()).is_some());
            }
            "controller" => {
                rig.custody.controller.store(true, Ordering::Release);
                round(&rig).await;
            }
            "battery" => rig.port.state.lock().unwrap().windows_on_battery = Some(Some(true)),
            _ => rig.port.state.lock().unwrap().windows_on_battery = Some(None),
        }
        if matches!(case, "battery" | "unknown") {
            assert_eq!(
                observer(&rig).due(tokio::time::Instant::now() + INTERVAL),
                None
            );
            if case == "unknown" {
                assert_eq!(rig.get().await["status"]["activePowerSource"], 3);
            }
        } else {
            assert_eq!(sent(&rig), exchanges, "{case}");
        }
        assert_eq!(samples(&rig), before, "{case}");
        rig.stop().await;
    }
    let rig = observed().await;
    adapter(&rig, Some(USB_C));
    let before = samples(&rig);
    display(&rig, 0);
    round(&rig).await;
    assert_eq!(samples(&rig), before + 2);
    assert_eq!(status(&rig)["activePowerSource"], 2);
    rig.stop().await;
}

/// The class first read after another controller left is adopted, not
/// applied over what the user chose there; a later swap is applied.
#[tokio::test]
async fn a_class_first_read_after_a_controller_left_is_not_applied() {
    let rig = observed().await;
    unplug(&rig);
    tick(&rig).await;
    rig.custody.controller.store(true, Ordering::Release);
    replug(&rig, FULL);
    round(&rig).await;
    rig.custody.controller.store(false, Ordering::Release);
    let before = writes(&rig);
    round(&rig).await;
    assert_eq!(writes(&rig), before);
    assert_eq!(status(&rig)["activePowerSource"], 0);
    adapter(&rig, Some(USB_C));
    round(&rig).await;
    assert!(writes(&rig) > before);
    rig.stop().await;
}
