//! The GPU sampler: the gate, the session and its lease against the managed
//! vectors on all three managed readers, and the NVML session's lifetime
//! over a fake NVML. The workers that drive it are tested beside each
//! (`installed::gpu_temperature`, `fan_stop_host::temperature`).
use super::fake::{FakeNvml, NvmlScript, READ, calls};
use super::*;
use serde_json::{Map, Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

/// One live-readings sample's temperature: the Service's reader.
fn live(sampler: &mut Sampler, cancel: &dyn Cancellation) -> Option<i32> {
    sampler.read(Reader::LIVE_READINGS, cancel).celsius
}

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/data/gpu-temperature-vectors.json"
    ))
    .unwrap()
}

fn rows<'a>(vectors: &'a Value, section: &str) -> &'a [Value] {
    let rows = vectors[section].as_array().unwrap();
    assert!(!rows.is_empty(), "{section}");
    rows
}

fn processes(snapshot: &Value) -> Option<BTreeMap<i32, f64>> {
    snapshot.as_array().map(|processes| {
        processes
            .iter()
            .map(|process| {
                (
                    process[0].as_i64().unwrap() as i32,
                    process[1].as_f64().unwrap(),
                )
            })
            .collect()
    })
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn power_name(power: Power) -> &'static str {
    match power {
        Power::On => "PoweredOn",
        Power::Down => "PoweredDown",
        Power::Unknown => "Unknown",
    }
}

/// The workload is managed's: a fresh query primed once, the window, and
/// the second read decides.
#[test]
fn the_workload_matches_the_managed_activity_vectors() {
    let vectors = vectors();
    for row in rows(&vectors, "activity") {
        let snapshots = [&row["first"], &row["second"]];
        let reads = Cell::new(0);
        let paused = Cell::new(None);
        let active = workload(
            || row["refresh"].as_bool().unwrap().then_some(()),
            |_| {
                let snapshot = snapshots[reads.get()];
                reads.set(reads.get() + 1);
                processes(snapshot)
            },
            |window| paused.set(Some((window, reads.get()))),
        );
        let name = &row["name"];
        assert_eq!(
            json!({"active": active, "reads": reads.get()}),
            row["expect"],
            "{name}"
        );
        let expected_pause = (reads.get() > 0).then_some((SAMPLE_WINDOW, 1));
        assert_eq!(paused.get(), expected_pause, "{name}");
    }
}

#[test]
fn the_power_data_matches_the_managed_classification() {
    let vectors = vectors();
    for row in rows(&vectors, "power") {
        let data = hex(row["data"].as_str().unwrap());
        let kind = row["type"].as_u64().unwrap() as u32;
        assert_eq!(
            power_name(classify_power_data(&data, kind)),
            row["expect"],
            "{}",
            row["name"]
        );
    }
}

fn d_state(state: u32) -> Vec<u8> {
    let mut data = vec![0; POWER_DATA];
    data[..4].copy_from_slice(&(POWER_DATA as u32).to_le_bytes());
    data[4..8].copy_from_slice(&state.to_le_bytes());
    data
}

type PowerCase = (
    &'static str,
    Vec<Option<&'static str>>,
    Option<(u32, Vec<u8>)>,
    Power,
    usize,
);

