//! A saved GPU clock tuning on the reconciliation paths (`thermal_gpu`): a
//! reconciliation applies the tuning as managed's `ApplyFullTransitionAsync`
//! does, with its performance step's GPU half (`Lane::prepare` before the
//! firmware setters, `Lane::complete` after their readback), under the same
//! write admission, fence, abandonment check and stop-on-ambiguity as an
//! explicit request. Every NVML call is scripted.
//!
//! Managed's rows are `tests/data/gpu-tuning-restore-vectors.json`, recorded by
//! `ServiceControlRuntimeTests.NativeGpuTuningRestoreVectors`.
use super::super::super::super::gpu_clock_tuning::{compose, fail_after_firmware, fenced};
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{Called, fake::Fake};
use crate::installed::readiness::thermal_gpu::{CALL_BUDGET, Lane};

const VECTORS: &str = include_str!("../../../../../tests/data/gpu-tuning-restore-vectors.json");
const FULL: u8 = 15;
const SILENT: u8 = 5;
const GAME: &str = r"C:\Games\Game.exe";

/// Balanced plugged in with enabled tuning 125/500, the Battery profile and
/// the Game rule (Performance plugged in) of managed's recorder.
fn tuned_game() -> MemoryFiles {
    let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}

#[cfg(feature = "service-thermal-convergence-v1")]
async fn reapply(rig: &Rig, n: u8) -> Value {
    let reply = rig
        .request(json!({"operation":"reapplyChangedSettings","version":94,"requestId":format!("ffffffff-bbbb-cccc-dddd-{n:012}")}))
        .await;
    assert_eq!(reply["success"], true, "{reply}");
    reply["result"].clone()
}

/// The recorded rows named `name` of managed's `section`, by step.
fn steps(section: &str, name: &str) -> Vec<Value> {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    vectors[section]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("{name}"))["steps"]
        .as_array()
        .unwrap()
        .clone()
}
fn step(steps: &[Value], name: &str) -> Value {
    steps
        .iter()
        .find(|step| step["step"] == name)
        .unwrap_or_else(|| panic!("{name}"))
        .clone()
}

/// The wire value of a managed performance preset name.
fn wire(preset: &str) -> i64 {
    match preset {
        "Silent" => 0,
        "Balanced" => 1,
        "Performance" => 2,
        "BatterySaver" => 3,
        "BatteryBalanced" => 4,
        other => panic!("{other}"),
    }
}

fn state(lane: &Lane) -> String {
    let Called::Done(state) = lane.call_for_tests(|m| m.state()) else {
        panic!("the management state");
    };
    format!("{state:?}")
}

/// What one native step left, to compare with managed's recorded step: the
/// firmware setters sent, the NVML writes made, the confirmed performance,
/// the offsets the driver holds and the management's state.
struct Left {
    firmware: bool,
    gpu: bool,
    performance: i64,
    offsets: (i32, i32),
    management: String,
}

struct Watch<'a> {
    rig: &'a Rig,
    fake: &'a Fake,
    lane: &'a Lane,
    firmware: usize,
    sets: usize,
}
impl<'a> Watch<'a> {
    fn new(rig: &'a Rig, fake: &'a Fake, lane: &'a Lane) -> Self {
        Self {
            rig,
            fake,
            lane,
            firmware: writes(rig),
            sets: fake.sets(),
        }
    }
    /// What happened since the last call.
    async fn left(&mut self) -> Left {
        let status = self.rig.get().await;
        let left = Left {
            firmware: writes(self.rig) > self.firmware,
            gpu: self.fake.sets() > self.sets,
            performance: status["status"]["confirmedState"]["performance"]
                .as_i64()
                .unwrap_or(-1),
            offsets: self.fake.current(),
            management: state(self.lane),
        };
        self.firmware = writes(self.rig);
        self.sets = self.fake.sets();
        left
    }
}

/// Managed's recorded step, which this native step matches: its performance
/// and GPU writes (any, not their count: native writes the destination's
/// setters and the offsets' core and memory sets), the confirmed preset, the
/// driver's offsets and the management state.
fn assert_step(left: &Left, managed: &Value, case: &str) {
    assert_eq!(
        left.firmware,
        managed["performanceWrites"].as_u64().unwrap() > 0,
        "{case}: firmware"
    );
    assert_eq!(
        left.gpu,
        managed["gpuWrites"].as_u64().unwrap() > 0,
        "{case}: NVML"
    );
    assert_eq!(
        left.performance,
        wire(managed["performance"].as_str().unwrap()),
        "{case}: performance"
    );
    if let Some(offsets) = managed["offsets"].as_object() {
        assert_eq!(
            left.offsets,
            (
                offsets["coreMegahertz"].as_i64().unwrap() as i32,
                offsets["memoryMegahertz"].as_i64().unwrap() as i32
            ),
            "{case}: offsets"
        );
    }
    assert_eq!(
        left.management,
        managed["gpuManagement"].as_str().unwrap(),
        "{case}: management"
    );
}

