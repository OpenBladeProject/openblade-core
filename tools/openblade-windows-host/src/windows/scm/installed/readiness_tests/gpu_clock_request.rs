//! `setGpuClockTuning` through the installed dispatcher (`gpu_tuning`): the
//! GPU half of a performance step and nothing else. Its admission follows
//! managed `SetGpuClockTuningAsync` in order, its NVML submission follows a
//! fresh recheck of power, write block reasons, ownership and the capture's
//! admission, and it commits the override managed stores only once the
//! readback confirmed. Every NVML call is scripted (`gpu_clock_offsets::fake`).
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Activity, Management, RZ09_0581, State, Worker, fake::Fake,
};
use crate::installed::readiness::thermal_gpu::{Backend, CALL_BUDGET, Lane};
use crate::installed::readiness::thermal_mutation::PENDING_PERFORMANCE;
use std::sync::mpsc;

use super::super::gpu_clock_tuning::{fenced, leave_uncertain, observed};

const APPLIED: &str = "GPU clock tuning setting applied and confirmed by readback.";
const UNCHANGED: &str = "GPU clock tuning is already confirmed.";
const POWER: &str = "GPU clock tuning requires a confirmed, unchanged external power connection.";
const UNOWNED: &str =
    "GPU clock tuning requires confirmed OpenBlade ownership of active HyperBoost.";
const CONTROLLER: &str = "GPU clock tuning is blocked by a competing or unverified controller.";
const LOST: &str = "Power or exact-device admission changed before GPU tuning.";
const OVERRIDES: &str = "manual-overrides.json";

/// Whose dGPU is active, so every read queries the driver and the confirmed
/// offsets are the driver's.
fn active() -> Activity {
    Box::new(|| Some(true))
}

/// A rig at firmware `selector` with Automatic fans on `actual`, and the
/// GPU clock lane over `fake`.
fn rig_with(selector: u8, actual: u8, files: MemoryFiles, fake: &Fake) -> (Rig, Arc<Lane>) {
    rig_with_activity(selector, actual, files, fake, active)
}

/// `rig_with` whose dGPU activity read is `activity`, built on the worker.
fn rig_with_activity(
    selector: u8,
    actual: u8,
    files: MemoryFiles,
    fake: &Fake,
    activity: impl FnOnce() -> Activity + Send + 'static,
) -> (Rig, Arc<Lane>) {
    let rig = rig_at(selector, 0, actual, files);
    let driver = fake.clone();
    let worker =
        Worker::spawn(move || Management::new(Box::new(driver) as Backend, activity(), RZ09_0581))
            .unwrap();
    let lane = Arc::new(Lane::new(worker));
    rig.runtime.compose_gpu(lane.clone());
    (rig, lane)
}

/// Balanced, on a full adapter, the confirmed firmware of a plugged-in laptop.
fn rig_plugged(fake: &Fake) -> (Rig, Arc<Lane>) {
    let files = MemoryFiles::default();
    files.profiles(1);
    rig_with(0, FULL, files, fake)
}

impl Rig {
    async fn gpu_clock(&self, n: u8, enabled: bool, core: i32, memory: i32, lifetime: u8) -> Value {
        let response = self
            .request(json!({
                "operation":"setGpuClockTuning","version":94,
                "requestId":format!("aaaaaaaa-bbbb-cccc-eeee-{n:012}"),
                "value":{"enabled":enabled,"offsets":{"coreMegahertz":core,"memoryMegahertz":memory}},
                "lifetime":lifetime
            }))
            .await;
        assert!(response["status"].is_null(), "{response}");
        assert!(!response["result"].is_null(), "{response}");
        response
    }
}

/// The saved override document, when one was written.
fn stored(rig: &Rig) -> Option<Value> {
    rig.files
        .read(OVERRIDES)
        .unwrap()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

fn firmware_writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}

fn state(lane: &Lane) -> State {
    let crate::installed::readiness::gpu_clock_offsets::Called::Done(state) =
        lane.call_for_tests(|m| m.state())
    else {
        panic!("the management state");
    };
    state
}

fn tuning(enabled: bool, core: i32, memory: i32) -> Value {
    json!({"enabled":enabled,"offsets":{"coreMegahertz":core,"memoryMegahertz":memory}})
}

