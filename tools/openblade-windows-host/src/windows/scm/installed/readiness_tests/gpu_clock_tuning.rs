//! GPU clock tuning on `setPerformanceOverride` through the installed
//! dispatcher (`thermal_gpu`): the paired write's NVML preflight before any
//! firmware row and its submission after the independent readback, the
//! GPU-only setter, a refused preflight, an NVML failure mid-pair, an
//! uncertain submission that stops further writes until a read-only
//! resolution, and the resume and power-change boundaries. Every NVML call
//! is scripted (`gpu_clock_offsets::fake`).
use super::*;
use crate::installed::readiness::thermal_gpu::CALL_BUDGET;
use crate::installed::readiness::thermal_mutation::{PENDING_OTHER, PENDING_PERFORMANCE};
use crate::installed::readiness::{
    gpu_clock_offsets::{Management, RZ09_0581, Worker, fake::Fake},
    thermal_gpu::{Backend, Lane},
};
use std::sync::atomic::AtomicU64;

const FULL: u8 = 15;
const STORED: &str = "Performance override intent was stored. Hardware result: ";

/// A rig at `selector` with Automatic fans on a full adapter, its GPU
/// clock tuning over `fake` with an idle dGPU, its gate generation and its
/// Windows power generation read from the returned counters.
pub(super) fn rig_at(selector: u8, fake: &Fake) -> (Rig, Arc<AtomicU64>, Arc<AtomicU64>) {
    let (rig, _, gate, power) = rig_with(MemoryFiles::default(), selector, fake, Arc::default());
    (rig, gate, power)
}

/// Composes GPU clock tuning over `fake` into `rig`, with an idle dGPU
/// whose activity read sleeps `slow` ms once when it is set.
pub(super) fn compose(rig: &Rig, fake: &Fake, slow: Arc<AtomicU64>) -> Arc<Lane> {
    compose_with(rig, fake, slow, Arc::default())
}

/// `compose` with the dGPU active while `active` is set.
fn compose_with(
    rig: &Rig,
    fake: &Fake,
    slow: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
) -> Arc<Lane> {
    let driver = fake.clone();
    let worker = Worker::spawn(move || {
        Management::new(
            Box::new(driver) as Backend,
            Box::new(move || {
                let ms = slow.swap(0, Ordering::AcqRel);
                if ms > 0 {
                    std::thread::sleep(Duration::from_millis(ms));
                }
                Some(active.load(Ordering::Acquire))
            }),
            RZ09_0581,
        )
    })
    .unwrap();
    let lane = Arc::new(Lane::new(worker));
    rig.runtime.compose_gpu(lane.clone());
    lane
}

/// Whether the runtime's thermal writers are fenced now, by the fence a
/// writer admitted now reads (`Runtime::gpu_fence`).
pub(super) fn fenced(rig: &Rig, budget: Duration) -> bool {
    rig.runtime.gpu_fence().is_some_and(|fenced| fenced(budget))
}

/// The firmware exchanges the rig has carried, reads included.
fn exchanges(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().sent.len()
}

/// `rig_at` over `files`, returning its lane too; the dGPU activity read
/// sleeps `slow` ms once when it is set.
fn rig_with(
    files: MemoryFiles,
    selector: u8,
    fake: &Fake,
    slow: Arc<AtomicU64>,
) -> (Rig, Arc<Lane>, Arc<AtomicU64>, Arc<AtomicU64>) {
    rig_active(files, selector, fake, slow, Arc::default())
}

/// `rig_with` with the dGPU active while `active` is set.
fn rig_active(
    files: MemoryFiles,
    selector: u8,
    fake: &Fake,
    slow: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
) -> (Rig, Arc<Lane>, Arc<AtomicU64>, Arc<AtomicU64>) {
    let rig = Rig::new(files);
    {
        let mut s = rig.port.state.lock().unwrap();
        s.selectors = [selector; 2];
        s.fans = [0; 2];
        s.actual = FULL;
    }
    let lane = compose_with(&rig, fake, slow, active);
    let gate = Arc::new(AtomicU64::new(0));
    let power = Arc::new(AtomicU64::new(1));
    let (g, p) = (gate.clone(), power.clone());
    rig.runtime.read_low_power(move || {
        Some(openblade_domain::low_power_gate::Transition {
            generation: g.load(Ordering::Acquire),
            timestamp: 0,
        })
    });
    rig.runtime
        .read_power_generation(move || Some(p.load(Ordering::Acquire)));
    (rig, lane, gate, power)
}

fn tuned(preset: i32, enabled: bool, core: i32, memory: i32) -> Value {
    let mut request = value(preset, 1);
    let offsets = json!({"coreMegahertz":core,"memoryMegahertz":memory});
    request["gpuClockTuning"] = json!({
        "enabled": enabled,
        "offsets": offsets,
        "effectiveOffsets": if enabled {
            offsets.clone()
        } else {
            json!({"coreMegahertz":0,"memoryMegahertz":0})
        },
    });
    request
}

fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}

fn message(reply: &Value) -> &str {
    reply["result"]["message"].as_str().unwrap()
}

#[tokio::test]
async fn a_paired_write_submits_the_offsets_after_the_confirmed_preset() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(
        message(&reply),
        "Bounded thermal preset and GPU clock tuning confirmed by independent readback."
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [2; 2]);
    assert_eq!(fake.current(), (125, 500));
    // One preflight query, and the core and memory writes.
    assert_eq!(fake.sets(), 2);
    rig.stop().await;
}

#[tokio::test]
async fn a_confirmed_preset_takes_the_gpu_only_setter_and_a_match_writes_nothing() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(2, &fake);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(writes(&rig), 0);
    assert_eq!(fake.current(), (125, 500));
    let sets = fake.sets();
    // Already confirmed: neither firmware nor NVML is written.
    let reply = rig.set(2, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!((writes(&rig), fake.sets()), (0, sets));
    rig.stop().await;
}

