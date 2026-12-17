//! The helper command over a scripted vendor client and admission: the
//! managed-recorded reads and writes, then the native line protocol's own
//! bounds. No vendor client is loaded and no setter reaches a device.
use super::super::super::test_json::normalized;
use super::super::super::{admission::PROFILES, wire::Mutation};
use super::*;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::{Arc, Mutex},
};

const VECTORS: &str = include_str!("../../../../../tests/data/thx-helper-read-vectors.json");
const WRITE_VECTORS: &str = include_str!("../../../../../tests/data/thx-helper-write-vectors.json");

/// One admission per request, in order.
struct SequencedAdmission(Mutex<VecDeque<Admission>>);

impl AdmissionSource for SequencedAdmission {
    fn check(&self) -> Admission {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .expect("an admission per request")
    }
}

fn sequenced(admissions: impl IntoIterator<Item = Admission>) -> SequencedAdmission {
    SequencedAdmission(Mutex::new(admissions.into_iter().collect()))
}

fn admission(value: &Value) -> Admission {
    let model = value["model"].as_str();
    Admission {
        availability: Availability::try_from(value["availability"].as_u64().unwrap() as u8)
            .unwrap(),
        error: value["error"].as_str().map(str::to_owned),
        profile: PROFILES
            .iter()
            .find(|profile| Some(profile.model_number) == model),
        mutation_allowed: false,
        requires_endpoint_probe: value["requiresEndpointProbe"].as_bool().unwrap(),
        driver_stack_identity: value["stack"].as_str().unwrap().to_owned(),
    }
}

/// The recorded vendor client: every property, list and result is a fixed
/// text; an absent property throws as managed's scripted client does.
struct ScriptedVendor {
    row: Value,
    calls: Rc<RefCell<Vec<String>>>,
    fail: Option<&'static str>,
}

impl ScriptedVendor {
    fn new(row: Value, calls: &Rc<RefCell<Vec<String>>>) -> Self {
        Self {
            row,
            calls: calls.clone(),
            fail: None,
        }
    }

    fn text(&self, value: &Value) -> Result<String, &'static str> {
        if let Some(fault) = self.fail {
            return Err(fault);
        }
        value
            .as_str()
            .map(str::to_owned)
            .ok_or("InvalidOperationException")
    }
}

impl Vendor for ScriptedVendor {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.calls.borrow_mut().push(format!("add:{device}"));
        Ok(self.row["addDevice"].as_bool().unwrap())
    }

    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.calls.borrow_mut().push(format!("check:{device}"));
        Ok(self.row["checkStatus"].as_bool().unwrap())
    }

    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.calls.borrow_mut().push(format!("remove:{device}"));
        Ok(true)
    }

    fn get_property(&mut self, _: &str, property: &str) -> Result<String, &'static str> {
        self.text(&self.row["properties"][property])
    }

    fn get_preset_list(&mut self, _: &str, group: &str) -> Result<String, &'static str> {
        assert_eq!(group, PRESET_GROUP);
        self.text(&self.row["presetList"])
    }

    fn get_selected_preset(&mut self, _: &str, group: &str) -> Result<String, &'static str> {
        assert_eq!(group, PRESET_GROUP);
        self.text(&self.row["selectedPreset"])
    }

    fn set_property(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<bool, &'static str> {
        panic!("a read never sets a property")
    }

    fn select_preset(&mut self, _: &str, _: &str, _: &str) -> Result<bool, &'static str> {
        panic!("a read never selects a preset")
    }
}

fn lines(output: &[u8]) -> Vec<Value> {
    String::from_utf8(output.to_vec())
        .unwrap()
        .lines()
        .map(|line| normalized(serde_json::from_str(line).unwrap()))
        .collect()
}

/// Managed read lines, as the client writes them.
fn request_lines(endpoints: impl IntoIterator<Item = u8>) -> Vec<u8> {
    endpoints
        .into_iter()
        .flat_map(|endpoint| {
            let endpoint = Endpoint::try_from(endpoint).unwrap();
            let mut line = serde_json::to_vec(&HelperRequest::read(endpoint)).unwrap();
            line.push(b'\n');
            line
        })
        .collect()
}

fn unobserved(_: &str, _: Endpoint) -> Option<bool> {
    None
}

fn unloadable() -> Result<ScriptedVendor, &'static str> {
    panic!("no client is loaded for this request")
}

