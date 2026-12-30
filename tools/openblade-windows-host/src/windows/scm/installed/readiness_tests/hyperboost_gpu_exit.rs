//! The GPU half of an explicit HyperBoost exit (`thermal_gpu::Half::Deferred`):
//! the saved GPU clock tuning is restored with the saved destination, as
//! managed's restore applies it after its firmware exit. No GPU call
//! precedes the exit's rows: the half is decided and submitted in one call
//! after the firmware readback confirmed the destination
//! (`thermal_gpu::Half::Deferred`). A refused, failed, unstarted or
//! abandoned GPU half is managed's not-fully-restored reply after the
//! firmware exit, and an uncertain one fences every thermal writer without
//! replay. Every NVML call is scripted.
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Activity, Called, Management, RZ09_0581, State, Worker, fake::Fake,
};
use crate::installed::readiness::tests::mutation::gpu_clock_tuning::{fenced, observed};
use crate::installed::readiness::thermal_gpu::{Backend, CALL_BUDGET, Lane};
use crate::installed::readiness::thermal_mutation::PENDING_PERFORMANCE;
use openblade_domain::profile_set::model::GpuClockOffsets;
use std::sync::mpsc;

const EXIT_VECTORS: &str =
    include_str!("../../../../../tests/data/hyperboost-gpu-exit-vectors.json");
const NOT_RESTORED: &str =
    "HyperBoost is off, but the prior performance or fan intent was not fully restored.";
const NO_RETRY: &str = "OpenBlade will not retry an indeterminate write.";

/// Saved Balanced on both adapters, with enabled tuning 125/500 plugged in.
fn tuned_files() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles_document(
        1,
        None,
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}}),
    );
    files
}

/// A rig in HyperBoost on a full adapter over `files`, with GPU clock tuning
/// over `fake` whose dGPU activity read `activity` builds on the worker from
/// the rig.
fn rig_with<F>(
    files: MemoryFiles,
    fake: &Fake,
    activity: impl FnOnce(&Rig) -> F,
) -> (Rig, Arc<Lane>)
where
    F: FnOnce() -> Activity + Send + 'static,
{
    let rig = rig_at(7, 0, FULL, files);
    let (driver, activity) = (fake.clone(), activity(&rig));
    let worker =
        Worker::spawn(move || Management::new(Box::new(driver) as Backend, activity(), RZ09_0581))
            .unwrap();
    let lane = Arc::new(Lane::new(worker));
    rig.runtime.compose_gpu(lane.clone());
    (rig, lane)
}

/// Whose dGPU is active, so every read queries the driver as managed's fake
/// reports the confirmed offsets.
fn active() -> impl FnOnce() -> Activity + Send + 'static {
    || -> Activity { Box::new(|| Some(true)) }
}

/// A rig in HyperBoost with tuning 125/500 saved and the dGPU active.
fn rig_in_hyperboost(fake: &Fake) -> (Rig, Arc<Lane>) {
    rig_with(tuned_files(), fake, |_| active())
}

/// Leaves the management Managed with 125/500 confirmed, as managed's
/// stored override left it before the entry.
fn manage(lane: &Lane) {
    let Called::Done(Ok(_)) = lane.call_for_tests(|m| {
        m.set(
            GpuClockOffsets {
                core_megahertz: 125,
                memory_megahertz: 500,
            },
            true,
        )
    }) else {
        panic!("the managed offsets");
    };
}

/// Firmware and driver changed outside OpenBlade while HyperBoost ran: the
/// driver reads core 0, memory 0.
fn reset_outside(fake: &Fake) {
    fake.with(|d| {
        d.core.2 = 0;
        d.memory.2 = 0;
    });
}

fn state(lane: &Lane) -> State {
    let Called::Done(state) = lane.call_for_tests(|m| m.state()) else {
        panic!("the management state");
    };
    state
}

