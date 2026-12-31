//! The ManualCurve loop (`curve_loop`): an explicit ManualCurve request or a
//! reconciliation of saved ManualCurve intent enters the curve with both
//! fans at maximum, and each run of the loop steps the owner's manual fans
//! to the per-channel targets its saved curve gives the scripted sample.
//! Each case drives runs over the rig's store, lifecycle and scripted
//! mailbox; no hardware or operating-system supplier is reached.
use super::*;
use crate::installed::readiness::mailbox_read::ReadSource;
use crate::installed::readiness::thermal_mutation::{
    FAN_CURVE_CPU_UNAVAILABLE, FAN_CURVE_HALTED, FAN_CURVE_THERMAL_SAFETY, FanCurveSampled,
    FanCurveSampler,
};
use openblade_domain::fan_curve::Temperatures;
use std::cell::RefCell;

#[path = "fan_journal_room.rs"]
mod journal_room;

/// The temperatures the loop's next samples answer: `None` answers nothing
/// in time.
#[derive(Clone, Default)]
struct Script(Rc<RefCell<Option<Temperatures>>>, Rc<Cell<usize>>);

impl Script {
    fn set(&self, cpu: Option<i32>, gpu: Option<i32>) {
        *self.0.borrow_mut() = Some(Temperatures {
            cpu,
            gpu,
            ..Temperatures::default()
        });
    }
    fn silent(&self) {
        *self.0.borrow_mut() = None;
    }
    fn samples(&self) -> usize {
        self.1.get()
    }
}

impl FanCurveSampler for Script {
    fn sample(&self, _: &ReadSource, _: Instant) -> Option<FanCurveSampled> {
        self.1.set(self.1.get() + 1);
        let answer = *self.0.borrow();
        Some(Box::pin(async move { answer }))
    }
}

/// Fan 1 follows a CPU curve from 2,000 RPM at 30 C to 5,400 RPM at 90 C,
/// fan 2 a GPU curve from 2,000 RPM at 30 C to 4,000 RPM at 80 C.
fn curve() -> Value {
    json!({"mode":2,"fixedSpeedRpm":3700,"manualCurve":{"cpu":[{"temperatureCelsius":30,"speedRpm":2000},{"temperatureCelsius":90,"speedRpm":5400}],"gpu":[{"temperatureCelsius":30,"speedRpm":2000},{"temperatureCelsius":80,"speedRpm":4000}],"useHigherTemperatureForBoth":false}})
}
fn fan_override(n: u32, mode: Option<u8>, settings: Value) -> Value {
    let value = mode.map(|mode| json!({"value":mode,"lifetime":1}));
    json!({"operation":"setFanOverride","version":95,"requestId":format!("eeeeeeee-bbbb-cccc-dddd-{n:012}"),"value":value,"settings":settings})
}
fn fixed(rpm: u16) -> Value {
    let mut settings = curve();
    settings["mode"] = json!(1);
    settings["fixedSpeedRpm"] = json!(rpm);
    settings
}
/// The per-channel target bytes (RPM / 100) of every 0D/01 setter sent.
fn targets(rig: &Rig) -> Vec<[u8; 2]> {
    rig.port
        .state
        .lock()
        .unwrap()
        .sent
        .iter()
        .filter(|sent| sent.0 == 13 && sent.1 == 1)
        .map(|sent| [sent.2[1], sent.2[2]])
        .collect()
}
/// The last target pair sent, fan 1 then fan 2.
fn last_pair(rig: &Rig) -> Option<[u8; 2]> {
    let sent = targets(rig);
    let [.., first, second] = sent.as_slice() else {
        return None;
    };
    assert_eq!((first[0], second[0]), (1, 2), "{sent:?}");
    Some([first[1], second[1]])
}
/// The 0D/02 state pairs sent.
fn state_pairs(rig: &Rig) -> usize {
    rig.port
        .state
        .lock()
        .unwrap()
        .sent
        .iter()
        .filter(|sent| sent.0 == 13 && sent.1 == 2)
        .count()
}
/// Moves the test clock `seconds` ahead between runs, as a paused clock
/// would, and lets it run again: each run's jobs spend real time, which
/// a paused clock would skip to their deadlines.
async fn skip(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(seconds)).await;
    tokio::time::resume();
}
/// One run of the loop, as the serving loop starts it every second, run as
/// a request's exchange is (`Rig::held`): on a paused clock its jobs spend
/// their own waits, not the host's delays.
async fn run(rig: &Rig) {
    let run = rig.source.lock().await.maintain_fan_curve();
    if let Some(run) = run {
        rig.held(HeldClock::Keep, run).await.unwrap();
    }
}
async fn step(rig: &Rig, script: &Script, cpu: Option<i32>, gpu: Option<i32>) {
    script.set(cpu, gpu);
    run(rig).await;
}
/// The active publication's message.
async fn message(rig: &Rig) -> Value {
    let source = rig.source.lock().await;
    let active = source.publications().unwrap().borrow().active.clone();
    serde_json::to_value(active).unwrap()["message"].clone()
}
/// Whether the status says that the loop is halted.
async fn halted(rig: &Rig) -> bool {
    message(rig)
        .await
        .as_str()
        .unwrap()
        .contains(FAN_CURVE_HALTED)
}
fn saved_fan_control(rig: &Rig) -> Value {
    rig.files.document("manual-overrides.json")["overrides"]["fanControl"].clone()
}

/// A Balanced rig on AC with the tick wired, the loop running, and the
/// curve entered by an explicit request: both fans manual at maximum.
async fn entered() -> (Rig, Script) {
    entered_under(1).await
}
/// `entered` over a plugged-in profile of `preset`.
async fn entered_under(preset: i32) -> (Rig, Script) {
    let files = MemoryFiles::default();
    files.profiles(preset);
    let rig = rig_at(files, 0);
    let script = Script::default();
    rig.runtime.run_fan_curve(Box::new(script.clone()));
    // The session's startup debt is settled before the gate is wired.
    report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    assert_eq!(owed(&rig), None);
    wired(&rig).await;
    let reply = rig.request(fan_override(101, Some(2), curve())).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    assert_eq!(last_pair(&rig), Some([54, 54]));
    observe(&rig, 1).await;
    (rig, script)
}

