//! The helper command over a scripted vendor client and admission: the
//! managed-recorded reads, then the native line protocol's own bounds. No
//! vendor client is loaded.
use super::super::super::admission::PROFILES;
use super::super::super::test_json::normalized;
use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::VecDeque, rc::Rc, sync::Mutex};

const VECTORS: &str = include_str!("../../../../../tests/data/thx-helper-read-vectors.json");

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
}

fn lines(output: &[u8]) -> Vec<Value> {
    String::from_utf8(output.to_vec())
        .unwrap()
        .lines()
        .map(|line| normalized(serde_json::from_str(line).unwrap()))
        .collect()
}

fn request_lines(endpoints: impl IntoIterator<Item = u8>) -> Vec<u8> {
    endpoints
        .into_iter()
        .flat_map(|endpoint| format!("{{\"version\":2,\"endpoint\":{endpoint}}}\n").into_bytes())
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
        &b"{\"version\":1,\"endpoint\":0}\n"[..],
        b"{\"version\":2,\"endpoint\":2}\n",
        b"{\"version\":2,\"endpoint\":0,\"operation\":\"read\"}\n",
        b"{\"operation\":\"setSpatial\",\"version\":2,\"endpoint\":0,\"enabled\":true}\n",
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
    let input = b"{\"version\":2,\"endpoint\":0}\r\n{\"version\":2,\"endpoint\":1}".to_vec();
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
