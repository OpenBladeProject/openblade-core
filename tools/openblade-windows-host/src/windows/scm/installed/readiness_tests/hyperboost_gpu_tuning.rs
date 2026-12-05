//! `setGpuClockTuning` beside owned HyperBoost (`gpu_tuning`): the request is
//! admitted over HyperBoost this Service owns and over nothing else, a managed
//! journal that is not Relinquished or a transition still unsettled refuses
//! it, and the override it stores is the tuning an owned exit restores
//! (`hyperboost::Step::restores_gpu`). Every NVML call is scripted.
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Activity, Called, Management, RZ09_0581, Worker, fake::Fake,
};
use crate::installed::readiness::thermal_gpu::{Backend, Lane};
use openblade_domain::profile_set::model::GpuClockOffsets;

const RECONCILE: &str =
    "HyperBoost restoration requires read-only reconciliation before GPU tuning.";
const APPLIED: &str = "GPU clock tuning setting applied and confirmed by readback.";
const OVERRIDES: &str = "manual-overrides.json";

/// Recorded by `ServiceControlRuntimeTests.NativeGpuClockTuningVectors`.
const VECTORS: &str = include_str!("../../../../../tests/data/gpu-clock-tuning-vectors.json");

/// A rig on a full adapter at firmware `selector`, saved Balanced on both
/// adapters, with the GPU clock lane over `fake` whose dGPU is active.
fn rig_with(selector: u8, fake: &Fake) -> (Rig, Arc<Lane>) {
    let rig = rig_at(selector, 0, FULL, saved_files());
    let driver = fake.clone();
    let worker = Worker::spawn(move || {
        Management::new(
            Box::new(driver) as Backend,
            Box::new(|| Some(true)) as Activity,
            RZ09_0581,
        )
    })
    .unwrap();
    let lane = Arc::new(Lane::new(worker));
    rig.runtime.compose_gpu(lane.clone());
    (rig, lane)
}

impl Rig {
    async fn gpu_clock_set(&self, n: u8, core: i32, memory: i32) -> Value {
        let response = self
            .request(json!({
                "operation":"setGpuClockTuning","version":92,
                "requestId":format!("aaaaaaaa-bbbb-cccc-eeee-{n:012}"),
                "value":{"enabled":true,"offsets":{"coreMegahertz":core,"memoryMegahertz":memory}},
                "lifetime":1
            }))
            .await;
        assert!(!response["result"].is_null(), "{response}");
        response
    }
}

/// Leaves the management Managed, so a read of the driver would query it.
fn manage(lane: &Lane) {
    let Called::Done(Ok(_)) = lane.call_for_tests(|m| {
        m.set(
            GpuClockOffsets {
                core_megahertz: 10,
                memory_megahertz: 10,
            },
            true,
        )
    }) else {
        panic!("the managed offsets");
    };
}

fn stored(rig: &Rig) -> Option<Value> {
    rig.files
        .read(OVERRIDES)
        .unwrap()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

/// Active HyperBoost this Service entered is owned: the request applies the
/// tuning, stores it as the saved intent, and a later exit restores exactly
/// that tuning with the saved destination, as managed's journal replacement
/// makes its restore intent.
#[tokio::test]
async fn owned_hyperboost_admits_the_request_and_the_exit_restores_its_tuning() {
    let fake = Fake::new(0, 0);
    let (rig, lane) = rig_with(0, &fake);
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    let before = setters(&rig);
    let reply = rig.gpu_clock_set(2, 125, 500).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":APPLIED}),
        "{reply}"
    );
    // Managed's row for the same state: the reply, the writes and the override.
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let row = vectors["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "ownedHyperBoost")
        .unwrap();
    assert_eq!(
        reply["result"],
        json!({"status":row["status"],"message":row["message"]})
    );
    assert_eq!(row["hyperBoostWrites"], 0);
    assert_eq!(row["performanceWrites"], 0);
    let published = rig.get().await["status"]["performanceOverride"].clone();
    assert_eq!(published["value"], row["override"]["value"]);
    assert_eq!(published["lifetime"], row["override"]["lifetime"]);
    // The request writes no firmware, and HyperBoost stays on.
    assert_eq!(setters(&rig), before);
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(hyperboost_active(&rig.get().await), true);
    let saved = stored(&rig).unwrap();
    assert_eq!(
        saved["overrides"]["gpuClockTuning"]["offsets"],
        json!({"coreMegahertz":125,"memoryMegahertz":500})
    );
    // The driver changed outside OpenBlade while HyperBoost ran.
    fake.with(|d| {
        d.core.2 = 0;
        d.memory.2 = 0;
    });
    let sets = fake.sets();
    let exit = rig.hyperboost(3, false).await;
    assert_eq!(exit["result"]["status"], 1, "{exit}");
    assert!(fake.sets() > sets);
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(hyperboost_active(&rig.get().await), false);
    let _ = lane;
    rig.stop().await;
}

/// Managed's HyperBoost journal that is not Relinquished, or cannot be read,
/// refuses the request before anything is read from the GPU.
#[tokio::test]
async fn a_pending_or_unreadable_managed_journal_refuses_the_request() {
    for (case, journal) in [("pending", Some(Some(journal_in(1)))), ("unreadable", None)] {
        let fake = Fake::new(0, 0);
        let (rig, lane) = rig_with(0, &fake);
        manage(&lane);
        let driver = (fake.sets(), fake.inits());
        *rig.hyperboost.journal.lock().unwrap() = journal;
        let reply = rig.gpu_clock_set(1, 125, 500).await;
        assert_eq!(
            reply["result"],
            json!({"status":2,"message":RECONCILE}),
            "{case}: {reply}"
        );
        // Refused before anything is read from the driver.
        assert_eq!((fake.sets(), fake.inits()), driver, "{case}");
        assert!(setters(&rig).is_empty(), "{case}");
        assert!(stored(&rig).is_none(), "{case}");
        rig.stop().await;
    }
}

/// A HyperBoost transition whose readback did not confirm leaves its row
/// unsettled, which pauses every control write, this request included.
#[tokio::test]
async fn an_unsettled_hyperboost_transition_pauses_the_request() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, &fake);
    rig.port.state.lock().unwrap().mismatch = true;
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 2, "{entered}");
    let writes = setters(&rig);
    let reply = rig.gpu_clock_set(2, 125, 500).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":PENDING}),
        "{reply}"
    );
    assert_eq!((fake.sets(), setters(&rig)), (0, writes));
    assert!(stored(&rig).is_none());
    rig.stop_in_hyperboost().await;
}