fn assert_refused(rig: &Rig, fake: &Fake, reply: &Value, message: &str, case: &str) {
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":message}),
        "{case}"
    );
    assert_eq!((fake.sets(), fake.inits()), (0, 0), "{case}");
    assert_eq!(firmware_writes(rig), 0, "{case}");
    assert!(stored(rig).is_none(), "{case}");
}

#[tokio::test]
async fn a_gpu_only_request_writes_the_offsets_and_commits_its_override() {
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_plugged(&fake);
    let before = rig.get().await;
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":APPLIED}),
        "{reply}"
    );
    // No firmware row and no setter: only the pair and the adapter were read.
    assert_eq!(firmware_writes(&rig), 0);
    assert!(rows(&rig).is_empty());
    assert_eq!(fake.current(), (125, 500));
    assert!(fake.sets() > 0);
    assert_eq!(state(&lane), State::Managed);
    // The override managed stores: the desired performance at this class,
    // persistent, with the requested tuning.
    let saved = stored(&rig).unwrap();
    assert_eq!(
        saved["overrides"]["performance"], before["status"]["desiredState"]["performance"]["value"],
        "{saved}"
    );
    assert_eq!(saved["overrides"]["gpuClockTuning"], tuning(true, 125, 500));
    let status = observed(&rig).await["status"].clone();
    assert_eq!(
        status["confirmedState"]["gpuClockOffsets"]["current"],
        json!({"coreMegahertz":125,"memoryMegahertz":500})
    );
    assert_eq!(status["performanceOverride"]["lifetime"], 1);
    rig.stop().await;
}

/// A GPU whose driver refuses clock offsets (managed's `ObservedOnly`
/// tuning): the request is refused as unsupported after the lane's one
/// support probe, with no NVML write, no firmware write and no override, and
/// the status publishes the capability as observed only.
#[tokio::test]
async fn a_gpu_that_refuses_offsets_refuses_the_request_as_unsupported() {
    let fake = Fake::new(0, 0);
    fake.with(|d| d.unsupported = true);
    let (rig, _) = rig_plugged(&fake);
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":"GPU clock tuning value is not supported by the verified capability table."}),
        "{reply}"
    );
    assert_eq!((fake.sets(), fake.inits()), (0, 1));
    assert_eq!(firmware_writes(&rig), 0);
    assert!(stored(&rig).is_none());
    let status = observed(&rig).await["status"].clone();
    assert_eq!(
        status["capabilities"]["gpuOverclock"]["access"], 0,
        "{status}"
    );
    assert!(status["confirmedState"]["gpuClockOffsets"].is_null());
    rig.stop().await;
}

#[tokio::test]
async fn a_matching_request_writes_nothing_and_still_commits() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    assert_eq!(
        rig.gpu_clock(1, true, 125, 500, 1).await["result"]["status"],
        1
    );
    // Another lifetime of the same tuning: nothing to write, an override to store.
    let sets = fake.sets();
    let reply = rig.gpu_clock(2, true, 125, 500, 0).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":UNCHANGED}),
        "{reply}"
    );
    assert_eq!(fake.sets(), sets);
    let status = rig.get().await["status"].clone();
    assert_eq!(status["performanceOverride"]["lifetime"], 0, "{status}");
    assert_eq!(
        status["performanceOverride"]["gpuClockTuning"],
        tuning(true, 125, 500)
    );
    // A temporary override is not saved.
    assert!(stored(&rig).unwrap()["overrides"]["performance"].is_null());
    rig.stop().await;
}

#[tokio::test]
async fn disabling_returns_the_offsets_to_the_default() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    rig.gpu_clock(1, true, 125, 500, 1).await;
    let reply = rig.gpu_clock(2, false, 125, 500, 1).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":APPLIED}),
        "{reply}"
    );
    assert_eq!(fake.current(), (0, 0));
    assert_eq!(
        stored(&rig).unwrap()["overrides"]["gpuClockTuning"],
        tuning(false, 125, 500)
    );
    rig.stop().await;
}

