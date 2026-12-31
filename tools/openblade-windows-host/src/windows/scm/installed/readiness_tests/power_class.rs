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
use crate::service_status::observation::PowerClass;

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
    unobserved_on(Some(FULL)).await
}
async fn unobserved_on(actual: Option<u8>) -> Rig {
    let files = MemoryFiles::default();
    files.profiles_with(1, Some(0));
    let rig = rig_at(files, 0);
    adapter(&rig, actual);
    wired(&rig).await;
    refreshed(&rig).await;
    tick(&rig).await;
    rig
}
/// The active status of a metadata refresh that brought evidence back. The
/// refresh reads on a thread of its own within a budget no held clock covers,
/// and one that brings none back publishes Windows power as unknown until the
/// next, as the Service does.
async fn refreshed(rig: &Rig) -> Value {
    for _ in 0..60 {
        let reply = rig.get().await;
        assert_eq!(reply["success"], true, "{reply}");
        if reply["status"]["controllerDetectionWarning"].is_null() {
            return reply["status"].clone();
        }
    }
    panic!("no metadata refresh brought evidence back")
}
pub(super) fn compose(rig: &Rig) {
    let power = Arc::new(CustodyPower(rig.custody.clone()));
    assert!(observer(rig).power_for_tests(power));
}
fn observer(rig: &Rig) -> Rc<Observer> {
    rig.reader.power_observer()
}
/// The adapter's reply from now on, `None` for one that classifies nothing.
pub(super) fn adapter(rig: &Rig, actual: Option<u8>) {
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
pub(super) async fn round(rig: &Rig) {
    observer(rig).age_for_tests(INTERVAL, false);
    for _ in 0..8 {
        tick(rig).await;
    }
    // A loaded host may have cut the last tick's metadata refresh short.
    if !status(rig)["controllerDetectionWarning"].is_null() {
        refreshed(rig).await;
    }
}
/// The status an ObserveState answers with, which alone carries a fresh read.
async fn replied(rig: &Rig) -> Value {
    refreshed(rig).await;
    let reply = rig.request(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-dddd-000000000001","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await;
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

/// Managed `CoolingPadChoosesAcOnly...` through the Service's own publication:
/// a charger the adapter query cannot name, over a retained USB-C class, moves
/// the pad to the plugged-in settings.
#[cfg(feature = "service-cooling-pad-v1")]
#[tokio::test]
async fn an_unnamed_charger_moves_the_pad_to_the_plugged_in_settings() {
    use openblade_domain::profile_set::PowerSource;
    let files = MemoryFiles::default();
    files.profiles_with(1, Some(0));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 900});
    document["profiles"]["usbC"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 1500});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 0);
    adapter(&rig, Some(USB_C));
    wired(&rig).await;
    refreshed(&rig).await;
    tick(&rig).await;
    compose(&rig);
    // The published source, and the source and speed the pad follows on it.
    let followed = || {
        let source = rig.source.try_lock().unwrap();
        let active = source.publications().unwrap().borrow().active.clone();
        let (pad, settings) = active.cooling_pad_policy(SID).unwrap().profile.unwrap();
        (
            active.thermal_power_source(),
            pad,
            settings.unwrap().fixed_rpm,
        )
    };
    round(&rig).await;
    assert_eq!(followed(), (2, PowerSource::UsbC, 1500));
    // A read verifies the laptop.
    replied(&rig).await;
    adapter(&rig, None);
    round(&rig).await;
    assert_eq!(status(&rig)["observationReason"], 3);
    assert_eq!(followed(), (2, PowerSource::PluggedIn, 900));
    rig.stop().await;
}

