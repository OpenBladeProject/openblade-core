//! The helper command over a scripted vendor client and admission: the
//! managed-recorded reads and writes, then the native line protocol's own
//! bounds. No vendor client is loaded and no setter reaches a device.
use super::super::super::test_json::normalized;
use super::super::super::{
    admission::{Backend, PROFILES, Profile},
    wire::Mutation,
};
use super::*;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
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
/// text; an absent property throws as managed's scripted client does. Each
/// call is recorded with its device, and a call on a device that is not
/// registered is a test failure, so a read sent to the wrong output cannot
/// pass.
struct ScriptedVendor {
    row: Value,
    calls: Rc<RefCell<Vec<String>>>,
    registered: Registered,
    fail: Option<&'static str>,
}

impl ScriptedVendor {
    fn new(row: Value, calls: &Rc<RefCell<Vec<String>>>) -> Self {
        Self {
            row,
            calls: calls.clone(),
            registered: Registered::default(),
            fail: None,
        }
    }

    fn record(&self, call: String) {
        self.calls.borrow_mut().push(call);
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

/// The devices a scripted vendor has registered.
#[derive(Default)]
struct Registered(BTreeSet<String>);

impl Registered {
    fn add(&mut self, device: &str) {
        self.0.insert(device.into());
    }

    fn remove(&mut self, device: &str) {
        self.check(device);
        self.0.remove(device);
    }

    /// Fails the test for a device the command has not registered.
    fn check<'a>(&self, device: &'a str) -> &'a str {
        assert!(self.0.contains(device), "unregistered device {device}");
        device
    }
}

impl Vendor for ScriptedVendor {
    fn add_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("add:{device}"));
        let added = self.row["addDevice"].as_bool().unwrap();
        if added {
            self.registered.add(device);
        }
        Ok(added)
    }

    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("check:{}", self.registered.check(device)));
        Ok(self.row["checkStatus"].as_bool().unwrap())
    }

    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("remove:{device}"));
        self.registered.remove(device);
        Ok(true)
    }

    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str> {
        self.record(format!("get:{}:{property}", self.registered.check(device)));
        self.text(&self.row["properties"][property])
    }

    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!("list:{}:{group}", self.registered.check(device)));
        self.text(&self.row["presetList"])
    }

    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!(
            "selected:{}:{group}",
            self.registered.check(device)
        ));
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

/// A legacy connection that cannot exist.
enum Disconnected {}

impl legacy::Native for Disconnected {
    fn read(&mut self) -> Result<legacy::NativeState, &'static str> {
        match *self {}
    }

    fn set_spatial(&mut self, _: bool) -> Result<(), &'static str> {
        match *self {}
    }
}

/// The legacy backend of a V4 helper: never reached.
struct NoLegacy;

impl legacy::Backend for NoLegacy {
    type Native = Disconnected;

    fn connect(&mut self) -> Result<Disconnected, &'static str> {
        panic!("a V4 profile never reaches the legacy backend")
    }

    fn default_output(
        &mut self,
        _: &'static Profile,
        _: Endpoint,
    ) -> Result<Option<String>, &'static str> {
        panic!("a V4 profile never reaches the legacy backend")
    }
}

/// A legacy backend whose every connection fails, counting them.
struct Unconnectable(Rc<RefCell<usize>>);

impl legacy::Backend for Unconnectable {
    type Native = Disconnected;