/// Each refusal on its own: power, the pending confirmation, HyperBoost and the
/// controller. Each stores and submits nothing; `combined_refusals_keep_natives_order`
/// names the order when two hold at once.
#[tokio::test]
async fn each_refusal_stores_and_submits_nothing() {
    // Battery and an adapter that classifies nothing are no external
    // connection (managed 2422-2427).
    for (case, actual, status) in [("battery", BATTERY, 0), ("unclassified", FULL, 3)] {
        let fake = Fake::new(0, 0);
        let (rig, _) = rig_with(0, actual, MemoryFiles::default(), &fake);
        rig.port.state.lock().unwrap().power_status = status;
        let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
        assert_refused(&rig, &fake, &reply, POWER, case);
        rig.stop().await;
    }
    // Active HyperBoost that native does not own.
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(7, FULL, MemoryFiles::default(), &fake);
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_refused(&rig, &fake, &reply, UNOWNED, "unowned HyperBoost");
    rig.stop().await;
    // A competing or unverified controller.
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    rig.custody.controller.store(true, Ordering::Release);
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_refused(&rig, &fake, &reply, CONTROLLER, "controller");
    rig.custody.controller.store(false, Ordering::Release);
    rig.stop().await;
    // An uncertain GPU submission: the pending-confirmation block.
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_plugged(&fake);
    leave_uncertain(&rig, &lane, &fake);
    let sets = fake.sets();
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":PENDING_PERFORMANCE}),
        "{reply}"
    );
    assert_eq!(fake.sets(), sets);
    assert_eq!(firmware_writes(&rig), 0);
    assert!(stored(&rig).is_none());
    rig.stop().await;
}

/// An unsettled thermal row pauses the request before anything else reads.
#[tokio::test]
async fn an_unsettled_thermal_row_pauses_the_request() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    rig.port.state.lock().unwrap().mismatch = true;
    let unconfirmed = rig.set(1, value(2, 1)).await;
    assert_eq!(unconfirmed["result"]["status"], 2, "{unconfirmed}");
    let writes = firmware_writes(&rig);
    let reply = rig.gpu_clock(2, true, 125, 500, 1).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(reply["result"]["message"], PENDING, "{reply}");
    assert_eq!((fake.sets(), firmware_writes(&rig)), (0, writes));
    rig.stop().await;
}

/// The adapter read again after the GPU half was prepared must keep the class
/// the request was admitted on (managed 2498-2537: power unchanged).
#[tokio::test]
async fn a_power_change_before_the_submission_submits_nothing() {
    for (case, to) in [("limited adapter", LIMITED), ("battery", BATTERY)] {
        let fake = Fake::new(0, 0);
        let (rig, _) = rig_plugged(&fake);
        // The first read classified the request; the second finds `to`.
        rig.port.state.lock().unwrap().change_power = Some((2, to));
        let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
        assert_eq!(
            reply["result"],
            json!({"status":2,"message":LOST}),
            "{case}: {reply}"
        );
        assert_eq!((fake.sets(), firmware_writes(&rig)), (0, 0), "{case}");
        assert_eq!(fake.current(), (0, 0), "{case}");
        assert!(stored(&rig).is_none(), "{case}");
        rig.stop().await;
    }
}

/// Write admission lost anywhere before the submission submits no offsets and
/// stores nothing; one lost exactly between the recheck and the call is the
/// GPU half's own refusal. Found by refusing each successive authorization.
#[tokio::test]
async fn a_lost_admission_submits_nothing_and_stores_nothing() {
    let mut replies = std::collections::BTreeSet::new();
    let mut lost = 0;
    for n in 1..=80 {
        let fake = Fake::new(0, 0);
        let (rig, _) = rig_plugged(&fake);
        rig.custody.read_refuse_at.store(n, Ordering::Release);
        let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
        let message = reply["result"]["message"].as_str().unwrap().to_owned();
        let (applied, current, saved) = (
            message == APPLIED,
            fake.current() == (125, 500),
            stored(&rig).is_some(),
        );
        // An applied request stored its override; every other one stored
        // nothing, and a refusal before the submission wrote nothing.
        assert_eq!(applied, saved, "{n}: {reply}");
        assert_eq!(firmware_writes(&rig), 0, "{n}: {reply}");
        if message == LOST {
            lost += 1;
            assert_eq!(fake.sets(), 0, "{n}: {reply}");
            assert_eq!(reply["result"]["status"], 2, "{n}: {reply}");
        }
        assert!(applied || !current || fake.sets() > 0, "{n}: {reply}");
        replies.insert(message);
        rig.stop().await;
    }
    assert!(replies.contains(APPLIED), "{replies:?}");
    // The admission lost before the recheck, and between the job and the call
    // (the GPU half's own check): both are managed's Blocked write-authority
    // loss. One lost after the readback keeps the confirmed hardware and stores
    // nothing.
    assert!(lost >= 2, "{lost}: {replies:?}");
    assert!(
        !replies
            .iter()
            .any(|m| m.contains("lost its write admission")),
        "{replies:?}"
    );
    assert!(replies.contains(
        "Confirmed hardware intent could not be committed: write admission was lost before the intent was saved."
    ), "{replies:?}");
}