#[tokio::test]
async fn no_tuning_relinquishes_and_writes_no_offsets() {
    let fake = Fake::new(50, 50);
    let (rig, _, _) = rig_at(0, &fake);
    let reply = rig.set(1, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(
        message(&reply),
        "Bounded thermal preset confirmed by independent paired readback."
    );
    // The driver keeps what it holds: nothing restores it. The lane's first
    // call opened NVML only for managed's one support probe, which reads the
    // ranges (`Management::installed_support`).
    assert_eq!(
        (fake.sets(), fake.inits(), fake.queries(), fake.current()),
        (0, 1, 2, (50, 50))
    );
    rig.stop().await;
}

#[tokio::test]
async fn a_refused_preflight_stores_the_intent_and_writes_nothing() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    // Inside the contract, outside the RZ09-0581 envelope.
    let reply = rig.set(1, tuned(2, true, 401, 0)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(
        message(&reply),
        format!(
            "{STORED}Performance is unavailable: The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver."
        )
    );
    assert_eq!((writes(&rig), fake.sets()), (0, 0));
    assert!(
        rig.files
            .read("thermal-mutation.journal")
            .unwrap()
            .is_none()
    );
    let saved: Value =
        serde_json::from_slice(&rig.files.read("manual-overrides.json").unwrap().unwrap()).unwrap();
    assert_eq!(
        saved["overrides"]["gpuClockTuning"]["offsets"]["coreMegahertz"],
        401
    );
    rig.stop().await;
}

#[tokio::test]
async fn a_refused_write_admission_stores_nothing_and_calls_no_nvml() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    rig.custody.activation_refusal.store(1, Ordering::Release);
    let reply = rig.set(2, tuned(0, true, 200, 600)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!((writes(&rig), fake.inits(), fake.sets()), (0, 0, 0));
    assert!(rig.files.read("manual-overrides.json").unwrap().is_none());
    rig.stop().await;
}

/// Makes the NVML submission fail after its core write, with a failing
/// restore, from the first firmware write on: after the preflight, before
/// the submission. `lost` also makes the driver unreadable then.
pub(super) fn fail_after_firmware(rig: &Rig, fake: &Fake, lost: bool) {
    let mut state = rig.port.state.lock().unwrap();
    let previous = state.before_write.take().unwrap();
    let fake = fake.clone();
    state.before_write = Some(Arc::new(move |number| {
        previous(number);
        fake.with(|d| {
            d.sets_fail = true;
            d.storing_failures = 1;
            d.lose_on_set = lost;
        });
    }));
}

#[tokio::test]
async fn an_nvml_failure_mid_pair_is_indeterminate_and_is_not_replayed() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    fail_after_firmware(&rig, &fake, false);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    let message = message(&reply);
    assert!(
        message.starts_with(&format!(
            "{STORED}Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. "
        )),
        "{message}"
    );
    assert!(
        message.ends_with("Fresh readback did not match the requested or prior performance state."),
        "{message}"
    );
    // The firmware half stands; the core write and its failed restore are
    // the only NVML writes.
    assert_eq!(rig.port.state.lock().unwrap().selectors, [2; 2]);
    assert_eq!(fake.sets(), 2);
    assert_eq!(fake.current(), (125, 0));
    rig.stop().await;
}