/// The D-state of the one present NVIDIA display device, read from that
/// device; none, two, a failed step or no property is Unknown.
#[test]
fn the_power_state_is_the_one_nvidia_display_device() {
    const NVIDIA: &str = r"PCI\VEN_10DE&DEV_2C58&SUBSYS_00000000&REV_A1\4&1";
    const LOWER: &str = r"pci\ven_10de&dev_2c58\4&1";
    const INTEL: &str = r"PCI\VEN_8086&DEV_7D67\3&1";
    let d0 = Some((BINARY, d_state(1)));
    let cases: [PowerCase; 9] = [
        (
            "one NVIDIA device",
            vec![Some(INTEL), Some(NVIDIA)],
            d0.clone(),
            Power::On,
            1,
        ),
        (
            "D3",
            vec![Some(NVIDIA)],
            Some((BINARY, d_state(4))),
            Power::Down,
            1,
        ),
        ("no display device", vec![], d0.clone(), Power::Unknown, 0),
        (
            "no NVIDIA device",
            vec![Some(INTEL)],
            d0.clone(),
            Power::Unknown,
            0,
        ),
        (
            "two NVIDIA devices",
            vec![Some(NVIDIA), Some(NVIDIA)],
            d0.clone(),
            Power::Unknown,
            1,
        ),
        (
            "a failed step after it",
            vec![Some(NVIDIA), None],
            d0.clone(),
            Power::Unknown,
            1,
        ),
        (
            "a failed step before it",
            vec![None, Some(NVIDIA)],
            d0.clone(),
            Power::Unknown,
            0,
        ),
        ("no property", vec![Some(NVIDIA)], None, Power::Unknown, 1),
        (
            "a lower-case instance ID",
            vec![Some(LOWER)],
            d0,
            Power::On,
            1,
        ),
    ];
    for (name, devices, property, expected, property_reads) in cases {
        let current = Cell::new(None);
        let reads = Cell::new(0);
        let power = nvidia_power(
            |index| match devices.get(index as usize) {
                None => Enumerated::End,
                Some(None) => Enumerated::Failed,
                Some(Some(instance)) => {
                    current.set(Some(*instance));
                    Enumerated::Device((*instance).into())
                }
            },
            || {
                reads.set(reads.get() + 1);
                let instance = current.get().unwrap().to_ascii_uppercase();
                assert!(instance.starts_with(NVIDIA_INSTANCE), "{name}");
                property.clone()
            },
        );
        assert_eq!(power, expected, "{name}");
        assert_eq!(reads.get(), property_reads, "{name}");
    }
    // A prefix of the vendor alone is not an NVIDIA instance.
    let power = nvidia_power(
        |index| match index {
            0 => Enumerated::Device(r"PCI\VEN_10D".into()),
            _ => Enumerated::End,
        },
        || panic!("no NVIDIA device"),
    );
    assert_eq!(power, Power::Unknown);
}

/// The sampler's fakes share one script, as managed's replay does.
#[derive(Default)]
struct Script {
    active: Option<bool>,
    power: VecDeque<Power>,
    last_power: Option<Power>,
    power_reads: usize,
    workloads: usize,
    temperature: Option<i32>,
    cancel: Option<String>,
    cancelled: bool,
    reads: usize,
    releases: usize,
    /// A step that advances the test clock, and by how much.
    stall: Option<(&'static str, Duration, Rc<Cell<Duration>>)>,
}

impl Script {
    /// Runs `step`: cancels or stalls there when the script says so.
    fn reached(&mut self, step: &str) {
        if self.cancel.as_deref() == Some(step) {
            self.cancelled = true;
        }
        if let Some((_, by, elapsed)) = self.stall.as_ref().filter(|(at, ..)| *at == step) {
            elapsed.set(elapsed.get() + *by);
        }
    }
}

/// A closure is managed's token alone: every sample is wanted.
impl<F: Fn() -> bool> Cancellation for F {
    fn cancelled(&self) -> bool {
        self()
    }

    fn unwanted(&self) -> bool {
        false
    }
}

/// The script's cancellation as an observation that stopped waiting, never
/// managed's token.
struct Unwanted<'a>(&'a RefCell<Script>);

impl Cancellation for Unwanted<'_> {
    fn cancelled(&self) -> bool {
        false
    }

    fn unwanted(&self) -> bool {
        self.0.borrow().cancelled
    }
}

struct ScriptedProbes(Rc<RefCell<Script>>);

impl Probes for ScriptedProbes {
    fn workload(&mut self) -> Option<bool> {
        let mut script = self.0.borrow_mut();
        script.workloads += 1;
        script.reached("activity");
        script.active
    }

    fn power(&mut self) -> Power {
        let mut script = self.0.borrow_mut();
        script.power_reads += 1;
        match script.power_reads {
            1 => script.reached("power"),
            2 => script.reached("recheck"),
            _ => {}
        }
        if let Some(power) = script.power.pop_front() {
            script.last_power = Some(power);
        }
        script.last_power.unwrap_or(Power::Unknown)
    }
}

struct ScriptedSession(Rc<RefCell<Script>>);