/// A client that disconnects once its NVML write has begun loses only the
/// reply: the readback finishes and the override is committed
/// (managed 2489-2495, 2546: the commit runs on `CancellationToken.None`).
#[tokio::test]
async fn a_disconnect_after_the_submission_still_commits() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    let (release, hold) = mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let payload = serde_json::to_vec(&json!({
        "operation":"setGpuClockTuning","version":94,
        "requestId":"aaaaaaaa-bbbb-cccc-eeee-000000000001",
        "value":tuning(true, 125, 500),"lifetime":1
    }))
    .unwrap();
    let driver = fake.clone();
    let held = async move {
        // The write began once the driver took its hold.
        while driver.with(|d| d.hold.is_some()) {
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let served = super::super::disconnect::serve_disconnected(&rig, payload, held, move || {
        release.send(()).unwrap();
    })
    .await;
    // Only the reply is lost.
    assert!(
        matches!(served, Err(ExchangeError::Client(_))),
        "{served:?}"
    );
    assert_eq!(fake.current(), (125, 500));
    let saved = stored(&rig).expect("the override was committed after the disconnect");
    assert_eq!(saved["overrides"]["gpuClockTuning"], tuning(true, 125, 500));
    rig.stop().await;
}

/// A submission that outlasts its request is replied indeterminate before
/// the deadline and fences every thermal writer until it ends on the worker,
/// which records what the driver holds; the request stores nothing and
/// nothing is replayed.
#[tokio::test]
async fn a_submission_outlasting_its_request_replies_indeterminate_and_fences() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_plugged(&fake);
    let (release, hold) = mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let started = std::time::Instant::now();
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert!(started.elapsed() < Duration::from_secs(6), "{reply}");
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    assert_eq!(
        reply["result"]["message"],
        "GPU clock tuning write is indeterminate: GPU clock tuning did not finish within its budget.",
        "{reply}"
    );
    assert!(fenced(&rig, Duration::ZERO));
    assert!(stored(&rig).is_none());
    assert_eq!(firmware_writes(&rig), 0);
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(state(&lane), State::Managed);
    assert!(stored(&rig).is_none());
    rig.stop().await;
}

/// A call whose first driver read hangs past its budget has not begun its
/// write: abandoned, it begins none once released
/// (`Management::submit`), as managed cancels before the NVIDIA write. The
/// request replies indeterminate, stores nothing, and the fence clears with
/// the call.
#[tokio::test]
async fn an_abandoned_call_submits_nothing_late() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_plugged(&fake);
    // Armed once the half is prepared (the adapter's second read follows it):
    // the first driver query of the GPU-only setter, its preflight, hangs.
    let (release, held) = mpsc::channel();
    let armed = Arc::new(StdMutex::new(Some(held)));
    {
        let driver = fake.clone();
        rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
            if read == 2
                && let Some(held) = armed.lock().unwrap().take()
            {
                driver.with(|d| d.query_hold = Some(held));
            }
        }));
    }
    let started = std::time::Instant::now();
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert!(started.elapsed() < Duration::from_secs(6), "{reply}");
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    assert_eq!(
        reply["result"]["message"],
        "GPU clock tuning write is indeterminate: GPU clock tuning did not finish within its budget.",
        "{reply}"
    );
    assert!(fenced(&rig, Duration::ZERO));
    assert!(stored(&rig).is_none());
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.sets(), 0);
    assert_eq!(fake.current(), (0, 0));
    // The canceled write leaves the management as it was.
    assert_eq!(state(&lane), State::Unknown);
    assert_eq!(firmware_writes(&rig), 0);
    assert!(stored(&rig).is_none());
    rig.stop().await;
}