#[tokio::test]
async fn an_uncertain_submission_stops_writes_until_a_read_only_resolution() {
    let fake = Fake::new(0, 0);
    let (rig, _, power) = rig_at(0, &fake);
    fail_after_firmware(&rig, &fake, true);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    assert!(
        message(&reply).ends_with("Fresh readback cannot confirm the GPU clock offsets."),
        "{reply}"
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let shown = async || write_doubts::shown(&rig).await;
    assert_eq!(shown().await, IN_DOUBT());
    super::fresh_observe(&rig).await;
    assert_eq!(shown().await, IN_DOUBT());
    let (firmware, sets, inits) = (writes(&rig), fake.sets(), fake.inits());
    // The dGPU is idle and the ungated query was spent: every next step is
    // refused before any firmware row, with or without tuning.
    for (n, request) in [(2, tuned(0, true, 125, 500)), (3, value(0, 1))] {
        let reply = rig.set(n, request).await;
        assert_eq!(reply["result"]["status"], 2, "{reply}");
        assert_eq!(
            message(&reply),
            format!(
                "{STORED}A thermal write requires read-only reconciliation before the performance command can be submitted."
            )
        );
    }
    assert_eq!(
        (writes(&rig), fake.sets(), fake.inits()),
        (firmware, sets, inits)
    );
    // A power change allows one more read-only query, which resolves it:
    // the core landed, so the confirmed preset takes the GPU-only setter.
    power.fetch_add(1, Ordering::AcqRel);
    let reply = rig.set(4, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(writes(&rig), firmware);
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(shown().await, write_doubts::open());
    rig.stop().await;
}

/// Requests a preset whose clock submission the driver neither confirms nor
/// refuses.
pub(super) async fn doubted_submission(rig: &Rig, fake: &Fake) {
    fail_after_firmware(rig, fake, true);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 3, "{reply}");
}

/// What the status shows while a clock submission is not confirmed. It gives
/// no reason: the next reading of the driver may end it.
const IN_DOUBT: fn() -> (bool, Value, u64) = || (true, json!([0]), 0);

/// A submission in doubt closes the controls, so no request could end it. The
/// Service's own observation does, by reading the driver as managed's does:
/// once after a power change, and always while the dGPU is active. It submits
/// nothing. An idle dGPU is not woken for it.
#[tokio::test]
async fn an_observation_ends_the_block_of_a_submission_in_doubt() {
    for wakes in [false, true] {
        let fake = Fake::new(0, 0);
        let active = Arc::new(AtomicBool::new(false));
        let (rig, _, _, power) = rig_active(
            MemoryFiles::default(),
            0,
            &fake,
            Arc::default(),
            active.clone(),
        );
        super::fresh_observe(&rig).await;
        assert_eq!(write_doubts::shown(&rig).await, write_doubts::open());
        doubted_submission(&rig, &fake).await;
        assert_eq!(write_doubts::shown(&rig).await, IN_DOUBT());
        fake.with(|d| {
            d.sets_fail = false;
            d.queries_fail = false;
            d.lose_on_set = false;
        });
        let (firmware, sets, inits) = (writes(&rig), fake.sets(), fake.inits());
        for _ in 0..5 {
            super::fresh_observe(&rig).await;
            assert_eq!(write_doubts::shown(&rig).await, IN_DOUBT());
        }
        assert_eq!(fake.inits(), inits, "an idle dGPU was woken");
        if wakes {
            active.store(true, Ordering::Release);
        } else {
            power.fetch_add(1, Ordering::AcqRel);
        }
        assert_eq!(super::fresh_observe(&rig).await["success"], true);
        assert_eq!(write_doubts::shown(&rig).await, write_doubts::open());
        assert_eq!((writes(&rig), fake.sets()), (firmware, sets), "replayed");
        rig.stop().await;
    }
}

/// No GPU call runs in low power, the observation's read for a submission in
/// doubt and the activity read before it included, also while the dGPU is
/// active: the block waits for the resume.
#[tokio::test]
async fn an_observation_in_low_power_reads_no_gpu_for_a_submission_in_doubt() {
    let fake = Fake::new(0, 0);
    let unread = Arc::new(AtomicU64::new(0));
    let (rig, _, gate, power) = rig_active(
        MemoryFiles::default(),
        0,
        &fake,
        unread.clone(),
        Arc::new(AtomicBool::new(true)),
    );
    super::fresh_observe(&rig).await;
    doubted_submission(&rig, &fake).await;
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let calls = || (fake.inits(), fake.queries(), fake.sets());
    let before = calls();
    // The next activity read takes this to zero.
    unread.store(1, Ordering::Release);
    gate.fetch_add(1, Ordering::AcqRel);
    // A power change would allow the one query that ignores the activity.
    power.fetch_add(1, Ordering::AcqRel);
    for _ in 0..2 {
        assert_eq!(super::fresh_observe(&rig).await["success"], true);
        assert_eq!(write_doubts::shown(&rig).await, IN_DOUBT());
    }
    assert_eq!(calls(), before);
    assert_eq!(unread.load(Ordering::Acquire), 1, "the activity was read");
    gate.fetch_add(1, Ordering::AcqRel);
    assert_eq!(super::fresh_observe(&rig).await["success"], true);
    assert_eq!(write_doubts::shown(&rig).await, write_doubts::open());
    assert_eq!(fake.sets(), before.2, "replayed");
    rig.stop().await;
}

/// Managed refuses a one-shot control while any thermal write is in doubt,
/// and nothing is sent for it.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_submission_in_doubt_refuses_the_one_shot_controls() {
    let fake = Fake::new(0, 0);
    let (rig, _, power) = rig_at(0, &fake);
    super::fresh_observe(&rig).await;
    doubted_submission(&rig, &fake).await;
    let control = |n: u8| json!({"operation":"applyOneShotLaptopControl","version":95,"requestId":format!("aaaaaaaa-bbbb-cccc-1111-{n:012}"),"value":{"control":3,"enabled":true,"functionKeyMode":null}});
    let reply = rig.request(control(41)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    let sent = || rig.port.state.lock().unwrap().one_shot_sent.len();
    assert_eq!(sent(), 0);
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    power.fetch_add(1, Ordering::AcqRel);
    super::fresh_observe(&rig).await;
    let reply = rig.request(control(42)).await;
    assert_ne!(reply["result"]["status"], 2, "{reply}");
    assert!(sent() > 0);
    rig.stop().await;
}

#[tokio::test]
async fn a_resume_withdraws_a_confirmed_reset() {
    let fake = Fake::new(0, 0);
    let (rig, gate, _) = rig_at(0, &fake);
    // A paired disable submits the reset.
    let reply = rig.set(1, tuned(2, false, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let (sets, inits) = (fake.sets(), fake.inits());
    // The next paired disable reuses it: no query and no write.
    let reply = rig.set(2, tuned(0, false, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!((fake.sets(), fake.inits()), (sets, inits));
    // After a suspend and resume it is not evidence: the paired disable
    // queries and submits the reset again.
    gate.fetch_add(2, Ordering::AcqRel);
    let reply = rig.set(3, tuned(2, false, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(fake.inits(), inits + 2);
    assert_eq!(fake.sets(), sets + 2);
    rig.stop().await;
}

/// Write admission lost after the independent firmware readback, before the
/// NVML submission: the submission is not made and the paired write is
/// indeterminate. Found by refusing each successive admission in turn.
#[tokio::test]
async fn admission_lost_before_the_submission_submits_no_offsets() {
    let mut found = false;
    for n in 1..=200 {
        let fake = Fake::new(0, 0);
        let (rig, _, _) = rig_at(0, &fake);
        rig.custody.read_refuse_at.store(n, Ordering::Release);
        let reply = rig.set(1, tuned(2, true, 125, 500)).await;
        let landed = rig.port.state.lock().unwrap().selectors == [2; 2];
        let refused = reply["result"]["message"].as_str().is_some_and(|m| {
            m.contains("GPU clock tuning lost its write admission before it was submitted.")
        });
        rig.stop().await;
        if landed && refused {
            assert_eq!(reply["result"]["status"], 3, "{reply}");
            assert_eq!(fake.sets(), 0);
            assert_eq!(fake.current(), (0, 0));
            found = true;
            break;
        }
        // Any other refusal point submits no offsets either.
        assert!(
            fake.sets() == 0 || fake.current() == (125, 500),
            "{n}: {reply}"
        );
    }
    assert!(found);
}

/// A firmware half its independent readback does not confirm submits no
/// offsets: only the preflight reached NVML.
#[tokio::test]
async fn an_unconfirmed_firmware_half_submits_no_offsets() {
    for timeout in [false, true] {
        let fake = Fake::new(0, 0);
        let (rig, _, _) = rig_at(0, &fake);
        {
            let mut state = rig.port.state.lock().unwrap();
            if timeout {
                state.final_read_timeout = true;
            } else {
                state.mismatch = true;
            }
        }
        let reply = rig.set(1, tuned(2, true, 125, 500)).await;
        assert_ne!(reply["result"]["status"], 1, "{reply}");
        assert!(writes(&rig) > 0, "{reply}");
        assert_eq!((fake.sets(), fake.current()), (0, (0, 0)), "{reply}");
        rig.stop().await;
    }
}

/// Leaves the lane's management with an unconfirmable submission on a
/// driver that stays unreadable, so the runtime's fence read, which spends
/// the one ungated query, cannot resolve it.
pub(super) fn leave_uncertain(rig: &Rig, lane: &Lane, fake: &Fake) {
    fake.with(|d| {
        d.sets_fail = true;
        d.storing_failures = 1;
        d.lose_on_set = true;
    });
    let _ = lane.call_for_tests(|m| {
        let _ = m.set(
            openblade_domain::profile_set::model::GpuClockOffsets {
                core_megahertz: 125,
                memory_megahertz: 500,
            },
            true,
        );
    });
    fake.with(|d| {
        d.sets_fail = false;
        d.lose_on_set = false;
    });
    assert!(fenced(rig, CALL_BUDGET));
}

async fn report(rig: &Rig, sequence: i64, path: Option<&str>) -> Value {
    rig.request(json!({"operation":"reportApplicationContext","version":95,"requestId":format!("bbbbbbbb-bbbb-cccc-dddd-{sequence:012}"),"instanceId":"cccccccc-bbbb-cccc-dddd-000000000003","sequence":sequence,"executablePath":path})).await
}

/// Review F-A: the GPU half is bounded by the request. A submission that
/// outlasts it is replied Failed and indeterminate before the deadline, and
/// fences every thermal writer until it ends on the worker. Before the fix
/// no reply arrived and the offsets landed after the request was dropped.
#[tokio::test]
async fn a_gpu_submission_outlasting_its_request_replies_failed_and_fences_writes() {
    keep_real_clock();
    let fake = Fake::new(0, 0);
    let slow = Arc::new(AtomicU64::new(0));
    let (rig, _, _, _) = rig_with(MemoryFiles::default(), 0, &fake, slow.clone());
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    // The preflight's activity read takes 1.3 s and the submission blocks
    // in the driver.
    slow.store(1300, Ordering::Release);
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let started = std::time::Instant::now();
    let reply = rig.set(2, tuned(0, true, 200, 600)).await;
    assert!(started.elapsed() < Duration::from_secs(6), "{reply}");
    assert_eq!(reply["result"]["status"], 3, "{reply}");
    assert_eq!(
        message(&reply),
        format!(
            "{STORED}Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. GPU clock tuning did not finish within its budget."
        )
    );
    assert_eq!(rig.port.state.lock().unwrap().selectors, [5; 2]);
    // Its caller has gone: it is in doubt until it ends, whoever asks.
    assert_eq!(write_doubts::shown(&rig).await, IN_DOUBT());
    super::fresh_observe(&rig).await;
    assert_eq!(write_doubts::shown(&rig).await, IN_DOUBT());
    // While it runs no thermal writer reaches firmware.
    assert!(fenced(&rig, Duration::ZERO));
    let firmware = writes(&rig);
    let reply = rig.set(3, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(message(&reply), format!("{STORED}{PENDING_PERFORMANCE}"));
    assert_eq!(writes(&rig), firmware);
    release.send(()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while fenced(&rig, Duration::ZERO) && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    // It ended on the worker, which recorded what the driver holds.
    assert_eq!(write_doubts::shown(&rig).await, write_doubts::open());
    assert!(!fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.current(), (200, 600));
    let reply = rig.set(4, tuned(2, true, 200, 600)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(rig.port.state.lock().unwrap().selectors, [2; 2]);
    rig.stop().await;
}

/// Review F-B: an uncertain GPU submission fences the fan writers too,
/// with managed's `ScopedThermalWriteBlockReason`: a manual fan request and
/// a return to Automatic that carries the saved preset store their intent
/// and write nothing. Before the fix both wrote firmware.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn an_uncertain_gpu_submission_fences_fan_writes() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles_with(2, Some(2));
    let (rig, _, _, _) = rig_with(files, 0, &fake, Arc::default());
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    rig.get().await;
    fail_after_firmware(&rig, &fake, true);
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert!(
        message(&reply).ends_with("Fresh readback cannot confirm the GPU clock offsets."),
        "{reply}"
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    // The saved preset becomes Silent; its step is refused.
    let reply = rig.set(3, value(0, 1)).await;
    assert_eq!(message(&reply), format!("{STORED}{PENDING_PERFORMANCE}"));
    let before = (writes(&rig), rig.port.state.lock().unwrap().fans);
    let manual = rig.request(fan_request(10, Some(1), 3700)).await;
    assert_eq!(manual["result"]["status"], 2, "{manual}");
    assert_eq!(
        manual["result"]["message"],
        format!("Fan override intent was stored. Hardware result: {PENDING_OTHER}")
    );
    let back = rig.request(fan_request(11, None, 0)).await;
    assert_eq!(back["result"]["status"], 2, "{back}");
    assert_eq!(
        back["result"]["message"],
        format!("Fan override was cleared. Hardware result: {PENDING_OTHER}")
    );
    let after = {
        let s = rig.port.state.lock().unwrap();
        (s.writes, s.fans, s.selectors)
    };
    assert_eq!((after.0, after.1), before);
    assert_eq!(after.2, [2; 2]);
    rig.stop().await;
}

/// Delta review F2 (D2) for a fan writer: with the dGPU idle and the
/// driver readable again, a manual fan request stays fenced until a power
/// change rearms its fence's one ungated query, which then resolves the
/// management read-only and releases the request. Before the fix the fence
/// crossed no boundary and the request stayed fenced.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_power_change_releases_a_fenced_fan_request_after_a_read() {
    let fake = Fake::new(0, 0);
    let (rig, lane, _, power) = rig_with(MemoryFiles::default(), 0, &fake, Arc::default());
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    rig.get().await;
    leave_uncertain(&rig, &lane, &fake);
    let sets = fake.sets();
    fake.with(|d| d.queries_fail = false);
    let firmware = writes(&rig);
    let manual = rig.request(fan_request(10, Some(1), 3700)).await;
    assert_eq!(manual["result"]["status"], 2, "{manual}");
    assert_eq!(
        manual["result"]["message"],
        format!("Fan override intent was stored. Hardware result: {PENDING_OTHER}")
    );
    assert_eq!(writes(&rig), firmware);
    power.fetch_add(1, Ordering::AcqRel);
    let manual = rig.request(fan_request(11, Some(1), 3700)).await;
    assert_eq!(manual["result"]["status"], 1, "{manual}");
    assert!(writes(&rig) > firmware);
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    assert_eq!(fake.sets(), sets);
    rig.stop().await;
}

/// A request-driven reconciliation is fenced as every other thermal writer
/// is: the changed report's steps are refused with nothing written, and the
/// writers are released once the submission is resolved read-only.
#[tokio::test]
async fn an_uncertain_gpu_submission_fences_a_trigger_reconciliation() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles(1);
    let (rig, lane, _, power) = rig_with(files, 0, &fake, Arc::default());
    // The lane has seen this power generation, as after an earlier step.
    let seen = crate::installed::readiness::thermal_gpu::Boundary {
        gate: Some(0),
        power: Some(1),
        source: None,
    };
    lane.prepare(
        seen,
        None,
        true,
        None,
        crate::installed::readiness::thermal_gpu::Subject::Performance,
        CALL_BUDGET,
    );
    leave_uncertain(&rig, &lane, &fake);
    let refused = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert!(
        refused["result"]["message"]
            .as_str()
            .unwrap()
            .contains(PENDING_OTHER),
        "{refused}"
    );
    assert_ne!(refused["result"]["status"], 1, "{refused}");
    assert_eq!(writes(&rig), 0);
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    // A power change rearms one query; the driver reads again and the next
    // explicit step resolves it read-only, releasing the writers.
    fake.with(|d| d.queries_fail = false);
    power.fetch_add(1, Ordering::AcqRel);
    let reply = rig.set(2, tuned(2, true, 125, 0)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert!(!fenced(&rig, CALL_BUDGET));
    rig.stop().await;
}

/// Delta review F1 (D1): a pending GPU clock confirmation refuses a
/// reconciliation at its admission, before any firmware read, and keeps the
/// pair's debt as the journal fence does, however many reports it refuses.
/// Once a read resolves the management, the next report applies the owed
/// profile. Before the fix the refused steps settled the debt, so nothing
/// applied the profile after the fence cleared.
#[tokio::test]
async fn a_reconciliation_refused_by_a_pending_gpu_confirmation_stays_owed() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles(1);
    let (rig, lane, _, _) = rig_with(files, 0, &fake, Arc::default());
    leave_uncertain(&rig, &lane, &fake);
    let sets = fake.sets();
    let read = exchanges(&rig);
    let game = Some(r"C:\Games\Game.exe");
    // More reports than a debt has retries.
    for sequence in 1..=4 {
        let refused = report(&rig, sequence, game).await;
        assert_eq!(refused["result"]["status"], 2, "{refused}");
        assert!(message(&refused).ends_with(PENDING_OTHER), "{refused}");
        assert_eq!(exchanges(&rig), read, "{refused}");
        assert_eq!(rig.runtime.owed_attempts(SID, 7), Some(0), "{refused}");
    }
    // The management resolves read-only, as once the dGPU is active.
    fake.with(|d| d.queries_fail = false);
    let _ = lane.call_for_tests(|m| {
        m.rearm();
        let _ = m.read();
    });
    assert!(!fenced(&rig, CALL_BUDGET));
    let applied = report(&rig, 5, game).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_eq!(rig.port.state.lock().unwrap().selectors, [2; 2]);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), None);
    assert_eq!(fake.sets(), sets);
    rig.stop().await;
}

/// Delta review F2: a Windows power change rearms the fence's one ungated
/// query, so with the dGPU idle the next report's admission resolves the
/// management read-only and runs what the pair owes. Without a power
/// change the spent query stays spent and the writers stay fenced. Before
/// the fix the fence's read crossed no boundary, so only an explicit
/// performance step could take the rearmed query.
#[tokio::test]
async fn a_power_change_rearms_the_fence_read_for_what_a_pair_owes() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles(1);
    let (rig, lane, _, power) = rig_with(files, 0, &fake, Arc::default());
    leave_uncertain(&rig, &lane, &fake);
    let sets = fake.sets();
    let game = Some(r"C:\Games\Game.exe");
    let refused = report(&rig, 1, game).await;
    assert!(message(&refused).ends_with(PENDING_OTHER), "{refused}");
    // The driver reads again, but the dGPU is idle and the query was spent.
    fake.with(|d| d.queries_fail = false);
    let inits = fake.inits();
    let refused = report(&rig, 2, game).await;
    assert!(message(&refused).ends_with(PENDING_OTHER), "{refused}");
    assert_eq!(fake.inits(), inits);
    assert_eq!(rig.port.state.lock().unwrap().selectors, [0; 2]);
    power.fetch_add(1, Ordering::AcqRel);
    let applied = report(&rig, 3, game).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    assert_eq!(fake.inits(), inits + 1);
    assert_eq!(rig.port.state.lock().unwrap().selectors, [2; 2]);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), None);
    assert_eq!(fake.sets(), sets);
    rig.stop().await;
}

/// Delta review F2 for a read that fails: the rearmed query is spent by a
/// read the driver refuses, the writers stay fenced, and the next fence at
/// the same boundary queries nothing.
#[tokio::test]
async fn a_rearmed_fence_read_that_fails_keeps_the_writers_fenced() {
    let fake = Fake::new(0, 0);
    let (rig, lane, _, power) = rig_with(MemoryFiles::default(), 0, &fake, Arc::default());
    leave_uncertain(&rig, &lane, &fake);
    power.fetch_add(1, Ordering::AcqRel);
    let inits = fake.inits();
    assert!(fenced(&rig, CALL_BUDGET));
    let spent = fake.inits();
    assert!(spent > inits);
    fake.with(|d| d.queries_fail = false);
    assert!(fenced(&rig, CALL_BUDGET));
    assert_eq!(fake.inits(), spent);
    rig.stop().await;
}

/// Delta review F2 while a call is outstanding: a power change releases
/// nothing until the call ends, however readable the driver is.
#[tokio::test]
async fn a_power_change_releases_no_writer_while_a_gpu_call_runs() {
    let fake = Fake::new(0, 0);
    let (rig, lane, _, power) = rig_with(MemoryFiles::default(), 0, &fake, Arc::default());
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let (started, running) = std::sync::mpsc::channel();
    let busy = {
        let lane = lane.clone();
        std::thread::spawn(move || {
            lane.call_for_tests(move |m| {
                started.send(()).unwrap();
                let _ = m.set(tuning_offsets(), true);
            })
        })
    };
    running.recv().unwrap();
    power.fetch_add(1, Ordering::AcqRel);
    assert!(fenced(&rig, CALL_BUDGET));
    release.send(()).unwrap();
    assert!(matches!(
        busy.join().unwrap(),
        crate::installed::readiness::gpu_clock_offsets::Called::Done(())
    ));
    assert!(!fenced(&rig, CALL_BUDGET));
    rig.stop().await;
}

fn tuning_offsets() -> openblade_domain::profile_set::model::GpuClockOffsets {
    openblade_domain::profile_set::model::GpuClockOffsets {
        core_megahertz: 125,
        memory_megahertz: 500,
    }
}

/// Delta review F1 for a profile save: a save whose reconciliation a
/// pending GPU clock confirmation refuses is stored, reads no firmware and
/// stays owed, so the report after the fence clears applies it. Before the
/// fix the refused save settled what the pair owed.
#[tokio::test]
async fn a_profile_save_refused_by_a_pending_gpu_confirmation_stays_owed() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles(1);
    let (rig, lane, _, _) = rig_with(files, 0, &fake, Arc::default());
    let game = Some(r"C:\Games\Game.exe");
    let applied = report(&rig, 1, game).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    let applied = rig.port.state.lock().unwrap().selectors;
    leave_uncertain(&rig, &lane, &fake);
    let read = exchanges(&rig);
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"] = json!(0);
    let saved = rig
        .request(json!({"operation":"updateProfiles","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000009","profiles":profiles}))
        .await;
    assert_eq!(saved["result"]["status"], 0, "{saved}");
    assert_eq!(
        message(&saved),
        format!("Profiles were stored. {PENDING_OTHER}")
    );
    assert_eq!(exchanges(&rig), read);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), Some(0));
    fake.with(|d| d.queries_fail = false);
    let _ = lane.call_for_tests(|m| {
        m.rearm();
        let _ = m.read();
    });
    let renewed = report(&rig, 2, game).await;
    assert_eq!(renewed["result"]["status"], 1, "{renewed}");
    assert_ne!(rig.port.state.lock().unwrap().selectors, applied);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), None);
    rig.stop().await;
}