/// A curve saved while HyperBoost was on returns with an explicit exit: its
/// reviewed entry holds both fans at maximum under the restored preset, and
/// the loop's next step follows the temperatures.
#[cfg(feature = "service-hyperboost-v1")]
#[tokio::test]
async fn a_hyperboost_exit_enters_the_saved_curve_and_hands_it_to_the_loop() {
    let files = MemoryFiles::default();
    files.profiles(2);
    let rig = rig_at(files, 2);
    let script = Script::default();
    rig.runtime.run_fan_curve(Box::new(script.clone()));
    // The session's startup debt is settled before the gate is wired.
    report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    wired(&rig).await;
    let hyperboost = async |n: u8, enabled: bool| {
        rig.request(json!({"operation":"setHyperBoost","version":crate::service_status::PROTOCOL_VERSION,"requestId":format!("aaaaaaaa-bbbb-cccc-eeee-{n:012}"),"enabled":enabled}))
            .await
    };
    let entered = hyperboost(1, true).await;
    assert_eq!(entered["result"]["status"], 1, "{entered}");
    let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
    profiles["pluggedIn"]["fans"] = json!(2);
    profiles["pluggedIn"]["fanControl"] = curve();
    let saved = rig.request(update(2, &profiles)).await;
    assert_eq!(saved["success"], true, "{saved}");
    assert_eq!(device(&rig), ([7; 2], [0; 2]));
    let reply = hyperboost(3, false).await;
    assert_eq!(
        reply["result"],
        json!({"status":1,"message":"HyperBoost is off and the prior Performance performance and fan intent is restored."})
    );
    assert_eq!(device(&rig), ([2; 2], [1; 2]));
    assert_eq!(last_pair(&rig), Some([54, 54]));
    observe(&rig, 1).await;
    let pairs = state_pairs(&rig);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    assert_eq!(state_pairs(&rig), pairs);
    rig.stop().await;
}

/// Each fan follows its own curve in one target pair, never a state pair;
/// targets equal to the owner's are not written again, and a lower sample
/// is held by the falling deadband.
#[tokio::test]
async fn a_curve_steps_each_fan_on_its_own_curve_and_skips_equal_targets() {
    let (rig, script) = entered().await;
    let (pairs, written) = (state_pairs(&rig), writes(&rig));
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    assert_eq!(writes(&rig), written + 2);
    assert_eq!(state_pairs(&rig), pairs);
    assert_ne!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    // The same sample, and one inside the falling deadband, write nothing.
    let written = writes(&rig);
    step(&rig, &script, Some(60), Some(55)).await;
    step(&rig, &script, Some(58), Some(53)).await;
    assert_eq!(writes(&rig), written);
    // A rise is followed through the filter's five-second smoothing, the
    // test clock moved ahead between runs: fan 1 climbs to the raw target, fan 2 holds.
    let mut climbed = Vec::new();
    for _ in 0..10 {
        skip(4).await;
        step(&rig, &script, Some(75), Some(55)).await;
        climbed.push(last_pair(&rig).unwrap());
    }
    assert!(
        climbed.windows(2).all(|w| w[0][0] <= w[1][0]),
        "{climbed:?}"
    );
    assert!(climbed[0][0] < 46, "{climbed:?}");
    assert_eq!(climbed.last(), Some(&[46, 30]), "{climbed:?}");
    assert_eq!(saved_fan_control(&rig), curve());
    // The v4 record carries the step's per-channel targets.
    let journal = rig.files.read("thermal-mutation.journal").unwrap().unwrap();
    assert!(
        String::from_utf8_lossy(&journal).contains("\"targets\":[4600,3000]"),
        "{}",
        String::from_utf8_lossy(&journal)
    );
    rig.stop().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0], "handed back");
    assert_eq!(saved_fan_control(&rig), curve());
}

/// The safety decision reads the raw sample: a missing CPU, a GPU outside
/// the sampler's range (read as missing) and an emergency temperature each
/// force both fans to maximum at once with managed's message, and so does
/// no sample for ten seconds.
#[tokio::test]
async fn missing_stale_or_out_of_range_temperatures_force_the_fail_safe_maximum() {
    let (rig, script) = entered().await;
    for (cpu, gpu, expected) in [
        (None, Some(50), FAN_CURVE_CPU_UNAVAILABLE),
        (Some(50), None, FAN_CURVE_THERMAL_SAFETY),
        (Some(96), Some(50), FAN_CURVE_THERMAL_SAFETY),
        (Some(50), Some(87), FAN_CURVE_THERMAL_SAFETY),
    ] {
        step(&rig, &script, Some(50), Some(50)).await;
        assert_ne!(last_pair(&rig), Some([54, 54]), "{cpu:?} {gpu:?}");
        step(&rig, &script, cpu, gpu).await;
        assert_eq!(last_pair(&rig), Some([54, 54]), "{cpu:?} {gpu:?}");
        assert_eq!(message(&rig).await, expected);
    }
    step(&rig, &script, Some(50), Some(50)).await;
    assert_ne!(last_pair(&rig), Some([54, 54]));
    // A late sample writes nothing until it has been missing for the stale
    // span on the test clock, which stands from the last sample on: a loaded
    // host adds nothing to the span.
    frozen(&rig.port, async {
        step(&rig, &script, Some(50), Some(50)).await;
        script.silent();
        let written = writes(&rig);
        run(&rig).await;
        tokio::time::advance(std::time::Duration::from_secs(9)).await;
        run(&rig).await;
        assert_eq!(writes(&rig), written);
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        run(&rig).await;
    })
    .await;
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    rig.stop().await;
}