/// Managed's recorded application change, return to Automatic power and
/// battery boundary with a saved tuning, replayed over the lifecycle tick.
///
/// - The report replies Applied where managed's reply is Failed: the same
///   scripted device leaves managed's battery and lighting unapplied, which
///   this rig has no counterpart for.
/// - Managed publishes no offsets on battery (`offsets` null) and native
///   publishes none either, as it publishes only what its last call confirmed.
#[tokio::test]
async fn managed_reconciliation_vectors_replay_through_the_lifecycle_tick() {
    let managed = steps("reconciles", "lifecycle");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    let applied = report(&rig, 1, Some(GAME)).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_step(
        &watch.left().await,
        &step(&managed, "gameReported"),
        "gameReported",
    );
    wired(&rig).await;
    assert_step(
        &watch.left().await,
        &step(&managed, "gameReportedAgain"),
        "wired",
    );
    // The same application again changes nothing.
    report(&rig, 2, Some(GAME)).await;
    assert_step(
        &watch.left().await,
        &step(&managed, "gameReportedAgain"),
        "gameReportedAgain",
    );
    // Battery: the saved battery preset, and the management relinquished with
    // no NVML write, as the tuning does not apply off external power.
    unplug(&rig);
    tick(&rig).await;
    let on_battery = watch.left().await;
    let recorded = step(&managed, "powerToBattery");
    assert_step(&on_battery, &recorded, "powerToBattery");
    assert_eq!(saved_battery_performance(&rig), on_battery.performance);
    let status = observed(&rig, 1).await;
    assert_eq!(
        status["status"]["confirmedState"]["gpuClockOffsets"],
        Value::Null
    );
    // Back on external power: the Game preset and the tuning in one pair.
    replug(&rig, FULL);
    tick(&rig).await;
    assert_step(
        &watch.left().await,
        &step(&managed, "powerToPluggedIn"),
        "powerToPluggedIn",
    );
    let status = observed(&rig, 2).await;
    assert_eq!(
        status["status"]["confirmedState"]["gpuClockOffsets"]["current"],
        json!({"coreMegahertz":125,"memoryMegahertz":500})
    );
    rig.stop().await;
}

/// Managed's startup applies the preset and the tuning as one paired write,
/// and the same user again writes nothing.
#[tokio::test]
async fn managed_startup_vectors_replay_through_the_lifecycle_tick() {
    let managed = steps("reconciles", "startup");
    let fake = Fake::new(0, 0);
    // Firmware at Silent and the driver at 0/0, as managed's startup row.
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    let first = watch.left().await;
    assert_step(&first, &step(&managed, "userActivated"), "userActivated");
    assert_eq!(owed(&rig), None);
    tick(&rig).await;
    assert_step(
        &watch.left().await,
        &step(&managed, "sameUserReactivated"),
        "sameUserReactivated",
    );
    rig.stop().await;
}

/// With the preset already confirmed, a startup takes the GPU-only setter and
/// writes no firmware, as managed's `CanApplyGpuClockOffsetsOnly` does; with
/// both confirmed it writes nothing.
#[tokio::test]
async fn a_startup_with_the_preset_confirmed_takes_the_gpu_only_setter() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    let left = watch.left().await;
    assert!(!left.firmware);
    assert!(left.gpu);
    assert_eq!(
        (left.offsets, left.management.as_str()),
        ((125, 500), "Managed")
    );
    assert_eq!(left.performance, 1);
    rig.stop().await;
}

/// Managed's reapply after offsets that changed outside OpenBlade writes the
/// GPU alone (`reapply`), as its state read marked Performance at once.
/// Native marks offsets another tool changed at the next reconciliation that
/// preserves drift, not at a status read, so a reapply with none between has
/// no changed setting and reapplies nothing; a preset changed outside
/// OpenBlade is one, and applies with the tuning.
#[cfg(feature = "service-thermal-convergence-v1")]
#[tokio::test]
async fn reapply_applies_the_tuning_with_a_drifted_preset_only() {
    let managed = steps("reconciles", "offsetsDrifted");
    assert_eq!(step(&managed, "reapply")["gpuWrites"], 1);
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    watch.left().await;
    // The driver changed outside OpenBlade: nothing is changed natively.
    fake.with(|d| {
        d.core.2 = 0;
        d.memory.2 = 0;
    });
    let reply = reapply(&rig, 1).await;
    assert_eq!(reply["status"], 0, "{reply}");
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu);
    // The preset changed outside OpenBlade: reapply writes it with the tuning.
    rig.port.state.lock().unwrap().selectors = [SILENT; 2];
    observed(&rig, 3).await;
    let reply = reapply(&rig, 2).await;
    assert_eq!(reply["status"], 1, "{reply}");
    let left = watch.left().await;
    assert!(left.firmware && left.gpu, "{reply}");
    assert_eq!((left.performance, left.offsets), (1, (125, 500)));
    rig.stop().await;
}

/// A tuning the driver's range refuses stops the reconciliation's performance
/// step before any firmware setter or NVML write, as it stops an explicit
/// request: managed's preflight (`PreflightGpuClockOffsets`) runs before its
/// write. Nothing is retried by the next tick.
#[tokio::test]
async fn a_refused_range_writes_nothing_on_a_reconciliation() {
    let fake = Fake::new(0, 0);
    // The driver's core range no longer contains 125.
    fake.with(|d| d.core.1 = 100);
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    rig.get().await;
    wired(&rig).await;
    assert_eq!(writes(&rig), 0);
    assert_eq!(fake.sets(), 0);
    assert_eq!(rig.port.state.lock().unwrap().selectors, [SILENT; 2]);
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(state(&lane), "Unknown");
    assert!(!rig.storage.pending());
    tick(&rig).await;
    assert_eq!(writes(&rig), 0);
    assert_eq!(fake.sets(), 0);
    rig.stop().await;
}

/// An NVML submission that fails after the reconciliation's firmware half
/// confirmed leaves the management uncertain: the preset stands, nothing is
/// replayed by the next tick, and every thermal writer stays fenced until a
/// read-only resolution.
#[tokio::test]
async fn an_uncertain_submission_on_a_reconciliation_is_not_replayed() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    fail_after_firmware(&rig, &fake, true);
    rig.get().await;
    wired(&rig).await;
    let firmware = writes(&rig);
    let sets = fake.sets();
    assert!(firmware > 0);
    assert!(sets > 0);
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert!(fenced(&rig, CALL_BUDGET));
    assert_eq!(state(&lane), "SubmissionUncertain");
    for _ in 0..2 {
        tick(&rig).await;
        report(&rig, 3, Some(GAME)).await;
    }
    assert_eq!(writes(&rig), firmware);
    assert_eq!(fake.sets(), sets);
    assert!(fenced(&rig, CALL_BUDGET));
    rig.stop().await;
}

