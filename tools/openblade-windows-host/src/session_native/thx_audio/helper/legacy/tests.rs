//! The legacy command over a scripted adapter, default output and
//! admission: the managed-recorded helper runs, the adapter's parsers and
//! the HRESULT mapping, then the native failure and recovery paths. No COM
//! class is activated and no setter reaches a device.
use super::super::super::admission::{Admission, AdmissionSource, PROFILES, Profile};
use super::super::super::test_json::normalized;
use super::super::super::wire::{Availability, Endpoint, Mutation, Status};
use super::super::command::{Command, Vendor};
use super::super::{HelperRequest, ResponseLine};
use super::output::{DefaultOutput, Devnodes, classify_form_factor, exact_default_output};
use super::*;
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const VECTORS: &str = include_str!("../../../../../tests/data/thx-helper-legacy-vectors.json");

type Calls = Arc<Mutex<Vec<String>>>;

fn push(calls: &Calls, call: impl Into<String>) {
    calls.lock().unwrap().push(call.into());
}

fn queue(value: &Value) -> VecDeque<Value> {
    value.as_array().unwrap().iter().cloned().collect()
}

fn model(model: &str) -> &'static Profile {
    PROFILES
        .iter()
        .find(|profile| profile.model_number == model)
        .unwrap()
}

/// The recorder's exception types, which a scripted call raises by name.
fn fault(value: &Value) -> &'static str {
    match value.as_str().unwrap() {
        "COMException" => "COMException",
        "InvalidDataException" => "InvalidDataException",
        "InvalidOperationException" => "InvalidOperationException",
        other => panic!("unscripted exception type {other}"),
    }
}

/// One recorded admission per `Check`, each recorded as a call.
struct ScriptedAdmission {
    admissions: Mutex<VecDeque<Value>>,
    calls: Calls,
}

impl AdmissionSource for ScriptedAdmission {
    fn check(&self) -> Admission {
        push(&self.calls, "admission");
        let value = self
            .admissions
            .lock()
            .unwrap()
            .pop_front()
            .expect("an admission per check");
        Admission {
            availability: Availability::try_from(value["availability"].as_u64().unwrap() as u8)
                .unwrap(),
            error: value["error"].as_str().map(str::to_owned),
            profile: PROFILES
                .iter()
                .find(|profile| Some(profile.model_number) == value["model"].as_str()),
            mutation_allowed: value["mutationAllowed"].as_bool().unwrap(),
            requires_endpoint_probe: false,
            driver_stack_identity: value["stack"].as_str().unwrap().to_owned(),
        }
    }
}

/// The scripted adapter's reads and setter results, shared by every
/// connection of one run.
struct Script {
    connects: VecDeque<Value>,
    reads: VecDeque<Value>,
    sets: VecDeque<Value>,
    outputs: VecDeque<Value>,
}

struct ScriptedBackend {
    script: Arc<Mutex<Script>>,
    calls: Calls,
}

struct ScriptedNative {
    script: Arc<Mutex<Script>>,
    calls: Calls,
}

impl Native for ScriptedNative {
    fn read(&mut self) -> Result<NativeState, &'static str> {
        push(&self.calls, "read");
        let value = self.script.lock().unwrap().reads.pop_front().unwrap();
        if value.is_string() {
            return Err(fault(&value));
        }
        Ok(NativeState {
            output_device_id: value["output"].as_str().unwrap().to_owned(),
            spatial_enabled: value["spatial"].as_bool().unwrap(),
            listening_mode_is_headphones: value["headphones"].as_bool().unwrap(),
        })
    }

    fn set_spatial(&mut self, enabled: bool) -> Result<(), &'static str> {
        push(&self.calls, format!("set:{enabled}"));
        match self.script.lock().unwrap().sets.pop_front().unwrap() {
            Value::Null => Ok(()),
            thrown => Err(fault(&thrown)),
        }
    }
}

impl Drop for ScriptedNative {
    fn drop(&mut self) {
        push(&self.calls, "dispose");
    }
}

impl Backend for ScriptedBackend {
    type Native = ScriptedNative;