/// The status the request publishes with its reply carries every private
/// member the next `getStatus` carries (the fan publication invariant,
/// `fan_publication`), including the stored override and the offsets the
/// request left confirmed.
#[tokio::test]
async fn the_request_publishes_what_the_next_status_read_carries() {
    const MEMBERS: [&str; 13] = [
        "keyboardLightingControlMode",
        "alwaysOverrideExternalLightingChanges",
        "lightingRefreshRate",
        "fanStopStatus",
        "profiles",
        "performanceOverride",
        "fanOverride",
        "fanControlOverride",
        "lightingOverride",
        "fullChargeOverride",
        "thermalConvergence",
        "allowUntestedFirmware",
        "externalChanges",
    ];
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    rig.get().await;
    let publications = rig.source.lock().await.publications().unwrap();
    for (n, offsets, lifetime) in [(1, (125, 500), 1), (2, (150, 600), 0)] {
        let revision = publications.borrow().active.revision();
        let reply = rig.gpu_clock(n, true, offsets.0, offsets.1, lifetime).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert!(publications.borrow().active.revision() > revision);
        let published = serde_json::to_value(&publications.borrow().active).unwrap();
        let read = rig.get().await["status"].clone();
        for member in MEMBERS {
            assert_eq!(published[member], read[member], "{n}: {member}");
        }
        assert_eq!(
            published["confirmedState"]["gpuClockOffsets"],
            read["confirmedState"]["gpuClockOffsets"],
            "{n}"
        );
        assert_eq!(
            published["confirmedState"]["gpuClockOffsets"]["current"],
            json!({"coreMegahertz":offsets.0,"memoryMegahertz":offsets.1}),
            "{n}"
        );
        assert_eq!(
            published["capabilities"]["gpuOverclock"]["access"], 2,
            "{n}"
        );
        assert_eq!(
            published["capabilities"]["gpuOverclock"], read["capabilities"]["gpuOverclock"],
            "{n}"
        );
        // The stored override, and the desired performance it selects.
        assert_eq!(
            published["performanceOverride"]["lifetime"], lifetime,
            "{n}"
        );
        assert_eq!(
            published["performanceOverride"]["gpuClockTuning"],
            tuning(true, offsets.0, offsets.1),
            "{n}"
        );
        // What the next read selects at its class is what the request's own
        // reading selected: the stored override.
        assert_eq!(
            published["desiredState"]["performance"], read["desiredState"]["performance"],
            "{n}"
        );
        assert_eq!(
            published["desiredState"]["performance"]["source"],
            if lifetime == 1 { 4 } else { 3 },
            "{n}"
        );
    }
    rig.stop().await;
}