#[test]
fn the_managed_helper_s_recorded_reads_replay_alike() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    for case in cases {
        let name = case["case"].as_str().unwrap();
        let requests = case["requests"].as_array().unwrap();
        let admission = sequenced(
            requests
                .iter()
                .map(|request| admission(&request["admission"])),
        );
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut loads = 0;
        let effects = Rc::clone(&calls);
        let mut command = Command::new(
            &admission,
            || {
                loads += 1;
                Ok(ScriptedVendor::new(case.clone(), &calls))
            },
            |product: &str, endpoint: Endpoint| {
                let role = match endpoint {
                    Endpoint::Speakers => "speakers",
                    Endpoint::Headphones => "headphones",
                };
                effects
                    .borrow_mut()
                    .push(format!("effects:{product}:{role}"));
                // Managed reports a throwing reader as null.
                case["systemEffects"][role].as_bool()
            },
        );
        let input = request_lines(
            requests
                .iter()
                .map(|request| request["endpoint"].as_u64().unwrap() as u8),
        );
        let mut output = Vec::new();
        command.run(&mut input.as_slice(), &mut output).unwrap();
        drop(command);
        let expected: Vec<Value> = case["responses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| normalized(serde_json::from_str(line.as_str().unwrap()).unwrap()))
            .collect();
        assert_eq!(lines(&output), expected, "{name}");
        let expected: Vec<_> = case["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| call.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(*calls.borrow(), expected, "{name}");
        // The client is loaded only when a read reaches it.
        assert_eq!(loads, usize::from(!expected.is_empty()), "{name}");
    }
    assert_eq!(cases.len(), 29);
}

fn admitted(stack: &str) -> Admission {
    Admission {
        availability: Availability::AvailableReadOnly,
        error: None,
        profile: Some(&PROFILES[1]),
        mutation_allowed: false,
        requires_endpoint_probe: true,
        driver_stack_identity: stack.into(),
    }
}

fn row() -> Value {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    vectors["cases"][0].clone()
}

#[test]
fn a_malformed_or_foreign_request_line_is_refused_and_ends_the_helper() {
    for line in [
        &b"{\"operation\":\"read\",\"version\":1,\"endpoint\":0}\n"[..],
        b"{\"operation\":\"read\",\"version\":2,\"endpoint\":2}\n",
        // Stage 1's private read line.
        b"{\"version\":2,\"endpoint\":0}\n",
        b"{\"operation\":\"read\",\"version\":2,\"endpoint\":0,\"extra\":0}\n",
        // The Tray's operation is not a helper operation.
        b"{\"operation\":\"setSpatial\",\"version\":2,\"endpoint\":0,\"enabled\":true}\n",
        // A nullable member is still required.
        b"{\"operation\":\"setEnhancement\",\"kind\":1,\"enabled\":true,\"version\":2,\"endpoint\":0}\n",
        b"{\"operation\":\"setProperty\",\"propertyId\":\"spatial_enabled\",\"value\":1,\"version\":2,\"endpoint\":0}\n",
        b"{\"operation\":\"applyApplicationProfile\",\"executableName\":\"r5apex.exe\",\"mode\":2,\"version\":2,\"endpoint\":0}\n",
        b"not json\n",
        b"\n",
    ] {
        let admission = sequenced([admitted("stack"), admitted("stack")]);
        let mut command = Command::new(&admission, unloadable, unobserved);
        let mut input = line.to_vec();
        input.extend(request_lines([0]));
        let mut output = Vec::new();
        command.run(&mut input.as_slice(), &mut output).unwrap();
        let responses = lines(&output);
        assert_eq!(responses.len(), 1, "{line:?}");
        assert_eq!(responses[0]["status"], json!(2));
        assert_eq!(responses[0]["availability"], json!(2));
        assert_eq!(
            responses[0]["error"],
            "THX helper failed: InvalidDataException."
        );
    }
}

#[test]
fn request_lines_are_bounded_and_end_cleanly() {
    let admission = sequenced([admitted("stack"), admitted("stack")]);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut command = Command::new(
        &admission,
        || Ok(ScriptedVendor::new(row(), &calls)),
        unobserved,
    );
    // CRLF ends a line, and EOF without a newline still serves the last.
    let input = b"{\"operation\":\"read\",\"version\":2,\"endpoint\":0}\r\n{\"operation\":\"read\",\"version\":2,\"endpoint\":1}".to_vec();
    let mut output = Vec::new();
    command.run(&mut input.as_slice(), &mut output).unwrap();
    assert_eq!(lines(&output).len(), 2);
    assert!(calls.borrow().last().unwrap().starts_with("remove:"));

    let admission = sequenced([]);
    let mut command = Command::new(&admission, unloadable, unobserved);
    let mut input = vec![b' '; MAXIMUM_LINE + 1];
    input.push(b'\n');
    let mut output = Vec::new();
    let error = command.run(&mut input.as_slice(), &mut output).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(output.is_empty());

    // A line of exactly 64 KiB is read, then refused as malformed.
    let mut command = Command::new(&admission, unloadable, unobserved);
    let mut input = vec![b' '; MAXIMUM_LINE];
    input.push(b'\n');
    let mut output = Vec::new();
    command.run(&mut input.as_slice(), &mut output).unwrap();
    assert_eq!(lines(&output).len(), 1);

    // Parent loss is EOF: nothing is written and nothing was registered.
    let mut command = Command::new(&admission, unloadable, unobserved);
    let mut output = Vec::new();
    command.run(&mut &b""[..], &mut output).unwrap();
    assert!(output.is_empty());
}

#[test]
fn a_client_that_cannot_be_loaded_fails_without_registration() {
    let admission = sequenced([admitted("stack")]);
    let mut command = Command::new(
        &admission,
        || -> Result<ScriptedVendor, _> { Err("Win32Exception") },
        unobserved,
    );
    let mut output = Vec::new();
    command
        .run(&mut request_lines([0]).as_slice(), &mut output)
        .unwrap();
    let response = &lines(&output)[0];
    assert_eq!(response["status"], json!(2));
    assert_eq!(response["availability"], json!(2));
    assert_eq!(response["error"], "THX helper failed: Win32Exception.");
}

#[test]
fn a_vendor_fault_mid_read_fails_and_unregisters() {
    let admission = sequenced([admitted("stack")]);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut command = Command::new(
        &admission,
        || {
            let mut vendor = ScriptedVendor::new(row(), &calls);
            vendor.fail = Some("SEHException");
            Ok(vendor)
        },
        unobserved,
    );
    let mut output = Vec::new();
    command
        .run(&mut request_lines([0, 0]).as_slice(), &mut output)
        .unwrap();
    let responses = lines(&output);
    assert_eq!(responses.len(), 1);
    assert_eq!(
        responses[0]["error"],
        "THX state could not be read: SEHException."
    );
    assert_eq!(
        *calls.borrow(),
        [
            r#"add:{"productId":"rznb11","endpointId":"speakers"}"#,
            r#"check:{"productId":"rznb11","endpointId":"speakers"}"#,
            r#"remove:{"productId":"rznb11","endpointId":"speakers"}"#,
        ]
    );
}

#[test]
fn a_new_helper_after_an_update_registers_and_probes_afresh() {
    // An update ends the helper that registered the old stack; the next
    // helper carries no registration and reads the new stack from scratch.
    for stack in ["stack-a", "stack-b"] {
        let admission = sequenced([admitted(stack)]);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut command = Command::new(
            &admission,
            || Ok(ScriptedVendor::new(row(), &calls)),
            unobserved,
        );
        let mut output = Vec::new();
        command
            .run(&mut request_lines([0]).as_slice(), &mut output)
            .unwrap();
        assert_eq!(lines(&output)[0]["status"], json!(0));
        let adds = calls
            .borrow()
            .iter()
            .filter(|call| call.starts_with("add:"))
            .count();
        assert_eq!(adds, 2, "{stack}");
    }
}

/// Managed `SequencedAdmission` of the write vectors: one admission per
/// check, the last repeating, each check recorded.
struct RecordedAdmission {
    admissions: Mutex<VecDeque<Admission>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl AdmissionSource for RecordedAdmission {
    fn check(&self) -> Admission {
        self.calls.lock().unwrap().push("admission".into());
        let mut admissions = self.admissions.lock().unwrap();
        if admissions.len() > 1 {
            admissions.pop_front().unwrap()
        } else {
            admissions.front().unwrap().clone()
        }
    }
}

fn writable(value: &Value) -> Admission {
    Admission {
        mutation_allowed: value["mutationAllowed"].as_bool().unwrap(),
        ..admission(value)
    }
}

/// Managed `StatefulVendor`: setters change the properties and selection
/// later reads return, unless the row scripts them to refuse, ignore or
/// throw. A scripted property fails once anything was submitted.
struct StatefulVendor {
    properties: BTreeMap<String, String>,
    selected: String,
    submitted: bool,
    row: Value,
    calls: Arc<Mutex<Vec<String>>>,
}

impl StatefulVendor {
    fn new(row: &Value, calls: &Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            properties: row["properties"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(id, value)| (id.clone(), value.as_str().unwrap().to_owned()))
                .collect(),
            selected: row["selectedPreset"].as_str().unwrap().to_owned(),
            submitted: false,
            row: row.clone(),
            calls: calls.clone(),
        }
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    /// The scripted behaviour of a setter: `Some` ends the call.
    fn scripted(&mut self, behaviour: &Value) -> Option<Result<bool, &'static str>> {
        self.submitted = true;
        match behaviour.as_str() {
            Some("refuse") => Some(Ok(false)),
            Some("ignore") => Some(Ok(true)),
            Some("throws") => Some(Err("InvalidOperationException")),
            _ => None,
        }
    }
}

impl Vendor for StatefulVendor {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("add:{device}"));
        Ok(true)
    }

    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("check:{device}"));
        Ok(self.row["checkStatus"].as_bool().unwrap())
    }

    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("remove:{device}"));
        Ok(true)
    }

    fn get_property(&mut self, _: &str, property: &str) -> Result<String, &'static str> {
        self.record(format!("get:{property}"));
        if self.submitted && self.row["failAfterSubmission"].as_str() == Some(property) {
            return Err("InvalidOperationException");
        }
        self.properties
            .get(property)
            .cloned()
            .ok_or("InvalidOperationException")
    }

    fn set_property(
        &mut self,
        _: &str,
        property: &str,
        value: &str,
        property_type: Option<&str>,
    ) -> Result<bool, &'static str> {
        self.record(format!(
            "set:{property}={value}:{}",
            property_type.unwrap_or("null")
        ));
        let behaviour = self.row["set"][property].clone();
        if let Some(result) = self.scripted(&behaviour) {
            return result;
        }
        self.properties.insert(property.into(), value.into());
        Ok(true)
    }

    fn get_preset_list(&mut self, _: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!("list:{group}"));
        Ok(self.row["presetList"].as_str().unwrap().to_owned())
    }

    fn get_selected_preset(&mut self, _: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!("selected:{group}"));
        Ok(self.selected.clone())
    }

    fn select_preset(&mut self, _: &str, group: &str, preset: &str) -> Result<bool, &'static str> {
        self.record(format!("select:{group}={preset}"));
        let behaviour = self.row["select"].clone();
        if let Some(result) = self.scripted(&behaviour) {
            return result;
        }
        self.selected = preset.into();
        Ok(true)
    }
}