    fn connect(&mut self) -> Result<ScriptedNative, &'static str> {
        push(&self.calls, "connect");
        match self.script.lock().unwrap().connects.pop_front().unwrap() {
            Value::Null => Ok(ScriptedNative {
                script: Arc::clone(&self.script),
                calls: Arc::clone(&self.calls),
            }),
            thrown => Err(fault(&thrown)),
        }
    }

    fn default_output(
        &mut self,
        profile: &'static Profile,
        endpoint: Endpoint,
    ) -> Result<Option<String>, &'static str> {
        let role = match endpoint {
            Endpoint::Speakers => "speakers",
            Endpoint::Headphones => "headphones",
        };
        push(
            &self.calls,
            format!("output:{}:{role}", profile.model_number),
        );
        match self.script.lock().unwrap().outputs.pop_front().unwrap() {
            Value::Null => Ok(None),
            Value::String(id) => Ok(Some(id)),
            thrown => Err(fault(&thrown["throws"])),
        }
    }
}

/// The V4 client of a legacy helper: never loaded.
enum NoVendor {}

impl Vendor for NoVendor {
    fn add_device(&mut self, _: &str) -> Result<bool, &'static str> {
        match *self {}
    }
    fn check_status(&mut self, _: &str) -> Result<bool, &'static str> {
        match *self {}
    }
    fn remove_device(&mut self, _: &str) -> Result<bool, &'static str> {
        match *self {}
    }
    fn get_property(&mut self, _: &str, _: &str) -> Result<String, &'static str> {
        match *self {}
    }
    fn set_property(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<bool, &'static str> {
        match *self {}
    }
    fn get_preset_list(&mut self, _: &str, _: &str) -> Result<String, &'static str> {
        match *self {}
    }
    fn get_selected_preset(&mut self, _: &str, _: &str) -> Result<String, &'static str> {
        match *self {}
    }
    fn select_preset(&mut self, _: &str, _: &str, _: &str) -> Result<bool, &'static str> {
        match *self {}
    }
}

/// One recorded case through the whole helper command: its response lines
/// and every call in order.
fn replay(case: &Value) -> (Vec<Value>, Vec<String>) {
    let calls: Calls = Arc::default();
    let admission = ScriptedAdmission {
        admissions: Mutex::new(queue(&case["admissions"])),
        calls: Arc::clone(&calls),
    };
    let backend = ScriptedBackend {
        script: Arc::new(Mutex::new(Script {
            connects: queue(&case["connects"]),
            reads: queue(&case["reads"]),
            sets: queue(&case["sets"]),
            outputs: queue(&case["outputs"]),
        })),
        calls: Arc::clone(&calls),
    };
    let v4 = Arc::clone(&calls);
    let mut command = Command::new(
        &admission,
        move || -> Result<NoVendor, &'static str> {
            push(&v4, "v4");
            Err("InvalidOperationException")
        },
        |_: &str, _: Endpoint| panic!("the legacy backend reads no system effects"),
        backend,
    );
    let input: String = case["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| format!("{}\n", line.as_str().unwrap()))
        .collect();
    let mut output = Vec::new();
    command.run(&mut input.as_bytes(), &mut output).unwrap();
    let responses = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| normalized(serde_json::from_str(line).unwrap()))
        .collect();
    let calls = calls.lock().unwrap().clone();
    (responses, calls)
}

#[test]
fn the_managed_helper_s_recorded_legacy_runs_replay_alike() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 40);
    for case in cases {
        let name = case["case"].as_str().unwrap();
        let (responses, calls) = replay(case);
        let expected: Vec<Value> = case["responses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| normalized(serde_json::from_str(line.as_str().unwrap()).unwrap()))
            .collect();
        assert_eq!(responses, expected, "{name}");
        let expected: Vec<&str> = case["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| call.as_str().unwrap())
            .collect();
        assert_eq!(calls, expected, "{name}");
        // No legacy run loads the V4 client.
        assert!(!calls.iter().any(|call| call == "v4"), "{name}");
    }
}

#[test]
fn the_adapter_s_parsers_match_managed() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let parsers = &vectors["parsers"];
    for row in parsers["outputDevices"].as_array().unwrap() {
        let units: Vec<u16> = row["units"]
            .as_array()
            .unwrap()
            .iter()
            .map(|unit| unit.as_u64().unwrap() as u16)
            .collect();
        let expected = match row["value"].as_str() {
            Some(value) => Ok(value.to_owned()),
            None => Err(row["throws"].as_str().unwrap()),
        };
        assert_eq!(parse_output_device(&units), expected, "{}", row["case"]);
    }
    for row in parsers["booleans"].as_array().unwrap() {
        let expected = match row["result"].as_bool() {
            Some(value) => Ok(value),
            None => Err(row["throws"].as_str().unwrap()),
        };
        assert_eq!(
            parse_boolean(row["value"].as_i64().unwrap() as i32),
            expected
        );
    }
    for row in parsers["mutationResults"].as_array().unwrap() {
        let expected = match row["throws"].as_str() {
            Some(name) => Err(name),
            None => Ok(()),
        };
        assert_eq!(
            validate_mutation_result(
                row["result"].as_i64().unwrap() as i32,
                row["size"].as_u64().unwrap()
            ),
            expected,
            "{row}"
        );
    }
    for row in parsers["serverPaths"].as_array().unwrap() {
        assert_eq!(
            server::is_exact_server_path(
                row["value"].as_str().unwrap(),
                row["expected"].as_str().unwrap()
            ),
            row["exact"].as_bool().unwrap(),
            "{row}"
        );
    }
}