/// Owned Stop's handback to firmware Automatic is fenced too (managed
/// blocks prior-authority cleanup while a confirmation is pending): the
/// fans stay as OpenBlade left them and nothing is written.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn an_uncertain_gpu_submission_fences_the_owned_stop_handback() {
    for composed in [true, false] {
        let fake = Fake::new(0, 0);
        let (rig, lane, _, _) = rig_with(MemoryFiles::default(), 0, &fake, Arc::default());
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        rig.get().await;
        let manual = rig.request(fan_request(10, Some(1), 3700)).await;
        assert_eq!(manual["result"]["status"], 1, "{manual}");
        if composed {
            let custody = rig.custody.clone();
            rig.runtime
                .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
        }
        leave_uncertain(&rig, &lane, &fake);
        let firmware = writes(&rig);
        rig.origin.stop();
        let _ = rig.source.lock().await.drain().await;
        let state = rig.port.state.lock().unwrap();
        assert_eq!((state.writes, state.fans), (firmware, [1, 1]), "{composed}");
    }
}

/// Delta review LOW-2: owned Stop's handback reads a fence built at Stop,
/// not at the owner's request, so an unplug that no fence has seen rearms
/// its one ungated query: the readable driver resolves the management and
/// the fans are handed back to Automatic, with no NVML write. Before the fix
/// the handback crossed no power change, its read stayed gated and the fans
/// stayed manual.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn an_owned_stop_after_an_unseen_unplug_hands_the_fans_back() {
    let fake = Fake::new(0, 0);
    let (rig, lane, _, power) = rig_with(MemoryFiles::default(), 0, &fake, Arc::default());
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    rig.get().await;
    let manual = rig.request(fan_request(10, Some(1), 3700)).await;
    assert_eq!(manual["result"]["status"], 1, "{manual}");
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
    leave_uncertain(&rig, &lane, &fake);
    let sets = fake.sets();
    fake.with(|d| d.queries_fail = false);
    let firmware = writes(&rig);
    // The unplug moves the Windows power generation and the owner's epoch.
    power.fetch_add(1, Ordering::AcqRel);
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
    let state = rig.port.state.lock().unwrap();
    assert!(state.writes > firmware);
    assert_eq!(state.fans, [0, 0]);
    assert_eq!(fake.sets(), sets);
}