#[test]
fn the_managed_helper_s_recorded_writes_replay_alike() {
    let vectors: Value = serde_json::from_str(WRITE_VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    for case in cases {
        let name = case["case"].as_str().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let admission = RecordedAdmission {
            admissions: Mutex::new(
                case["admissions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(writable)
                    .collect(),
            ),
            calls: calls.clone(),
        };
        let vendor_calls = calls.clone();
        let effects = calls.clone();
        let mut command = Command::new(
            &admission,
            || Ok(StatefulVendor::new(case, &vendor_calls)),
            |product: &str, endpoint: Endpoint| {
                let role = match endpoint {
                    Endpoint::Speakers => "speakers",
                    Endpoint::Headphones => "headphones",
                };
                effects
                    .lock()
                    .unwrap()
                    .push(format!("effects:{product}:{role}"));
                Some(false)
            },
        );
        let input: Vec<u8> = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|line| format!("{}\n", line.as_str().unwrap()).into_bytes())
            .collect();
        let mut output = Vec::new();
        command.run(&mut input.as_slice(), &mut output).unwrap();
        drop(command);
        let expected: Vec<Value> = case["responses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| normalized(serde_json::from_str(line.as_str().unwrap()).unwrap()))
            .collect();
        assert_eq!(lines(&output), expected, "{name}");
        let expected: Vec<_> = case["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| call.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(*calls.lock().unwrap(), expected, "{name}");
        // The native lines are managed's lines, member for member.
        for line in case["lines"].as_array().unwrap() {
            let line = line.as_str().unwrap();
            if let Some(request) = HelperRequest::parse(line.as_bytes()) {
                assert_eq!(serde_json::to_string(&request).unwrap(), line, "{name}");
            }
        }
    }
    assert_eq!(cases.len(), 51);
}

/// A vendor whose preset list fails from its second call on, after the
/// pre-write read and before the setter sequence's first setter.
struct ListFailsAfterOne(StatefulVendor, usize);

impl Vendor for ListFailsAfterOne {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.0.add_device(device)
    }
    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.0.check_status(device)
    }
    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.0.remove_device(device)
    }
    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str> {
        self.0.get_property(device, property)
    }
    fn set_property(
        &mut self,
        device: &str,
        property: &str,
        value: &str,
        property_type: Option<&str>,
    ) -> Result<bool, &'static str> {
        self.0.set_property(device, property, value, property_type)
    }
    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.1 += 1;
        if self.1 > 1 {
            return Err("SEHException");
        }
        self.0.get_preset_list(device, group)
    }
    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.0.get_selected_preset(device, group)
    }
    fn select_preset(
        &mut self,
        device: &str,
        group: &str,
        preset: &str,
    ) -> Result<bool, &'static str> {
        self.0.select_preset(device, group, preset)
    }
}