/// The GPU half follows the firmware readback on a reconciliation too: a
/// readback that does not confirm the destination leaves its row unsettled
/// and submits no NVML write, and the next tick replays nothing.
#[tokio::test]
async fn an_unconfirmed_firmware_half_submits_no_gpu_call_on_a_reconciliation() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    rig.port.state.lock().unwrap().mismatch = true;
    rig.get().await;
    wired(&rig).await;
    let firmware = writes(&rig);
    assert!(firmware > 0);
    assert!(rig.storage.pending());
    assert_eq!(fake.sets(), 0);
    assert_eq!(state(&lane), "Unknown");
    rig.port.state.lock().unwrap().mismatch = false;
    tick(&rig).await;
    report(&rig, 3, Some(GAME)).await;
    assert_eq!(writes(&rig), firmware);
    assert_eq!(fake.sets(), 0);
    rig.stop().await;
}

/// A submission that outlasts the reconciliation's call budget is abandoned
/// on the Service side and finishes on the worker: the writers stay fenced
/// while it runs and nothing is replayed, then the worker records what the
/// driver holds and releases them.
#[tokio::test]
async fn an_abandoned_submission_on_a_reconciliation_fences_writes_until_it_ends() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let started = std::time::Instant::now();
    rig.get().await;
    wired(&rig).await;
    // The reconciliation answered by its bound, with the call outstanding.
    assert!(started.elapsed() < Duration::from_secs(12));
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert!(fenced(&rig, Duration::ZERO));
    let firmware = writes(&rig);
    tick(&rig).await;
    report(&rig, 3, Some(GAME)).await;
    assert_eq!(writes(&rig), firmware);
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(state(&lane), "Managed");
    rig.stop().await;
}

/// A reading that already shows the intent a reconciliation applies is
/// OpenBlade's own, whatever it held before (`thermal_drift::Tracker::decide`):
/// the preset moved outside OpenBlade to the one the application's end selects
/// is adopted, not paused over. The saved tuning must not hide that
/// destination from the drift decision, which compares the same intent as the
/// step applies (`drift_intent`).
#[tokio::test]
async fn a_reading_that_shows_the_new_intent_is_adopted_with_a_saved_tuning() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    let applied = report(&rig, 1, Some(GAME)).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    wired(&rig).await;
    watch.left().await;
    // Outside OpenBlade: Balanced, which the rule's end selects.
    rig.port.state.lock().unwrap().selectors = [0; 2];
    let status = observed(&rig, 1).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    let ended = report(&rig, 2, Some(r"C:\Tools\Other.exe")).await;
    assert_eq!(ended["result"]["status"], 1, "{ended}");
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// A saved tuning at every class the adapter could classify as leaves a
/// reconciliation nothing to refuse from saved intent alone
/// (`refused_by_saved_intent`): the step reads firmware and applies it.
#[tokio::test]
async fn a_tuning_saved_at_every_external_class_is_applied() {
    let files = tuned_game();
    let mut document = files.document("profiles.json");
    document["profiles"]["usbC"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    let fake = Fake::new(0, 0);
    let rig = rig_at(files, SILENT);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    let left = watch.left().await;
    assert!(left.firmware && left.gpu);
    assert_eq!(
        (left.performance, left.offsets, left.management.as_str()),
        (1, (125, 500), "Managed")
    );
    rig.stop().await;
}

/// The lane over `fake` with an active dGPU: every managed read queries the
/// driver, as managed's state read does while the dGPU is active.
fn compose_active(rig: &Rig, fake: &Fake) -> Arc<Lane> {
    use crate::installed::readiness::gpu_clock_offsets::{Management, RZ09_0581, Worker};
    use crate::installed::readiness::thermal_gpu::Backend;
    let driver = fake.clone();
    let worker = Worker::spawn(move || {
        Management::new(
            Box::new(driver) as Backend,
            Box::new(|| Some(true)),
            RZ09_0581,
        )
    })
    .unwrap();
    let lane = Arc::new(Lane::new(worker));
    rig.runtime.compose_gpu(lane.clone());
    lane
}

/// `tuned_game` with the Same rule of managed's recorder: it overrides the
/// plugged-in preset with the power profile's own.
fn tuned_rules() -> MemoryFiles {
    let files = tuned_game();
    let mut document = files.document("profiles.json");
    document["profiles"]["applicationProfiles"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"22222222-3333-4444-5555-666666666666","name":"Same","executablePath":"C:\\Games\\Same.exe","activationMode":0,"enabled":true,"overrides":{"pluggedIn":{"performance":1}}}));
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}
const SAME: &str = r"C:\Games\Same.exe";
const OTHER: &str = r"C:\Tools\Other.exe";

/// Offsets another tool changed: the driver reads core 0, memory 0.
fn changed_outside(fake: &Fake) {
    fake.with(|d| {
        d.core.2 = 0;
        d.memory.2 = 0;
    });
}

/// The changes outside OpenBlade managed recorded, as native publishes them.
fn managed_external(step: &Value) -> Value {
    Value::Array(
        step["externalChanges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| match name.as_str().unwrap() {
                "Performance" => json!(0),
                "Fans" => json!(1),
                other => panic!("{other}"),
            })
            .collect(),
    )
}

/// What the native step left, against managed's recorded step: the writes,
/// the offsets the driver holds and the changes outside OpenBlade.
async fn assert_replayed(rig: &Rig, left: &Left, managed: &Value, n: u8, case: &str) {
    assert_step(left, managed, case);
    let status = observed(rig, n).await;
    assert_eq!(
        status["status"]["externalChanges"],
        managed_external(managed),
        "{case}: external"
    );
}