/// A profile save is a reconciliation, and a reconciliation applies the saved
/// GPU clock tuning with its preset: saving an active rule that carries
/// tuning writes the rule's preset and the offsets as one pair
/// (`gpu_tuning_restore`). Managed stores a changed plugged-in tuning with no
/// application active and applies nothing (`profileSaved` in
/// `gpu-tuning-restore-vectors.json`); native compares an active
/// application's rule only, as it does without GPU tuning.
#[tokio::test]
async fn a_profile_save_with_gpu_clock_tuning_applies_it_with_the_preset() {
    let fake = Fake::new(0, 0);
    let files = MemoryFiles::default();
    files.profiles(1);
    let (rig, _, _, _) = rig_with(files, 0, &fake, Arc::default());
    let applied = report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(applied["result"]["status"], 1, "{applied}");
    let (firmware, sets) = (writes(&rig), fake.sets());
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    let game = &mut profiles["applicationProfiles"][0]["overrides"]["pluggedIn"];
    game["performance"] = json!(0);
    game["gpuClockTuning"] =
        json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}});
    let saved = rig
        .request(json!({"operation":"updateProfiles","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000009","profiles":profiles}))
        .await;
    assert_eq!(saved["result"]["status"], 1, "{saved}");
    assert!(writes(&rig) > firmware, "{saved}");
    assert!(fake.sets() > sets, "{saved}");
    assert_eq!(fake.current(), (125, 500));
    rig.stop().await;
}