/// Recorded by `ServiceControlRuntimeTests.NativeHyperBoostGpuExitVectors`:
/// each managed row replays on the native dispatcher from the same saved
/// Balanced intent with tuning 125/500 and the same GPU state, and matches
/// its status, firmware destination, NVML writes, driver offsets and
/// management state, except for one deviation, asserted literally:
///
/// - refusedRange: managed also sets its HyperBoost journal safety block,
///   which blocks later writes. Native keeps no such journal and fences only
///   an uncertain GPU submission, so writes stay admitted.
///
/// Managed counts its exit as one HyperBoost call; native writes the saved
/// destination's Balanced pair.
#[tokio::test]
async fn managed_gpu_exit_vectors_replay_through_the_dispatcher() {
    let vectors: Value = serde_json::from_str(EXIT_VECTORS).unwrap();
    let rows = vectors["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let fake = Fake::new(0, 0);
        let (rig, lane) = rig_in_hyperboost(&fake);
        manage(&lane);
        if name != "match" {
            reset_outside(&fake);
        }
        match name {
            "match" | "gpuOnly" => {}
            // The driver's core range no longer contains 125.
            "refusedRange" => fake.with(|d| d.core.1 = 100),
            "uncertain" => fake.with(|d| {
                d.sets_fail = true;
                d.storing_failures = 1;
                d.lose_on_set = true;
            }),
            other => panic!("unexpected row {other}"),
        }
        let sets = fake.sets();
        let result = rig.hyperboost(1, false).await;
        assert_eq!(
            result["result"],
            json!({"status":row["status"],"message":row["message"]}),
            "{name}"
        );
        assert_eq!(row["hyperBoostWrites"], 1, "{name}");
        assert_eq!(row["performanceWrites"], 0, "{name}");
        assert_eq!(setters(&rig).len(), 2, "{name}");
        assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2], "{name}");
        assert_eq!(row["performance"], "Balanced", "{name}");
        assert_eq!(row["hyperBoostActive"], false, "{name}");
        // Managed counts completed GPU writes; its failed call is the
        // uncertain row's. A match or a refused range reaches no NVML set.
        assert_eq!(row["gpuWrites"], u8::from(name == "gpuOnly"), "{name}");
        assert_eq!(
            fake.sets() > sets,
            matches!(name, "gpuOnly" | "uncertain"),
            "{name}"
        );
        // Managed's device confirms no offsets after the uncertain write;
        // the management state below says the same of native.
        if let Some(offsets) = row["offsets"].as_object() {
            let offsets = (
                offsets["coreMegahertz"].as_i64().unwrap() as i32,
                offsets["memoryMegahertz"].as_i64().unwrap() as i32,
            );
            assert_eq!(fake.current(), offsets, "{name}");
        }
        assert_eq!(
            format!("{:?}", state(&lane)),
            row["gpuManagement"].as_str().unwrap(),
            "{name}"
        );
        // The status publishes the offsets the exit's GPU half left
        // confirmed, and none after the uncertain write.
        let published =
            observed(&rig).await["status"]["confirmedState"]["gpuClockOffsets"]["current"].clone();
        assert_eq!(published, row["offsets"], "{name}");
        let blocked = fenced(&rig, CALL_BUDGET);
        assert_eq!(
            blocked,
            row["writesBlocked"].as_bool().unwrap() && name != "refusedRange",
            "{name}"
        );
        rig.stop().await;
    }
}

/// Managed's restore returns before its fan half when the performance half did
/// not complete, the GPU included: a refused tuning leaves saved manual fans
/// unwritten, and a restored one is followed by them.
#[tokio::test]
async fn saved_manual_fans_follow_only_a_restored_gpu_half() {
    for refused in [true, false] {
        let fake = Fake::new(0, 0);
        let files = tuned_files();
        let mut document = files.document("profiles.json");
        document["profiles"]["pluggedIn"]["fans"] = json!(1);
        document["profiles"]["pluggedIn"]["fanControl"] =
            crate::installed::readiness::thermal_storage::legacy_fan(1);
        files.put("profiles.json", document);
        files.commit_configuration();
        let (rig, lane) = rig_with(files, &fake, |_| active());
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        manage(&lane);
        reset_outside(&fake);
        if refused {
            // The driver's core range no longer contains 125.
            fake.with(|d| d.core.1 = 100);
        }
        let result = rig.hyperboost(1, false).await;
        let message = result["result"]["message"].as_str().unwrap();
        let fans = rig.port.state.lock().unwrap().fans;
        if refused {
            assert_eq!(result["result"]["status"], 3, "{result}");
            assert!(message.starts_with(NOT_RESTORED), "{message}");
            assert_eq!(fans, [0; 2]);
            assert_eq!(setters(&rig).len(), 2);
        } else {
            assert_eq!(
                result["result"],
                json!({"status":1,"message":"HyperBoost is off and the prior Balanced performance and fan intent is restored."}),
            );
            assert_eq!(fans, [1; 2]);
            assert_eq!(fake.current(), (125, 500));
        }
        rig.origin.stop();
        rig.stop().await;
    }
}