impl TemperatureSession for ScriptedSession {
    fn try_read(&mut self) -> Option<i32> {
        let mut script = self.0.borrow_mut();
        script.reads += 1;
        script.reached("read");
        script.temperature
    }

    fn release(&mut self) {
        self.0.borrow_mut().releases += 1;
    }
}

type Clock = Box<dyn Fn() -> Instant>;

/// A test clock: the base instant plus what the test advanced.
fn clock() -> (Instant, Rc<Cell<Duration>>, Clock) {
    let base = Instant::now();
    let elapsed = Rc::new(Cell::new(Duration::ZERO));
    let reader = elapsed.clone();
    (base, elapsed, Box::new(move || base + reader.get()))
}

fn power_states(states: &Value) -> VecDeque<Power> {
    states
        .as_array()
        .unwrap()
        .iter()
        .map(|state| match state.as_str().unwrap() {
            "on" => Power::On,
            "down" => Power::Down,
            _ => Power::Unknown,
        })
        .collect()
}

/// Managed's sampler replay over the native sampler: a read is `read` with
/// its reader (no `reader` for ReadAsync, `live` for
/// ReadForLiveReadingsAsync, `fanStop` for ReadForFanStopAsync) that
/// advances the clock by `readMs` during the session's read, the session
/// timer is `expire` and disposal is `release`. Any other reader is a
/// recorder this replay does not know. A step's `cancel` is managed's token,
/// which a closure stands for; a cancelled read has no reading.
fn replay(steps: &[Value]) -> Vec<Value> {
    let script = Rc::new(RefCell::new(Script::default()));
    let (base, elapsed, clock) = clock();
    let mut sampler = Sampler::new(
        Box::new(ScriptedProbes(script.clone())),
        Box::new(ScriptedSession(script.clone())),
        clock,
    );
    steps
        .iter()
        .map(|step| {
            let advance = Duration::from_millis(step["advanceMs"].as_u64().unwrap_or(0));
            elapsed.set(elapsed.get() + advance);
            let mut expect = Map::new();
            match step["action"].as_str().unwrap_or("read") {
                "read" => {
                    let reader = match &step["reader"] {
                        Value::Null => Reader::ORDINARY,
                        Value::String(reader) if reader == "live" => Reader::LIVE_READINGS,
                        Value::String(reader) if reader == "fanStop" => Reader::FAN_STOP,
                        reader => panic!("unknown sampler reader {reader}"),
                    };
                    {
                        let mut script = script.borrow_mut();
                        script.active = step["active"].as_bool();
                        script.power = power_states(&step["power"]);
                        script.power_reads = 0;
                        script.temperature = step["session"].as_i64().map(|c| c as i32);
                        script.cancel = step["cancel"].as_str().map(str::to_owned);
                        script.cancelled = false;
                        script.stall = step["readMs"]
                            .as_u64()
                            .map(|ms| ("read", Duration::from_millis(ms), elapsed.clone()));
                    }
                    let reading = sampler.read(reader, &|| script.borrow().cancelled);
                    let script = script.borrow();
                    expect.insert("celsius".into(), json!(reading.celsius));
                    if !script.cancelled {
                        expect.insert("inactive".into(), json!(reading.inactive));
                        expect.insert("poweredDown".into(), json!(reading.powered_down));
                    }
                    expect.insert("cancelled".into(), json!(script.cancelled));
                    expect.insert("powerReads".into(), json!(script.power_reads));
                }
                "fire" => sampler.expire(),
                "dispose" => sampler.release(),
                action => panic!("unknown sampler action {action}"),
            }
            let script = script.borrow();
            expect.insert("reads".into(), json!(script.reads));
            expect.insert("releases".into(), json!(script.releases));
            let lease = sampler
                .renewed
                .map(|renewed| (renewed + LEASE - base).as_millis() as u64);
            expect.insert("leaseAtMs".into(), json!(lease));
            Value::Object(expect)
        })
        .collect()
}