/// The journal managed owns turning pending between the request's admission
/// and its submission is a refusal at the recheck: nothing is submitted or
/// stored.
#[tokio::test]
async fn a_journal_that_changes_before_the_submission_submits_nothing() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, &fake);
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    let (journal, base) = (
        rig.hyperboost.journal.clone(),
        rig.port.state.lock().unwrap().power_reads,
    );
    // The adapter's second read of the request follows its admission.
    rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
        if read == base + 2 {
            *journal.lock().unwrap() = Some(Some(journal_in(1)));
        }
    }));
    let reply = rig.gpu_clock_set(2, 125, 500).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":RECONCILE}),
        "{reply}"
    );
    assert_eq!(fake.sets(), 0);
    assert!(stored(&rig).is_none());
    *rig.hyperboost.journal.lock().unwrap() = Some(None);
    rig.stop_in_hyperboost().await;
}

/// HyperBoost that stops being this Service's between the request's admission
/// and its submission (a reading shows firmware out of it, which ends the
/// ownership, `Tracker::left_hyperboost`) refuses the submission: nothing is
/// submitted or stored.
#[tokio::test]
async fn ownership_lost_before_the_submission_submits_nothing() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, &fake);
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    let (drift, base) = (
        MailboxSource::Reader(rig.reader.clone()).drift(),
        rig.port.state.lock().unwrap().power_reads,
    );
    rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
        if read == base + 2 {
            drift.lock().unwrap().leave_hyperboost();
        }
    }));
    let reply = rig.gpu_clock_set(2, 125, 500).await;
    assert_eq!(
        reply["result"],
        json!({"status":2,"message":"HyperBoost ownership changed before GPU tuning."}),
        "{reply}"
    );
    assert_eq!(fake.sets(), 0);
    assert!(stored(&rig).is_none());
    rig.stop_in_hyperboost().await;
}

/// The request's reading of the pair is observed as every reading is: firmware
/// that left HyperBoost since the entry ends the ownership, so a HyperBoost
/// entered outside OpenBlade afterwards is not admitted as this Service's.
#[tokio::test]
async fn a_reading_outside_hyperboost_ends_the_ownership() {
    let fake = Fake::new(0, 0);
    let (rig, _) = rig_with(0, &fake);
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    let drift = MailboxSource::Reader(rig.reader.clone()).drift();
    assert!(!drift.lock().unwrap().left_hyperboost());
    // Firmware left HyperBoost outside OpenBlade; the request reads Balanced.
    rig.port.state.lock().unwrap().selectors = [0; 2];
    let reply = rig.gpu_clock_set(2, 125, 500).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert!(drift.lock().unwrap().left_hyperboost());
    // A HyperBoost that appears afterwards is not this Service's.
    rig.port.state.lock().unwrap().selectors = [7; 2];
    let reply = rig.gpu_clock_set(3, 150, 600).await;
    assert_eq!(
        reply["result"]["message"],
        "GPU clock tuning requires confirmed OpenBlade ownership of active HyperBoost.",
        "{reply}"
    );
    rig.stop().await;
}
