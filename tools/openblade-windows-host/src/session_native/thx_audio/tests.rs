//! The endpoint over a scripted admission and helper worker and in-memory
//! pipes: the managed-recorded codec and dispatcher vectors, frame bounds,
//! interruption and the connection loop. No pipe, process or vendor client
//! is created.
use super::test_json::normalized;
use super::{
    admission::{Admission, PROFILES},
    base_audio::Proof,
    dispatcher::Dispatcher,
    helper::{HelperRequest, WorkerResult},
    wire::{Availability, Endpoint, Response, State, Status},
    *,
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::VecDeque,
    rc::Rc,
    sync::{Arc, Mutex},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const VECTORS: &str = include_str!("../../../tests/data/session-audio-vectors.json");
const REPLAY: &str =
    include_str!("../../../../../tests/OpenBlade.Session.Tests/WindowsReplay/v1/session.json");
const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

/// Discovery's admission, replaced by each step, and the base-audio proof
/// with the number of times it was read.
#[derive(Default)]
pub(super) struct ScriptedAdmission(Mutex<Option<Admission>>, Mutex<(Option<Proof>, usize)>);

impl admission::AdmissionSource for ScriptedAdmission {
    fn check(&self) -> Admission {
        self.0
            .lock()
            .unwrap()
            .clone()
            .expect("admission was not scripted")
    }

    fn base_audio(&self) -> Option<Proof> {
        let mut proof = self.1.lock().unwrap();
        proof.1 += 1;
        proof.0.clone()
    }
}

impl ScriptedAdmission {
    pub(super) fn set(&self, admission: Option<Admission>) {
        *self.0.lock().unwrap() = admission;
    }
}

/// The helper client: scripted results, the requests it received, and an
/// optional hold until the dispatch is cancelled.
#[derive(Default)]
pub(super) struct ScriptedWorker {
    pub(super) results: VecDeque<WorkerResult>,
    pub(super) requests: Vec<HelperRequest>,
    hold: bool,
    started: Rc<Cell<bool>>,
    cancelled: Rc<Cell<bool>>,
    done: Rc<Cell<bool>>,
}

impl Worker for ScriptedWorker {
    async fn execute(&mut self, request: HelperRequest, cancel: &Cancel) -> WorkerResult {
        self.requests.push(request);
        self.started.set(true);
        if self.hold {
            cancel.cancelled().await;
            self.cancelled.set(true);
            // The client still retires its child before it returns.
            sleep(Duration::from_millis(50)).await;
        }
        self.done.set(true);
        self.results
            .pop_front()
            .expect("the worker was not scripted")
    }
}

fn enumerated<T: TryFrom<u8>>(value: &Value) -> T {
    let number = u8::try_from(value.as_u64().unwrap()).unwrap();
    T::try_from(number).ok().unwrap()
}

pub(super) fn admission_from(value: &Value) -> Admission {
    let model = value["model"].as_str();
    Admission {
        availability: enumerated(&value["availability"]),
        error: value["error"].as_str().map(str::to_owned),
        profile: PROFILES
            .iter()
            .find(|profile| Some(profile.model_number) == model),
        mutation_allowed: false,
        requires_endpoint_probe: false,
        driver_stack_identity: String::new(),
    }
}

pub(super) fn result_from(value: &Value) -> WorkerResult {
    WorkerResult {
        status: enumerated(&value["status"]),
        availability: enumerated(&value["availability"]),
        error: value["error"].as_str().map(str::to_owned),
        state: serde_json::from_value(value["state"].clone()).unwrap(),
    }
}

/// A recorded response body as a native [`Response`], or `None` where the
/// managed reader refuses it before validation.
fn response_from(value: &Value) -> Option<Response> {
    let number = |name: &str| {
        value[name]
            .as_u64()
            .and_then(|value| u8::try_from(value).ok())
    };
    let state = serde_json::from_value::<Option<State>>(value["state"].clone()).ok()?;
    (value["version"] == 2).then_some(())?;
    let mut response = Response::new(
        value["requestId"].as_str()?,
        Status::try_from(number("status")?).ok()?,
        Availability::try_from(number("availability")?).ok()?,
        value["error"].as_str().map(str::to_owned),
        state,
    );
    response.base_audio = match &value["baseAudio"] {
        Value::Null => None,
        proof => Some(Proof {
            exact_root: proof["exactRoot"].as_bool()?,
            ready: proof["ready"].as_bool()?,
            can_install: proof["canInstall"].as_bool()?,
            detail: proof["detail"].as_str()?.to_owned(),
        }),
    };
    Some(response)
}

/// The helper line managed's dispatcher sends, member for member.
pub(super) fn helper_line(request: &HelperRequest) -> String {
    serde_json::to_string(request).unwrap()
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

#[test]
fn the_managed_codec_s_recorded_requests_parse_alike() {
    let vectors = vectors();
    let rows = vectors["requests"].as_array().unwrap();
    for row in rows {
        let body = row["body"].as_str().unwrap();
        assert_eq!(
            Request::parse(body.as_bytes()).is_ok(),
            row["valid"].as_bool().unwrap(),
            "{}",
            row["case"]
        );
    }
    assert_eq!(rows.len(), 34);
}

#[test]
fn the_managed_codec_s_recorded_responses_validate_alike() {
    let vectors = vectors();
    let rows = vectors["responses"].as_array().unwrap();
    for row in rows {
        let body: Value = serde_json::from_str(row["body"].as_str().unwrap()).unwrap();
        let native = response_from(&body).is_some_and(|response| response.frame().is_ok());
        assert_eq!(native, row["valid"].as_bool().unwrap(), "{}", row["case"]);
    }
    assert_eq!(rows.len(), 30);
}

#[tokio::test]
async fn the_managed_dispatcher_s_recorded_sequences_replay_alike() {
    let vectors = vectors();
    let mut steps = 0;
    for case in vectors["dispatch"].as_array().unwrap() {
        let name = case["case"].as_str().unwrap();
        let admission = Arc::new(ScriptedAdmission::default());
        let mut dispatcher = Dispatcher::new(admission.clone(), ScriptedWorker::default());
        for step in case["steps"].as_array().unwrap() {
            let request_text = step["request"].as_str().unwrap();
            admission.set(
                Some(&step["admission"])
                    .filter(|value| !value.is_null())
                    .map(admission_from),
            );
            let worker = dispatcher.worker();
            worker.requests.clear();
            worker.results.extend(
                Some(&step["worker"])
                    .filter(|value| !value.is_null())
                    .map(result_from),
            );
            let request = Request::parse(request_text.as_bytes()).unwrap();
            let (_sender, cancel) = Cancel::new();
            let response = dispatcher.dispatch(&request, &cancel).await;
            let reply = response
                .frame()
                .ok()
                .map(|frame| normalized(serde_json::from_slice(&frame[4..]).unwrap()));
            let expected = step["response"]
                .as_str()
                .map(|text| normalized(serde_json::from_str(text).unwrap()));
            assert_eq!(reply, expected, "{name}: {request_text}");
            let worker = dispatcher.worker();
            let requests: Vec<_> = worker.requests.iter().map(helper_line).collect();
            let expected: Vec<_> = step["workerRequests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(requests, expected, "{name}: {request_text}");
            assert!(worker.results.is_empty(), "{name}: unused worker result");
            steps += 1;
        }
    }
    assert_eq!(steps, 101);
}

#[tokio::test]
async fn only_an_explicit_discovery_carries_the_base_audio_proof() {
    let admission = Arc::new(ScriptedAdmission::default());
    admission.set(Some(admission_from(&json!({
        "availability": 2, "error": "The THX stack is not installed.", "model": "RZ09-0528"
    }))));
    let proof = Proof {
        exact_root: true,
        ready: false,
        can_install: true,
        detail: "The exact audio root is unbound; the reviewed base driver can be installed."
            .into(),
    };
    admission.1.lock().unwrap().0 = Some(proof.clone());
    let mut dispatcher = Dispatcher::new(admission.clone(), ScriptedWorker::default());
    let (_sender, cancel) = Cancel::new();
    let request = Request::parse(
        format!(r#"{{"operation":"discover","version":2,"requestId":"{ID}"}}"#).as_bytes(),
    )
    .unwrap();

    let explicit = dispatcher.dispatch(&request, &cancel).await;
    assert_eq!(explicit.base_audio, Some(proof));
    let body: Value = serde_json::from_slice(&explicit.frame().unwrap()[4..]).unwrap();
    // The proof changes neither THX availability nor the reply status.
    assert_eq!(body["status"], 1);
    assert_eq!(body["availability"], 2);
    assert_eq!(body["baseAudio"]["canInstall"], true);
    assert_eq!(admission.1.lock().unwrap().1, 1);

    let automatic = dispatcher
        .dispatch_automatic(ID, &request.operation, &cancel)
        .await;
    assert_eq!(automatic.base_audio, None);
    let body: Value = serde_json::from_slice(&automatic.frame().unwrap()[4..]).unwrap();
    assert!(body.get("baseAudio").is_none());
    assert_eq!(admission.1.lock().unwrap().1, 1);
    assert!(dispatcher.worker().requests.is_empty());
}

/// An admission whose base-audio proof panics.
struct PanickingProof(Admission);

impl admission::AdmissionSource for PanickingProof {
    fn check(&self) -> Admission {
        self.0.clone()
    }

    fn base_audio(&self) -> Option<Proof> {
        panic!("scripted base-audio panic")
    }
}

#[tokio::test]
async fn a_panicking_base_audio_proof_keeps_the_discovery_reply() {
    let admission = admission_from(&json!({
        "availability": 2, "error": "The THX stack is not installed.", "model": "RZ09-0528"
    }));
    let mut dispatcher = Dispatcher::new(
        Arc::new(PanickingProof(admission)),
        ScriptedWorker::default(),
    );
    let (_sender, cancel) = Cancel::new();
    let request = Request::parse(
        format!(r#"{{"operation":"discover","version":2,"requestId":"{ID}"}}"#).as_bytes(),
    )
    .unwrap();

    let response = dispatcher.dispatch(&request, &cancel).await;
    let body: Value = serde_json::from_slice(&response.frame().unwrap()[4..]).unwrap();
    // Managed's catch-all proof, beside the unchanged admission reply.
    assert_eq!(body["status"], 1);
    assert_eq!(body["availability"], 2);
    assert_eq!(body["error"], "The THX stack is not installed.");
    assert_eq!(
        body["baseAudio"],
        json!({
            "exactRoot": false, "ready": false, "canInstall": false,
            "detail": "The base-audio diagnostic query failed: Exception."
        })
    );
    assert!(dispatcher.worker().requests.is_empty());
}

#[test]
fn the_replay_inventory_s_audio_family_parses() {
    let replay: Value = serde_json::from_str(REPLAY).unwrap();
    let family = &replay["families"]["audio"];
    assert_eq!(family["version"], wire::VERSION);
    assert_eq!(family["maxMessageBytes"], wire::MAX_FRAME);
    assert_eq!(family["pipeAffix"], "OpenBlade.Session.Audio.v2");
    let mut checked = 0;
    for vector in family["requests"].as_array().unwrap() {
        let Some(input) = vector.get("input") else {
            continue;
        };
        // Encode like the managed codec: the `operation` discriminator first.
        let mut members = input.as_object().unwrap().clone();
        let operation = members.remove("operation").unwrap();
        let rest = serde_json::to_string(&members).unwrap();
        let separator = if members.is_empty() { "" } else { "," };
        let body = format!("{{\"operation\":{operation}{separator}{}", &rest[1..]);
        let body = body.into_bytes();
        assert_eq!(
            Request::parse(&body).is_err(),
            vector.get("failure").is_some(),
            "{vector}"
        );
        checked += 1;
    }
    assert!(checked >= 8, "{checked}");
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut frame = (body.len() as i32).to_le_bytes().to_vec();
    frame.extend(body);
    frame
}

fn read(endpoint: u8) -> Vec<u8> {
    frame(
        format!(r#"{{"operation":"read","version":2,"requestId":"{ID}","endpoint":{endpoint}}}"#)
            .as_bytes(),
    )
}

fn state(endpoint: Endpoint) -> State {
    serde_json::from_value(json!({
        "endpoint": endpoint as u8, "spatialEnabled": true, "equalizerEnabled": false,
        "selectedPresetId": null, "presets": [], "equalizer": 1, "selectedNativeProfileId": null,
        "equalizerBands": [], "factoryPresetCurves": [], "soundNormalization": null,
        "voiceClarity": null, "applicationProfiles": 1, "applicationProfileCatalog": [],
        "applicationAutomationPaused": false, "systemEffectsDisabled": null
    }))
    .unwrap()
}

fn read_back(endpoint: Endpoint) -> WorkerResult {
    WorkerResult {
        status: Status::Succeeded,
        availability: Availability::AvailableReadOnly,
        error: None,
        state: Some(state(endpoint)),
    }
}

type TestOperations = Operations<ScriptedAdmission, ScriptedWorker>;

/// Explicit requests without automation, as the endpoint serves them.
fn dispatcher(worker: ScriptedWorker) -> TestOperations {
    Operations::new(
        Dispatcher::new(Arc::new(ScriptedAdmission::default()), worker),
        Arc::default(),
    )
}

async fn exchange(
    dispatcher: &TestOperations,
    bytes: &[u8],
    authorize: impl Fn(&tokio::io::DuplexStream) -> io::Result<()>,
) -> (Result<(), ServeError>, Option<Value>) {
    let (mut server, mut client) = tokio::io::duplex(256 * 1024);
    client.write_all(bytes).await.unwrap();
    let (_sender, mut stop) = watch::channel(false);
    let (result, reply) = tokio::join!(
        async {
            let result = serve(&mut server, &mut stop, dispatcher, authorize, || Ok(())).await;
            drop(server);
            result
        },
        async {
            let mut bytes = Vec::new();
            client.read_to_end(&mut bytes).await.unwrap();
            bytes
        },
    );
    (result, decode(&reply))
}

fn decode(reply: &[u8]) -> Option<Value> {
    if reply.is_empty() {
        return None;
    }
    let length = i32::from_le_bytes(reply[..4].try_into().unwrap()) as usize;
    assert_eq!(length, reply.len() - 4);
    Some(serde_json::from_slice(&reply[4..]).unwrap())
}

#[tokio::test]
async fn a_read_is_answered_in_the_managed_shape() {
    let dispatcher = dispatcher(ScriptedWorker {
        results: [read_back(Endpoint::Headphones)].into(),
        ..ScriptedWorker::default()
    });
    let (result, reply) = exchange(&dispatcher, &read(1), |_| Ok(())).await;
    result.unwrap();
    let reply = reply.unwrap();
    assert_eq!(reply["requestId"], ID);
    assert_eq!(reply["status"], 0);
    assert_eq!(reply["availability"], 5);
    assert_eq!(reply["state"]["endpoint"], 1);
    // Managed member order: the envelope, then the state's constructor
    // members and then its init members.
    let text = String::from_utf8(read_back_frame(Endpoint::Headphones)[4..].to_vec()).unwrap();
    let order = [
        "\"version\"",
        "\"requestId\"",
        "\"status\"",
        "\"availability\"",
        "\"error\"",
        "\"state\"",
        "\"endpoint\"",
        "\"spatialEnabled\"",
        "\"equalizerEnabled\"",
        "\"selectedPresetId\"",
        "\"presets\"",
        "\"equalizer\"",
        "\"selectedNativeProfileId\"",
        "\"equalizerBands\"",
        "\"factoryPresetCurves\"",
        "\"soundNormalization\"",
        "\"voiceClarity\"",
        "\"applicationProfiles\"",
        "\"applicationProfileCatalog\"",
        "\"applicationAutomationPaused\"",
        "\"systemEffectsDisabled\"",
    ];
    let positions: Vec<_> = order
        .iter()
        .map(|name| text.find(name).unwrap_or_else(|| panic!("{name}")))
        .collect();
    assert!(positions.is_sorted(), "{text}");
}

fn read_back_frame(endpoint: Endpoint) -> Vec<u8> {
    Response::new(
        ID,
        Status::Succeeded,
        Availability::AvailableReadOnly,
        None,
        Some(state(endpoint)),
    )
    .frame()
    .unwrap()
}

#[tokio::test]
async fn invalid_frames_close_the_connection_before_any_dispatch() {
    for bytes in [
        0_i32.to_le_bytes().to_vec(),
        (-1_i32).to_le_bytes().to_vec(),
        ((wire::MAX_FRAME + 1) as i32).to_le_bytes().to_vec(),
        8_i32.to_le_bytes().to_vec(),
        frame(b"[]"),
        frame(b"{\"version\":2,\"operation\":\"discover\"}"),
        frame(
            format!(r#"{{"operation":"read","version":2,"requestId":"{ID}","endpoint":2}}"#)
                .as_bytes(),
        ),
        vec![1, 0],
    ] {
        let mut dispatcher = dispatcher(ScriptedWorker::default());
        let (result, reply) = exchange(&dispatcher, &bytes, |_| Ok(())).await;
        assert!(
            matches!(result, Err(ServeError::Connection(_))),
            "{bytes:?}"
        );
        assert!(reply.is_none());
        assert!(dispatcher.worker().requests.is_empty());
    }
}

#[tokio::test]
async fn an_unauthorized_peer_gets_no_dispatch_and_no_reply() {
    let mut dispatcher = dispatcher(ScriptedWorker {
        results: [read_back(Endpoint::Speakers)].into(),
        ..ScriptedWorker::default()
    });
    let calls = Cell::new(0);
    let (result, reply) = exchange(&dispatcher, &read(0), |_| {
        calls.set(calls.get() + 1);
        Err(io::Error::from_raw_os_error(5))
    })
    .await;
    assert!(matches!(result, Err(ServeError::Connection(_))));
    assert!(reply.is_none());
    assert_eq!(calls.get(), 1);
    assert!(dispatcher.worker().requests.is_empty());
}

/// Managed authorizes the peer again before it writes: a peer whose identity
/// stops verifying during the dispatch gets nothing, though the read ran.
#[tokio::test]
async fn a_peer_that_fails_its_second_authorization_gets_no_reply() {
    let mut dispatcher = dispatcher(ScriptedWorker {
        results: [read_back(Endpoint::Speakers)].into(),
        ..ScriptedWorker::default()
    });
    let calls = Cell::new(0);
    let (result, reply) = exchange(&dispatcher, &read(0), |_| {
        calls.set(calls.get() + 1);
        match calls.get() {
            1 => Ok(()),
            _ => Err(io::Error::from_raw_os_error(5)),
        }
    })
    .await;
    assert!(matches!(result, Err(ServeError::Connection(_))));
    assert!(reply.is_none());
    assert_eq!(calls.get(), 2);
    assert_eq!(dispatcher.worker().requests.len(), 1);
}
#[tokio::test]
async fn an_invalid_dispatch_result_fails_the_write_without_a_reply() {
    // Managed answers a read whose state names the other output with
    // Succeeded and an error, which its response validation then refuses.
    let dispatcher = dispatcher(ScriptedWorker {
        results: [read_back(Endpoint::Speakers)].into(),
        ..ScriptedWorker::default()
    });
    let (result, reply) = exchange(&dispatcher, &read(1), |_| Ok(())).await;
    assert!(matches!(result, Err(ServeError::Connection(_))));
    assert!(reply.is_none());
}

#[tokio::test(start_paused = true)]
async fn interruption_cancels_and_joins_the_dispatch_and_writes_no_reply() {
    let spatial = frame(
        format!(
            r#"{{"operation":"setSpatial","version":2,"requestId":"{ID}","endpoint":0,"enabled":true}}"#
        )
        .as_bytes(),
    );
    for reason in ["stop", "deadline", "origin"] {
        for mutation in [false, true] {
            let worker = ScriptedWorker {
                results: [
                    read_back(Endpoint::Speakers),
                    WorkerResult::refused(Status::Failed, Availability::Available, "Canceled."),
                ]
                .into(),
                ..ScriptedWorker::default()
            };
            let (started, cancelled, done) = (
                worker.started.clone(),
                worker.cancelled.clone(),
                worker.done.clone(),
            );
            let mut dispatcher = dispatcher(worker);
            if mutation {
                // Confirm the speakers first, so the mutation reaches the
                // worker.
                exchange(&dispatcher, &read(0), |_| Ok(())).await.0.unwrap();
                started.set(false);
            } else {
                dispatcher.worker().results.pop_front();
            }
            dispatcher.worker().hold = true;
            let (mut server, mut client) = tokio::io::duplex(8192);
            let request = if mutation { spatial.clone() } else { read(0) };
            client.write_all(&request).await.unwrap();
            let (signal, mut stop) = watch::channel(false);
            let origin_live = Cell::new(true);
            let begun = tokio::time::Instant::now();
            let (result, reply) = tokio::join!(
                async {
                    let result = serve(
                        &mut server,
                        &mut stop,
                        &dispatcher,
                        |_| Ok(()),
                        || {
                            if origin_live.get() {
                                Ok(())
                            } else {
                                Err(io::Error::from_raw_os_error(5))
                            }
                        },
                    )
                    .await;
                    assert!(done.get(), "{reason}");
                    drop(server);
                    result
                },
                async {
                    while !started.get() {
                        sleep(Duration::from_millis(1)).await;
                    }
                    match reason {
                        "stop" => signal.send(true).unwrap(),
                        "origin" => origin_live.set(false),
                        _ => (),
                    }
                    let mut bytes = Vec::new();
                    client.read_to_end(&mut bytes).await.unwrap();
                    bytes
                },
            );
            assert!(cancelled.get(), "{reason}");
            assert!(reply.is_empty(), "{reason}");
            let deadline = if mutation {
                MUTATION_DISPATCH_TIMEOUT
            } else {
                READ_DISPATCH_TIMEOUT
            };
            if reason == "deadline" {
                assert!(begun.elapsed() >= deadline);
                assert!(begun.elapsed() < deadline + Duration::from_secs(1));
            } else {
                assert!(begun.elapsed() < Duration::from_secs(2), "{reason}");
            }
            if reason == "origin" {
                assert!(matches!(result, Err(ServeError::Fatal(_))));
            } else {
                result.unwrap();
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_stalled_frame_times_out_after_two_seconds() {
    let dispatcher = dispatcher(ScriptedWorker::default());
    let (mut server, mut client) = tokio::io::duplex(8192);
    client.write_all(&10_i32.to_le_bytes()).await.unwrap();
    let (_signal, mut stop) = watch::channel(false);
    let begun = tokio::time::Instant::now();
    let result = serve(&mut server, &mut stop, &dispatcher, |_| Ok(()), || Ok(())).await;
    assert!(matches!(result, Err(ServeError::Connection(_))));
    assert!(begun.elapsed() >= FRAME_TIMEOUT);
    drop(client);
}

#[tokio::test]
async fn connections_are_served_in_turn_and_stop_ends_the_listener() {
    let dispatcher = dispatcher(ScriptedWorker {
        results: [
            read_back(Endpoint::Speakers),
            read_back(Endpoint::Headphones),
        ]
        .into(),
        ..ScriptedWorker::default()
    });
    let requests = [read(0), frame(b"[]"), read(1)];
    let mut servers = VecDeque::new();
    let mut clients = Vec::new();
    for bytes in &requests {
        let (server, mut client) = tokio::io::duplex(8192);
        client.write_all(bytes).await.unwrap();
        servers.push_back(server);
        clients.push(client);
    }
    let accepted = Cell::new(0);
    let (signal, mut stop) = watch::channel(false);
    let (result, replies) = tokio::join!(
        run_connections(
            &mut stop,
            &dispatcher,
            || {
                let next = servers.pop_front();
                accepted.set(accepted.get() + usize::from(next.is_some()));
                async move {
                    match next {
                        Some(server) => Ok(server),
                        None => std::future::pending().await,
                    }
                }
            },
            |_| Ok(()),
            || Ok(()),
        ),
        async {
            let mut replies = Vec::new();
            for mut client in clients {
                let mut bytes = Vec::new();
                client.read_to_end(&mut bytes).await.unwrap();
                replies.push(decode(&bytes));
            }
            signal.send(true).unwrap();
            replies
        },
    );
    result.unwrap();
    assert_eq!(accepted.get(), 3);
    assert_eq!(replies[0].as_ref().unwrap()["state"]["endpoint"], 0);
    assert!(replies[1].is_none());
    assert_eq!(replies[2].as_ref().unwrap()["state"]["endpoint"], 1);
}

#[tokio::test]
async fn a_listener_or_origin_failure_ends_the_endpoint() {
    let dispatcher = dispatcher(ScriptedWorker::default());
    let (_signal, mut stop) = watch::channel(false);
    let result = run_connections(
        &mut stop,
        &dispatcher,
        || async { Err::<tokio::io::DuplexStream, _>(io::Error::from_raw_os_error(231)) },
        |_| Ok(()),
        || Ok(()),
    )
    .await;
    assert!(result.is_err());
    let result = run_connections(
        &mut stop,
        &dispatcher,
        std::future::pending::<io::Result<tokio::io::DuplexStream>>,
        |_| Ok(()),
        || Err(io::Error::from_raw_os_error(5)),
    )
    .await;
    assert!(result.is_err());
}