/// A step that may have been submitted is never replayed: the loop halts
/// and writes nothing however the temperatures move or whatever a read-only
/// observation finds, and Stop refuses for the row the fence keeps. (The
/// halt's end at a fresh owner the loop did not make is the unit test
/// `a_halt_ends_only_at_a_fresh_owner_the_loop_did_not_make`.)
#[tokio::test]
async fn an_uncertain_step_halts_without_replay() {
    let (rig, script) = entered().await;
    let written = writes(&rig);
    rig.port.state.lock().unwrap().fail_write = Some(written + 1);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(writes(&rig), written + 1);
    assert!(rig.storage.pending());
    assert!(rig.runtime.fan_curve_halted());
    let sent = targets(&rig).len();
    for cpu in [70, 80, 40] {
        step(&rig, &script, Some(cpu), Some(55)).await;
    }
    assert_eq!(targets(&rig).len(), sent);
    observe(&rig, 2).await;
    step(&rig, &script, Some(70), Some(55)).await;
    assert_eq!(targets(&rig).len(), sent);
    assert!(rig.runtime.fan_curve_halted());
    assert_eq!(
        rig.drain().await.unwrap_err().to_string(),
        "Fan submission remains unresolved at Stop."
    );
}

/// A competing controller refuses the step before any setter, and fans set
/// outside OpenBlade are external: the loop writes nothing over either.
#[tokio::test]
async fn a_competing_controller_or_an_external_fan_change_stops_the_curve() {
    let (rig, script) = entered().await;
    let written = writes(&rig);
    rig.custody.controller.store(true, Ordering::Release);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(writes(&rig), written);
    assert!(!rig.storage.pending());
    rig.custody.controller.store(false, Ordering::Release);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    // Another controller sets Silent with manual fans.
    moved(&rig, 5, 1);
    observe(&rig, 2).await;
    let written = writes(&rig);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(writes(&rig), written);
    // The owner's selector is gone, so Stop hands nothing back over it and
    // keeps the evidence, as for any owner another controller moved.
    assert_eq!(
        rig.drain().await.unwrap_err().to_string(),
        "Automatic fan handback was not independently confirmed; evidence is retained."
    );
}

/// Battery runs no curve: the unplug's reconciliation resolves the battery
/// profile's fans over the saved curve, as managed's
/// `ProfileAutomationState.Resolve` does, and hands the owned fans back with
/// that profile's preset. The override stays saved and reported. Back on AC
/// it applies again, entered at maximum, and the loop steps it.
#[tokio::test]
async fn battery_hands_the_curve_fans_back_and_external_power_reenters_the_curve() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    // Before the reconciliation the loop writes nothing on battery, even
    // over a publication that still reads external power.
    let written = writes(&rig);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(writes(&rig), written);
    tick(&rig).await;
    let status = observe(&rig, 2).await;
    // Automatic fans under the battery profile's preset, in its own pair.
    assert_eq!(writes(&rig), written + 2);
    {
        let state = rig.port.state.lock().unwrap();
        assert_eq!((state.selectors, state.fans), ([3; 2], [0; 2]));
    }
    let status = &status["status"];
    assert_eq!(status["desiredState"]["fans"]["value"], 0, "{status}");
    assert_eq!(status["desiredState"]["fans"]["source"], 1, "{status}");
    assert_eq!(status["fanOverride"]["value"], 2, "{status}");
    assert_eq!(status["fanControlOverride"], curve(), "{status}");
    // A late refresh keeps showing clients the curve that waits.
    rig.metadata.fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
    let late = rig.get().await;
    let late = &late["status"];
    assert_eq!(late["activePowerSource"], 1, "{late}");
    assert_eq!(late["desiredState"]["fans"], status["desiredState"]["fans"]);
    assert_eq!(late["fanControlOverride"], curve(), "{late}");
    rig.metadata.fetch_and(!OBSERVER_EXPIRES, Ordering::AcqRel);
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    assert_eq!(saved_fan_control(&rig), curve());
    replug(&rig, ac);
    tick(&rig).await;
    observe(&rig, 3).await;
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(rig.port.state.lock().unwrap().fans, [1; 2]);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(last_pair(&rig), Some([48, 36]));
    rig.stop().await;
}

