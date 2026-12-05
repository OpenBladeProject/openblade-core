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
        .request(json!({"operation":"reapplyChangedSettings","version":92,"requestId":format!("ffffffff-bbbb-cccc-dddd-{n:012}")}))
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
/// GPU alone (`reapply`). Native reads no driver offsets for its drift (a
/// status publishes the last call's confirmation), so offsets alone are no
/// changed setting and nothing is reapplied; a preset changed outside
/// OpenBlade is, and applies with the tuning.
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