/// `setGpuClockTuning` decodes only managed's well-formed value
/// (`GpuClockTuningSettings.IsWellFormed`: offsets inside the contract
/// bounds, as the saved intent is) and a defined lifetime.
#[test]
fn a_malformed_value_or_lifetime_is_refused_by_the_codec() {
    use crate::service_status::StatusRequest;
    let request = |value: Value, lifetime: Value| json!({"operation":"setGpuClockTuning","version":94,"requestId":"cccccccc-bbbb-cccc-dddd-000000000001","value":value,"lifetime":lifetime});
    for (case, rejected) in [
        ("lifetime 2", request(tuning(true, 125, 500), json!(2))),
        ("lifetime -1", request(tuning(true, 125, 500), json!(-1))),
        ("lifetime text", request(tuning(true, 125, 500), json!("1"))),
        (
            "core above bounds",
            request(tuning(true, 10001, 0), json!(1)),
        ),
        (
            "memory below bounds",
            request(tuning(false, 0, -10001), json!(0)),
        ),
        (
            "null offsets",
            request(json!({"enabled":true,"offsets":null}), json!(1)),
        ),
        (
            "missing enabled",
            request(
                json!({"offsets":{"coreMegahertz":0,"memoryMegahertz":0}}),
                json!(1),
            ),
        ),
        (
            "fractional offset",
            request(
                json!({"enabled":true,"offsets":{"coreMegahertz":1.5,"memoryMegahertz":0}}),
                json!(1),
            ),
        ),
        ("a null value", request(Value::Null, json!(1))),
        (
            "an extra member",
            request(
                json!({"enabled":true,"offsets":{"coreMegahertz":0,"memoryMegahertz":0},"extra":1}),
                json!(1),
            ),
        ),
    ] {
        assert!(
            StatusRequest::decode(&serde_json::to_vec(&rejected).unwrap()).is_err(),
            "{case}"
        );
    }
    for (case, accepted) in [
        ("bounds", request(tuning(true, 10000, -10000), json!(0))),
        (
            "disabled with offsets",
            request(tuning(false, 125, 500), json!(1)),
        ),
        (
            "consistent effective offsets",
            request(
                json!({"enabled":true,"offsets":{"coreMegahertz":1,"memoryMegahertz":2},"effectiveOffsets":{"coreMegahertz":1,"memoryMegahertz":2}}),
                json!(1),
            ),
        ),
    ] {
        assert!(
            StatusRequest::decode(&serde_json::to_vec(&accepted).unwrap()).is_ok(),
            "{case}"
        );
    }
}

/// Recorded by `ServiceControlRuntimeTests.NativeGpuClockTuningVectors`.
const VECTORS: &str = include_str!("../../../../../tests/data/gpu-clock-tuning-vectors.json");