#[test]
fn a_fault_in_the_setter_sequence_before_any_setter_is_indeterminate() {
    // Managed marks a possible submission before the setter sequence's own
    // reads, so a fault there is never reported as a clean failure.
    let vectors: Value = serde_json::from_str(WRITE_VECTORS).unwrap();
    let row = &vectors["cases"][0];
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut unprobed = writable(&row["admissions"][0]);
    unprobed.requires_endpoint_probe = false;
    let admission = RecordedAdmission {
        admissions: Mutex::new([unprobed].into()),
        calls: calls.clone(),
    };
    let vendor_calls = calls.clone();
    let mut command = Command::new(
        &admission,
        || {
            Ok(ListFailsAfterOne(
                StatefulVendor::new(row, &vendor_calls),
                0,
            ))
        },
        |_: &str, _: Endpoint| panic!("no advisory call after a possible write"),
    );
    let response = command.execute(&HelperRequest::SelectPreset {
        preset_id: "game".into(),
        gains_db: vec![0.0; 10],
        version: super::super::V2,
        endpoint: Endpoint::Speakers,
    });
    assert_eq!(response.status, Status::Indeterminate);
    assert_eq!(response.availability, Availability::Available);
    assert_eq!(
        response.error.as_deref(),
        Some("THX mutation readback failed: SEHException.")
    );
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|call| !call.starts_with("set:") && !call.starts_with("select:"))
    );
}