/// A curve waiting on battery is no manual fan intent there: a return to
/// Automatic over manual fans set outside OpenBlade keeps their selector and
/// carries no preset, as managed's `previousManual` reads the resolved state.
#[tokio::test]
async fn a_waiting_curve_carries_no_preset_into_a_return_on_battery() {
    let (rig, _script) = entered().await;
    unplug(&rig);
    tick(&rig).await;
    assert_eq!(device(&rig), ([3; 2], [0; 2]));
    moved(&rig, 6, 1);
    observe(&rig, 2).await;
    let mut automatic = curve();
    automatic["mode"] = json!(0);
    let reply = rig.request(fan_override(102, Some(0), automatic)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(device(&rig), ([6; 2], [0; 2]));
    rig.stop().await;
}

/// Windows can turn to AC and back while a battery request resolves: managed's
/// source check then sees external power and admits a curve, and the battery
/// reading still decides. The curve is saved, waits as any saved curve does,
/// and the battery profile's Automatic fans apply. A curve kept until the
/// power source changes waits the same way.
#[tokio::test]
async fn a_curve_admitted_in_a_windows_ac_blip_waits_on_battery() {
    for lifetime in [1, 0] {
        let (rig, _script) = entered().await;
        unplug(&rig);
        tick(&rig).await;
        assert_eq!(device(&rig), ([3; 2], [0; 2]));
        let written = writes(&rig);
        let mut request = fan_override(104, Some(2), curve());
        request["value"]["lifetime"] = json!(lifetime);
        {
            let mut state = rig.port.state.lock().unwrap();
            let read = state.power_reads + 1;
            // The admission, the contradiction check and the generation
            // sample battery; the override's own source check does not.
            state.windows_samples.insert((read, 4), Some(false));
        }
        let reply = rig.request(request).await;
        assert_eq!(reply["result"]["status"], 1, "{lifetime}: {reply}");
        assert!(rig.port.state.lock().unwrap().windows_samples.is_empty());
        assert_eq!(saved_fan(&rig.storage, 1).unwrap().unwrap()["mode"], 0);
        assert_eq!(
            rig.storage.waiting_curve(1).unwrap(),
            Some(curve()),
            "{lifetime}"
        );
        assert_eq!(writes(&rig), written, "{lifetime}");
        assert_eq!(device(&rig), ([3; 2], [0; 2]));
        rig.stop().await;
    }
}

/// A curve kept until the power source changes is over at the unplug: the
/// first status on battery no longer reports it, before any reading retires
/// it.
#[tokio::test]
async fn a_temporary_curve_is_not_reported_as_waiting_on_battery() {
    let (rig, _script) = entered().await;
    let mut request = fan_override(103, Some(2), curve());
    request["value"]["lifetime"] = json!(0);
    let reply = rig.request(request).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    let status = rig.get().await;
    assert_eq!(status["status"]["fanControlOverride"], curve(), "{status}");
    unplug(&rig);
    let status = rig.get().await;
    assert_eq!(status["status"]["fanOverride"], Value::Null, "{status}");
    assert_eq!(
        status["status"]["fanControlOverride"],
        Value::Null,
        "{status}"
    );
    tick(&rig).await;
    assert_eq!(device(&rig), ([3; 2], [0; 2]));
    rig.stop().await;
}

/// Under Silent the curve enters with the state pair, steps with target pairs
/// alone, and stops for Performance another controller sets. Stop hands the
/// fans back under Silent.
#[tokio::test]
async fn a_curve_enters_steps_and_returns_under_silent() {
    for moved_away in [false, true] {
        let (rig, script) = entered_under(0).await;
        assert_eq!(device(&rig), ([5; 2], [1; 2]));
        let pairs = state_pairs(&rig);
        step(&rig, &script, Some(60), Some(55)).await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
        assert_eq!(state_pairs(&rig), pairs);
        if moved_away {
            moved(&rig, 2, 1);
            observe(&rig, 2).await;
            let written = writes(&rig);
            step(&rig, &script, Some(80), Some(70)).await;
            assert_eq!(writes(&rig), written);
            assert!(rig.drain().await.is_err());
            assert_eq!(writes(&rig), written);
        } else {
            let port = rig.port.state.clone();
            rig.stop().await;
            let state = port.lock().unwrap();
            assert_eq!((state.selectors, state.fans), ([5; 2], [0; 2]));
        }
    }
}

/// The low-power gate stops the loop before any sample; Stop closes it, and
/// the drain hands the owned curve fans back with the saved intent kept.
#[tokio::test]
async fn low_power_and_stop_write_nothing_and_stop_hands_the_fans_back() {
    let (rig, script) = entered().await;
    suspend(&rig);
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    resume(&rig);
    tick(&rig).await;
    observe(&rig, 2).await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    rig.runtime.stop_fan_curve();
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    rig.stop().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0]);
    assert_eq!(saved_fan_control(&rig), curve());
}

/// A Performance request while the curve runs is stored for the return to
/// Automatic: the curve's manual fans stay, and the loop keeps stepping them
/// with target pairs only. An observed HyperBoost stops the loop.
#[tokio::test]
async fn a_preset_change_keeps_target_only_steps_and_hyperboost_stops_them() {
    let (rig, script) = entered().await;
    let set = rig.set(2, value(2, 1)).await;
    observe(&rig, 2).await;
    let pairs = state_pairs(&rig);
    assert_eq!(
        set["result"],
        json!({"status":0,"message":"Performance intent was stored and will be applied when fans return to Automatic."})
    );
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    assert_eq!(state_pairs(&rig), pairs);
    // Firmware reports HyperBoost (mode 7 with Automatic fans).
    moved(&rig, 7, 0);
    observe(&rig, 3).await;
    let written = writes(&rig);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(writes(&rig), written);
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// A switch away from ManualCurve applies through its own request; the
/// loop then has no curve owner and writes nothing.
#[tokio::test]
async fn a_switch_away_from_manual_curve_stops_the_curve() {
    let (rig, script) = entered().await;
    let reply = rig.request(fan_override(102, Some(1), fixed(3700))).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(last_pair(&rig), Some([37, 37]));
    observe(&rig, 2).await;
    let written = writes(&rig);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(writes(&rig), written);
    let reply = rig.request(fan_override(103, None, Value::Null)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0]);
    let written = writes(&rig);
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!(writes(&rig), written);
    rig.stop().await;
}

/// A restart with saved ManualCurve and the curve's manual fans re-enters
/// the curve once at maximum through the startup reconciliation, as
/// managed's recovery does, and the loop then steps it.
#[tokio::test]
async fn a_restart_with_saved_manual_curve_reenters_at_maximum_then_steps() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    let (selectors, fans) = {
        let state = rig.port.state.lock().unwrap();
        (state.selectors, state.fans)
    };
    let files = rig.files.clone();
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
    let rig = Rig::restarted(files);
    *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
    {
        let mut state = rig.port.state.lock().unwrap();
        state.selectors = selectors;
        state.fans = fans;
    }
    let script = Script::default();
    rig.runtime.run_fan_curve(Box::new(script.clone()));
    wired(&rig).await;
    rig.get().await;
    tick(&rig).await;
    observe(&rig, 1).await;
    if rig.port.state.lock().unwrap().fans == [1, 1] && last_pair(&rig) == Some([54, 54]) {
        step(&rig, &script, Some(60), Some(55)).await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
    }
    assert_eq!(state_pairs(&rig), 0);
    rig.stop().await;
}