/// The gate, the reading, the session's use and its lease match managed's
/// sampler step by step, on each managed reader.
#[test]
fn the_sampler_matches_the_managed_sampler_vectors() {
    let vectors = vectors();
    for row in rows(&vectors, "sampler") {
        let observed = replay(row["steps"].as_array().unwrap());
        let expected = row["expect"].as_array().unwrap();
        assert_eq!(observed.len(), expected.len(), "{}", row["name"]);
        for (index, (observed, expected)) in observed.iter().zip(expected).enumerate() {
            assert_eq!(observed, expected, "{} step {index}", row["name"]);
        }
    }
}

/// Managed `NvidiaNvmlTemperatureSession`: one init per session, a failed
/// init retried by the next read with nothing to shut down, a failed handle
/// or temperature call shut down, and a sensor above 125 C refused alone.
#[test]
fn the_nvml_session_matches_managed() {
    let nvml = FakeNvml::new(52);
    let mut session = NvmlSession::new(nvml.clone());
    nvml.script(|script| script.init = 9);
    assert_eq!(session.try_read(), None);
    session.release();
    assert_eq!(nvml.calls(), calls(&[&["init"]]));

    nvml.script(|script| script.init = 0);
    assert_eq!(session.try_read(), Some(52));
    assert_eq!(session.try_read(), Some(52));
    assert_eq!(nvml.calls(), calls(&[&["init", "init"], &READ, &READ]));

    nvml.script(|script| script.celsius = 126);
    assert_eq!(session.try_read(), None);
    nvml.script(|script| script.celsius = 125);
    assert_eq!(session.try_read(), Some(125));
    session.release();
    session.release();
    assert_eq!(
        nvml.calls(),
        calls(&[&["init", "init"], &READ, &READ, &READ, &READ, &["shutdown"]])
    );

    let failures: [fn(&mut NvmlScript); 2] = [
        |script| script.device = Some(999),
        |script| script.temperature = Some(999),
    ];
    for failure in failures {
        let nvml = FakeNvml::new(52);
        let mut session = NvmlSession::new(nvml.clone());
        nvml.script(failure);
        assert_eq!(session.try_read(), None);
        // The failed read shut the session down itself.
        let after_failure = nvml.calls();
        assert_eq!(after_failure.last().map(String::as_str), Some("shutdown"));
        assert_eq!(after_failure.iter().filter(|c| *c == "shutdown").count(), 1);
        nvml.script(|script| {
            script.device = None;
            script.temperature = None;
        });
        assert_eq!(session.try_read(), Some(52));
        assert_eq!(nvml.calls()[after_failure.len()], "init");
    }
}

fn nvml_sampler(nvml: &FakeNvml, script: &Rc<RefCell<Script>>) -> (Sampler, Rc<Cell<Duration>>) {
    let (_, elapsed, clock) = clock();
    let sampler = Sampler::new(
        Box::new(ScriptedProbes(script.clone())),
        Box::new(NvmlSession::new(nvml.clone())),
        clock,
    );
    (sampler, elapsed)
}

fn set(script: &Rc<RefCell<Script>>, active: Option<bool>, power: &[Power]) {
    let mut script = script.borrow_mut();
    script.active = active;
    script.power = power.iter().copied().collect();
    script.power_reads = 0;
}

/// No sample loads, starts or reads NVML for a GPU outside D0, whatever the
/// counters report and however long the samples go on.
#[test]
fn no_nvml_call_while_the_gpu_is_powered_down_or_unknown() {
    for (active, power) in [
        (Some(true), Power::Down),
        (Some(true), Power::Unknown),
        (Some(false), Power::Down),
        (Some(false), Power::Unknown),
        (None, Power::Down),
        (None, Power::Unknown),
    ] {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
        for _ in 0..3 {
            set(&script, active, &[power]);
            assert_eq!(live(&mut sampler, &|| false), None);
            sampler.expire();
            elapsed.set(elapsed.get() + IDLE_DWELL);
        }
        sampler.release();
        assert_eq!(nvml.calls(), Vec::<String>::new(), "{active:?} {power:?}");
    }
}

const MILLISECOND: Duration = Duration::from_millis(1);