/// Offsets another tool changed while an application's rule is active. The
/// reconciliation that follows (another application's report, a lease
/// expiry, a startup's first report) pauses and marks Performance changed
/// outside OpenBlade, writes nothing and leaves the driver as it is, as
/// managed's state read does (`sameDriftThenOther` and the rows beside it,
/// replayed with an active dGPU so the lane reads the driver). The same
/// reconciliation over offsets that did not change applies as before.
#[tokio::test]
async fn offsets_another_tool_changed_pause_a_reconciliation_as_managed_does() {
    for (name, game, second, lease) in [
        ("sameThenOther", SAME, OTHER, false),
        ("sameDriftThenOther", SAME, OTHER, false),
        ("sameThenLease", SAME, OTHER, true),
        ("sameDriftThenLease", SAME, OTHER, true),
        ("gameDriftThenOther", GAME, OTHER, false),
    ] {
        let managed = steps("reconciles", name);
        let fake = Fake::new(0, 0);
        let rig = rig_at(tuned_rules(), 0);
        let lane = compose_active(&rig, &fake);
        let mut watch = Watch::new(&rig, &fake, &lane);
        let applied = report(&rig, 1, Some(game)).await;
        assert_eq!(applied["result"]["status"], 1, "{name}: {applied}");
        wired(&rig).await;
        watch.left().await;
        if name.contains("Drift") {
            changed_outside(&fake);
        }
        let reply = if lease {
            rig.runtime.expire_application_lease();
            tick(&rig).await;
            None
        } else {
            Some(report(&rig, 2, Some(second)).await)
        };
        let recorded = &managed[1];
        let left = watch.left().await;
        assert_replayed(&rig, &left, recorded, 2, name).await;
        // Managed pauses with its own text; native names the same pause.
        if let Some(reply) = reply {
            assert_eq!(
                reply["result"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("paused"),
                recorded["message"].as_str().unwrap().contains("paused"),
                "{name}: {reply}"
            );
        }
        rig.stop().await;
    }
}

/// A startup that applied the tuning, offsets that another tool changed, and
/// then an application's report: paused, nothing written.
#[tokio::test]
async fn a_report_after_a_startup_pauses_over_offsets_another_tool_changed() {
    let managed = steps("reconciles", "startupDriftThenGame");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), SILENT);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    report(&rig, 1, Some(GAME)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "gameReported"), 2, "game").await;
    rig.stop().await;
}

/// A round trip through battery overwrites the offsets another tool changed,
/// as managed's does (`driftedOverBatteryRoundTripGame`): battery relinquishes,
/// and the return writes the pair.
#[tokio::test]
async fn a_round_trip_through_battery_overwrites_offsets_another_tool_changed() {
    let managed = steps("reconciles", "driftedOverBatteryRoundTripGame");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    unplug(&rig);
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "powerToBattery"), 1, "battery").await;
    replug(&rig, FULL);
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "powerToPluggedIn"), 2, "back").await;
    rig.stop().await;
}

/// Battery saves Fixed fans, so its preset waits for their return to
/// Automatic and is not written. The GPU management is relinquished all the
/// same, as managed's `ApplyDesiredStateAsync` does before it looks at any
/// subsystem, and the return to external power applies the tuning again.
#[tokio::test]
async fn a_battery_preset_that_waits_still_relinquishes_the_gpu_management() {
    let fake = Fake::new(0, 0);
    let files = tuned_game();
    let mut document = files.document("profiles.json");
    document["profiles"]["battery"]["fans"] = json!(1);
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(OTHER)).await;
    wired(&rig).await;
    let left = watch.left().await;
    assert_eq!((left.gpu, left.offsets), (true, (125, 500)));
    assert_eq!(left.management, "Managed");
    unplug(&rig);
    tick(&rig).await;
    let left = watch.left().await;
    // The fans' own setters; no NVML write.
    assert_eq!(
        (left.firmware, left.gpu, left.offsets),
        (true, false, (125, 500))
    );
    assert_eq!(left.management, "Relinquished");
    {
        let state = rig.port.state.lock().unwrap();
        assert_eq!((state.selectors, state.fans), ([0; 2], [1; 2]));
    }
    replug(&rig, FULL);
    tick(&rig).await;
    let left = watch.left().await;
    assert_eq!((left.gpu, left.offsets), (true, (125, 500)));
    assert_eq!(left.management, "Managed");
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    rig.stop().await;
}

/// A battery preset before the unplug is reconciled returns the fans
/// OpenBlade owns and relinquishes the GPU management first, as every battery
/// preset does.
#[tokio::test]
async fn a_battery_preset_that_returns_owned_fans_relinquishes_the_gpu_management() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(OTHER)).await;
    wired(&rig).await;
    let reply = rig.request(fan_request(2, Some(1), 3700)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(watch.left().await.management, "Managed");
    unplug(&rig);
    let reply = rig.set(3, value(4, 1)).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":"Bounded thermal preset confirmed by independent paired readback."})
    );
    let left = watch.left().await;
    assert_eq!((left.gpu, left.offsets), (false, (125, 500)));
    assert_eq!(left.management, "Relinquished");
    {
        let state = rig.port.state.lock().unwrap();
        assert_eq!((state.selectors, state.fans), ([6; 2], [0; 2]));
    }
    rig.stop().await;
}

