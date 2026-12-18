//! Replays `ThxAudioAutomationNativeVectorTests`
//! (`tests/data/thx-audio-automation-vectors.json`): the managed status
//! projection, coordinator, controller, the dispatcher and coordinator wired as
//! `Program.cs` wires them, the output classification and the preference
//! read. No test reaches Windows; the helper is the scripted worker.
use super::{
    super::{
        Cancel,
        dispatcher::Dispatcher,
        operations::Operations,
        test_json::normalized,
        tests::{ScriptedAdmission, ScriptedWorker, admission_from, helper_line, result_from},
        wire::{Availability, Operation, Request, Response, Status},
    },
    *,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

const VECTORS: &str = include_str!("../../../../tests/data/thx-audio-automation-vectors.json");
const FRAMES: &[u8] = include_bytes!("../../../../tests/fixtures/get-status-v92.frames");
const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

pub(super) fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn endpoint(value: &Value) -> Option<Endpoint> {
    let number = u8::try_from(value.as_u64()?).ok()?;
    Endpoint::try_from(number).ok()
}

fn status(value: &Value) -> Status {
    Status::try_from(u8::try_from(value.as_u64().unwrap()).unwrap())
        .ok()
        .unwrap()
}

/// A named setting as the Service status writes it.
pub(super) fn named(vectors: &Value, name: &Value) -> Arc<ThxAudioProfile> {
    status::settings(Some(&vectors["settings"][name.as_str().unwrap()]))
        .expect("recorded settings are well formed")
        .expect("recorded settings are present")
}

/// A recorded managed target.
fn assert_target(vectors: &Value, actual: &Target, expected: &Value, context: &str) {
    let executable = expected["executable"].as_str().unwrap().to_owned();
    let target = Target::new(
        named(vectors, &expected["settings"]),
        endpoint(&expected["endpoint"]).unwrap(),
        executable,
    );
    assert!(same_key(Some(&target), Some(actual)), "{context}");
    let rule = actual
        .rule
        .as_ref()
        .map(|rule| json!({"executableName": rule.executable_name, "output": rule.output.0}));
    assert_eq!(rule.unwrap_or(Value::Null), expected["rule"], "{context}");
}

/// A coordinator step the coordinator and operations sections share.
async fn step(vectors: &Value, coordinator: &Coordinator, step: &Value) {
    let (kind, value) = step.as_object().unwrap().iter().next().unwrap();
    match kind.as_str() {
        "integration" => coordinator.set_integration_enabled(value.as_bool().unwrap()),
        "foreground" => coordinator
            .observe_foreground(value["executable"].as_str(), endpoint(&value["endpoint"])),
        "settings" => coordinator.observe((!value.is_null()).then(|| named(vectors, value))),
        "unavailable" => coordinator.mark_unavailable(),
        "manual" => coordinator.pause_for_manual_operation(),
        "reset" => coordinator.reset_after_explicit_read().await,
        _ => panic!("unknown step {kind}"),
    }
}

/// The v92 fixture status with the recorded members.
pub(super) fn snapshot(wire: &Value) -> crate::service_status::Snapshot {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let mut status = frame["status"].take();
    for (name, value) in wire.as_object().unwrap() {
        if name == "profiles" {
            for (profile, settings) in value.as_object().unwrap() {
                status["profiles"][profile]["thxAudio"] = settings.clone();
            }
        } else {
            status[name] = value.clone();
        }
    }
    serde_json::from_value(status).unwrap()
}

#[tokio::test]
async fn the_managed_status_observations_replay_alike() {
    let vectors = vectors();
    let rows = vectors["statuses"].as_array().unwrap();
    for row in rows {
        let name = row["case"].as_str().unwrap();
        let coordinator = Coordinator::default();
        coordinator.set_integration_enabled(true);
        coordinator.observe_foreground(Some("game.exe"), Some(Endpoint::Speakers));
        let mut projection = Projection::default();
        coordinator.observe(projection.settings(snapshot(&row["wire"]).thx_audio_automation()));
        let applied = RefCell::new(Vec::new());
        coordinator
            .settle(async |target, _| {
                applied.borrow_mut().push(target);
                Status::Succeeded
            })
            .await;
        let applied = applied.into_inner();
        match &row["applied"] {
            Value::Null => assert!(applied.is_empty(), "{name}"),
            expected => {
                assert_eq!(applied.len(), 1, "{name}");
                assert_target(&vectors, &applied[0], expected, name);
            }
        }
    }
    assert_eq!(rows.len(), 38);
}

#[tokio::test]
async fn the_managed_coordinator_s_sequences_replay_alike() {
    let vectors = vectors();
    let mut steps = 0;
    for case in vectors["coordinator"].as_array().unwrap() {
        let name = case["case"].as_str().unwrap();
        let results: RefCell<VecDeque<Status>> = RefCell::new(
            case["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(status)
                .collect(),
        );
        let coordinator = Coordinator::default();
        for row in case["steps"].as_array().unwrap() {
            let context = format!("{name}: {}", row["step"]);
            step(&vectors, &coordinator, &row["step"]).await;
            let applied = RefCell::new(Vec::new());
            coordinator
                .settle(async |target, _| {
                    applied.borrow_mut().push(target);
                    results
                        .borrow_mut()
                        .pop_front()
                        .unwrap_or(Status::Succeeded)
                })
                .await;
            let applied = applied.into_inner();
            let expected = row["applied"].as_array().unwrap();
            assert_eq!(applied.len(), expected.len(), "{context}");
            for (actual, expected) in applied.iter().zip(expected) {
                assert_target(&vectors, actual, expected, &context);
            }
            assert_eq!(coordinator.is_paused(), row["paused"], "{context}");
            steps += 1;
        }
        assert!(results.borrow().is_empty(), "{name}: unused result");
    }
    assert_eq!(steps, 83);
}

/// The controller's session, consumed in order as managed's delegates are.
struct ScriptedEnvironment {
    sessions: RefCell<VecDeque<Value>>,
    integrations: RefCell<VecDeque<Value>>,
    outputs: RefCell<VecDeque<Value>>,
    endpoint: Endpoint,
}

impl Environment for ScriptedEnvironment {
    fn active_session(&self) -> bool {
        self.sessions
            .borrow_mut()
            .pop_front()
            .is_none_or(|active| active.as_bool().unwrap())
    }

    async fn integration_enabled(&self) -> bool {
        self.integrations
            .borrow_mut()
            .pop_front()
            .is_none_or(|enabled| enabled.as_bool().unwrap())
    }

    async fn active_output(&self) -> Result<Option<Endpoint>, ()> {
        match self.outputs.borrow_mut().pop_front() {
            None => Ok(Some(self.endpoint)),
            Some(Value::String(failure)) if failure == "throw" => Err(()),
            Some(value) => Ok(endpoint(&value)),
        }
    }
}

/// Managed's scripted dispatch: each request takes the next response.
struct ScriptedPort {
    responses: VecDeque<Value>,
    operations: Vec<Operation>,
    cancel: tokio::sync::watch::Sender<bool>,
}

impl Port for ScriptedPort {
    async fn dispatch(&mut self, operation: Operation, _: &Cancel) -> Option<Response> {
        self.operations.push(operation);
        let response = self.responses.pop_front().expect("unscripted dispatch");
        match response.as_str() {
            Some("throw") => return None,
            Some("cancel") => {
                self.cancel.send_replace(true);
                return None;
            }
            _ => {}
        }
        let number = |name: &str| u8::try_from(response[name].as_u64().unwrap()).unwrap();
        Some(Response::new(
            ID,
            Status::try_from(number("status")).ok().unwrap(),
            Availability::try_from(number("availability")).ok().unwrap(),
            response["error"].as_str().map(str::to_owned),
            serde_json::from_value(response["state"].clone()).unwrap(),
        ))
    }
}

#[tokio::test]
async fn the_managed_controller_s_applications_replay_alike() {
    let vectors = vectors();
    let rows = vectors["controller"].as_array().unwrap();
    let queue = |value: &Value| RefCell::new(value.as_array().unwrap().iter().cloned().collect());
    for row in rows {
        let name = row["case"].as_str().unwrap();
        let recorded = &row["target"];
        let target = Target::new(
            named(&vectors, &recorded["settings"]),
            endpoint(&recorded["endpoint"]).unwrap(),
            recorded["executable"].as_str().unwrap().to_owned(),
        );
        assert_target(&vectors, &target, recorded, name);
        let environment = ScriptedEnvironment {
            sessions: queue(&row["sessions"]),
            integrations: queue(&row["integrations"]),
            outputs: queue(&row["outputs"]),
            endpoint: target.endpoint,
        };
        let (sender, cancel) = Cancel::new();
        let mut port = ScriptedPort {
            responses: row["responses"]
                .as_array()
                .unwrap()
                .iter()
                .cloned()
                .collect(),
            operations: Vec::new(),
            cancel: sender,
        };
        let result = apply(&target, &mut port, &environment, &cancel).await;
        assert_eq!(result, status(&row["status"]), "{name}");
        let requests: Vec<_> = row["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|body| {
                Request::parse(body.as_str().unwrap().as_bytes())
                    .unwrap()
                    .operation
            })
            .collect();
        assert_eq!(port.operations, requests, "{name}");
        assert!(port.responses.is_empty(), "{name}: unused response");
    }
    assert_eq!(rows.len(), 39);
}

/// A recorded request body with its discriminator first, as managed writes
/// it (the parsed object's members are sorted).
fn operation_first(body: &Value) -> String {
    let mut members = body.as_object().unwrap().clone();
    let operation = members.remove("operation").unwrap();
    let rest = serde_json::to_string(&members).unwrap();
    format!("{{\"operation\":{operation},{}", &rest[1..])
}

/// A reply as its frame carries it, or `None` when the server would refuse to
/// write it.
fn carried(response: &Response) -> Option<Value> {
    response
        .frame()
        .ok()
        .map(|frame| normalized(serde_json::from_slice(&frame[4..]).unwrap()))
}

/// The operations section's session: active, with the stepped preference and
/// the foreground endpoint as the active output.
#[derive(Default)]
struct SteppedSession {
    integration: Cell<bool>,
    output: Cell<Option<Endpoint>>,
}

impl Environment for SteppedSession {
    fn active_session(&self) -> bool {
        true
    }

    async fn integration_enabled(&self) -> bool {
        self.integration.get()
    }

    async fn active_output(&self) -> Result<Option<Endpoint>, ()> {
        Ok(self.output.get())
    }
}

#[tokio::test]
async fn the_managed_operations_replay_alike() {
    let vectors = vectors();
    let mut steps = 0;
    for case in vectors["operations"].as_array().unwrap() {
        let name = case["case"].as_str().unwrap();
        let admission = Arc::new(ScriptedAdmission::default());
        admission.set(Some(admission_from(&case["admission"])));
        let coordinator = Arc::new(Coordinator::default());
        let mut operations = Operations::new(
            Dispatcher::new(admission, ScriptedWorker::default()),
            coordinator.clone(),
        );
        let session = SteppedSession::default();
        for row in case["steps"].as_array().unwrap() {
            let value = &row["step"];
            let context = format!("{name}: {value}");
            let worker = operations.worker();
            worker.requests.clear();
            if let Some(results) = value["workers"].as_array() {
                worker.results.extend(results.iter().map(result_from));
            }
            if let Some(enabled) = value["integration"].as_bool() {
                session.integration.set(enabled);
            }
            let mut reply = None;
            if let Some(body) = value.get("request") {
                let request = Request::parse(operation_first(body).as_bytes()).unwrap();
                let (_sender, cancel) = Cancel::new();
                reply = carried(&operations.dispatch(&request, &cancel).await.unwrap());
            } else if let Some(body) = value.get("automatic") {
                let request = Request::parse(operation_first(body).as_bytes()).unwrap();
                let (_sender, cancel) = Cancel::new();
                reply = carried(&operations.dispatch_automatic(&request, &cancel).await);
            } else if value.get("workers").is_none() {
                if let Some(foreground) = value.get("foreground") {
                    session.output.set(endpoint(&foreground["endpoint"]));
                }
                step(&vectors, &coordinator, value).await;
            }
            coordinator
                .settle(async |target, cancel| {
                    operations.automate(&target, &session, &cancel).await
                })
                .await;
            let expected = row["response"]
                .as_str()
                .map(|text| normalized(serde_json::from_str(text).unwrap()));
            assert_eq!(reply, expected, "{context}");
            let worker = operations.worker();
            let requests: Vec<_> = worker.requests.iter().map(helper_line).collect();
            let expected: Vec<_> = row["workerRequests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|line| line.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(requests, expected, "{context}");
            assert_eq!(coordinator.is_paused(), row["paused"], "{context}");
            steps += 1;
        }
        assert!(
            operations.worker().results.is_empty(),
            "{name}: unused worker result"
        );
    }
    assert_eq!(steps, 67);
}

/// Output names managed numbers in a digit outside ASCII, which `\d` matches;
/// the native match refuses them (see `output::product_endpoint`).
const NON_ASCII_NUMBERING: [&str; 1] = ["Speakers (\u{662}- Realtek Audio Jack)"];

#[test]
fn the_managed_output_classification_replays_alike() {
    let vectors = vectors();
    let rows = vectors["outputs"].as_array().unwrap();
    for row in rows {
        let name = row["name"].as_str().unwrap();
        let container = row["container"]
            .as_str()
            .map(|text| u128::from_str_radix(&text.replace('-', ""), 16).unwrap());
        let managed = endpoint(&row["endpoint"]);
        let refused = NON_ASCII_NUMBERING.contains(&name);
        assert!(
            !refused || managed.is_some(),
            "{name:?}: managed refuses it too"
        );
        assert_eq!(
            output::classify(Some(name), container),
            managed.filter(|_| !refused),
            "{name:?} {container:?}"
        );
    }
    assert_eq!(rows.len(), 22);
}

/// Managed `WindowsThxActiveOutput.Read` returns no output, and reads none,
/// unless the exact host is a V4 profile: automation never reaches a legacy
/// or unrecognized host.
#[test]
fn only_a_v4_host_observes_its_default_output() {
    use super::super::admission::{Backend, PROFILES};
    for profile in &PROFILES {
        let reads = Cell::new(0);
        let observed = output::admitted_output(Some(profile), || {
            reads.set(reads.get() + 1);
            Some(Endpoint::Speakers)
        });
        let v4 = profile.backend == Backend::V4;
        assert_eq!(
            observed,
            v4.then_some(Endpoint::Speakers),
            "{}",
            profile.model_number
        );
        assert_eq!(reads.get(), usize::from(v4), "{}", profile.model_number);
    }
    assert_eq!(
        output::admitted_output(None, || panic!("no host profile reads no output")),
        None
    );
}

/// Rows where managed falls back to its default preferences because another
/// member of the record does not bind; the native read does not validate other
/// members (see `preference`), so it reads these as enabled. They are examples,
/// not every such case.
const OTHER_MEMBERS_UNVALIDATED: [&str; 5] = [
    "a malformed other member",
    "an undefined enum name",
    "a malformed date",
    "a wrong-typed nested item",
    "a wrong-typed nested list",
];

#[test]
fn the_managed_preference_reads_replay_alike() {
    let vectors = vectors();
    let rows = vectors["preferences"].as_array().unwrap();
    for row in rows {
        let case = row["case"].as_str().unwrap();
        let content = row["content"].as_str().map(|content| {
            let mut bytes = Vec::new();
            if row["bom"].as_bool().unwrap() {
                bytes.extend_from_slice(b"\xEF\xBB\xBF");
            }
            bytes.extend_from_slice(content.replace("PAD", &"x".repeat(1024 * 1024)).as_bytes());
            bytes
        });
        let managed = row["enabled"].as_bool().unwrap();
        let unvalidated = OTHER_MEMBERS_UNVALIDATED.contains(&case);
        assert!(
            !(unvalidated && managed),
            "{case}: managed no longer refuses it"
        );
        assert_eq!(
            preference::parse(content.as_deref()),
            managed || unvalidated,
            "{case}"
        );
    }
    assert_eq!(rows.len(), 31);
}