/// An idle sample, with idle or unavailable counters, of a GPU that has
/// reported D0 for `IDLE_DWELL` reads NVML in a session that ends before the
/// sample returns. Until that reading is `IDLE_INTERVAL` old the samples
/// reuse it without an NVML call; the first at that age reads again.
#[test]
fn an_idle_d0_gpu_is_read_after_the_dwell_at_most_once_per_interval() {
    for active in [Some(false), None] {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
        let advance = |by| elapsed.set(elapsed.get() + by);
        set(&script, active, &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), None, "{active:?}");
        advance(IDLE_DWELL - MILLISECOND);
        set(&script, active, &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), None, "{active:?}");
        assert_eq!(nvml.calls(), Vec::<String>::new(), "{active:?}");

        advance(MILLISECOND);
        set(&script, active, &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{active:?}");
        let mut expected = calls(&[&["init"], &READ, &["shutdown"]]);
        assert_eq!(nvml.calls(), expected, "{active:?}");
        assert_eq!(sampler.remaining_lease(), None, "{active:?}");

        nvml.script(|script| script.celsius = 53);
        advance(IDLE_INTERVAL - MILLISECOND);
        set(&script, active, &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{active:?}");
        assert_eq!(nvml.calls(), expected, "{active:?}");

        advance(MILLISECOND);
        set(&script, active, &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(53), "{active:?}");
        expected.extend(calls(&[&["init"], &READ, &["shutdown"]]));
        assert_eq!(nvml.calls(), expected, "{active:?}");
    }
}

/// A sample outside D0 drops the last reading, active or idle, and restarts
/// the dwell: the D0 samples after it reuse nothing and make no NVML call
/// until the GPU has again reported D0 for `IDLE_DWELL`.
#[test]
fn a_sample_outside_d0_drops_the_reading_and_restarts_the_dwell() {
    for (first, power) in [
        (Some(true), Power::Down),
        (Some(true), Power::Unknown),
        (Some(false), Power::Down),
        (Some(false), Power::Unknown),
    ] {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
        let advance = |by| elapsed.set(elapsed.get() + by);
        let name = format!("{first:?} {power:?}");
        set(&script, Some(false), &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), None, "{name}");
        advance(IDLE_DWELL);
        set(&script, first, &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{name}");
        let read = nvml.calls();

        advance(Duration::from_secs(1));
        set(&script, Some(false), &[power]);
        assert_eq!(live(&mut sampler, &|| false), None, "{name}");
        for wait in [MILLISECOND, IDLE_DWELL - MILLISECOND] {
            advance(wait);
            set(&script, Some(false), &[Power::On]);
            assert_eq!(live(&mut sampler, &|| false), None, "{name}");
        }
        // Only the active reading's session was still open.
        let ended = &nvml.calls()[read.len()..];
        assert!(ended.iter().all(|call| call == "shutdown"), "{name}");

        advance(MILLISECOND);
        set(&script, Some(false), &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{name}");
        assert_eq!(
            nvml.calls().iter().filter(|call| *call == "init").count(),
            2
        );
    }
}

/// A recheck outside D0 after an idle read drops the value, ends the session,
/// keeps nothing to reuse and restarts the dwell.
#[test]
fn the_power_recheck_drops_an_idle_d0_reading() {
    for recheck in [Power::Down, Power::Unknown] {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
        let advance = |by| elapsed.set(elapsed.get() + by);
        set(&script, Some(false), &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), None, "{recheck:?}");
        advance(IDLE_DWELL);
        set(&script, Some(false), &[Power::On, recheck]);
        assert_eq!(live(&mut sampler, &|| false), None, "{recheck:?}");
        let expected = calls(&[&["init"], &READ, &["shutdown"]]);
        assert_eq!(nvml.calls(), expected, "{recheck:?}");

        for wait in [MILLISECOND, IDLE_DWELL - MILLISECOND] {
            advance(wait);
            set(&script, Some(false), &[Power::On]);
            assert_eq!(live(&mut sampler, &|| false), None, "{recheck:?}");
        }
        assert_eq!(nvml.calls(), expected, "{recheck:?}");
    }
}