/// The pause lasts as long as the offsets match neither tuning, as managed's
/// does: it compares the prior and the new desired tuning, which no read, lease
/// expiry or resume replaces, so each reconciliation after another tool's
/// change pauses again (`sameDriftOtherSame`, `gameDriftOtherGame`).
#[tokio::test]
async fn the_pause_over_offsets_another_tool_changed_outlasts_each_reconciliation() {
    for (name, first, after) in [
        (
            "sameDriftOtherSame",
            SAME,
            [
                (OTHER, "otherReported"),
                (SAME, "sameReportedAgain"),
                (OTHER, "otherReportedAgain"),
            ],
        ),
        (
            "gameDriftOtherGame",
            GAME,
            [
                (OTHER, "otherReported"),
                (GAME, "gameReportedAgain"),
                (OTHER, "otherReportedAgain"),
            ],
        ),
    ] {
        let managed = steps("reconciles", name);
        let fake = Fake::new(0, 0);
        let rig = rig_at(tuned_rules(), 0);
        let lane = compose_active(&rig, &fake);
        let mut watch = Watch::new(&rig, &fake, &lane);
        report(&rig, 1, Some(first)).await;
        wired(&rig).await;
        watch.left().await;
        changed_outside(&fake);
        for (n, (path, label)) in after.into_iter().enumerate() {
            let reply = report(&rig, n as i64 + 2, Some(path)).await;
            let left = watch.left().await;
            let recorded = step(&managed, label);
            assert_replayed(&rig, &left, &recorded, n as u8 + 2, label).await;
            assert!(
                reply["result"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("paused"),
                "{name} {label}: {reply}"
            );
            // Nothing wrote the driver: the offsets are still another tool's.
            assert_eq!(left.offsets, (0, 0), "{name} {label}");
        }
        rig.stop().await;
    }
}

/// A lease expiry, an unchanged power source and a status observation after
/// the change: managed pauses at the lease and the report that follows, and at
/// the report after the unchanged source (`sameDriftLeaseGame`,
/// `sameDriftOtherPowerUnchangedSame`). A status observation is the one
/// difference: managed's state read marks Performance at once
/// (`sameDriftObserveOther`'s `observeDrifted`), and native reads no driver
/// for a status, so it marks at the report that follows, which pauses as
/// managed's does.
#[tokio::test]
async fn the_pause_survives_a_lease_an_unchanged_source_and_a_status_observation() {
    // The lease expiry, then another application's report.
    let managed = steps("reconciles", "sameDriftLeaseGame");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    rig.runtime.expire_application_lease();
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "leaseExpired"), 2, "lease").await;
    report(&rig, 2, Some(GAME)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "gameReported"), 3, "game").await;
    rig.stop().await;

    // An unchanged power source between the reports.
    let managed = steps("reconciles", "sameDriftOtherPowerUnchangedSame");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "otherReported"), 2, "other").await;
    replug(&rig, FULL);
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(
        &rig,
        &left,
        &step(&managed, "powerUnchanged"),
        3,
        "unchanged",
    )
    .await;
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_replayed(
        &rig,
        &left,
        &step(&managed, "sameReportedAgain"),
        4,
        "again",
    )
    .await;
    rig.stop().await;

    // A status observation first: the named deviation, then the same pause.
    let managed = steps("reconciles", "sameDriftObserveOther");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    let status = observed(&rig, 2).await;
    let left = watch.left().await;
    let recorded = step(&managed, "observeDrifted");
    assert_step(&left, &recorded, "observeDrifted");
    assert_eq!(managed_external(&recorded), json!([0]));
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "otherReported"), 3, "other").await;
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_replayed(
        &rig,
        &left,
        &step(&managed, "sameReportedAgain"),
        4,
        "again",
    )
    .await;
    rig.stop().await;
}

/// Offsets another tool changed while the machine was in low power
/// (`sameDriftOverLowPowerOther`): the first reconciliation after the resume
/// compares them, as managed's does. The resume withdraws the lane's
/// confirmation of the offsets, which the recorder's fake device does not
/// model (managed's `InvalidateGpuClockOffsetConfirmation`,
/// `WindowsVerifiedBladeDeviceProvider` 2154-2176 and 2250-2326); native's
/// real lane does, and the comparison does not depend on it. The tick after
/// the resume is no power change either, so it carries no resume flag: the
/// resume-hold leg (`thermal_drift`'s `a_resume_creates_no_hold_for_offsets_alone`)
/// is covered by its tracker test.
#[tokio::test]
async fn offsets_another_tool_changed_in_low_power_pause_the_reconciliation_after_the_resume() {
    let managed = steps("reconciles", "sameDriftOverLowPowerOther");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    suspend(&rig);
    changed_outside(&fake);
    resume(&rig);
    tick(&rig).await;
    let left = watch.left().await;
    let recorded = step(&managed, "resumeUnchangedDrifted");
    assert_step(&left, &recorded, "resume");
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "otherReported"), 2, "other").await;
    // And the next one.
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_eq!(
        (left.firmware, left.gpu, left.offsets),
        (false, false, (0, 0))
    );
    rig.stop().await;
}

/// The deferred resume over offsets another tool changed
/// (`resumeUnchangedAfterDeferral` with the drift): the report that low power
/// deferred is replayed at the resume (a lifecycle replay with no power
/// change, so with no resume flag), and the
/// comparison pauses it as it pauses every other reconciliation: nothing is
/// written and Performance is marked, where over offsets nobody changed it
/// applies the pair (`a_lease_expiry_and_a_deferred_resume_write_the_pair...`,
/// the lifecycle tick's existing divergence). The resume leaves the pause as
/// the next report finds it.
#[tokio::test]
async fn a_deferred_resume_over_offsets_another_tool_changed_pauses() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    suspend(&rig);
    changed_outside(&fake);
    report(&rig, 2, Some(OTHER)).await;
    resume(&rig);
    tick(&rig).await;
    let left = watch.left().await;
    assert_eq!(
        (left.firmware, left.gpu, left.offsets),
        (false, false, (0, 0))
    );
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_eq!(
        (left.firmware, left.gpu, left.offsets),
        (false, false, (0, 0))
    );
    rig.stop().await;
}