#[test]
fn the_hresult_mapping_is_the_recorded_runtime_s() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let hresults = &vectors["parsers"]["hresults"];
    let facilities: Vec<u32> = hresults["facilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_u64().unwrap() as u32)
        .collect();
    assert_eq!(facilities, hresult::FACILITIES);
    let mapped: Vec<(u32, &str)> = hresults["mapped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["hresult"].as_i64().unwrap() as i32 as u32,
                row["exception"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(mapped, hresult::MAPPED);
    assert!(hresult::MAPPED.is_sorted_by_key(|(code, _)| *code));
    // Every swept code maps as recorded, the rest to COMException.
    for facility in hresult::FACILITIES {
        for code in 0..=0xFFFF_u32 {
            let value = facility << 16 | code;
            let expected = mapped
                .iter()
                .find(|(mapped, _)| *mapped == value)
                .map_or("COMException", |(_, name)| *name);
            assert_eq!(hresult::check(value as i32), Err(expected));
        }
    }
    for row in hresults["successes"].as_array().unwrap() {
        assert!(row["exception"].is_null());
        assert_eq!(
            hresult::check(row["hresult"].as_i64().unwrap() as i32),
            Ok(())
        );
    }
}

const SPEAKERS: &str = "{0.0.0.00000000}.{6f1b6a0e-3c2d-4e5f-8a9b-0c1d2e3f4a5b}";

fn spatial(enabled: bool) -> HelperRequest {
    HelperRequest::from(&Mutation::SetSpatial {
        endpoint: Endpoint::Speakers,
        enabled,
    })
}

fn admitted(stack: &str) -> Value {
    serde_json::json!({
        "model": "RZ09-0483",
        "availability": 4,
        "error": null,
        "mutationAllowed": true,
        "stack": stack,
    })
}

fn speakers(spatial: bool) -> Value {
    serde_json::json!({ "output": SPEAKERS, "spatial": spatial, "headphones": false })
}

/// A scripted helper command and its call log.
struct Run {
    admission: ScriptedAdmission,
    script: Arc<Mutex<Script>>,
    calls: Calls,
}

impl Run {
    fn new(admissions: Vec<Value>, reads: Vec<Value>, sets: Vec<Value>, outputs: usize) -> Self {
        let calls: Calls = Arc::default();
        Self {
            admission: ScriptedAdmission {
                admissions: Mutex::new(admissions.into()),
                calls: Arc::clone(&calls),
            },
            script: Arc::new(Mutex::new(Script {
                connects: std::iter::repeat_n(Value::Null, 8).collect(),
                reads: reads.into(),
                sets: sets.into(),
                outputs: std::iter::repeat_n(Value::from(SPEAKERS), outputs).collect(),
            })),
            calls,
        }
    }

    fn execute(&self, requests: &[HelperRequest]) -> Vec<ResponseLine> {
        let mut command = Command::new(
            &self.admission,
            || -> Result<NoVendor, &'static str> { panic!("no V4 client") },
            |_: &str, _: Endpoint| None,
            ScriptedBackend {
                script: Arc::clone(&self.script),
                calls: Arc::clone(&self.calls),
            },
        );
        requests
            .iter()
            .map(|request| command.execute(request))
            .collect()
    }

    fn sets(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.starts_with("set:"))
            .count()
    }
}

#[test]
fn a_write_after_a_possible_submission_is_indeterminate_and_never_replayed() {
    // The setter faults: the connection is released, and the helper's
    // stop-at-first-non-success ends it before any later line.
    let run = Run::new(
        vec![admitted("a"), admitted("a")],
        vec![speakers(false), speakers(false)],
        vec![Value::from("COMException")],
        2,
    );
    let mut command = Command::new(
        &run.admission,
        || -> Result<NoVendor, &'static str> { panic!("no V4 client") },
        |_: &str, _: Endpoint| None,
        ScriptedBackend {
            script: Arc::clone(&run.script),
            calls: Arc::clone(&run.calls),
        },
    );
    let line = serde_json::to_string(&spatial(true)).unwrap();
    let input = format!("{line}\n{line}\n");
    let mut output = Vec::new();
    command.run(&mut input.as_bytes(), &mut output).unwrap();
    let responses: Vec<ResponseLine> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| ResponseLine::read(line.as_bytes()).unwrap())
        .collect();
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].status, Status::Indeterminate);
    assert_eq!(
        responses[0].error.as_deref(),
        Some("Legacy THX settings could not be confirmed: COMException.")
    );
    assert_eq!(run.sets(), 1);
    assert_eq!(run.calls.lock().unwrap().last().unwrap(), "dispose");
}