/// Each managed row replays on the native dispatcher from the same state and
/// request (enabled tuning 125/500, persistent unless the row says otherwise)
/// and matches its status, message, firmware and NVML writes, confirmed
/// offsets, stored override and management state, except for these
/// deviations, each asserted below:
///
/// - Native counts NVML sets (core and memory), where managed counts one
///   completed GPU write; the rows compare whether any was made.
/// - `matches`: managed's device reports offsets it holds and its management
///   is `Relinquished`; native judges a match only against offsets it manages
///   (`Management::read`), so the replay manages them first and the state
///   afterwards is `Managed`.
/// - `ownedHyperBoost` and the cancellation rows replay beside their own
///   setup (`hyperboost_gpu_tuning`, `a_disconnect_after_the_submission_still_commits`
///   and `a_dropped_request_submits_nothing`): a client cannot cancel a native
///   request, which runs to its end whatever its client does.
/// - `writesBlocked` is managed's status flag. Native has no such flag for a
///   GPU submission: its fence refuses the writers instead, which the
///   uncertain row asserts.
/// - Managed reports the driver's offsets in the status while it does not
///   manage them; native publishes only what its management confirmed
///   (`Lane::published`).
#[tokio::test]
async fn managed_gpu_clock_tuning_vectors_replay_through_the_dispatcher() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = vectors["rows"].as_array().unwrap();
    let mut replayed = Vec::new();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let fake = Fake::new(0, 0);
        let lifetime = if name == "temporary" { 0 } else { 1 };
        let (rig, lane) = match name {
            "battery" => rig_with(0, BATTERY, MemoryFiles::default(), &fake),
            "unclassified" => {
                let scenario = rig_with(0, FULL, MemoryFiles::default(), &fake);
                scenario.0.port.state.lock().unwrap().power_status = 3;
                scenario
            }
            "unownedHyperBoost" => rig_with(7, FULL, MemoryFiles::default(), &fake),
            "applied" | "matches" | "temporary" | "controller" | "refusedRange" | "uncertain"
            | "powerChange" => rig_plugged(&fake),
            // Replayed beside their own setup.
            "ownedHyperBoost" | "canceledBefore" | "canceledAfter" => continue,
            other => panic!("unexpected row {other}"),
        };
        match name {
            "matches" => {
                let crate::installed::readiness::gpu_clock_offsets::Called::Done(Ok(_)) = lane
                    .call_for_tests(|m| {
                        m.set(
                            openblade_domain::profile_set::model::GpuClockOffsets {
                                core_megahertz: 125,
                                memory_megahertz: 500,
                            },
                            true,
                        )
                    })
                else {
                    panic!("the managed offsets");
                };
            }
            "controller" => rig.custody.controller.store(true, Ordering::Release),
            // The driver's core range no longer contains 125.
            "refusedRange" => fake.with(|d| d.core.1 = 100),
            "uncertain" => fake.with(|d| {
                d.sets_fail = true;
                d.storing_failures = 1;
                d.lose_on_set = true;
            }),
            "powerChange" => rig.port.state.lock().unwrap().change_power = Some((2, BATTERY)),
            _ => {}
        }
        let sets = fake.sets();
        let reply = rig.gpu_clock(1, true, 125, 500, lifetime).await;
        assert_eq!(
            reply["result"],
            json!({"status":row["status"],"message":row["message"]}),
            "{name}: {reply}"
        );
        assert_eq!(firmware_writes(&rig), 0, "{name}");
        assert_eq!(row["hyperBoostWrites"], 0, "{name}");
        assert_eq!(row["performanceWrites"], 0, "{name}");
        // Whether the driver was written, and what it holds afterwards.
        assert_eq!(
            fake.sets() > sets,
            row["gpuWrites"].as_u64().unwrap() > 0 || name == "uncertain",
            "{name}"
        );
        if let Some(offsets) = row["offsets"].as_object() {
            let offsets = (
                offsets["coreMegahertz"].as_i64().unwrap() as i32,
                offsets["memoryMegahertz"].as_i64().unwrap() as i32,
            );
            assert_eq!(fake.current(), offsets, "{name}");
        }
        let published =
            observed(&rig).await["status"]["confirmedState"]["gpuClockOffsets"]["current"].clone();
        // Only offsets OpenBlade manages are published: managed also reports
        // the driver's offsets it does not manage (`Relinquished`), which
        // native leaves unpublished.
        match row["gpuManagement"].as_str().unwrap() {
            "Managed" => assert_eq!(published, row["offsets"], "{name}"),
            // The replay manages the matching offsets first.
            _ if name == "matches" => assert_eq!(published, row["offsets"], "{name}"),
            _ => assert!(published.is_null(), "{name}: {published}"),
        }
        if name != "matches" {
            assert_eq!(
                format!("{:?}", state(&lane)),
                if row["gpuManagement"] == "Relinquished" {
                    "Unknown"
                } else {
                    row["gpuManagement"].as_str().unwrap()
                },
                "{name}"
            );
        }
        // The stored override: managed's `PerformanceOverride` as the status
        // reports it.
        let status = rig.get().await["status"].clone();
        match row["override"].as_object() {
            None => {
                assert!(status["performanceOverride"].is_null(), "{name}: {status}");
                assert!(stored(&rig).is_none(), "{name}");
            }
            Some(stored_override) => {
                let published = &status["performanceOverride"];
                assert_eq!(published["value"], stored_override["value"], "{name}");
                assert_eq!(published["lifetime"], stored_override["lifetime"], "{name}");
                assert_eq!(
                    published["gpuClockTuning"]["enabled"],
                    stored_override["gpuClockTuning"]["enabled"],
                    "{name}"
                );
                assert_eq!(
                    published["gpuClockTuning"]["offsets"],
                    json!({
                        "coreMegahertz":stored_override["gpuClockTuning"]["coreMegahertz"],
                        "memoryMegahertz":stored_override["gpuClockTuning"]["memoryMegahertz"]
                    }),
                    "{name}"
                );
            }
        }
        // Managed blocks writes after an uncertain submission; native fences.
        assert_eq!(
            fenced(&rig, CALL_BUDGET),
            row["writesBlocked"].as_bool().unwrap(),
            "{name}"
        );
        replayed.push(name.to_owned());
        rig.stop().await;
    }
    assert_eq!(replayed.len() + 3, rows.len(), "{replayed:?}");
}