/// A paired step's pace keeps time for its NVML submission
/// (`Permit::reserve`). At this fixture exchange pace the firmware recipe
/// alone fits the request, but not with the submission's 1 s reserve: the
/// paired step is refused before any row or setter, with nothing written.
#[tokio::test]
async fn a_paired_step_without_time_for_its_submission_writes_nothing() {
    for paired in [false, true] {
        let fake = Fake::new(0, 0);
        let (rig, _, _) = rig_at(0, &fake);
        rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(285));
        let request = if paired {
            tuned(2, true, 125, 500)
        } else {
            value(2, 1)
        };
        let reply = rig.set(1, request).await;
        rig.port.state.lock().unwrap().latency = None;
        if paired {
            assert_eq!(reply["result"]["status"], 2, "{reply}");
            assert_eq!(
                message(&reply),
                format!(
                    "{STORED}The remaining request time cannot cover this recipe at the measured device pace; no thermal setter was submitted."
                )
            );
            assert_eq!((writes(&rig), fake.sets()), (0, 0));
        } else {
            assert_eq!(reply["result"]["status"], 1, "{reply}");
        }
        rig.stop().await;
    }
}

/// The preflight's own call is bounded by what remains of the request, not
/// by the 5 s call cap: after slow exchanges have spent part of the
/// request, a preflight that outlasts the rest is refused as unresponsive,
/// with nothing written.
#[tokio::test]
async fn a_preflight_outlasting_the_rest_of_its_request_is_refused() {
    let fake = Fake::new(0, 0);
    let slow = Arc::new(AtomicU64::new(0));
    let (rig, _, _, _) = rig_with(MemoryFiles::default(), 0, &fake, slow.clone());
    let reply = rig.set(1, tuned(2, true, 125, 500)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let (firmware, sets) = (writes(&rig), fake.sets());
    // The exchanges before the preflight spend fixture time; the preflight's
    // activity read then takes 4 s, under the call cap but past what is
    // left of the request.
    rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(600));
    slow.store(4000, Ordering::Release);
    let reply = rig.set(2, tuned(0, true, 200, 600)).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(
        message(&reply),
        format!("{STORED}GPU clock management did not respond; no thermal setter was submitted.")
    );
    assert_eq!((writes(&rig), fake.sets()), (firmware, sets));
    rig.stop().await;
}