/// An ordinary (`ReadAsync`) idle sample neither reuses a live reading nor
/// reads NVML, and its D0 report keeps the reading for the next live sample.
#[test]
fn an_ordinary_read_does_not_reuse_a_live_reading() {
    let nvml = FakeNvml::new(52);
    let script = Rc::new(RefCell::new(Script::default()));
    let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
    set(&script, Some(false), &[Power::On]);
    assert_eq!(live(&mut sampler, &|| false), None);
    elapsed.set(elapsed.get() + IDLE_DWELL);
    set(&script, Some(false), &[Power::On, Power::On]);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    let expected = calls(&[&["init"], &READ, &["shutdown"]]);

    set(&script, Some(false), &[Power::On]);
    assert_eq!(sampler.read(Reader::ORDINARY, &|| false).celsius, None);
    assert_eq!(nvml.calls(), expected);
    set(&script, Some(false), &[Power::On]);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    assert_eq!(nvml.calls(), expected);
}

/// The session spans consecutive active samples and ends with the workload,
/// with power leaving D0, at the end of the lease and at release; the next
/// active sample starts a new one.
#[test]
fn the_nvml_session_follows_activity() {
    let nvml = FakeNvml::new(52);
    let script = Rc::new(RefCell::new(Script::default()));
    let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
    let on = [Power::On, Power::On];
    set(&script, Some(true), &on);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    set(&script, Some(true), &on);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    assert_eq!(nvml.calls(), calls(&[&["init"], &READ, &READ]));

    // The idle sample reuses the active reading and still ends the session.
    set(&script, Some(false), &[Power::On]);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    assert_eq!(
        nvml.calls(),
        calls(&[&["init"], &READ, &READ, &["shutdown"]])
    );

    set(&script, Some(true), &on);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    set(&script, Some(true), &[Power::On, Power::Down]);
    assert_eq!(live(&mut sampler, &|| false), None);
    let mut expected = calls(&[
        &["init"],
        &READ,
        &READ,
        &["shutdown", "init"],
        &READ,
        &READ,
        &["shutdown"],
    ]);
    assert_eq!(nvml.calls(), expected);

    set(&script, Some(true), &on);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    elapsed.set(elapsed.get() + LEASE - Duration::from_millis(1));
    sampler.expire();
    expected.extend(calls(&[&["init"], &READ]));
    assert_eq!(nvml.calls(), expected);
    assert_eq!(sampler.remaining_lease(), Some(Duration::from_millis(1)));
    elapsed.set(elapsed.get() + Duration::from_millis(1));
    sampler.expire();
    expected.push("shutdown".into());
    assert_eq!(nvml.calls(), expected);
    assert_eq!(sampler.remaining_lease(), None);

    set(&script, Some(true), &on);
    assert_eq!(live(&mut sampler, &|| false), Some(52));
    sampler.release();
    sampler.release();
    expected.extend(calls(&[&["init"], &READ, &["shutdown"]]));
    assert_eq!(nvml.calls(), expected);
}

/// A sample ends a held session whose lease ends within `SAMPLE_BUDGET`
/// before its workload read, and one whose lease ran out during the Windows
/// reads before NVML is called; either way the read opens a new session.
#[test]
fn a_sample_never_reads_on_a_session_past_its_lease() {
    let on = [Power::On, Power::On];
    let renewed = || {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, elapsed) = nvml_sampler(&nvml, &script);
        set(&script, Some(true), &on);
        assert_eq!(live(&mut sampler, &|| false), Some(52));
        set(&script, Some(true), &on);
        (nvml, script, sampler, elapsed)
    };
    let kept = calls(&[&["init"], &READ, &READ]);
    let renewed_session = calls(&[&["init"], &READ, &["shutdown", "init"], &READ]);

    for (ahead, expected) in [
        (LEASE - SAMPLE_BUDGET - Duration::from_millis(1), &kept),
        (LEASE - SAMPLE_BUDGET, &renewed_session),
    ] {
        let (nvml, _script, mut sampler, elapsed) = renewed();
        elapsed.set(elapsed.get() + ahead);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{ahead:?}");
        assert_eq!(&nvml.calls(), expected, "{ahead:?}");
    }

    for step in ["activity", "power"] {
        let (nvml, script, mut sampler, elapsed) = renewed();
        script.borrow_mut().stall = Some((step, LEASE, elapsed));
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{step}");
        assert_eq!(nvml.calls(), renewed_session, "{step}");
    }
}

