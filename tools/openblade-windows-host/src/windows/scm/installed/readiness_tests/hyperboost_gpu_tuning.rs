//! `setGpuClockTuning` beside owned HyperBoost (`gpu_tuning`): the request is
//! admitted over HyperBoost this Service owns and over nothing else, a managed
//! journal that is not Relinquished or a transition still unsettled refuses
//! it, and the override it stores is the tuning an owned exit restores
//! (`thermal_gpu::Half::Deferred`). Every NVML call is scripted.
use super::*;
use crate::installed::readiness::gpu_clock_offsets::{
    Activity, Called, Management, RZ09_0581, Worker, fake::Fake,
};
use crate::installed::readiness::tests::mutation::gpu_clock_tuning::fenced;
use crate::installed::readiness::thermal_gpu::{Backend, CALL_BUDGET, Lane};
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

/// Managed's recorded entries with a saved tuning
/// (`ServiceControlRuntimeTests.NativeGpuTuningRestoreVectors`).
const RESTORE_VECTORS: &str =
    include_str!("../../../../../tests/data/gpu-tuning-restore-vectors.json");
const ENTRY_NOT_ADMITTED: &str = "The current external-power performance or fan intent is not admitted for this verified device.";

/// Balanced on both adapters with enabled tuning 125/500 saved plugged in.
fn tuned_files() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles_document(
        1,
        None,
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}}),
    );
    files
}

/// A rig with the saved tuning, the GPU clock lane over `fake` with an active
/// dGPU, and the management left Managed at 125/500, as managed's stored
/// override left it before the entry.
fn tuned_rig(fake: &Fake) -> (Rig, Arc<Lane>) {
    let rig = rig_at(0, 0, FULL, tuned_files());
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
    (rig, lane)
}

fn entry_steps(name: &str) -> Vec<Value> {
    let vectors: Value = serde_json::from_str(RESTORE_VECTORS).unwrap();
    vectors["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("{name}"))["steps"]
        .as_array()
        .unwrap()
        .clone()
}

/// Managed's entry with a saved GPU clock tuning is admitted and writes only
/// HyperBoost (`IsSupportedHyperBoostRestoreIntent` admits the intent while
/// the GPU overclock capability is ReadWrite, which the composed lane
/// publishes), whether the confirmed offsets match the tuning or changed
/// outside OpenBlade. Native matches each recorded reply, its firmware
/// destination and its GPU state: no NVML write, the offsets the driver held,
/// the management still Managed, and writes not blocked. It writes the enable
/// pair where managed counts one HyperBoost call.
#[tokio::test]
async fn managed_entry_vectors_replay_through_the_dispatcher() {
    for name in ["match", "drifted"] {
        let managed = &entry_steps(name)[0];
        let fake = Fake::new(0, 0);
        let (rig, lane) = tuned_rig(&fake);
        if name == "drifted" {
            fake.with(|d| {
                d.core.2 = 0;
                d.memory.2 = 0;
            });
        }
        let sets = fake.sets();
        let entered = rig.hyperboost(1, true).await;
        assert_eq!(
            entered["result"],
            json!({"status":managed["status"],"message":managed["message"]}),
            "{name}: {entered}"
        );
        assert_eq!(managed["hyperBoostWrites"], 1, "{name}");
        assert_eq!(managed["performanceWrites"], 0, "{name}");
        assert_eq!(managed["gpuWrites"], 0, "{name}");
        assert_eq!(setters(&rig), enable(), "{name}");
        assert_eq!(fake.sets(), sets, "{name}");
        let offsets = managed["offsets"].as_object().unwrap();
        assert_eq!(
            fake.current(),
            (
                offsets["coreMegahertz"].as_i64().unwrap() as i32,
                offsets["memoryMegahertz"].as_i64().unwrap() as i32
            ),
            "{name}"
        );
        let Called::Done(management) = lane.call_for_tests(|m| m.state()) else {
            panic!("the management state");
        };
        assert_eq!(
            format!("{management:?}"),
            managed["gpuManagement"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(managed["writesBlocked"], false, "{name}");
        assert!(!fenced(&rig, CALL_BUDGET), "{name}");
        assert_eq!(hyperboost_active(&rig.get().await), true, "{name}");
        rig.stop_in_hyperboost().await;
    }
}

/// The 8c review's probe: enter, tune while owned, exit, enter again. The
/// tuning the request stored is the saved intent: the exit restores it with
/// the saved destination, and the second entry is admitted, as managed's is
/// (`reenter`). Before the entry admitted a saved GPU clock effect it was
/// refused with managed's intent text.
#[tokio::test]
async fn entry_after_an_owned_tuning_is_admitted_and_the_exit_restored_it() {
    let managed = entry_steps("reenter");
    let fake = Fake::new(0, 0);
    let (rig, _lane) = tuned_rig(&fake);
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(
        entered["result"]["status"], managed[0]["status"],
        "{entered}"
    );
    let tuned = rig.gpu_clock_set(2, 150, 600).await;
    assert_eq!(
        tuned["result"],
        json!({"status":managed[1]["status"],"message":managed[1]["message"]}),
        "{tuned}"
    );
    assert_eq!(fake.current(), (150, 600));
    let exit = rig.hyperboost(3, false).await;
    assert_eq!(exit["result"]["status"], managed[2]["status"], "{exit}");
    assert_eq!(managed[2]["performance"], "Balanced");
    assert_eq!(hyperboost_active(&rig.get().await), false);
    // The exit restored what the request stored.
    assert_eq!(fake.current(), (150, 600));
    let again = rig.hyperboost(4, true).await;
    assert_eq!(
        again["result"],
        json!({"status":managed[3]["status"],"message":managed[3]["message"]}),
        "{again}"
    );
    assert_ne!(again["result"]["message"], ENTRY_NOT_ADMITTED);
    assert_eq!(hyperboost_active(&rig.get().await), true);
    assert_eq!(fake.current(), (150, 600));
    rig.stop_in_hyperboost().await;
}

/// Without the lane no tuning is restorable, and the entry keeps managed's
/// refusal text before any row (managed's capability has no GPU overclock
/// access then): a saved GPU clock effect is not admitted intent.
#[tokio::test]
async fn an_entry_without_the_lane_refuses_a_saved_tuning() {
    let rig = rig_at(0, 0, FULL, tuned_files());
    let entered = rig.hyperboost(1, true).await;
    assert_eq!(
        entered["result"],
        json!({"status":2,"message":ENTRY_NOT_ADMITTED}),
        "{entered}"
    );
    assert!(setters(&rig).is_empty());
    assert!(rows(&rig).is_empty());
    rig.stop().await;
}