#[test]
fn a_changed_stack_is_refused_without_a_connection() {
    let run = Run::new(
        vec![admitted("a"), admitted("b")],
        vec![speakers(true)],
        Vec::new(),
        2,
    );
    let responses = run.execute(&[
        HelperRequest::read(Endpoint::Speakers),
        HelperRequest::read(Endpoint::Speakers),
    ]);
    assert_eq!(responses[0].status, Status::Succeeded);
    assert_eq!(responses[1].status, Status::Unavailable);
    assert_eq!(
        responses[1].error.as_deref(),
        Some("The THX device or driver stack identity changed.")
    );
    let calls = run.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|call| *call == "connect").count(), 1);
}

#[test]
fn a_failed_connection_remembers_no_identity() {
    // Managed sets the identity only once the adapter is constructed: a
    // failed connection under one stack does not refuse the next stack.
    let run = Run::new(
        vec![admitted("a"), admitted("b")],
        vec![speakers(true)],
        Vec::new(),
        2,
    );
    run.script.lock().unwrap().connects = vec![Value::from("COMException"), Value::Null].into();
    let responses = run.execute(&[
        HelperRequest::read(Endpoint::Speakers),
        HelperRequest::read(Endpoint::Speakers),
    ]);
    assert_eq!(responses[0].status, Status::Failed);
    assert_eq!(responses[1].status, Status::Succeeded);
}

#[test]
fn the_legacy_state_exposes_only_the_spatial_switch() {
    let run = Run::new(vec![admitted("a")], vec![speakers(true)], Vec::new(), 2);
    let response = run.execute(&[HelperRequest::read(Endpoint::Speakers)]);
    let state = response[0].state.as_ref().unwrap();
    assert!(state.spatial_enabled);
    assert_eq!(state.equalizer, FeatureAccess::ObservedOnly);
    assert_eq!(state.application_profiles, FeatureAccess::Unavailable);
    assert!(state.presets.is_empty() && state.equalizer_bands.is_empty());
    assert!(state.sound_normalization.is_none() && state.voice_clarity.is_none());
    assert_eq!(state.system_effects_disabled, None);
}

/// A `HardwareIds` read: its type and bytes, or the failing `CONFIGRET`.
type Property = Result<(u32, Vec<u8>), u32>;

/// Configuration-manager nodes: each locatable instance, parent and
/// property result.
#[derive(Default)]
struct Tree {
    instances: Vec<(String, u32)>,
    parents: Vec<(u32, u32)>,
    properties: Vec<(u32, Property)>,
}

impl Devnodes for Tree {
    fn locate(&self, instance_id: &str) -> Option<u32> {
        self.instances
            .iter()
            .find(|(id, _)| id == instance_id)
            .map(|(_, node)| *node)
    }

    fn parent(&self, node: u32) -> Option<u32> {
        self.parents
            .iter()
            .find(|(child, _)| *child == node)
            .map(|(_, parent)| *parent)
    }

    fn hardware_ids(&self, node: u32) -> Result<(u32, Vec<u8>), u32> {
        self.properties
            .iter()
            .find(|(id, _)| *id == node)
            .map_or(Err(0x25), |(_, result)| result.clone())
    }
}

/// `DEVPROP_TYPE_STRING_LIST` bytes.
fn string_list(ids: &[&str]) -> (u32, Vec<u8>) {
    let units: Vec<u16> = ids
        .iter()
        .flat_map(|id| id.encode_utf16().chain([0]))
        .chain([0])
        .collect();
    (
        0x2012,
        units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
    )
}