const STATUS_VECTORS: &str =
    include_str!("../../../../../tests/data/gpu-clock-offset-status-vectors.json");

/// Managed's status after each GPU clock outcome of a performance override
/// (`gpu-clock-offset-status-vectors.json`), replayed through the dispatcher:
/// the confirmed offsets after a confirmed write, and null after a relinquish
/// or an uncertain submission. Each row starts confirmed Balanced and takes
/// the GPU-only setter, as the managed row does. The managed fake names its
/// GPU "Test NVIDIA GPU"; native publishes the one name it admits, the only
/// deviation.
#[tokio::test]
async fn managed_gpu_clock_offset_status_vectors_replay_through_the_dispatcher() {
    let vectors: Value = serde_json::from_str(STATUS_VECTORS).unwrap();
    let rows = vectors["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let fake = Fake::new(0, 0);
        let (rig, _, _) = rig_at(0, &fake);
        let reply = rig.set(1, tuned(1, true, 125, 500)).await;
        assert_eq!(reply["result"]["status"], 1, "{name}: {reply}");
        let reply = match name {
            "confirmed" => reply,
            "relinquished" => rig.set(2, value(1, 1)).await,
            "uncertain" => {
                fake.with(|d| {
                    d.sets_fail = true;
                    d.storing_failures = 1;
                    d.lose_on_set = true;
                });
                rig.set(2, tuned(1, true, 150, 600)).await
            }
            other => panic!("unknown row {other}"),
        };
        assert_eq!(reply["result"]["status"], row["status"], "{name}: {reply}");
        let mut published =
            observed(&rig).await["status"]["confirmedState"]["gpuClockOffsets"].clone();
        if let Some(offsets) = published.as_object_mut() {
            assert_eq!(
                offsets["deviceName"], "NVIDIA GeForce RTX 5090 Laptop GPU",
                "{name}"
            );
            offsets["deviceName"] = json!("Test NVIDIA GPU");
        }
        assert_eq!(published, row["gpuClockOffsets"], "{name}");
        rig.stop().await;
    }
}