/// A curve entry or step that stopped between its setters is a partial
/// owner once a look settles it: its speeds may not be the record's, so the
/// loop writes nothing over it. A later request enters the curve again, and
/// the loop steps it.
#[tokio::test]
async fn an_interrupted_curve_change_is_not_stepped_until_a_fresh_entry() {
    for step_cut in [false, true] {
        let (rig, script) = entered().await;
        let ac = {
            let mut s = rig.port.state.lock().unwrap();
            s.shared_flag = true;
            s.actual
        };
        if !step_cut {
            moved(&rig, 0, 0);
            observe(&rig, 2).await;
        }
        {
            let mut s = rig.port.state.lock().unwrap();
            s.change_power_past_write = Some((s.writes + 1, 0));
        }
        let written = writes(&rig);
        if step_cut {
            step(&rig, &script, Some(60), Some(55)).await;
        } else {
            let reply = rig.request(fan_override(102, Some(2), curve())).await;
            assert_eq!(reply["result"]["status"], 2, "{reply}");
        }
        assert_eq!(writes(&rig), written + 1, "{step_cut}");
        assert!(rig.storage.pending());
        {
            let mut s = rig.port.state.lock().unwrap();
            (s.change_power_past_write, s.actual) = (None, ac);
        }
        let settle = rig.source.lock().await.settle_open_row().unwrap();
        rig.held(HeldClock::Keep, settle).await.unwrap();
        assert!(!rig.storage.pending() && rig.storage.outstanding_fan());
        observe(&rig, 3).await;
        step(&rig, &script, Some(80), Some(70)).await;
        assert_eq!(writes(&rig), written + 1, "{step_cut}");
        // Only a step halts the loop.
        assert_eq!(halted(&rig).await, step_cut);
        let reply = rig.request(fan_override(103, Some(2), curve())).await;
        assert_eq!(reply["result"]["status"], 1, "{reply}");
        assert_eq!(last_pair(&rig), Some([54, 54]));
        observe(&rig, 4).await;
        step(&rig, &script, Some(60), Some(55)).await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
        rig.stop().await;
        assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
    }
}

/// A step that stopped after its last setter was acknowledged settles as a
/// complete owner. It was still not confirmed, so the loop stays halted at the
/// speeds it sent, for an emergency temperature too, and every status says so
/// until a fan request establishes a fresh owner.
#[tokio::test]
async fn a_curve_halted_after_its_last_setter_says_so() {
    let (rig, script) = entered().await;
    let from = rig.port.state.lock().unwrap().sent.len();
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    assert!(!halted(&rig).await);
    {
        // The next step's first readback after its setters never comes.
        let mut s = rig.port.state.lock().unwrap();
        let step = &s.sent[from..];
        let last = step.iter().rposition(|sent| sent.0 == 13 && sent.1 == 1);
        let at = s.sent.len() + last.unwrap() + 2;
        let budget = crate::service_frame::RECONCILE_BUDGET;
        s.exchange_stall = vec![(at, budget * 2)];
    }
    skip(10).await;
    let written = writes(&rig);
    step(&rig, &script, Some(75), Some(65)).await;
    let sent = last_pair(&rig).unwrap();
    assert_eq!(writes(&rig), written + 2);
    assert!(rig.storage.pending() && rig.runtime.fan_curve_halted());
    assert!(halted(&rig).await);

    let settle = rig.source.lock().await.settle_open_row().unwrap();
    rig.held(HeldClock::Keep, settle).await.unwrap();
    let closed = fan_rows(&rig).pop().unwrap();
    assert_eq!(
        closed["reconciled"],
        json!({"of": 13, "observed": [[0, 1], [0, 1]]})
    );
    assert!(!rig.storage.pending() && rig.storage.outstanding_fan());
    assert!(halted(&rig).await);
    let samples = script.samples();
    for _ in 0..3 {
        observe(&rig, 3).await;
        step(&rig, &script, Some(96), Some(88)).await;
        assert!(halted(&rig).await);
    }
    assert_eq!((writes(&rig), script.samples()), (written + 2, samples));
    assert_eq!(last_pair(&rig), Some(sent));

    let reply = rig.request(fan_override(103, Some(2), curve())).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    observe(&rig, 4).await;
    assert!(!halted(&rig).await);
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    rig.stop().await;
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2]);
}

/// Another fan write whose submission is uncertain fences the store: the
/// loop does not sample or write over it, and Stop refuses for its row.
#[tokio::test]
async fn an_uncertain_fan_write_beside_the_curve_stops_the_loop() {
    let (rig, script) = entered().await;
    let written = writes(&rig);
    rig.port.state.lock().unwrap().fail_write = Some(written + 1);
    rig.request(fan_override(102, Some(1), fixed(3000))).await;
    assert!(rig.storage.pending());
    assert!(!rig.runtime.fan_curve_halted());
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    assert_eq!(
        rig.drain().await.unwrap_err().to_string(),
        "Fan submission remains unresolved at Stop."
    );
}