/// A request dropped before its submission (its client's connection, and so
/// the job's cancellation, is gone) submits nothing and stores nothing, as a
/// managed request canceled before the NVIDIA write does. The job stalls at
/// the adapter read that follows the half's preparation.
#[tokio::test]
async fn a_dropped_request_submits_nothing() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_plugged(&fake);
    let (release, hold) = mpsc::channel();
    let hold = Arc::new(StdMutex::new(Some(hold)));
    let reached = Arc::new(tokio::sync::Notify::new());
    {
        let reached = reached.clone();
        rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
            if read == 2
                && let Some(hold) = hold.lock().unwrap().take()
            {
                reached.notify_one();
                let _ = hold.recv();
            }
        }));
    }
    // The request is dropped where the job stands, however long it took to
    // get there.
    tokio::select! {
        biased;
        () = reached.notified() => {}
        reply = rig.gpu_clock(1, true, 125, 500, 1) => panic!("completed: {reply}"),
    }
    release.send(()).unwrap();
    // Wait for the job's thread to end, not for a time it was given: whatever
    // it was going to submit is then in. Only the dropped request has
    // cancelled it; draining the reader here would cancel it too.
    tokio::time::timeout(
        crate::discovery::performance::worker_tests::HANG_GUARD,
        async {
            while rig.port.running_threads() > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        },
    )
    .await
    .expect("the dropped job ended");
    assert_eq!(fake.sets(), 0);
    assert_eq!(firmware_writes(&rig), 0);
    assert!(stored(&rig).is_none());
    rig.stop().await;
}

/// Native's order when two refusals hold at once. Managed refuses the power
/// source first; native admits the controller, the unsettled-row pause and the
/// owned Fan Stop release before the job reads the adapter (they need no
/// reading), so those win over the power class. A Windows power kind that is
/// not external, which the capture reports as a lost admission, is the power
/// refusal.
#[tokio::test]
async fn combined_refusals_keep_natives_order() {
    // Battery adapter and a competing controller: the controller.
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, BATTERY, MemoryFiles::default(), &fake);
    rig.custody.controller.store(true, Ordering::Release);
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_refused(&rig, &fake, &reply, CONTROLLER, "battery and controller");
    rig.custody.controller.store(false, Ordering::Release);
    rig.stop().await;
    // Windows reports battery, or nothing, beside a full adapter: the power
    // refusal, where the generic admission text would hide it.
    for (case, windows) in [("windows battery", Some(true)), ("windows unknown", None)] {
        let fake = Fake::new(0, 0);
        let (rig, _) = rig_plugged(&fake);
        rig.port.state.lock().unwrap().windows_on_battery = Some(windows);
        let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
        assert_refused(&rig, &fake, &reply, POWER, case);
        rig.stop().await;
    }
    // An unsettled row and a battery adapter: the pause.
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, FULL, MemoryFiles::default(), &fake);
    rig.port.state.lock().unwrap().mismatch = true;
    let unconfirmed = rig.set(1, value(2, 1)).await;
    assert_eq!(unconfirmed["result"]["status"], 2, "{unconfirmed}");
    rig.port.state.lock().unwrap().actual = BATTERY;
    let reply = rig.gpu_clock(2, true, 125, 500, 1).await;
    assert_eq!(reply["result"]["message"], PENDING, "{reply}");
    assert_eq!(fake.sets(), 0);
    rig.stop().await;
}

/// A GPU submission that becomes uncertain between the request's admission and
/// its recheck (here, while the adapter is read again) is the fence's refusal:
/// nothing is submitted or stored.
#[tokio::test]
async fn a_fence_raised_before_the_submission_refuses_it() {
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_plugged(&fake);
    let (driver, raised) = (fake.clone(), lane.clone());
    rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
        if read == 2 {
            driver.with(|d| {
                d.sets_fail = true;
                d.storing_failures = 1;
                d.lose_on_set = true;
            });
            let _ = raised.call_for_tests(|m| {
                let _ = m.set(
                    openblade_domain::profile_set::model::GpuClockOffsets {
                        core_megahertz: 125,
                        memory_megahertz: 500,
                    },
                    true,
                );
            });
            driver.with(|d| {
                d.sets_fail = false;
                d.lose_on_set = false;
            });
        }
    }));
    let reply = rig.gpu_clock(1, true, 125, 500, 1).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":PENDING_PERFORMANCE}),
        "{reply}"
    );
    assert!(stored(&rig).is_none());
    rig.stop().await;
}