/// The RZ09-0483 render endpoint below a software node, below its codec.
fn tree() -> Tree {
    let codec = model("RZ09-0483").codec_hardware_ids[0];
    Tree {
        instances: vec![(format!(r"SWD\MMDEVAPI\{SPEAKERS}"), 1)],
        parents: vec![(1, 2), (2, 3)],
        properties: vec![(3, Ok(string_list(&[codec, r"INTELAUDIO\OTHER"])))],
    }
}

fn output(form_factor: Option<u32>) -> Option<DefaultOutput> {
    Some(DefaultOutput {
        id: SPEAKERS.into(),
        form_factor,
    })
}

#[test]
fn the_exact_default_output_is_below_the_exact_codec_with_its_form_factor() {
    let profile = model("RZ09-0483");
    assert_eq!(
        exact_default_output(output(Some(1)), profile, Endpoint::Speakers, &tree()),
        Ok(Some(SPEAKERS.into()))
    );
    for (form_factor, endpoint) in [
        (Some(1), Some(Endpoint::Speakers)),
        (Some(3), Some(Endpoint::Headphones)),
        (Some(5), Some(Endpoint::Headphones)),
        (Some(0), None),
        (Some(2), None),
        (Some(4), None),
        (Some(8), None),
        (None, None),
    ] {
        assert_eq!(classify_form_factor(form_factor), endpoint);
    }
    // Headphones form factor for a speakers request, no output, or another
    // model's codec: none.
    assert_eq!(
        exact_default_output(output(Some(3)), profile, Endpoint::Speakers, &tree()),
        Ok(None)
    );
    assert_eq!(
        exact_default_output(None, profile, Endpoint::Speakers, &tree()),
        Ok(None)
    );
    assert_eq!(
        exact_default_output(
            output(Some(1)),
            model("RZ09-0484"),
            Endpoint::Speakers,
            &tree()
        ),
        Ok(None)
    );
}

#[test]
fn the_codec_ancestry_is_bounded_and_fails_closed() {
    let profile = model("RZ09-0483");
    let codec = profile.codec_hardware_ids[0];
    let check = |tree: &Tree, id: &str| super::output::has_exact_endpoint_codec(tree, id, profile);
    // Not a render endpoint ID, even below the codec, or not a present
    // devnode.
    let capture = "{0.0.1.00000000}.{6f1b6a0e-3c2d-4e5f-8a9b-0c1d2e3f4a5b}";
    let mut captured = tree();
    captured
        .instances
        .push((format!(r"SWD\MMDEVAPI\{capture}"), 1));
    assert_eq!(check(&captured, capture), Ok(false));
    let mut absent = tree();
    absent.instances.clear();
    assert_eq!(check(&absent, SPEAKERS), Ok(false));
    // The eighth ancestor is the last one inspected.
    let mut deep = Tree {
        instances: vec![(format!(r"SWD\MMDEVAPI\{SPEAKERS}"), 1)],
        parents: (1..=8).map(|node| (node, node + 1)).collect(),
        properties: vec![(9, Ok(string_list(&[codec])))],
    };
    assert_eq!(check(&deep, SPEAKERS), Ok(true));
    deep.parents.push((9, 10));
    deep.properties = vec![(10, Ok(string_list(&[codec])))];
    assert_eq!(check(&deep, SPEAKERS), Ok(false));
    // A property failure other than a missing value ends the walk
    // unmatched; a malformed property is managed's InvalidDataException.
    let mut failing = tree();
    failing.properties.insert(0, (2, Err(0x1A)));
    assert_eq!(check(&failing, SPEAKERS), Ok(false));
    let mut malformed = tree();
    malformed
        .properties
        .insert(0, (2, Ok((0x2012, vec![0, 0]))));
    assert_eq!(check(&malformed, SPEAKERS), Err("InvalidDataException"));
    let mut wrong_type = tree();
    wrong_type
        .properties
        .insert(0, (2, Ok((0x12, string_list(&[codec]).1))));
    assert_eq!(check(&wrong_type, SPEAKERS), Err("InvalidDataException"));
    // A lost parent link ends the walk.
    let mut orphan = tree();
    orphan.parents.truncate(1);
    assert_eq!(check(&orphan, SPEAKERS), Ok(false));
}