    fn connect(&mut self) -> Result<Disconnected, &'static str> {
        *self.0.borrow_mut() += 1;
        Err("COMException")
    }

    fn default_output(
        &mut self,
        _: &'static Profile,
        _: Endpoint,
    ) -> Result<Option<String>, &'static str> {
        panic!("nothing is verified without a connection")
    }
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
            NoLegacy,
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
fn a_legacy_profile_goes_to_the_legacy_backend_and_never_to_the_v4_client() {
    let legacy: Vec<_> = PROFILES
        .iter()
        .filter(|profile| profile.backend == Backend::Legacy265)
        .collect();
    assert_eq!(legacy.len(), 3);
    for profile in legacy {
        for request in [
            HelperRequest::read(Endpoint::Speakers),
            HelperRequest::from(&Mutation::SetSpatial {
                endpoint: Endpoint::Speakers,
                enabled: true,
            }),
        ] {
            let admission = sequenced([Admission {
                availability: Availability::Available,
                profile: Some(profile),
                mutation_allowed: true,
                requires_endpoint_probe: false,
                ..admitted("stack")
            }]);
            let connects = Rc::new(RefCell::new(0));
            let mut command = Command::new(
                &admission,
                unloadable,
                unobserved,
                Unconnectable(Rc::clone(&connects)),
            );
            let response = command.execute(&request);
            assert_eq!(*connects.borrow(), 1, "{}", profile.model_number);
            assert_eq!(response.status, Status::Failed);
            assert_eq!(response.availability, Availability::Available);
            assert_eq!(
                response.error.as_deref(),
                Some("Legacy THX settings could not be confirmed: COMException.")
            );
        }
    }
    // Every V4 profile is one of managed's exact tuples.
    for profile in PROFILES
        .iter()
        .filter(|profile| profile.backend == Backend::V4)
    {
        assert!(V4_PRODUCTS.contains(&(profile.product_id, profile.model_number)));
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
        NoLegacy,
    );
    // CRLF ends a line, and EOF without a newline still serves the last.
    let input = b"{\"operation\":\"read\",\"version\":2,\"endpoint\":0}\r\n{\"operation\":\"read\",\"version\":2,\"endpoint\":1}".to_vec();
    let mut output = Vec::new();
    command.run(&mut input.as_slice(), &mut output).unwrap();
    assert_eq!(lines(&output).len(), 2);
    assert!(calls.borrow().last().unwrap().starts_with("remove:"));

    let admission = sequenced([]);
    let mut command = Command::new(&admission, unloadable, unobserved, NoLegacy);
    let mut input = vec![b' '; MAXIMUM_LINE + 1];
    input.push(b'\n');
    let mut output = Vec::new();
    let error = command.run(&mut input.as_slice(), &mut output).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(output.is_empty());

    // A line of exactly 64 KiB is read, then refused as malformed.
    let mut command = Command::new(&admission, unloadable, unobserved, NoLegacy);
    let mut input = vec![b' '; MAXIMUM_LINE];
    input.push(b'\n');
    let mut output = Vec::new();
    command.run(&mut input.as_slice(), &mut output).unwrap();
    assert_eq!(lines(&output).len(), 1);

    // Parent loss is EOF: nothing is written and nothing was registered.
    let mut command = Command::new(&admission, unloadable, unobserved, NoLegacy);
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
        NoLegacy,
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
        NoLegacy,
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
            r#"get:{"productId":"rznb11","endpointId":"speakers"}:spatial_enabled"#,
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
            NoLegacy,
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
/// later reads of the same device return, unless the row scripts them to
/// refuse, ignore or throw. Each device starts from the row's state and keeps
/// its own across a removal. A scripted property fails once anything was
/// submitted. Calls are recorded with their device, and a call on a device
/// that is not registered is a test failure.
struct StatefulVendor {
    devices: BTreeMap<String, DeviceState>,
    registered: Registered,
    submitted: bool,
    row: Value,
    calls: Arc<Mutex<Vec<String>>>,
}

/// One device's properties and selected preset.
struct DeviceState {
    properties: BTreeMap<String, String>,
    selected: String,
}

impl StatefulVendor {
    fn new(row: &Value, calls: &Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            devices: BTreeMap::new(),
            registered: Registered::default(),
            submitted: false,
            row: row.clone(),
            calls: calls.clone(),
        }
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    /// The registered device's state, first scripted by the row.
    fn state(&mut self, device: &str) -> &mut DeviceState {
        self.registered.check(device);
        let row = &self.row;
        self.devices
            .entry(device.into())
            .or_insert_with(|| DeviceState {
                properties: row["properties"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(id, value)| (id.clone(), value.as_str().unwrap().to_owned()))
                    .collect(),
                selected: row["selectedPreset"].as_str().unwrap().to_owned(),
            })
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
        self.registered.add(device);
        Ok(true)
    }

    fn check_status(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("check:{}", self.registered.check(device)));
        Ok(self.row["checkStatus"].as_bool().unwrap())
    }

    fn remove_device(&mut self, device: &str) -> Result<bool, &'static str> {
        self.record(format!("remove:{device}"));
        self.registered.remove(device);
        Ok(true)
    }

    fn get_property(&mut self, device: &str, property: &str) -> Result<String, &'static str> {
        self.record(format!("get:{}:{property}", self.registered.check(device)));
        if self.submitted && self.row["failAfterSubmission"].as_str() == Some(property) {
            return Err("InvalidOperationException");
        }
        self.state(device)
            .properties
            .get(property)
            .cloned()
            .ok_or("InvalidOperationException")
    }

    fn set_property(
        &mut self,
        device: &str,
        property: &str,
        value: &str,
        property_type: Option<&str>,
    ) -> Result<bool, &'static str> {
        self.record(format!(
            "set:{}:{property}={value}:{}",
            self.registered.check(device),
            property_type.unwrap_or("null")
        ));
        let behaviour = self.row["set"][property].clone();
        if let Some(result) = self.scripted(&behaviour) {
            return result;
        }
        self.state(device)
            .properties
            .insert(property.into(), value.into());
        Ok(true)
    }

    fn get_preset_list(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!("list:{}:{group}", self.registered.check(device)));
        Ok(self.row["presetList"].as_str().unwrap().to_owned())
    }

    fn get_selected_preset(&mut self, device: &str, group: &str) -> Result<String, &'static str> {
        self.record(format!(
            "selected:{}:{group}",
            self.registered.check(device)
        ));
        Ok(self.state(device).selected.clone())
    }

    fn select_preset(
        &mut self,
        device: &str,
        group: &str,
        preset: &str,
    ) -> Result<bool, &'static str> {
        self.record(format!(
            "select:{}:{group}={preset}",
            self.registered.check(device)
        ));
        let behaviour = self.row["select"].clone();
        if let Some(result) = self.scripted(&behaviour) {
            return result;
        }
        self.state(device).selected = preset.into();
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
            NoLegacy,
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
            if let Ok(request) = HelperRequest::parse(line.as_bytes()) {
                assert_eq!(serde_json::to_string(&request).unwrap(), line, "{name}");
            }
        }
    }
    assert_eq!(cases.len(), 79);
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
        NoLegacy,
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
        assert_eq!(HelperRequest::parse(line.as_bytes()), Ok(request));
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
        NoLegacy,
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