/// A status publishes the GPU overclock record and confirmed offsets only
/// beside a composed lane: a rig without one publishes managed's
/// absent-backend record and no offsets, and one with it publishes the
/// ReadWrite envelope.
#[tokio::test]
async fn the_gpu_overclock_record_follows_the_composed_lane() {
    let rig = Rig::new(MemoryFiles::default());
    rig.port.state.lock().unwrap().selectors = [0; 2];
    let status = observed(&rig).await;
    assert!(status["status"]["confirmedState"].is_object(), "{status}");
    assert!(status["status"]["capabilities"]["gpuOverclock"].is_null());
    assert!(status["status"]["confirmedState"]["gpuClockOffsets"].is_null());
    rig.stop().await;
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    let status = observed(&rig).await;
    assert_eq!(
        status["status"]["capabilities"]["gpuOverclock"]["access"],
        2
    );
    assert!(status["status"]["confirmedState"]["gpuClockOffsets"].is_null());
    rig.stop().await;
}

/// A fresh thermal observation's reply, whose status confirms a state.
pub(super) async fn observed(rig: &Rig) -> Value {
    // The metadata probe production runs before it serves observations.
    assert_eq!(rig.get().await["success"], true);
    let observed = rig.request(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-1111-000000000002","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await;
    assert_eq!(observed["success"], true, "{observed}");
    observed
}

/// Starts a paired preset and GPU clock write, holds its firmware job, and
/// queues an ObserveState's observation behind it on the read lane; `then`
/// releases the job. The write still awaits its GPU half when the observation
/// gets the lane.
async fn paired_write_and_observation<R>(
    rig: &Rig,
    then: impl AsyncFnOnce(Pin<&mut dyn Future<Output = Value>>, Observation, Arc<AtomicBool>) -> R,
) -> R {
    let held = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((1, held.clone()));
        state.holding.clone()
    };
    let write = rig.set(1, tuned(2, true, 125, 500));
    tokio::pin!(write);
    tokio::select! {
        reply = &mut write => panic!("the held write completed: {reply}"),
        entered = tokio::time::timeout(HANG_GUARD, holding.notified()) => entered.unwrap(),
    }
    let mut observation = read_lane::client_observation(rig).await;
    read_lane::unanswered(&mut observation).await;
    then(write, observation, held).await
}

/// An observation queued behind a paired write reads after it, so the write's
/// reply, which stores the write's earlier reading, never discards it: with
/// that read still in flight at the reply.
#[tokio::test]
async fn a_paired_write_s_reply_keeps_the_observation_queued_behind_it() {
    let (rig, _, _) = rig_at(0, &Fake::new(0, 0));
    let read = Arc::new(AtomicBool::new(false));
    {
        // The next thermal read after the write job is the observation's.
        let mut state = rig.port.state.lock().unwrap();
        let (port, read) = (rig.port.state.clone(), read.clone());
        state.on_mutation_retired = Some(Arc::new(move || {
            port.lock().unwrap().held_read = Some(read.clone());
        }));
    }
    paired_write_and_observation(&rig, async |mut write, mut observation, held| {
        held.store(true, Ordering::Release);
        let reply = tokio::select! {
            reply = &mut write => reply,
            _ = &mut observation => panic!("the held observation completed first"),
        };
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        rig.port.state.lock().unwrap().on_mutation_retired = None;
        read_worker_restart::release_held_read(&rig, &read);
        assert!(observation.await.unwrap().is_some(), "discarded");
    })
    .await;
    rig.stop().await;
}

/// The same with nothing held after the write, in the order it falls.
#[tokio::test]
async fn an_observation_queued_behind_a_paired_write_is_never_discarded() {
    for _ in 0..3 {
        let (rig, _, _) = rig_at(0, &Fake::new(0, 0));
        let (reply, observed) =
            paired_write_and_observation(&rig, async |write, observation, held| {
                held.store(true, Ordering::Release);
                tokio::join!(write, observation)
            })
            .await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert!(observed.unwrap().is_some(), "discarded");
        rig.stop().await;
    }
}

/// An observation that finishes while the write still awaits its GPU half is
/// the newer reading: the write's reply neither publishes nor retains its own
/// earlier one over it.
#[tokio::test]
async fn a_paired_write_never_returns_the_status_to_its_earlier_reading() {
    let fake = Fake::new(0, 0);
    let (rig, _, _) = rig_at(0, &fake);
    let (release, submission) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(submission));
    {
        // Balanced again, changed outside OpenBlade once the job is over.
        let mut state = rig.port.state.lock().unwrap();
        let port = rig.port.state.clone();
        state.on_mutation_retired = Some(Arc::new(move || {
            port.lock().unwrap().selectors = [0; 2];
        }));
    }
    paired_write_and_observation(&rig, async |mut write, mut observation, held| {
        held.store(true, Ordering::Release);
        let observed = tokio::select! {
            reply = &mut write => panic!("the submission is held: {reply}"),
            observed = &mut observation => observed,
        };
        let observed = serde_json::to_value(observed.unwrap().expect("a reading")).unwrap();
        assert_eq!(observed["confirmedState"]["performance"], 1);
        // Its request still waits for the submission, which is not in doubt.
        assert_eq!(write_doubts::shown(&rig).await, write_doubts::open());
        release.send(()).unwrap();
        let reply = write.await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
    })
    .await;
    rig.port.state.lock().unwrap().on_mutation_retired = None;
    let published = rig.source.lock().await.publications().unwrap();
    let published = serde_json::to_value(&published.borrow().active).unwrap();
    assert_eq!(published["confirmedState"]["performance"], 1, "published");
    // The write's saved intent is published all the same.
    assert_eq!(published["performanceOverride"]["value"], 2, "{published}");
    let retained = rig.get().await;
    let retained = &retained["status"]["confirmedState"]["performance"];
    assert_eq!(retained, 1, "retained");
    rig.stop().await;
}