/// Each step of a held session's sample ends it when its observation goes:
/// no NVML call follows, and the session ends unless the sample was
/// cancelled before its power read.
#[test]
fn a_cancelled_sample_makes_no_further_call() {
    for (step, workloads, power_reads, nvml_calls, released) in [
        ("before", 0, 0, 0, false),
        ("activity", 1, 0, 0, false),
        ("power", 1, 1, 0, true),
        ("read", 1, 1, 2, true),
        ("recheck", 1, 2, 2, true),
    ] {
        let nvml = FakeNvml::new(52);
        let script = Rc::new(RefCell::new(Script::default()));
        let (mut sampler, _) = nvml_sampler(&nvml, &script);
        set(&script, Some(true), &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52));
        set(&script, Some(true), &[Power::On, Power::On]);
        {
            let mut script = script.borrow_mut();
            script.workloads = 0;
            script.cancel = Some(step.into());
            script.cancelled = step == "before";
        }
        // The real session has no cancellation of its own: "read" is the
        // observation going while NVML is read.
        let before = nvml.calls().len();
        let cancelled =
            || script.borrow().cancelled || (step == "read" && nvml.calls().len() > before);
        assert_eq!(live(&mut sampler, &cancelled), None, "{step}");
        let script = script.borrow();
        assert_eq!(script.workloads, workloads, "{step}");
        assert_eq!(script.power_reads, power_reads, "{step}");
        let after = &nvml.calls()[before..];
        let reads = after.iter().filter(|c| *c != "shutdown").count();
        assert_eq!(reads, nvml_calls, "{step}");
        assert_eq!(
            after.last().is_some_and(|c| c == "shutdown"),
            released,
            "{step}"
        );
        assert_eq!(sampler.renewed.is_some(), !released, "{step}");
    }
}

/// A dwelled idle sample that becomes unwanted before its NVML read stops
/// there and keeps the dwell. One that becomes unwanted during or after the
/// read still rechecks the D-state and keeps the reading. Either way the
/// next idle sample reads NVML once at most.
#[test]
fn an_unwanted_sample_stops_before_the_nvml_read_and_keeps_one_it_made() {
    for (step, power_reads, reads, kept) in [
        ("activity", 0, 0, false),
        ("power", 1, 0, false),
        ("read", 2, 1, true),
        ("recheck", 2, 1, true),
    ] {
        let script = Rc::new(RefCell::new(Script {
            temperature: Some(52),
            ..Script::default()
        }));
        let (_, elapsed, clock) = clock();
        let mut sampler = Sampler::new(
            Box::new(ScriptedProbes(script.clone())),
            Box::new(ScriptedSession(script.clone())),
            clock,
        );
        set(&script, Some(false), &[Power::On]);
        assert_eq!(live(&mut sampler, &|| false), None, "{step}");
        elapsed.set(elapsed.get() + IDLE_DWELL);
        set(&script, Some(false), &[Power::On, Power::On]);
        script.borrow_mut().cancel = Some(step.into());
        // The worker publishes nothing for an unwanted sample.
        let celsius = live(&mut sampler, &Unwanted(&script));
        assert_eq!(celsius, kept.then_some(52), "{step}");
        {
            let mut script = script.borrow_mut();
            assert!(script.cancelled, "{step}");
            assert_eq!(script.power_reads, power_reads, "{step}");
            assert_eq!(script.reads, reads, "{step}");
            script.cancel = None;
            script.cancelled = false;
        }

        set(&script, Some(false), &[Power::On, Power::On]);
        assert_eq!(live(&mut sampler, &|| false), Some(52), "{step}");
        assert_eq!(script.borrow().reads, 1, "{step}");
    }
}

/// Dropping an NVML session that is still started shuts it down.
#[test]
fn dropping_a_started_nvml_session_ends_it() {
    let nvml = FakeNvml::new(52);
    drop(NvmlSession::new(nvml.clone()));
    assert_eq!(nvml.calls(), Vec::<String>::new());
    let mut session = NvmlSession::new(nvml.clone());
    assert_eq!(session.try_read(), Some(52));
    drop(session);
    assert_eq!(nvml.calls(), calls(&[&["init"], &READ, &["shutdown"]]));
}