/// A reading that finds the fans back in firmware Automatic confirms no
/// manual fans: the loop does not sample or write over it.
#[tokio::test]
async fn a_reading_of_automatic_fans_stops_the_loop() {
    let (rig, script) = entered().await;
    moved(&rig, 0, 0);
    observe(&rig, 2).await;
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// A step whose setter does not complete answers at its bound, and the loop
/// halts: after the Reader retires the setter and a fresh reading, nothing
/// is sampled or replayed while the row it left fences the store. Real
/// time: a held setter keeps the real clock.
#[tokio::test]
async fn a_step_dropped_at_its_bound_keeps_the_loop_halted() {
    keep_real_clock();
    let (rig, script) = entered().await;
    let started = std::time::Instant::now();
    let first = writes(&rig) + 1;
    let bound = crate::service_frame::RECONCILE_BUDGET + crate::service_frame::RECONCILE_MARGIN;
    rig.port.state.lock().unwrap().before_write = Some(Arc::new(move |number| {
        if number == first {
            std::thread::sleep(bound + std::time::Duration::from_secs(3));
        }
    }));
    step(&rig, &script, Some(60), Some(55)).await;
    // The step answers at its bound; the setter is still held.
    assert!(started.elapsed() >= bound && started.elapsed() < bound * 2);
    assert!(rig.runtime.fan_curve_halted());
    rig.reader.drain_active().await.unwrap();
    rig.port.state.lock().unwrap().before_write = None;
    observe(&rig, 2).await;
    let (written, samples) = (writes(&rig), script.samples());
    assert!(rig.storage.pending());
    step(&rig, &script, Some(80), Some(70)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    assert!(rig.runtime.fan_curve_halted());
    rig.origin.stop();
    let _ = rig.source.lock().await.drain().await;
}

/// A Fixed request the device is too slow for is stored and not applied, so
/// the curve owner stays. A step after it writes nothing over the saved
/// Fixed intent.
#[tokio::test]
async fn a_step_over_a_saved_switch_away_writes_nothing() {
    let (rig, script) = entered().await;
    let written = writes(&rig);
    rig.port.state.lock().unwrap().latency = Some(std::time::Duration::from_millis(800));
    let reply = rig.request(fan_override(102, Some(1), fixed(3700))).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!(saved_fan_control(&rig), fixed(3700), "{reply}");
    observe(&rig, 3).await;
    step(&rig, &script, Some(80), Some(70)).await;
    // The loop sampled and reached the permit, which found no curve intent.
    assert_eq!((script.samples(), writes(&rig)), (1, written));
    let reply = rig.request(fan_override(103, Some(1), fixed(3700))).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(last_pair(&rig), Some([37, 37]));
    rig.stop().await;
}

/// The publication drops the confirmed thermal state once its read expires
/// while a client subscribes, and the loop requests no read: it judges the
/// confirmed fans and HyperBoost from the reader's retained observation, so
/// an ordinary step and a fail-safe step both still write.
#[tokio::test]
async fn an_expired_publication_keeps_the_curve_stepping() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    rig.reader
        .age_retained_for_tests(std::time::Duration::from_secs(6));
    rig.source
        .lock()
        .await
        .refresh_publications()
        .await
        .unwrap();
    let source = rig.source.lock().await;
    let active = source.publications().unwrap().borrow().active.clone();
    drop(source);
    assert!(!active.confirmed_manual_fans());
    let written = writes(&rig);
    skip(4).await;
    step(&rig, &script, Some(80), Some(70)).await;
    assert!(writes(&rig) > written);
    assert_ne!(last_pair(&rig), Some([37, 30]));
    step(&rig, &script, None, Some(50)).await;
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    rig.stop().await;
}

/// A fail-safe maximum the fans already run writes nothing again, but its
/// notice is still published. The loop's first admitted run writes its
/// targets even when they equal the entry's, as managed's first run after
/// a curve entry does.
#[tokio::test]
async fn a_fail_safe_at_the_current_maximum_still_publishes_its_notice() {
    let (rig, script) = entered().await;
    assert_ne!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    let written = writes(&rig);
    step(&rig, &script, None, Some(50)).await;
    assert!(writes(&rig) > written);
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    let source = rig.source.lock().await;
    let active = source.publications().unwrap().borrow().active.clone();
    drop(source);
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let written = writes(&rig);
    let curved = rig
        .held(
            HeldClock::Keep,
            rig.runtime.maintain_fan_curve(&mailbox, || active.clone()),
        )
        .await
        .unwrap();
    assert_eq!(writes(&rig), written);
    assert!(curved.snapshot.is_none());
    assert_eq!(curved.message, Some(FAN_CURVE_CPU_UNAVAILABLE));
    rig.stop().await;
}

/// A status that names a potential competing controller admits no step:
/// the loop does not even sample.
#[tokio::test]
async fn a_named_potential_controller_stops_the_loop() {
    let (rig, script) = entered().await;
    let source = rig.source.lock().await;
    let named = source
        .publications()
        .unwrap()
        .borrow()
        .active
        .clone()
        .with_potential_controllers_for_tests(&["RazerAppEngine"]);
    drop(source);
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    script.set(Some(60), Some(55));
    let (written, samples) = (writes(&rig), script.samples());
    let curved = rig
        .held(
            HeldClock::Keep,
            rig.runtime.maintain_fan_curve(&mailbox, || named.clone()),
        )
        .await
        .unwrap();
    assert!(curved.snapshot.is_none() && curved.message.is_none());
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    rig.stop().await;
}

/// Rule reports over a running curve with the same saved curve find the fans
/// matching, as managed's `FanModeMatches` does: neither writes a fan setter,
/// and the loop's targets stand.
#[tokio::test]
async fn rule_reports_over_a_running_curve_write_no_fan_setter() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    let (sent, pairs) = (targets(&rig).len(), state_pairs(&rig));
    for (n, rule) in [(2, r"C:\Games\Game.exe"), (3, r"C:\Tools\Other.exe")] {
        let reply = report(&rig, n, Some(rule)).await;
        assert_eq!(
            reply["result"]["message"],
            "The active application profile was recorded. Performance intent was stored and will be applied when fans return to Automatic.",
            "{reply}"
        );
    }
    assert_eq!((targets(&rig).len(), state_pairs(&rig)), (sent, pairs));
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    observe(&rig, 2).await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(targets(&rig).len(), sent);
    skip(4).await;
    step(&rig, &script, Some(80), Some(70)).await;
    assert!(targets(&rig).len() > sent);
    assert_ne!(last_pair(&rig), Some([37, 30]));
    rig.stop().await;
}

/// An explicit ManualCurve request over a running curve is not a
/// reconciliation: it enters the curve again at maximum.
#[tokio::test]
async fn an_explicit_request_over_a_running_curve_reenters_at_maximum() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    let reply = rig.request(fan_override(102, Some(2), curve())).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(last_pair(&rig), Some([54, 54]));
    rig.stop().await;
}