/// No NVML set precedes the firmware readback: an exit whose readback does
/// not confirm the destination leaves its row unsettled and submits no GPU
/// call after it; nothing is replayed.
#[tokio::test]
async fn an_unconfirmed_exit_submits_no_gpu_call() {
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_in_hyperboost(&fake);
    manage(&lane);
    reset_outside(&fake);
    rig.port.state.lock().unwrap().mismatch = true;
    let sets = fake.sets();
    let result = rig.hyperboost(1, false).await;
    assert_eq!(
        result["result"],
        json!({"status":2,"message":PENDING}),
        "{result}"
    );
    assert_eq!(setters(&rig).len(), 2);
    assert_eq!(fake.sets(), sets);
    assert_eq!(fake.current(), (0, 0));
    let retry = rig.hyperboost(2, false).await;
    assert_eq!(retry["result"]["status"], 2, "{retry}");
    assert_eq!(setters(&rig).len(), 2);
    assert_eq!(fake.sets(), sets);
    rig.stop().await;
}

/// A GPU-only setter that outlasts the request is replied indeterminate
/// after the confirmed exit, and fences every thermal writer until it ends
/// on the worker; nothing is replayed.
#[tokio::test]
async fn an_abandoned_gpu_half_is_indeterminate_and_fences_writes() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_in_hyperboost(&fake);
    manage(&lane);
    reset_outside(&fake);
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let started = std::time::Instant::now();
    let result = rig.hyperboost(1, false).await;
    assert!(started.elapsed() < Duration::from_secs(6), "{result}");
    assert_eq!(
        result["result"],
        json!({"status":3,"message":format!("{NOT_RESTORED} Performance write is indeterminate: GPU clock tuning did not finish within its budget. {NO_RETRY}")}),
        "{result}"
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert_eq!(hyperboost_active(&rig.get().await), false);
    // While it runs no thermal writer reaches firmware.
    assert!(fenced(&rig, Duration::ZERO));
    let firmware = setters(&rig);
    let reply = rig.set(2, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(
        reply["result"]["message"],
        format!("Performance override intent was stored. Hardware result: {PENDING_PERFORMANCE}"),
        "{reply}"
    );
    assert_eq!(setters(&rig), firmware);
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    // It ended on the worker, which recorded what the driver holds.
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(state(&lane), State::Managed);
    rig.stop().await;
}

/// The firmware setters the rig's port has sent.
fn sent_setters(port: &StdMutex<crate::discovery::performance::mutation_fixture::State>) -> usize {
    port.lock()
        .unwrap()
        .sent
        .iter()
        .filter(|(class, command, _, _)| (*class, *command) == (13, 2))
        .count()
}

/// No GPU call precedes the exit's firmware rows: every dGPU activity read
/// of the exit, which each driver query of its GPU half takes, finds both
/// firmware setters sent, and the GPU-only setter follows.
#[tokio::test]
async fn the_exit_makes_no_gpu_call_before_its_rows() {
    let fake = Fake::new(0, 0);
    let reads = Arc::new(StdMutex::new(Vec::new()));
    let (rig, lane) = rig_with(tuned_files(), &fake, |rig| {
        let (port, reads) = (rig.port.state.clone(), reads.clone());
        move || -> Activity {
            Box::new(move || {
                reads.lock().unwrap().push(sent_setters(&port));
                Some(true)
            })
        }
    });
    manage(&lane);
    reset_outside(&fake);
    reads.lock().unwrap().clear();
    let sets = fake.sets();
    let result = rig.hyperboost(1, false).await;
    assert_eq!(result["result"]["status"], 1, "{result}");
    let reads = reads.lock().unwrap().clone();
    assert!(!reads.is_empty());
    assert!(reads.iter().all(|setters| *setters == 2), "{reads:?}");
    assert!(fake.sets() > sets);
    assert_eq!(fake.current(), (125, 500));
    rig.stop().await;
}

/// A GPU half whose first read hangs past its budget: the firmware has
/// already exited, so the exit replies managed's not-fully-restored
/// indeterminate reply and fences every thermal writer until the call ends
/// on the worker. Nothing is replayed: a retry finds HyperBoost off and
/// writes nothing.
#[tokio::test]
async fn a_hung_gpu_read_after_the_exit_is_not_fully_restored() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let hold = Arc::new(StdMutex::new(None::<mpsc::Receiver<()>>));
    let (rig, lane) = rig_with(tuned_files(), &fake, |_| {
        let hold = hold.clone();
        move || -> Activity {
            Box::new(move || {
                if let Some(hold) = hold.lock().unwrap().take() {
                    let _ = hold.recv();
                }
                Some(true)
            })
        }
    });
    manage(&lane);
    let sets = fake.sets();
    let (release, held) = mpsc::channel();
    *hold.lock().unwrap() = Some(held);
    let result = rig.hyperboost(1, false).await;
    assert_eq!(
        result["result"],
        json!({"status":3,"message":format!("{NOT_RESTORED} Performance write is indeterminate: GPU clock tuning did not finish within its budget. {NO_RETRY}")}),
        "{result}"
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert_eq!(setters(&rig).len(), 2);
    assert!(fenced(&rig, Duration::ZERO));
    let retry = rig.hyperboost(2, false).await;
    assert_eq!(
        retry["result"],
        json!({"status":1,"message":"HyperBoost is already off."}),
        "{retry}"
    );
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fenced(&rig, CALL_BUDGET));
    // The held call found its tuning matching and wrote nothing.
    assert_eq!(fake.sets(), sets);
    assert_eq!(setters(&rig).len(), 2);
    assert_eq!(state(&lane), State::Managed);
    rig.stop().await;
}

