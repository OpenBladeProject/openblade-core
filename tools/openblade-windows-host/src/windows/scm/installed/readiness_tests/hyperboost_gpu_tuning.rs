//! `setGpuClockTuning` beside owned HyperBoost (`gpu_tuning`): the request is
//! admitted over HyperBoost this Service owns and over nothing else, a managed
//! journal that is not Relinquished or a transition still unsettled refuses
//! it, and the override it stores is the tuning an owned exit restores
//! (`hyperboost::Step::restores_gpu`). Every NVML call is scripted.
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Activity, Management, RZ09_0581, Worker, fake::Fake,
};
use crate::installed::readiness::thermal_gpu::{Backend, Lane};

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
        let (rig, _) = rig_with(0, &fake);
        *rig.hyperboost.journal.lock().unwrap() = journal;
        let reply = rig.gpu_clock_set(1, 125, 500).await;
        assert_eq!(
            reply["result"],
            json!({"status":2,"message":RECONCILE}),
            "{case}: {reply}"
        );
        assert_eq!((fake.sets(), fake.inits()), (0, 0), "{case}");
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