/// Fans moved to Automatic and back to manual outside OpenBlade, both
/// observed, are not OpenBlade's: a rule report does not match them as the
/// running curve, although its own reading shows the saved manual mode. It
/// enters the curve again at maximum, and the loop then steps from there
/// (managed `ExactFanControlOwnership.ObserveTopology`).
#[tokio::test]
async fn a_rule_report_over_an_observed_external_fan_change_reenters_at_maximum() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    moved(&rig, 0, 0);
    observe(&rig, 2).await;
    moved(&rig, 0, 1);
    observe(&rig, 3).await;
    // Not admitted while the fans are not OpenBlade's own.
    let (written, samples) = (writes(&rig), script.samples());
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!((writes(&rig), script.samples()), (written, samples));
    let sent = targets(&rig).len();
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(targets(&rig)[sent..], [[1, 54], [2, 54]]);
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    observe(&rig, 4).await;
    // The same sample steps again from the entry's maximum.
    skip(4).await;
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    // A fail-safe writes the maximum the fans no longer run.
    let written = writes(&rig);
    step(&rig, &script, None, Some(50)).await;
    assert!(writes(&rig) > written);
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    rig.stop().await;
}

/// After a run that was not admitted the record's targets are not trusted,
/// as managed's `ClearLastFanCurveTargets`: a fail-safe maximum equal to them
/// is written again before its notice stands.
#[tokio::test]
async fn a_fail_safe_after_a_run_not_admitted_writes_the_maximum_again() {
    let (rig, script) = entered().await;
    step(&rig, &script, None, Some(50)).await;
    let written = writes(&rig);
    step(&rig, &script, None, Some(50)).await;
    assert_eq!(writes(&rig), written);
    suspend(&rig);
    step(&rig, &script, None, Some(50)).await;
    assert_eq!(writes(&rig), written);
    resume(&rig);
    tick(&rig).await;
    observe(&rig, 2).await;
    let written = writes(&rig);
    step(&rig, &script, None, Some(50)).await;
    assert!(writes(&rig) > written);
    assert_eq!(last_pair(&rig), Some([54, 54]));
    assert_eq!(message(&rig).await, FAN_CURVE_CPU_UNAVAILABLE);
    rig.stop().await;
}

/// Firmware observed back in Automatic while another console user is
/// active: activating the owner's user again applies over drift, and the
/// running-curve match does not hold over Automatic fans, so it enters the
/// curve again at maximum.
#[tokio::test]
async fn an_activation_over_observed_automatic_fans_reenters_at_maximum() {
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let (rig, _script) = entered().await;
    *rig.custody.current_sid.lock().unwrap() = OTHER.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    moved(&rig, 0, 0);
    observe(&rig, 2).await;
    let sent = targets(&rig).len();
    *rig.custody.current_sid.lock().unwrap() = SID.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    assert_eq!(targets(&rig)[sent..], [[1, 54], [2, 54]]);
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    assert_eq!(owed(&rig), None);
    rig.stop().await;
}

/// As above, with Automatic first shown by the activation's own reading:
/// the drift tracker still owned the manual fans before it, so only the
/// reading's Automatic fans keep the match from holding.
#[tokio::test]
async fn an_activation_reading_automatic_fans_reenters_at_maximum() {
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let (rig, _script) = entered().await;
    *rig.custody.current_sid.lock().unwrap() = OTHER.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    moved(&rig, 0, 0);
    let sent = targets(&rig).len();
    *rig.custody.current_sid.lock().unwrap() = SID.to_owned();
    rig.custody.lifecycle.ingress(SESSION_CHANGE, 5);
    tick(&rig).await;
    assert_eq!(targets(&rig)[sent..], [[1, 54], [2, 54]]);
    assert_eq!(rig.port.state.lock().unwrap().fans, [1, 1]);
    rig.stop().await;
}

/// The fail-safe notice copies the latest status after the Driver-mode
/// confirmation lapsed: it carries the special-key pair as the Service holds
/// it now, not the stale one the latest publication had
/// (`ReadSource::project_device`).
#[cfg(feature = "service-special-key-bindings-v1")]
#[tokio::test]
async fn a_fail_safe_notice_carries_no_stale_special_key_pair() {
    let pair = |status: &Value| {
        (
            status["capabilities"]["specialKeyBindingsAccess"].clone(),
            status["capabilities"]["writableSpecialKeySlots"].clone(),
        )
    };
    let (rig, script) = entered().await;
    // At the fail-safe maximum already, so the next step writes nothing and
    // publishes only its notice, copied from the latest status.
    step(&rig, &script, None, Some(50)).await;
    let admission = ReadCustody::authorize(&*rig.custody).unwrap();
    rig.reader.record_driver_mode(
        admission,
        crate::discovery::performance::DeviceModeRead::Confirmed(
            openblade_protocol::device_mode::DeviceMode::Driver,
        ),
        Instant::now(),
    );
    let got = rig.get().await;
    assert_eq!(pair(&got["status"]), (json!(2), json!(31)), "{got}");
    // The feed's latest publication holds the pair the notice copies.
    let latest = {
        let source = rig.source.lock().await;
        let active = source.publications().unwrap().borrow().active.clone();
        serde_json::to_value(active).unwrap()
    };
    assert_eq!(pair(&latest), (json!(2), json!(31)), "{latest}");
    // The confirmation lapses; the notice is published from the latest.
    rig.reader
        .driver_mode_age_for_tests(std::time::Duration::from_secs(15));
    step(&rig, &script, None, Some(50)).await;
    let source = rig.source.lock().await;
    let active = source.publications().unwrap().borrow().active.clone();
    drop(source);
    let published = serde_json::to_value(active).unwrap();
    assert_eq!(published["message"], FAN_CURVE_CPU_UNAVAILABLE);
    assert_eq!(pair(&published), (Value::Null, json!(0)), "{published}");
    rig.stop().await;
}