/// A slow device paces the exit's rows, and the pace reserves nothing for
/// the GPU-only half: the firmware exits, and the half runs on what remains
/// of the request, which here leaves it time to restore the tuning.
#[tokio::test]
async fn a_slow_device_exits_with_a_gpu_only_half() {
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_in_hyperboost(&fake);
    manage(&lane);
    reset_outside(&fake);
    let sets = fake.sets();
    rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(290));
    let result = rig.hyperboost(1, false).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(
        result["result"],
        json!({"status":1,"message":"HyperBoost is off and the prior Balanced performance and fan intent is restored."}),
        "{result}"
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert!(fake.sets() > sets);
    assert_eq!(fake.current(), (125, 500));
    rig.stop().await;
}

/// Saved Balanced on both adapters, with no tuning.
fn untuned_files() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles_document(1, None, Value::Null);
    files
}

/// An exit without saved tuning relinquishes management only after its
/// firmware exit is confirmed: an unconfirmed exit leaves it managed.
#[tokio::test]
async fn an_exit_without_tuning_relinquishes_only_after_the_firmware_exit() {
    for confirmed in [false, true] {
        let fake = Fake::new(0, 0);
        let (rig, lane) = rig_with(untuned_files(), &fake, |_| active());
        manage(&lane);
        rig.port.state.lock().unwrap().mismatch = !confirmed;
        let result = rig.hyperboost(1, false).await;
        let (status, relinquished) = if confirmed {
            (1, State::Relinquished)
        } else {
            (2, State::Managed)
        };
        assert_eq!(result["result"]["status"], status, "{result}");
        assert_eq!(setters(&rig).len(), 2);
        assert_eq!(state(&lane), relinquished, "{confirmed}");
        rig.stop().await;
    }
}

