//! The GPU half of an explicit HyperBoost exit (`hyperboost::Step::restores_gpu`):
//! the saved GPU clock tuning is restored with the saved destination, as
//! managed's restore applies it after its firmware exit. `Lane::prepare`
//! reads before any row; the GPU-only setter runs only after the firmware
//! readback confirmed the destination. A failed or abandoned GPU half is
//! managed's not-fully-restored reply, and an uncertain one fences every
//! thermal writer without replay. Every NVML call is scripted.
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Called, Management, RZ09_0581, State, Worker, fake::Fake,
};
use crate::installed::readiness::tests::mutation::gpu_clock_tuning::fenced;
use crate::installed::readiness::thermal_gpu::{Backend, CALL_BUDGET, Lane};
use crate::installed::readiness::thermal_mutation::PENDING_PERFORMANCE;
use openblade_domain::profile_set::model::GpuClockOffsets;

const EXIT_VECTORS: &str =
    include_str!("../../../../../tests/data/hyperboost-gpu-exit-vectors.json");
const NOT_RESTORED: &str =
    "HyperBoost is off, but the prior performance intent was not fully restored.";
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

/// A rig in HyperBoost on a full adapter with GPU clock tuning over `fake`,
/// whose dGPU is active, so every read queries the driver as managed's fake
/// reports the confirmed offsets.
fn rig_in_hyperboost(fake: &Fake) -> (Rig, Arc<Lane>) {
    let rig = rig_at(7, 0, FULL, tuned_files());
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
    (rig, lane)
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
/// management state, except for these deviations, each asserted literally:
///
/// - The reply names the performance intent only, as for every native exit:
///   " and fan intent" and " or fan" are dropped.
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
        let message = row["message"]
            .as_str()
            .unwrap()
            .replace(" and fan intent is restored", " is restored")
            .replace("performance or fan intent", "performance intent");
        assert_eq!(
            result["result"],
            json!({"status":row["status"],"message":message}),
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
        let blocked = fenced(&rig, CALL_BUDGET);
        assert_eq!(
            blocked,
            row["writesBlocked"].as_bool().unwrap() && name != "refusedRange",
            "{name}"
        );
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