/// Offsets the device does not report are not a change
/// (`sameNullOffsetsOther`): the lane reads none for offsets outside the
/// envelope, and the reconciliation applies the tuning as managed does.
#[tokio::test]
async fn offsets_the_device_does_not_report_do_not_pause_a_reconciliation() {
    let managed = steps("reconciles", "sameNullOffsetsOther");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    // Core 450 is outside the envelope (maximum 400): no offsets are read.
    fake.with(|d| d.core.2 = 450);
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "otherReported"), 2, "other").await;
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_replayed(
        &rig,
        &left,
        &step(&managed, "sameReportedAgain"),
        3,
        "again",
    )
    .await;
    rig.stop().await;
}

/// A profile save that changes the active rule's preset, with the offsets
/// unchanged, stores and pauses in managed (`sameProfileSaved`: it publishes
/// the new intent before it compares, so its own preset change reads as
/// drift), where native's save compares OpenBlade's own confirmed state and
/// applies the new preset and the tuning: a named deviation of the save path,
/// not of reconciliations, which the rows above replay. Over offsets another
/// tool changed both pause (`a_profile_save_over_offsets_another_tool_changed_pauses`).
#[tokio::test]
async fn a_profile_save_applies_the_new_preset_where_managed_pauses() {
    let managed = steps("reconciles", "sameProfileSaved");
    let recorded = step(&managed, "profileSaved");
    assert_eq!(recorded["performanceWrites"], 0);
    assert_eq!(managed_external(&recorded), json!([0]));
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    let mut document = rig.files.document("profiles.json");
    document["profiles"]["applicationProfiles"][1]["overrides"]["pluggedIn"]["performance"] =
        json!(wire("Silent"));
    let stored = rig.request(update(8, &document["profiles"])).await;
    assert_eq!(stored["result"]["status"], 1, "{stored}");
    let left = watch.left().await;
    assert!(left.firmware, "the new preset is applied");
    assert_eq!(left.performance, wire("Silent"));
    rig.stop().await;
}

/// A round trip through battery with the preset and the offsets both changed
/// meanwhile (`driftedOverBatteryRoundTrip`): the return pauses over the
/// preset, writes nothing and leaves the management relinquished, as managed's
/// does.
#[tokio::test]
async fn a_return_from_battery_over_a_changed_preset_and_offsets_pauses() {
    let managed = steps("reconciles", "driftedOverBatteryRoundTrip");
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    unplug(&rig);
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "powerToBattery"), 1, "battery").await;
    rig.port.state.lock().unwrap().selectors = [SILENT; 2];
    changed_outside(&fake);
    replug(&rig, FULL);
    tick(&rig).await;
    // The status reads the preset that moved.
    observed(&rig, 3).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&managed, "powerToPluggedIn"), 4, "back").await;
    rig.stop().await;
}

/// Native writes the pair at a lease expiry and at a deferred resume, where
/// managed writes nothing (`leaseExpired` and `resumeUnchangedAfterDeferral`
/// in the lifecycle rows): the existing divergences of the lifecycle tick,
/// which now also write NVML when the tuning has to be applied again.
#[tokio::test]
async fn a_lease_expiry_and_a_deferred_resume_write_the_pair_where_managed_writes_nothing() {
    let managed = steps("reconciles", "lifecycle");
    for name in ["leaseExpired", "resumeUnchangedAfterDeferral"] {
        let recorded = step(&managed, name);
        assert_eq!(recorded["performanceWrites"], 0, "{name}");
        assert_eq!(recorded["gpuWrites"], 0, "{name}");
        let fake = Fake::new(0, 0);
        let rig = rig_at(tuned_game(), 0);
        let lane = compose(&rig, &fake, Arc::default());
        let mut watch = Watch::new(&rig, &fake, &lane);
        report(&rig, 1, Some(GAME)).await;
        wired(&rig).await;
        watch.left().await;
        if name == "leaseExpired" {
            rig.runtime.expire_application_lease();
            tick(&rig).await;
        } else {
            suspend(&rig);
            report(&rig, 2, Some(OTHER)).await;
            resume(&rig);
            tick(&rig).await;
        }
        let left = watch.left().await;
        assert!(left.firmware && left.gpu, "{name}");
        assert_eq!((left.performance, left.offsets), (1, (125, 500)), "{name}");
        rig.stop().await;
    }
}

/// The remaining recorded rows, where an unchanged class, a preset moved
/// outside OpenBlade and a startup observation write nothing, and a profile
/// save only stores. Native matches each, with an active dGPU.
#[tokio::test]
async fn managed_rows_that_write_nothing_replay_with_an_active_dgpu() {
    let lifecycle = steps("reconciles", "lifecycle");
    let preset = steps("reconciles", "presetDrifted");
    let startup = steps("reconciles", "startup");
    let saved = steps("reconciles", "profileSaved");
    assert_eq!(step(&lifecycle, "powerUnchanged")["performanceWrites"], 0);
    assert_eq!(step(&preset, "powerUnchanged")["performanceWrites"], 0);
    assert_eq!(step(&startup, "observeDrifted")["gpuWrites"], 0);
    assert_eq!(step(&saved, "profileSaved")["performanceWrites"], 0);

    // An unchanged power class, then the preset moved outside OpenBlade.
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    replug(&rig, FULL);
    tick(&rig).await;
    let left = watch.left().await;
    assert_replayed(
        &rig,
        &left,
        &step(&lifecycle, "powerUnchanged"),
        1,
        "unchanged",
    )
    .await;
    rig.port.state.lock().unwrap().selectors = [SILENT; 2];
    replug(&rig, FULL);
    tick(&rig).await;
    // The status reads the preset that moved.
    observed(&rig, 3).await;
    let left = watch.left().await;
    assert_replayed(&rig, &left, &step(&preset, "powerUnchanged"), 2, "preset").await;
    rig.stop().await;

    // A startup, then the offsets change and are observed.
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), SILENT);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    observed(&rig, 1).await;
    let left = watch.left().await;
    let recorded = step(&startup, "observeDrifted");
    assert_step(&left, &recorded, "observed");
    // Managed's state read marks Performance changed outside OpenBlade at
    // once; native reads no driver for a status, so the next reconciliation
    // marks it (`offsets_another_tool_changed_pause_a_reconciliation_as_managed_does`).
    assert_eq!(managed_external(&recorded), json!([0]));
    let status = observed(&rig, 4).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    // The saved plugged-in tuning changes with no application active: stored.
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    profiles["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":150,"memoryMegahertz":600}});
    let stored = rig.request(update(8, &profiles)).await;
    assert_eq!(stored["result"]["status"], 0, "{stored}");
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu);
    rig.stop().await;
}