/// A saved tuning managed `IsWellFormed` refuses does not hold the exit:
/// the firmware exits, and the GPU half replies managed's unsupported value
/// after it, with no GPU call.
#[tokio::test]
async fn a_malformed_tuning_fails_after_the_firmware_exit() {
    let files = MemoryFiles::default();
    files.profiles_document(1, None, json!({"enabled":true,"offsets":null}));
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_with(files, &fake, |_| active());
    manage(&lane);
    let sets = fake.sets();
    let result = rig.hyperboost(1, false).await;
    assert_eq!(
        result["result"],
        json!({"status":3,"message":format!("{NOT_RESTORED} Performance value is not supported by the verified capability table. {NO_RETRY}")}),
        "{result}"
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert_eq!(fake.sets(), sets);
    assert_eq!(state(&lane), State::Managed);
    rig.stop().await;
}

/// A GPU half whose first read hangs past its budget, with the tuning reset
/// outside OpenBlade: the exit replies indeterminate after its firmware
/// exit, and the call it abandoned submits no setter once released, as
/// managed cancels before the NVIDIA write. The cancel leaves the driver
/// and the management as they were, and the fence clears with the call.
#[tokio::test]
async fn an_abandoned_gpu_read_submits_no_setter_after_the_reply() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let hold = Arc::new(StdMutex::new(None::<mpsc::Receiver<()>>));
    let (rig, lane) = rig_with(tuned_files(), &fake, |_| {
        let hold = hold.clone();
        move || -> Activity {
            Box::new(move || {
                if let Some(hold) = hold.lock().unwrap().take() {
                    let _ = hold.recv();
                }
                Some(true)
            })
        }
    });
    manage(&lane);
    reset_outside(&fake);
    let sets = fake.sets();
    let (release, held) = mpsc::channel();
    *hold.lock().unwrap() = Some(held);
    let result = rig.hyperboost(1, false).await;
    assert_eq!(
        result["result"],
        json!({"status":3,"message":format!("{NOT_RESTORED} Performance write is indeterminate: GPU clock tuning did not finish within its budget. {NO_RETRY}")}),
        "{result}"
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    assert!(fenced(&rig, Duration::ZERO));
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.sets(), sets);
    assert_eq!(fake.current(), (0, 0));
    assert_eq!(state(&lane), State::Managed);
    assert_eq!(setters(&rig).len(), 2);
    rig.stop().await;
}

/// Saved Balanced on both adapters with `tuning` on both.
fn files_tuned_on_both(tuning: Value) -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles_document(1, None, tuning.clone());
    let mut document = files.document("profiles.json");
    document["profiles"]["usbC"]["gpuClockTuning"] = tuning;
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}

/// An adapter class change during the exit to a class whose saved
/// destination and tuning are the same leaves the exit's GPU half as
/// decided: valid or no tuning restores it, and a malformed tuning fails
/// alike after the firmware exit, with no GPU call. The half's boundary
/// names the power source, so a later change rearms the driver query.
#[tokio::test]
async fn a_class_change_to_the_same_tuning_keeps_the_exit_gpu_half() {
    let valid = json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    let malformed = json!({"enabled":true,"offsets":null});
    for (tuning, status) in [(valid, 1), (Value::Null, 1), (malformed, 3)] {
        let fake = Fake::new(0, 0);
        let (rig, lane) = rig_with(files_tuned_on_both(tuning.clone()), &fake, |_| active());
        manage(&lane);
        let sets = fake.sets();
        rig.port.state.lock().unwrap().change_power = Some((2, LIMITED));
        let result = rig.hyperboost(1, false).await;
        rig.port.state.lock().unwrap().change_power = None;
        assert_eq!(result["result"]["status"], status, "{tuning}: {result}");
        assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2], "{tuning}");
        assert_eq!(setters(&rig).len(), 2, "{tuning}");
        if status == 3 {
            assert_eq!(
                result["result"]["message"],
                format!(
                    "{NOT_RESTORED} Performance value is not supported by the verified capability table. {NO_RETRY}"
                ),
                "{tuning}"
            );
            assert_eq!(fake.sets(), sets, "{tuning}");
            assert_eq!(state(&lane), State::Managed, "{tuning}");
        } else {
            assert!(
                lane.seen_for_tests()
                    .is_some_and(|seen| seen.source.is_some()),
                "{tuning}"
            );
        }
        rig.stop().await;
    }
}