/// The getters of the first preread, 0D/82, and of the second, 07/8C, time
/// out from now on; none does.
fn silence(rig: &Rig, getters: &[(u8, u8)]) {
    rig.port.state.lock().unwrap().silent =
        getters.iter().map(|(class, of)| (*class, *of, 0)).collect();
}
const THERMAL: (u8, u8) = (13, 0x82);
const ADAPTER: (u8, u8) = (7, 0x8c);
fn tries(rig: &Rig, (class, command): (u8, u8)) -> usize {
    let state = rig.port.state.lock().unwrap();
    let sent = state.sent.iter();
    sent.filter(|sent| (sent.0, sent.1) == (class, command))
        .count()
}
async fn advance(milliseconds: u64) {
    tokio::time::advance(std::time::Duration::from_millis(milliseconds)).await;
}
/// `count` runs of a silent device, each once its wait is over.
async fn unanswered_steps(rig: &Rig, count: usize) {
    for wait in [1, 2, 4, 8]
        .into_iter()
        .chain(std::iter::repeat(15))
        .take(count)
    {
        run(rig).await;
        advance(wait * 1000).await;
    }
}

/// While a preread gets no reply, the steps wait 1, 2, 4, 8 and then 15 s,
/// each costing one request, and nothing is written. The first step after
/// the device answers again writes the fail-safe maximum the sample asked
/// for meanwhile.
#[tokio::test]
async fn steps_the_device_does_not_answer_wait_up_to_fifteen_seconds() {
    for preread in [THERMAL, ADAPTER] {
        let (rig, script) = entered().await;
        step(&rig, &script, Some(60), Some(55)).await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
        let written = writes(&rig);
        frozen(&rig.port, async {
            silence(&rig, &[preread]);
            script.set(None, Some(50));
            for wait in [1, 2, 4, 8, 15, 15] {
                let before = tries(&rig, preread);
                run(&rig).await;
                assert_eq!(tries(&rig, preread), before + 1, "{preread:?} {wait}");
                advance(wait * 500).await;
                run(&rig).await;
                assert_eq!(tries(&rig, preread), before + 1, "{preread:?} {wait}");
                advance(wait * 500).await;
            }
            assert_eq!(writes(&rig), written);
            silence(&rig, &[]);
            run(&rig).await;
            assert_eq!(last_pair(&rig), Some([54, 54]));
            assert_eq!(writes(&rig), written + 2);
            // That step was answered, so the waits start over.
            silence(&rig, &[preread]);
            script.set(Some(60), Some(55));
            let before = tries(&rig, preread);
            run(&rig).await;
            advance(1000).await;
            run(&rig).await;
            assert_eq!(tries(&rig, preread), before + 2, "{preread:?}");
            silence(&rig, &[]);
        })
        .await;
        rig.stop().await;
    }
}

/// An answered read ends the wait at once, a client's as well as the
/// Service's own, and a session notice lets one step through.
#[tokio::test]
async fn an_answered_read_or_a_notice_ends_the_wait_of_a_curve_step() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    script.set(None, Some(50));
    frozen(&rig.port, async {
        silence(&rig, &[THERMAL]);
        unanswered_steps(&rig, 5).await;
        let before = tries(&rig, THERMAL);
        run(&rig).await;
        run(&rig).await;
        assert_eq!(tries(&rig, THERMAL), before + 1);
        rig.custody.lifecycle.ingress(SESSION_CHANGE, UNLOCK);
        tick(&rig).await;
        let before = tries(&rig, THERMAL);
        run(&rig).await;
        run(&rig).await;
        assert_eq!(tries(&rig, THERMAL), before + 1);
        silence(&rig, &[]);
        run(&rig).await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
    })
    .await;
    observe(&rig, 2).await;
    run(&rig).await;
    assert_eq!(last_pair(&rig), Some([54, 54]));
    rig.stop().await;
}

/// A user's request and Stop's handback do not wait for a step's pause.
#[tokio::test]
async fn a_request_and_stop_do_not_wait_for_a_curve_step() {
    for request in [true, false] {
        let (rig, script) = entered().await;
        step(&rig, &script, Some(60), Some(55)).await;
        script.set(None, Some(50));
        frozen(&rig.port, async {
            silence(&rig, &[THERMAL]);
            unanswered_steps(&rig, 4).await;
            run(&rig).await;
            silence(&rig, &[]);
            run(&rig).await;
        })
        .await;
        assert_eq!(last_pair(&rig), Some([37, 30]));
        if request {
            let reply = rig.request(fan_override(102, Some(1), fixed(4200))).await;
            assert_eq!(reply["result"]["status"], 1, "{reply}");
            assert_eq!(last_pair(&rig), Some([42, 42]));
        }
        rig.stop().await;
        assert_eq!(rig.port.state.lock().unwrap().fans, [0, 0]);
    }
}

/// A step refused on answered prereads spends no ID, so it does not wait: an
/// adapter query firmware rejects is a complete answer.
#[tokio::test]
async fn a_step_refused_by_an_answered_reading_does_not_wait() {
    let (rig, script) = entered().await;
    step(&rig, &script, Some(60), Some(55)).await;
    let written = writes(&rig);
    frozen(&rig.port, async {
        rig.port.state.lock().unwrap().power_status = 3;
        script.set(None, Some(50));
        for _ in 0..3 {
            let before = tries(&rig, ADAPTER);
            run(&rig).await;
            assert_eq!(tries(&rig, ADAPTER), before + 1);
        }
        assert_eq!(writes(&rig), written);
        rig.port.state.lock().unwrap().power_status = 0;
        run(&rig).await;
    })
    .await;
    assert_eq!(last_pair(&rig), Some([54, 54]));
    rig.stop().await;
}