#[test]
fn every_valid_request_round_trips_in_managed_member_order() {
    for (request, line) in [
        (
            HelperRequest::read(Endpoint::Headphones),
            r#"{"operation":"read","version":2,"endpoint":1}"#,
        ),
        (
            HelperRequest::from(&Mutation::SetEqualizer {
                endpoint: Endpoint::Speakers,
                enabled: false,
            }),
            r#"{"operation":"setProperty","propertyId":"eq_enabled","value":false,"version":2,"endpoint":0}"#,
        ),
        (
            HelperRequest::from(&Mutation::SetEnhancement {
                endpoint: Endpoint::Speakers,
                kind: EnhancementKind::SoundNormalization,
                enabled: true,
                level_percent: None,
            }),
            r#"{"operation":"setEnhancement","kind":0,"enabled":true,"levelPercent":null,"version":2,"endpoint":0}"#,
        ),
        (
            HelperRequest::from(&Mutation::ApplyApplicationProfile {
                endpoint: Endpoint::Headphones,
                executable_name: "r5apex.exe".into(),
                mode: ApplicationMode::Competitive,
            }),
            r#"{"operation":"applyApplicationProfile","executableName":"r5apex.exe","mode":1,"version":2,"endpoint":1}"#,
        ),
    ] {
        assert_eq!(serde_json::to_string(&request).unwrap(), line);
        assert_eq!(HelperRequest::parse(line.as_bytes()), Some(request));
    }
}

/// A parent pipe that is gone by the time the helper answers.
struct LostParent;

impl Write for LostParent {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_parent_lost_during_a_write_ends_the_helper_without_a_retry() {
    let vectors: Value = serde_json::from_str(WRITE_VECTORS).unwrap();
    let row = &vectors["cases"][0];
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut unprobed = writable(&row["admissions"][0]);
    unprobed.requires_endpoint_probe = false;
    let admission = RecordedAdmission {
        admissions: Mutex::new([unprobed].into()),
        calls: calls.clone(),
    };
    let vendor_calls = calls.clone();
    let mut command = Command::new(
        &admission,
        || Ok(StatefulVendor::new(row, &vendor_calls)),
        unobserved,
    );
    // The same write twice: the helper stops at the first lost answer.
    let line = serde_json::to_vec(&HelperRequest::from(&Mutation::SetSpatial {
        endpoint: Endpoint::Speakers,
        enabled: false,
    }))
    .unwrap();
    let input = [&line[..], b"\n", &line[..], b"\n"].concat();
    let error = command
        .run(&mut input.as_slice(), &mut LostParent)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls.iter().filter(|call| call.starts_with("set:")).count(),
        1
    );
    assert_eq!(
        calls.last().unwrap(),
        r#"remove:{"productId":"rznb11","endpointId":"speakers"}"#
    );
}