/// A change that nobody waits for any more blocks writes, and the pad then
/// keeps the settings of the source it last followed, as in managed: an
/// unnamed charger moves it to the plugged-in ones on a writable laptop only.
#[cfg(feature = "service-cooling-pad-v1")]
#[tokio::test]
async fn a_cut_change_keeps_the_pad_from_the_plugged_in_settings() {
    use openblade_domain::profile_set::PowerSource;
    let files = MemoryFiles::default();
    files.profiles_with(1, Some(0));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 900});
    document["profiles"]["usbC"]["coolingPad"] = json!({"fanMode": 2, "fixedRpm": 1500});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 0);
    adapter(&rig, Some(USB_C));
    wired(&rig).await;
    refreshed(&rig).await;
    tick(&rig).await;
    compose(&rig);
    round(&rig).await;
    replied(&rig).await;
    let followed = || {
        let source = rig.source.try_lock().unwrap();
        let active = source.publications().unwrap().borrow().active.clone();
        active.cooling_pad_policy(SID).unwrap().profile.map(|p| p.0)
    };
    // The pair's second setter, so that later readings succeed.
    let release = write_doubts::cut(&rig, 2, rig.set(1, value(1, 1))).await;
    write_doubts::let_go(&rig, &release).await;
    replied(&rig).await;
    adapter(&rig, None);
    round(&rig).await;
    let shown = status(&rig);
    assert_eq!(shown["observationReason"], 3, "{shown}");
    assert_eq!(shown["writesBlocked"], true, "{shown}");
    assert_ne!(followed(), Some(PowerSource::PluggedIn));
    // Stop reports the change in doubt.
    assert!(rig.drain().await.is_err());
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
                assert_eq!(published[member], step[member], "{member} {step}");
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

/// One round whose own reading of the laptop fails, which ends it without a
/// class.
async fn lost_round(rig: &Rig) {
    rig.port.state.lock().unwrap().zone_replies = [[0xff; 2]; 8].into();
    observer(rig).age_for_tests(INTERVAL, true);
    tick(rig).await;
    rig.port.state.lock().unwrap().zone_replies.clear();
}

/// A round that finds no class blocks nothing while the laptop answers, and
/// neither does one missed reply in its own reading. While that reading is in
/// doubt already, both are, which blocks writes until a reading succeeds, with
/// the charger still unnamed. The pause of the thermal reads takes no round, so
/// it changes neither.
#[tokio::test]
async fn a_round_without_a_class_beside_a_failed_reading_blocks_writes() {
    let rig = observed().await;
    replied(&rig).await;
    adapter(&rig, None);
    round(&rig).await;
    assert_eq!(status(&rig)["writesBlocked"], false);
    for blocked in [false, true] {
        lost_round(&rig).await;
        for status in [status(&rig), refreshed(&rig).await] {
            assert_eq!(status["observationReason"], 2, "{status}");
            assert_eq!(status["writesBlocked"], blocked, "{status}");
        }
    }
    rig.reader.pause_thermal_reads_for_tests();
    let taken = samples(&rig);
    round(&rig).await;
    assert_eq!(samples(&rig), taken);
    assert_eq!(status(&rig)["observationReason"], 2);
    assert_eq!(status(&rig)["writesBlocked"], true);
    assert_eq!(replied(&rig).await["writesBlocked"], false);
    assert_eq!(status(&rig)["observationReason"], 3);
    rig.stop().await;
}