/// Fans go first when the saved intent returns manual fans to Automatic, and
/// the fan step decides the drift from the same intent as the performance
/// step does: here a saved tuning leaves the fan handback a native recipe
/// (Fixed fans under a Balanced destination), and the preset another tool
/// moved is the one the application's end selects. The reconciliation hands
/// the fans back and is not paused, and its reply does not say the saved
/// performance intent was left unapplied, as the following performance step
/// applies it.
#[tokio::test]
async fn fans_first_hands_back_beside_a_saved_tuning() {
    let fake = Fake::new(0, 0);
    let files = files_with_game(json!({"pluggedIn":{"performance":1,"fans":1}}));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["performance"] = json!(2);
    document["profiles"]["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 2);
    let lane = compose(&rig, &fake, Arc::default());
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    // Performance outside OpenBlade, manual fans kept.
    moved(&rig, 2, 1);
    let status = observe(&rig, 1).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    let before = writes(&rig);
    let reply = report(&rig, 2, Some(OTHER)).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(!message.contains("paused"), "{reply}");
    assert!(!message.contains("was not applied"), "{reply}");
    assert!(writes(&rig) > before, "the fan handback ran: {reply}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2], "{reply}");
    let status = observe(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// The fan step may be the one that decides the drift (fans go first), so it
/// looks at the GPU offsets too: offsets another tool changed pause the fan
/// handback and the performance step alike, and nothing is written.
#[tokio::test]
async fn fans_first_pauses_over_offsets_another_tool_changed() {
    let fake = Fake::new(0, 0);
    let files = files_with_game(json!({"pluggedIn":{"performance":1,"fans":1}}));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["performance"] = json!(2);
    document["profiles"]["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    let rig = rig_at(files, 2);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2]);
    changed_outside(&fake);
    let reply = report(&rig, 2, Some(OTHER)).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.contains("paused"), "{reply}");
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu, "{reply}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2], "{reply}");
    assert_eq!(left.offsets, (0, 0));
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    rig.stop().await;
}

/// Saved rules for a reconciliation that runs fans after performance: the
/// power profile's preset 2 with a tuning, and the Game rule's fan intent.
fn fans_rules() -> MemoryFiles {
    let files = files_with_game(json!({"pluggedIn":{"performance":1,"fans":1}}));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["performance"] = json!(2);
    document["profiles"]["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}

/// Holds the next clock-offset query until its caller has given it up: the
/// caller blocks its mailbox job until the call ends or is abandoned, so the
/// first job to retire behind the held query releases it, and goes on only
/// once it has ended. The flag says that this happened.
fn stall_the_next_query(rig: &Rig, fake: &Fake, lane: &Arc<Lane>) -> Arc<AtomicBool> {
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.query_hold = Some(hold));
    let released = Arc::new(AtomicBool::new(false));
    let (fake, lane, done) = (fake.clone(), lane.clone(), released.clone());
    let release = std::sync::Mutex::new(Some(release));
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        if fake.with(|d| d.query_hold.is_some()) {
            return;
        }
        let Some(release) = release.lock().unwrap().take() else {
            return;
        };
        release.send(()).unwrap();
        // The lane runs one call at a time, so this one follows the held one.
        assert!(matches!(
            lane.call_for_tests(|m| m.state()),
            Called::Done(_)
        ));
        done.store(true, Ordering::Release);
    }));
    released
}

/// A lane that could not look at the offsets the reconciliation compares gives
/// no verdict, so neither step writes: the observation outlives its budget and
/// the query returns only then, before the fan step reaches its own fence, which
/// would otherwise let it write beside the performance step's refusal. Both
/// steps reply with the thermal fence's message and nothing is marked, and the
/// next reconciliation looks afresh.
#[tokio::test]
async fn a_stalled_observation_refuses_both_steps_and_the_fans_do_not_write() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let rig = rig_at(fans_rules(), 2);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    rig.get().await;
    wired(&rig).await;
    watch.left().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0]);
    changed_outside(&fake);
    let released = stall_the_next_query(&rig, &fake, &lane);
    let reply = report(&rig, 1, Some(GAME)).await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    assert!(released.load(Ordering::Acquire), "the query was never held");
    let message = reply["result"]["message"].as_str().unwrap();
    // Both steps reply with the fence's message, which the reply joins once.
    assert!(
        message.contains(crate::installed::readiness::thermal_mutation::PENDING_OTHER),
        "{message}"
    );
    assert!(!message.contains("changed outside OpenBlade"), "{message}");
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu, "{message}");
    assert_eq!(left.offsets, (0, 0));
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0], "{message}");
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    // The query ended: the next reconciliation sees the offsets and pauses.
    assert!(!fenced(&rig, CALL_BUDGET));
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu);
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0]);
    let status = observed(&rig, 3).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    rig.stop().await;
}