/// A request whose own reading gives a battery class while Windows confirms
/// external power is refused, and the status says that writes are blocked
/// until a round names the charger again (managed `PublishScopedUnavailable`).
#[tokio::test]
async fn a_step_windows_contradicts_blocks_writes_until_the_charger_is_named() {
    for fans in [false, true] {
        let rig = observed().await;
        replied(&rig).await;
        assert_eq!(status(&rig)["writesBlocked"], false);
        {
            let mut port = rig.port.state.lock().unwrap();
            port.windows_on_battery = Some(Some(false));
            port.actual = 0;
        }
        let before = writes(&rig);
        let refused = if fans {
            rig.request(fan_request(1, Some(1), 3700)).await
        } else {
            rig.set(1, value(2, 0)).await
        };
        assert_ne!(refused["result"]["status"], 1, "{refused}");
        assert_eq!(writes(&rig), before);
        assert_eq!(refreshed(&rig).await["writesBlocked"], true, "fans {fans}");
        adapter(&rig, Some(FULL));
        // No round is taken while the thermal reads pause, so the doubt stays.
        rig.reader.pause_thermal_reads_for_tests();
        round(&rig).await;
        assert_eq!(status(&rig)["writesBlocked"], true, "fans {fans}");
        rig.reader.end_thermal_pause_for_tests();
        round(&rig).await;
        assert_eq!(status(&rig)["writesBlocked"], false, "fans {fans}");
        rig.stop().await;
    }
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

/// The fan selectors and manual flags the port holds.
fn fans_held(rig: &Rig) -> ([u8; 2], [u8; 2]) {
    let port = rig.port.state.lock().unwrap();
    (port.selectors, port.fans)
}
/// Returns manual fans to Automatic under battery `selector` on an adapter
/// that classifies nothing: the class held then is not the return's.
async fn returned(rig: &Rig, selector: u8) {
    rig.port.state.lock().unwrap().fans = [1; 2];
    let before = writes(rig);
    let reply = rig.request(fan_request(1, Some(0), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let row = fan_rows(rig).last().unwrap().clone();
    assert_eq!(row["progress"], 50);
    assert_eq!(row["fan"]["source"], 3);
    assert_eq!(row["fan"]["selector"], selector);
    assert_eq!(fans_held(rig), ([selector; 2], [0; 2]));
    assert_eq!(writes(rig), before + 2);
    // A round that still reads no class writes nothing.
    round(rig).await;
    assert_eq!(writes(rig), before + 2);
}
/// A battery mode another program left stays as it is after the return: the
/// round that reads another class sees a changed performance and pauses.
#[tokio::test]
async fn a_return_under_anothers_battery_mode_leaves_it_to_the_pause() {
    for selector in [3, 6] {
        let rig = observed().await;
        adapter(&rig, None);
        rig.port.state.lock().unwrap().selectors = [selector; 2];
        returned(&rig, selector).await;
        let before = writes(&rig);
        adapter(&rig, Some(USB_C));
        round(&rig).await;
        assert_eq!(status(&rig)["activePowerSource"], 2);
        assert_eq!(writes(&rig), before, "{selector}");
        assert_eq!(fans_held(&rig), ([selector; 2], [0; 2]));
        rig.stop().await;
    }
}
/// The class held for this Windows power lends the return no preset: its
/// profile's Balanced would be applied on a full adapter, and an unread one
/// keeps the battery mode firmware reports.
#[tokio::test]
async fn a_return_under_a_held_class_applies_none_of_its_profile() {
    for selector in [3, 6] {
        let rig = observed().await;
        let entered = rig.request(fan_request(1, Some(1), 3700)).await;
        assert_eq!(entered["result"]["status"], 1, "{entered}");
        adapter(&rig, None);
        rig.port.state.lock().unwrap().selectors = [selector; 2];
        let before = writes(&rig);
        let reply = rig.request(fan_request(2, Some(0), 3700)).await;
        assert_eq!(fans_held(&rig), ([selector; 2], [0; 2]), "{reply}");
        assert_eq!(writes(&rig), before + 2);
        assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
        rig.stop().await;
    }
}
/// OpenBlade's own battery mode, kept on a charger that classifies nothing:
/// the round that reads its class after the return applies the profile once.
#[tokio::test]
async fn a_return_under_openblades_battery_mode_leaves_the_next_round_its_profile() {
    let rig = observed().await;
    unclassified(&rig, false).await;
    let ([selector, _], _) = fans_held(&rig);
    assert!([3, 6].contains(&selector), "{selector}");
    returned(&rig, selector).await;
    let before = writes(&rig);
    adapter(&rig, Some(USB_C));
    round(&rig).await;
    let applied = writes(&rig);
    assert!(applied > before);
    assert_eq!(performance(&rig.get().await), 0);
    assert_eq!(fans_held(&rig).1, [0; 2]);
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
    let reply = read_worker_restart::observed_behind(&rig, super::tick(&rig)).await;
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

/// Low power, battery, an unknown Windows source, a held operation gate and
/// an unverified device take no sample, as in managed. Native also takes none
/// while the console user's write capture is refused, here by another
/// controller, where managed classifies: the class would be stored for writes
/// that are refused too, and is asked for again once per interval. A dark
/// display does not stop the rounds.
#[tokio::test]
async fn rounds_are_skipped_only_where_a_reading_serves_no_write() {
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
                let now = tokio::time::Instant::now();
                assert_eq!(observer(&rig).due(now), None);
                assert!(observer(&rig).due(now + INTERVAL).is_some());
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

/// Every temporary choice managed recorded while the class was retained ends
/// as it did there: kept when the held class is confirmed, lapsed at the other
/// external class and at battery, and never back in the next Windows power
/// generation. Without a held class it follows the first one.
#[cfg(feature = "service-lighting-v1")]
#[tokio::test]
async fn temporary_choices_end_as_managed_recorded() {
    let recorded: Value = serde_json::from_str(VECTORS).unwrap();
    let mut replayed = 0;
    for sequence in recorded["overrides"].as_array().unwrap() {
        let held = sequence["started"] == 0;
        let rig = unobserved_on(held.then_some(FULL)).await;
        compose(&rig);
        round(&rig).await;
        let mut chosen = false;
        for step in sequence["steps"].as_array().unwrap() {
            replayed += 1;
            // Managed's AdapterPowerState: 0 unknown, 1 USB-C, 2 full.
            let actual = match step["adapter"].as_i64().unwrap() {
                1 => Some(USB_C),
                2 => Some(FULL),
                _ => None,
            };
            let before = writes(&rig);
            match step["step"].as_str().unwrap() {
                "classify" => adapter(&rig, actual),
                "choose" => {
                    choose(&rig).await;
                    chosen = true;
                }
                // A native step on battery reads the adapter too, where
                // managed goes by Windows: it answers with battery here.
                "battery" => {
                    adapter(&rig, Some(FULL));
                    unplug(&rig);
                }
                "external" => {
                    adapter(&rig, actual);
                    rig.metadata.store(0, Ordering::Release);
                    power_notice(&rig);
                }
                other => panic!("{other}"),
            }
            round(&rig).await;
            // A second projection of the same step shows the same intent.
            refreshed(&rig).await;
            let status = refreshed(&rig).await;
            let row = format!("{} {step}\n{status}", sequence["sequence"]);
            let active = &step["activePowerSource"];
            assert_eq!(&status["activePowerSource"], active, "{row}");
            if chosen {
                for (member, value) in [
                    ("performance", &status["performanceOverride"]["value"]),
                    ("fan", &status["fanOverride"]["value"]),
                    ("lighting", &status["lightingOverride"]["value"]["effect"]),
                ] {
                    assert_eq!(value, &step[member], "{member} {row}");
                }
            }
            // Managed keeps the battery intent while the next adapter is not
            // classified; native has none to apply there and writes nothing.
            if active != 3 || !step["performance"].is_null() {
                assert_eq!(
                    status["desiredState"]["performance"]["value"], step["desiredPerformance"],
                    "{row}"
                );
            }
            // Native's reconciliation at a first class writes the fixed
            // targets, which no reading confirms, again.
            let first = !held && step["adapter"] == 1;
            assert_eq!(
                writes(&rig) > before,
                step["setters"] != 0 || first,
                "{row}"
            );
            if first {
                let port = rig.port.state.lock().unwrap();
                assert_eq!((port.selectors, port.fans), ([2; 2], [1; 2]), "{row}");
            }
        }
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
    assert_eq!(replayed, 23);
}
/// A temporary preset, lighting effect and fan speed, each applied.
#[cfg(feature = "service-lighting-v1")]
async fn choose(rig: &Rig) {
    let preset = rig.set(7, value(2, 0)).await;
    assert_eq!(preset["result"]["status"], 1, "{preset}");
    let (status, message) =
        lighting_override::set(rig, 8, Some(lighting_override::STATIC), 0).await;
    assert_eq!(status, 1, "{message}");
    let mut fixed = fan_request(9, Some(1), 3700);
    fixed["value"]["lifetime"] = json!(0);
    let fans = rig.request(fixed).await;
    assert_eq!(fans["result"]["status"], 1, "{fans}");
}

/// A temporary preset chosen before any class was read belongs to the class
/// the round then reads, which writes nothing over it.
#[tokio::test]
async fn a_choice_before_the_first_verdict_survives_the_round() {
    let rig = observed().await;
    unclassified(&rig, false).await;
    assert_eq!(refreshed(&rig).await["activePowerSource"], 3);
    let chosen = rig.set(7, value(2, 0)).await;
    assert_eq!(chosen["result"]["status"], 1, "{chosen}");
    let written = writes(&rig);
    adapter(&rig, Some(FULL));
    for _ in 0..2 {
        round(&rig).await;
        let after = refreshed(&rig).await;
        assert_eq!(after["activePowerSource"], 0);
        assert_eq!(after["performanceOverride"]["value"], 2, "{after}");
        assert_eq!(writes(&rig), written, "a round wrote over the choice");
    }
    rig.stop().await;
}

/// A temporary preset and fan speed chosen while the class is retained stay
/// through every later round at that class, and the fans stay OpenBlade's own.
#[tokio::test]
async fn a_choice_under_a_retained_class_survives_the_rounds() {
    let rig = observed().await;
    adapter(&rig, None);
    round(&rig).await;
    assert_eq!(status(&rig)["observationReason"], 3);
    let chosen = rig.set(7, value(2, 0)).await;
    assert_eq!(chosen["result"]["status"], 1, "{chosen}");
    let mut fixed = fan_request(8, Some(1), 3700);
    fixed["value"]["lifetime"] = json!(0);
    let fans = rig.request(fixed).await;
    assert_eq!(fans["result"]["status"], 1, "{fans}");
    let written = writes(&rig);
    for actual in [None, Some(FULL)] {
        adapter(&rig, actual);
        round(&rig).await;
        let status = refreshed(&rig).await;
        assert_eq!(status["activePowerSource"], 0);
        assert_eq!(status["performanceOverride"]["value"], 2, "{status}");
        assert_eq!(status["fanOverride"]["value"], 1, "{status}");
        assert_eq!(writes(&rig), written, "a round wrote over the choice");
        let desired = saved_fan(&rig.storage, 0).unwrap();
        assert!(
            rig.runtime.owns_exact_fans(SID, 7, 0, desired.as_ref()),
            "{actual:?}"
        );
    }
    rig.origin.stop();
    rig.stop().await;
}

/// A step's reading that classifies nothing retains the held class, and only
/// another external class replaces it.
#[test]
fn a_reading_without_a_class_retains_the_held_one() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let storage = Storage::open(Box::new(files), SID).unwrap();
    let held = |generation| storage.power_class(generation).unwrap();
    storage.observe_power(0, 7).unwrap();
    assert_eq!(held(7), (Some(0), PowerClass::Confirmed));
    assert_eq!(storage.observed_power(7).unwrap(), Some(0));
    storage.observe_power(3, 7).unwrap();
    assert_eq!(held(7), (Some(0), PowerClass::Retained));
    assert_eq!(storage.observed_power(7).unwrap(), None);
    assert_eq!(storage.automation_class(3).unwrap(), 0);
    storage.observe_power(1, 7).unwrap();
    assert_eq!(held(7), (Some(0), PowerClass::Confirmed));
    storage.observe_power(2, 7).unwrap();
    assert_eq!(held(7), (Some(2), PowerClass::Confirmed));
    // Another Windows power generation holds no class yet.
    storage.observe_power(3, 8).unwrap();
    assert_eq!(held(8), (None, PowerClass::Retained));
    assert_eq!(storage.automation_class(3).unwrap(), 3);
}

/// The lighting power policy goes by the held class while the adapter
/// classifies nothing, as managed's automation source stays there.
#[cfg(feature = "service-lighting-policy-v1")]
#[test]
fn the_last_power_is_the_held_class_while_none_is_read() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let storage = Storage::open(Box::new(files), SID).unwrap();
    assert_eq!(storage.last_power().unwrap(), None);
    for (class, generation, last) in [(2, 7, 2), (3, 7, 2), (1, 8, 1), (3, 9, 3)] {
        storage.observe_power(class, generation).unwrap();
        assert_eq!(storage.last_power().unwrap(), Some(last));
    }
}

/// Fatal admission evidence ends the Service wherever a pass meets it: at the
/// console user's capture and in the read job. Evidence retained before the
/// pass revokes the read admission, so no sample is due, and the holder that
/// retained it reports it.
#[tokio::test]
async fn fatal_admission_evidence_ends_a_pass() {
    for (case, fails) in [("retained", false), ("capture", true), ("read", true)] {
        let rig = observed().await;
        // The class is retained already, so the read that fails moves nothing
        // whose publication would meet the evidence too.
        adapter(&rig, None);
        round(&rig).await;
        observer(&rig).age_for_tests(INTERVAL, false);
        let before = samples(&rig);
        let publication = {
            let source = rig.source.lock().await;
            source.publications().unwrap().borrow().clone()
        };
        let publisher = tokio::sync::watch::channel(publication).0;
        match case {
            "retained" => {
                let evidence = MailboxSource::Reader(rig.reader.clone()).fatal_evidence();
                *evidence.lock().unwrap() = Some("injected retained failure");
            }
            "capture" => rig.fatal_capture.store(true, Ordering::Release),
            _ => {}
        }
        let mut pass = Box::pin(rig.runtime.observe_power_class(&rig.reader, &publisher));
        if case == "read" {
            let held = Arc::new(AtomicBool::new(false));
            read_worker_restart::hold_read(&rig, &held, &mut pass).await;
            rig.custody.integrity_lost.store(true, Ordering::Release);
            read_worker_restart::release_held_read(&rig, &held);
        }
        let ended = pass.await;
        assert_eq!(ended.is_err(), fails, "{case}");
        if let Err(error) = ended {
            assert!(
                crate::installed::readiness::thermal_mutation::is_fatal_admission(&error),
                "{case} {error}"
            );
        }
        assert_eq!(samples(&rig), before, "{case}");
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
    }
}

/// Every temporary choice ends with the Windows power generation it was made
/// in, though no step or status read the battery stretch in between and the
/// charger is the same again: the console was locked, or both changes fell
/// between two ticks. Lock and sleep notices alone end none.
#[cfg(feature = "service-lighting-v1")]
#[tokio::test]
async fn an_unread_battery_stretch_ends_the_temporary_choices() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Away {
        LockedStretch,
        BetweenTicks,
        LockedResume,
        SleepOnAc,
    }
    use Away::{BetweenTicks, LockedResume, LockedStretch, SleepOnAc};
    for away in [LockedStretch, BetweenTicks, LockedResume, SleepOnAc] {
        // The class the choices are made at, and the charger's reply after.
        for (retained, after) in [(false, Some(FULL)), (true, Some(FULL)), (true, None)] {
            let case = format!("{away:?} retained={retained} after={after:?}");
            let rig = observed().await;
            if retained {
                adapter(&rig, None);
                round(&rig).await;
                assert_eq!(status(&rig)["observationReason"], 3, "{case}");
            }
            choose(&rig).await;
            let locked = matches!(away, LockedStretch | LockedResume);
            if matches!(away, LockedResume | SleepOnAc) {
                suspend(&rig);
                tick(&rig).await;
            }
            rig.custody.fresh_refuse.store(locked, Ordering::Release);
            if away == LockedResume {
                // Unplugged asleep: the resume notice is the first to see it.
                rig.port.state.lock().unwrap().actual = 0;
                rig.metadata.store(1, Ordering::Release);
                Fresh::power_generation(rig.custody.as_ref());
            }
            match away {
                LockedStretch | BetweenTicks => unplug(&rig),
                LockedResume | SleepOnAc => resume(&rig),
            }
            if away != BetweenTicks {
                tick(&rig).await;
            }
            if away != SleepOnAc {
                replug(&rig, FULL);
            }
            adapter(&rig, after);
            if locked {
                tick(&rig).await;
                rig.custody.fresh_refuse.store(false, Ordering::Release);
                unlock(&rig);
            }
            round(&rig).await;

            let status = refreshed(&rig).await;
            for member in ["performanceOverride", "fanOverride", "lightingOverride"] {
                assert_eq!(
                    status[member].is_null(),
                    away != SleepOnAc,
                    "{case} {status}"
                );
            }
            rig.origin.stop();
            let _ = rig.source.lock().await.drain().await;
        }
    }
}

/// The class a lifecycle reconciliation applied is not applied again by the
/// round that classifies it: only the round's own samples read the adapter,
/// which each step of a reconciliation would.
#[tokio::test]
async fn a_class_a_lifecycle_cause_applied_is_not_applied_again() {
    let rig = observed().await;
    unplug(&rig);
    round(&rig).await;
    replug(&rig, USB_C);
    tick(&rig).await;
    assert_eq!(owed(&rig), None);
    let reads = |rig: &Rig| rig.port.state.lock().unwrap().power_reads as u64;
    let (read, sampled) = (reads(&rig), samples(&rig));
    round(&rig).await;
    assert_eq!(status(&rig)["activePowerSource"], 2);
    assert!(samples(&rig) > sampled);
    assert_eq!(reads(&rig) - read, samples(&rig) - sampled);
    rig.stop().await;
}

/// A sample is time the Service ran: one that takes most of the gap a sleep
/// is told by, after a tick that already did, still lets the application
/// lease expire.
#[tokio::test]
async fn a_slow_sample_is_no_sleep() {
    let short = crate::installed::readiness::thermal_mutation::Runtime::lifecycle_sleep_gap()
        - std::time::Duration::from_secs(1);
    let rig = applied_game().await;
    compose(&rig);
    round(&rig).await;
    assert_eq!(performance(&rig.get().await), 2);
    observer(&rig).age_for_tests(INTERVAL, false);
    age(&rig, short);
    rig.runtime.expire_application_lease();
    let sampled = samples(&rig);
    let mut pass = Box::pin(super::tick(&rig));
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::hold_read(&rig, &held, &mut pass).await;
    age(&rig, short);
    read_worker_restart::release_held_read(&rig, &held);
    pass.await;
    // A tick that skipped its sample would hold the reconciliation's read.
    assert!(samples(&rig) > sampled);
    assert_eq!(performance(&rig.get().await), 1);
    rig.stop().await;
}