/// An explicit `setGpuClockTuning` that is confirmed ends the pause at once,
/// as managed's confirmed scoped intent does: the status shows no change
/// outside OpenBlade, and the reports after it compare with the new offsets.
#[tokio::test]
async fn an_explicit_tuning_ends_the_pause_over_offsets_another_tool_changed() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu);
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    let reply = rig
        .request(json!({"operation":"setGpuClockTuning","version":94,"requestId":"aaaaaaaa-bbbb-cccc-eeee-000000000077","value":{"enabled":true,"offsets":{"coreMegahertz":100,"memoryMegahertz":400}},"lifetime":0}))
        .await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let left = watch.left().await;
    assert_eq!((left.gpu, left.offsets), (true, (100, 400)));
    let status = observed(&rig, 3).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    // The offsets are OpenBlade's again: the next report does not pause.
    report(&rig, 3, Some(SAME)).await;
    let left = watch.left().await;
    assert_eq!(left.offsets, (100, 400));
    let status = observed(&rig, 4).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// A GPU half whose submission outlives its step and lands is OpenBlade's own
/// write: the report that follows, with nothing changed outside, is not
/// paused over it (`submitted.gpu`). The Game rule's tuning is submitted at
/// the report and held until its budget passes.
#[tokio::test]
async fn a_dropped_submission_that_lands_is_not_a_change_outside_openblade() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let rig = rig_at(two_tunings(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(OTHER)).await;
    wired(&rig).await;
    watch.left().await;
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    report(&rig, 2, Some(GAME)).await;
    assert!(fenced(&rig, Duration::ZERO));
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = watch.left().await;
    assert_eq!(left.offsets, (100, 400), "the submission landed");
    tick(&rig).await;
    // Nothing changed outside OpenBlade: the next report applies.
    report(&rig, 3, Some(OTHER)).await;
    let left = watch.left().await;
    assert_eq!(left.offsets, (125, 500));
    assert!(left.gpu, "the report applied its tuning");
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// The same landed submission, then another tool changes the offsets: that
/// does pause, as it does over any offsets OpenBlade manages.
#[tokio::test]
async fn a_change_after_a_dropped_submission_landed_still_pauses() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    // On battery OpenBlade relinquishes the offsets; the return submits the
    // pair again, and that submission outlives the step.
    unplug(&rig);
    tick(&rig).await;
    watch.left().await;
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    replug(&rig, FULL);
    tick(&rig).await;
    assert!(fenced(&rig, Duration::ZERO));
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = watch.left().await;
    assert_eq!(left.offsets, (125, 500), "the submission landed");
    tick(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    report(&rig, 2, Some(OTHER)).await;
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu, "nothing is written over them");
    assert_eq!(left.offsets, (0, 0));
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    rig.stop().await;
}

/// A profile save that changes the active rule's preset over offsets another
/// tool changed pauses and writes nothing, as managed's save does
/// (`sameProfileSaved` pauses over its own preset change too, so the two agree
/// here though not with the offsets unchanged).
#[tokio::test]
async fn a_profile_save_over_offsets_another_tool_changed_pauses() {
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_rules(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(SAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    let mut document = rig.files.document("profiles.json");
    document["profiles"]["applicationProfiles"][1]["overrides"]["pluggedIn"]["performance"] =
        json!(wire("Silent"));
    let stored = rig.request(update(8, &document["profiles"])).await;
    assert_eq!(stored["result"]["status"], 0, "{stored}");
    assert!(
        stored["result"]["message"]
            .as_str()
            .unwrap()
            .contains("paused because the setting changed outside OpenBlade"),
        "{stored}"
    );
    let left = watch.left().await;
    assert!(!left.firmware && !left.gpu, "{stored}");
    assert_eq!(left.offsets, (0, 0));
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([0]), "{status}");
    rig.stop().await;
}

/// `offsetsDrifted.powerUnchanged`: the reconciliation at an unchanged source
/// over offsets another tool changed writes nothing, as managed's does. The
/// recorded row also marks Performance, because managed's state read marks
/// the offsets before the reconciliation; native marks them at the next
/// reconciliation that compares them, so here nothing is marked yet.
#[tokio::test]
async fn an_unchanged_source_over_changed_offsets_writes_nothing_and_marks_nothing_yet() {
    let managed = steps("reconciles", "offsetsDrifted");
    let recorded = step(&managed, "powerUnchanged");
    assert_eq!(managed_external(&recorded), json!([0]));
    let fake = Fake::new(0, 0);
    let rig = rig_at(tuned_game(), 0);
    let lane = compose_active(&rig, &fake);
    let mut watch = Watch::new(&rig, &fake, &lane);
    report(&rig, 1, Some(GAME)).await;
    wired(&rig).await;
    watch.left().await;
    changed_outside(&fake);
    replug(&rig, FULL);
    tick(&rig).await;
    let left = watch.left().await;
    assert_eq!(
        (left.firmware, left.gpu),
        (
            recorded["performanceWrites"].as_u64().unwrap() > 0,
            recorded["gpuWrites"].as_u64().unwrap() > 0
        )
    );
    assert_eq!(left.offsets, (0, 0));
    let status = observed(&rig, 2).await;
    assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
    rig.stop().await;
}

/// Two contexts with different tunings: the power profile's 125/500 and the
/// Game rule's 100/400.
fn two_tunings() -> MemoryFiles {
    let files = files_with_game(
        json!({"pluggedIn":{"performance":2,"gpuClockTuning":{"enabled":true,"offsets":{"coreMegahertz":100,"memoryMegahertz":400}}}}),
    );
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}
