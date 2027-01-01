//! The helper client over scripted children: the managed-recorded
//! outcomes, then start and containment failures, crash, hang, malformed and
//! abnormal replies, the unresolved child block, writes that may have been
//! submitted, and shutdown. No process is started.
use super::super::super::{
    test_json::normalized,
    wire::{Endpoint, FeatureAccess, Mutation, State},
};
use super::*;
use serde_json::{Value, json};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const VECTORS: &str = include_str!("../../../../../tests/data/thx-helper-client-vectors.json");

/// What a scripted exchange does.
enum Reply {
    Line(Vec<u8>),
    Fail(io::ErrorKind),
    Hang,
}

/// One scripted helper. `events` records the client's calls in order.
#[derive(Clone)]
struct Script {
    events: Rc<RefCell<Vec<String>>>,
    exited: Rc<RefCell<bool>>,
    exit_code: Option<u32>,
    assign: bool,
    replies: Rc<RefCell<VecDeque<Reply>>>,
    /// The exchange ends the process with this code before replying.
    exits_on_reply: Option<u32>,
    graceful_exit: bool,
    terminates: bool,
}

impl Script {
    fn new(events: &Rc<RefCell<Vec<String>>>, replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            events: events.clone(),
            exited: Rc::new(RefCell::new(false)),
            exit_code: None,
            assign: true,
            replies: Rc::new(RefCell::new(replies.into_iter().collect())),
            exits_on_reply: None,
            graceful_exit: true,
            terminates: true,
        }
    }

    fn event(&self, event: &str) {
        self.events.borrow_mut().push(event.into());
    }
}

impl Child for Script {
    fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    fn exit_code(&self) -> Option<u32> {
        self.has_exited().then_some(self.exit_code.unwrap_or(0))
    }

    fn assign_to_lifetime_owner(&mut self) -> bool {
        self.event("assign");
        self.assign
    }

    async fn exchange(&mut self, line: Vec<u8>) -> io::Result<Vec<u8>> {
        self.event(&format!("exchange:{}", String::from_utf8(line).unwrap()));
        let reply = self
            .replies
            .borrow_mut()
            .pop_front()
            .expect("a scripted reply");
        if let Some(code) = self.exits_on_reply {
            *self.exited.borrow_mut() = true;
            self.exit_code = Some(code);
        }
        match reply {
            Reply::Line(line) => Ok(line),
            Reply::Fail(kind) => Err(kind.into()),
            Reply::Hang => std::future::pending().await,
        }
    }

    fn close_connection(&mut self) {
        self.event("close");
    }

    async fn confirm_exit(&mut self, within: Duration) -> bool {
        assert_eq!(within, GRACEFUL_EXIT);
        self.event("confirm");
        if self.graceful_exit {
            *self.exited.borrow_mut() = true;
        }
        self.has_exited()
    }

    async fn terminate_and_confirm_exit(&mut self) -> bool {
        self.event("terminate");
        if self.terminates {
            *self.exited.borrow_mut() = true;
        }
        self.has_exited()
    }
}

#[derive(Default)]
struct Children {
    queue: VecDeque<Result<Script, &'static str>>,
    starts: usize,
}

impl Factory for Children {
    type Child = Script;

    fn start(&mut self) -> Result<Script, &'static str> {
        self.starts += 1;
        self.queue.pop_front().expect("a scripted start")
    }
}

fn make_client(starts: impl IntoIterator<Item = Result<Script, &'static str>>) -> Client<Children> {
    Client::new(Children {
        queue: starts.into_iter().collect(),
        starts: 0,
    })
}

fn state(endpoint: Endpoint) -> State {
    serde_json::from_value(json!({
        "endpoint": endpoint as u8, "spatialEnabled": true, "equalizerEnabled": false,
        "selectedPresetId": null, "presets": [], "equalizer": 0, "selectedNativeProfileId": null,
        "equalizerBands": [], "factoryPresetCurves": [], "soundNormalization": null,
        "voiceClarity": null, "applicationProfiles": 1, "applicationProfileCatalog": [],
        "applicationAutomationPaused": false, "systemEffectsDisabled": null
    }))
    .unwrap()
}

fn line(response: &ResponseLine) -> Reply {
    Reply::Line(serde_json::to_vec(response).unwrap())
}

fn succeeded(endpoint: Endpoint) -> Reply {
    let mut response = ResponseLine::new(Status::Succeeded, Availability::AvailableReadOnly, None);
    response.state = Some(state(endpoint));
    line(&response)
}

async fn read(client: &mut Client<Children>, endpoint: Endpoint) -> WorkerResult {
    let (_sender, cancel) = Cancel::new();
    client.execute(HelperRequest::read(endpoint), &cancel).await
}

fn spatial() -> HelperRequest {
    HelperRequest::from(&Mutation::SetSpatial {
        endpoint: Endpoint::Speakers,
        enabled: true,
    })
}

async fn write(client: &mut Client<Children>) -> WorkerResult {
    let (_sender, cancel) = Cancel::new();
    client.execute(spatial(), &cancel).await
}

fn events(events: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
    events.borrow_mut().drain(..).collect()
}

const READ_0: &str = r#"exchange:{"operation":"read","version":2,"endpoint":0}"#;
const READ_1: &str = r#"exchange:{"operation":"read","version":2,"endpoint":1}"#;
const WRITE: &str = r#"exchange:{"operation":"setProperty","propertyId":"spatial_enabled","value":true,"version":2,"endpoint":0}"#;

#[tokio::test]
async fn a_helper_is_started_once_and_reused_for_successful_reads() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let script = Script::new(
        &log,
        [
            succeeded(Endpoint::Speakers),
            succeeded(Endpoint::Headphones),
        ],
    );
    let mut client = make_client([Ok(script)]);
    let first = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(first.status, Status::Succeeded);
    assert_eq!(first.availability, Availability::AvailableReadOnly);
    assert_eq!(first.state, Some(state(Endpoint::Speakers)));
    let second = read(&mut client, Endpoint::Headphones).await;
    assert_eq!(second.state, Some(state(Endpoint::Headphones)));
    assert_eq!(client.factory().starts, 1);
    assert_eq!(events(&log), ["assign", READ_0, READ_1]);
    client.shutdown().await;
    assert_eq!(events(&log), ["close", "confirm"]);
}

#[tokio::test]
async fn a_helper_that_exited_is_replaced() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let first = Script::new(&log, [succeeded(Endpoint::Speakers)]);
    let exited = first.exited.clone();
    let second = Script::new(&log, [succeeded(Endpoint::Speakers)]);
    let mut client = make_client([Ok(first), Ok(second)]);
    read(&mut client, Endpoint::Speakers).await;
    *exited.borrow_mut() = true;
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.status, Status::Succeeded);
    assert_eq!(client.factory().starts, 2);
}

#[tokio::test]
async fn start_and_containment_failures_are_component_failures() {
    let mut client = make_client([Err("Win32Exception")]);
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Failed,
            Availability::ComponentsUnavailable,
            "The THX helper could not be started: Win32Exception.",
        )
    );

    let log = Rc::new(RefCell::new(Vec::new()));
    let mut uncontained = Script::new(&log, []);
    uncontained.assign = false;
    let mut client = make_client([Ok(uncontained)]);
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(
        result.error.as_deref(),
        Some("The THX helper could not be assigned to its lifetime owner.")
    );
    assert_eq!(result.availability, Availability::ComponentsUnavailable);
    assert_eq!(events(&log), ["assign", "terminate"]);
}

#[tokio::test]
async fn an_unconfirmed_exit_blocks_every_later_request_until_it_is_seen() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut stuck = Script::new(&log, []);
    stuck.assign = false;
    stuck.terminates = false;
    let exited = stuck.exited.clone();
    let next = Script::new(&log, [succeeded(Endpoint::Speakers)]);
    let mut client = make_client([Ok(stuck), Ok(next)]);
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(
        result.error.as_deref(),
        Some("The THX helper lifetime could not be contained or confirmed.")
    );
    for request in [HelperRequest::read(Endpoint::Headphones), spatial()] {
        let (_sender, cancel) = Cancel::new();
        let blocked = client.execute(request, &cancel).await;
        assert_eq!(
            blocked,
            WorkerResult::refused(
                Status::Unavailable,
                Availability::ComponentsUnavailable,
                BLOCKED
            )
        );
    }
    assert_eq!(client.factory().starts, 1);
    *exited.borrow_mut() = true;
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.status, Status::Succeeded);
    assert_eq!(client.factory().starts, 2);
}

#[tokio::test(start_paused = true)]
async fn a_hung_helper_times_out_and_is_terminated() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let mut client = make_client([Ok(hung)]);
    let begun = tokio::time::Instant::now();
    let result = read(&mut client, Endpoint::Speakers).await;
    assert!(begun.elapsed() >= READ_TIMEOUT);
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Failed,
            Availability::Available,
            "The THX helper timed out while reading state.",
        )
    );
    assert_eq!(events(&log), ["assign", READ_0, "terminate"]);

    // A hung helper that cannot be terminated blocks what follows.
    let mut stuck = Script::new(&log, [Reply::Hang]);
    stuck.terminates = false;
    let mut client =
        make_client([Ok(stuck)]).with_timeouts(Duration::from_millis(10), MUTATION_TIMEOUT);
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.availability, Availability::ComponentsUnavailable);
    let blocked = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(blocked.error.as_deref(), Some(BLOCKED));
}

#[tokio::test]
async fn cancellation_retires_the_helper_like_a_timeout() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let mut client = make_client([Ok(hung)]);
    let (sender, cancel) = Cancel::new();
    let (result, ()) = tokio::join!(
        client.execute(HelperRequest::read(Endpoint::Speakers), &cancel),
        async {
            tokio::task::yield_now().await;
            sender.send(true).unwrap();
        },
    );
    assert_eq!(result.status, Status::Failed);
    assert_eq!(events(&log), ["assign", READ_0, "terminate"]);
}

#[tokio::test]
async fn crashes_and_malformed_replies_fail_the_read_and_retire_the_helper() {
    let invalid_state = {
        let mut response =
            ResponseLine::new(Status::Succeeded, Availability::AvailableReadOnly, None);
        let mut state = state(Endpoint::Speakers);
        state.selected_preset_id = Some("movie".into());
        response.state = Some(state);
        line(&response)
    };
    let cases: Vec<(Reply, Option<u32>, &str)> = vec![
        (
            Reply::Fail(io::ErrorKind::UnexpectedEof),
            None,
            "InvalidDataException",
        ),
        (Reply::Fail(io::ErrorKind::BrokenPipe), None, "IOException"),
        // Managed's reader refuses an empty line and a null reply itself;
        // System.Text.Json refuses the rest.
        (Reply::Line(Vec::new()), None, "InvalidDataException"),
        (Reply::Line(b"null".to_vec()), None, "InvalidDataException"),
        (Reply::Line(b"not json".to_vec()), None, "JsonException"),
        (
            Reply::Line(
                br#"{"version":2,"status":0,"availability":5,"error":null,"state":null,"extra":1}"#
                    .to_vec(),
            ),
            None,
            "JsonException",
        ),
        // A nullable member is still required.
        (
            Reply::Line(br#"{"version":2,"status":2,"availability":2,"error":"x"}"#.to_vec()),
            None,
            "JsonException",
        ),
        // Managed reads an undefined status, then refuses it.
        (
            Reply::Line(
                br#"{"version":2,"status":4,"availability":2,"error":"x","state":null}"#.to_vec(),
            ),
            None,
            "InvalidDataException",
        ),
        (
            line(&ResponseLine::new(
                Status::Succeeded,
                Availability::AvailableReadOnly,
                None,
            )),
            None,
            "InvalidDataException",
        ),
        (
            line(&ResponseLine {
                version: 1,
                ..ResponseLine::new(Status::Failed, Availability::Available, Some("x".into()))
            }),
            None,
            "InvalidDataException",
        ),
        (invalid_state, None, "InvalidDataException"),
        // A valid reply from a helper that then exited abnormally.
        (
            succeeded(Endpoint::Speakers),
            Some(3),
            "InvalidDataException",
        ),
        // Managed reads the reply before it checks the exit code.
        (Reply::Line(b"not json".to_vec()), Some(3), "JsonException"),
    ];
    for (reply, exit_code, name) in cases {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut script = Script::new(&log, [reply]);
        script.exits_on_reply = exit_code;
        let mut client = make_client([Ok(script)]);
        let result = read(&mut client, Endpoint::Speakers).await;
        assert_eq!(
            result,
            WorkerResult::refused(
                Status::Failed,
                Availability::Available,
                &format!("The THX helper read failed: {name}."),
            ),
            "{name} {exit_code:?}"
        );
        let expected: &[&str] = if exit_code.is_some() {
            &["assign", READ_0]
        } else {
            &["assign", READ_0, "terminate"]
        };
        assert_eq!(events(&log), expected);
    }
}

#[tokio::test]
async fn a_non_success_reply_passes_through_and_closes_the_helper_gracefully() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let refused = ResponseLine::new(
        Status::Unavailable,
        Availability::ControllerActive,
        Some("Razer Synapse is active.".into()),
    );
    let script = Script::new(&log, [line(&refused)]);
    let mut client = make_client([Ok(script)]);
    let result = read(&mut client, Endpoint::Headphones).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Unavailable,
            Availability::ControllerActive,
            "Razer Synapse is active.",
        )
    );
    assert_eq!(events(&log), ["assign", READ_1, "close", "confirm"]);

    // A helper that neither exits nor can be terminated is unconfirmed.
    let mut stuck = Script::new(&log, [line(&refused)]);
    stuck.graceful_exit = false;
    stuck.terminates = false;
    let mut client = make_client([Ok(stuck)]);
    let result = read(&mut client, Endpoint::Headphones).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Failed,
            Availability::ComponentsUnavailable,
            UNCONFIRMED_EXIT
        )
    );
    assert_eq!(
        events(&log),
        ["assign", READ_1, "close", "confirm", "terminate"]
    );
}

#[tokio::test]
async fn shutdown_terminates_an_unresolved_helper() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut stuck = Script::new(&log, []);
    stuck.assign = false;
    stuck.terminates = false;
    let mut client = make_client([Ok(stuck)]);
    read(&mut client, Endpoint::Speakers).await;
    events(&log);
    client.shutdown().await;
    assert_eq!(events(&log), ["terminate"]);
}

/// Managed `ScriptedFactory` of the client vectors: children start in order
/// and every start is recorded; a missing child fails to start.
struct VectorChildren {
    events: Rc<RefCell<Vec<String>>>,
    queue: VecDeque<Option<Script>>,
    started: Vec<Rc<RefCell<bool>>>,
}

impl Factory for VectorChildren {
    type Child = Script;

    fn start(&mut self) -> Result<Script, &'static str> {
        self.events
            .borrow_mut()
            .push(format!("start:{}", self.started.len()));
        let child = self.queue.pop_front().expect("a scripted start");
        self.started.push(
            child
                .as_ref()
                .map_or_else(|| Rc::new(RefCell::new(true)), |child| child.exited.clone()),
        );
        child.ok_or("InvalidOperationException")
    }
}

fn vector_child(events: &Rc<RefCell<Vec<String>>>, value: &Value) -> Script {
    let replies = value["replies"].as_array().unwrap().iter().map(|reply| {
        match reply.as_str() {
            Some("hang") => Reply::Hang,
            // Managed's scripted child throws an IOException.
            Some("throws") => Reply::Fail(io::ErrorKind::BrokenPipe),
            _ => Reply::Line(serde_json::to_vec(reply).unwrap()),
        }
    });
    let mut child = Script::new(events, replies);
    child.assign = value["assign"].as_bool().unwrap();
    child.exits_on_reply = value["exitCode"].as_u64().map(|code| code as u32);
    child.graceful_exit = value["gracefulExit"].as_bool().unwrap();
    child.terminates = value["terminates"].as_bool().unwrap();
    child
}

#[tokio::test(start_paused = true)]
async fn the_managed_client_s_recorded_outcomes_replay_alike() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    for case in cases {
        let name = case["case"].as_str().unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let factory = VectorChildren {
            events: log.clone(),
            queue: case["children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| (!child.is_null()).then(|| vector_child(&log, child)))
                .collect(),
            started: Vec::new(),
        };
        // Managed recorded these with a 100 ms read and 150 ms write bound.
        let mut client = Client::new(factory)
            .with_timeouts(Duration::from_millis(100), Duration::from_millis(150));
        let mut results = Vec::new();
        for request in case["requests"].as_array().unwrap() {
            if request["exitBefore"].as_bool().unwrap() {
                for exited in &client.factory().started {
                    *exited.borrow_mut() = true;
                }
            }
            let line = request["line"].as_str().unwrap();
            let (_sender, cancel) = Cancel::new();
            let result = client
                .execute(HelperRequest::parse(line.as_bytes()).unwrap(), &cancel)
                .await;
            results.push(json!({
                "status": result.status as u8,
                "availability": result.availability as u8,
                "error": result.error,
                "state": result.state,
            }));
        }
        let expected: Vec<Value> = case["results"].as_array().unwrap().clone();
        assert_eq!(
            results.into_iter().map(normalized).collect::<Vec<_>>(),
            expected.into_iter().map(normalized).collect::<Vec<_>>(),
            "{name}"
        );
        let expected: Vec<_> = case["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(*log.borrow(), expected, "{name}");
    }
    assert_eq!(cases.len(), 20);
}

#[tokio::test(start_paused = true)]
async fn a_hung_write_is_bounded_by_the_mutation_timeout_and_never_resent() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let next = Script::new(&log, [succeeded(Endpoint::Speakers)]);
    let mut client = make_client([Ok(hung), Ok(next)]);
    let begun = tokio::time::Instant::now();
    let result = write(&mut client).await;
    assert_eq!(begun.elapsed(), MUTATION_TIMEOUT);
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Indeterminate,
            Availability::Available,
            "The THX helper timed out after a possible mutation. Read state before retrying.",
        )
    );
    assert_eq!(events(&log), ["assign", WRITE, "terminate"]);
    // The next request is the caller's read on a new helper; the client
    // holds no copy of the write to send again.
    assert_eq!(
        read(&mut client, Endpoint::Speakers).await.status,
        Status::Succeeded
    );
    assert_eq!(events(&log), ["assign", READ_0]);
}

#[tokio::test]
async fn a_write_canceled_by_stop_is_indeterminate_and_retires_the_helper() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let mut client = make_client([Ok(hung)]);
    let (sender, cancel) = Cancel::new();
    let (result, ()) = tokio::join!(client.execute(spatial(), &cancel), async {
        tokio::task::yield_now().await;
        sender.send(true).unwrap();
    });
    assert_eq!(result.status, Status::Indeterminate);
    assert_eq!(result.availability, Availability::Available);
    assert_eq!(events(&log), ["assign", WRITE, "terminate"]);
    client.shutdown().await;
    assert!(events(&log).is_empty());
}

#[tokio::test]
async fn a_write_whose_helper_dies_is_indeterminate_whatever_the_fault() {
    for (reply, exit_code, name) in [
        (Reply::Fail(io::ErrorKind::BrokenPipe), None, "IOException"),
        (
            Reply::Fail(io::ErrorKind::UnexpectedEof),
            None,
            "InvalidDataException",
        ),
        (Reply::Line(b"not json".to_vec()), None, "JsonException"),
        (
            succeeded(Endpoint::Speakers),
            Some(3),
            "InvalidDataException",
        ),
    ] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut script = Script::new(&log, [reply]);
        script.exits_on_reply = exit_code;
        let mut client = make_client([Ok(script)]);
        assert_eq!(
            write(&mut client).await,
            WorkerResult::refused(
                Status::Indeterminate,
                Availability::Available,
                &format!("The THX helper ended after a possible mutation: {name}."),
            ),
            "{name} {exit_code:?}"
        );
    }
}

/// Discovery's admission, which these dispatches never reach.
struct NoDiscovery;

impl super::super::super::admission::AdmissionSource for NoDiscovery {
    fn check(&self) -> super::super::super::admission::Admission {
        panic!("no discovery in this sequence")
    }
}

#[tokio::test(start_paused = true)]
async fn a_write_lost_with_its_helper_pauses_writes_until_an_explicit_read() {
    lost_write(state).await;
    // The legacy backend's state, the spatial switch only, pauses alike.
    lost_write(legacy_state).await;
}

/// The legacy helper's state (`LegacyThxAudioCommand`).
fn legacy_state(endpoint: Endpoint) -> State {
    State {
        equalizer: FeatureAccess::ObservedOnly,
        application_profiles: FeatureAccess::Unavailable,
        ..state(endpoint)
    }
}

async fn lost_write(shape: fn(Endpoint) -> State) {
    use super::super::super::{dispatcher::Dispatcher, wire::Request};
    const ID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let request = |body: &str| {
        Request::parse(
            format!(r#"{{"operation":{body},"version":2,"requestId":"{ID}","endpoint":0}}"#)
                .as_bytes(),
        )
        .unwrap()
    };
    let read_request = request(r#""read""#);
    let connect_request = request(r#""connect""#);
    let write_request = request(r#""setSpatial","enabled":true"#);
    let reply = |spatial_enabled| {
        let mut response = ResponseLine::new(Status::Succeeded, Availability::Available, None);
        response.state = Some(State {
            spatial_enabled,
            ..shape(Endpoint::Speakers)
        });
        line(&response)
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let first = Script::new(&log, [reply(false), Reply::Hang]);
    let second = Script::new(&log, [reply(false), reply(true)]);
    let mut dispatcher = Dispatcher::new(
        std::sync::Arc::new(NoDiscovery),
        make_client([Ok(first), Ok(second)]),
    );
    let (_sender, cancel) = Cancel::new();
    let dispatch = async |dispatcher: &mut Dispatcher<_, _>, request| {
        let response = dispatcher.dispatch(request, &cancel).await;
        (response.status, response.error)
    };

    assert_eq!(
        dispatch(&mut dispatcher, &read_request).await.0,
        Status::Succeeded
    );
    // The write's helper hangs: the result is uncertain and its helper is
    // terminated, never asked again.
    assert_eq!(
        dispatch(&mut dispatcher, &write_request).await,
        (
            Status::Indeterminate,
            Some(
                "The THX helper timed out after a possible mutation. Read state before retrying."
                    .into()
            )
        )
    );
    assert_eq!(events(&log), ["assign", READ_0, WRITE, "terminate"]);
    // Writes and Connect pause without reaching a helper.
    assert_eq!(
        dispatch(&mut dispatcher, &write_request).await,
        (
            Status::Unavailable,
            Some("Read THX state before changing it.".into())
        )
    );
    assert_eq!(
        dispatch(&mut dispatcher, &connect_request).await,
        (
            Status::Unavailable,
            Some("An explicit THX read is required after an uncertain write.".into())
        )
    );
    assert!(events(&log).is_empty());
    // An explicit successful read on a new helper lifts the pause; the next
    // write is the caller's own new request.
    assert_eq!(
        dispatch(&mut dispatcher, &read_request).await.0,
        Status::Succeeded
    );
    assert_eq!(
        dispatch(&mut dispatcher, &write_request).await.0,
        Status::Succeeded
    );
    assert_eq!(events(&log), ["assign", READ_0, WRITE]);
}

#[test]
fn the_helper_bounds_are_managed_s_and_fit_inside_the_dispatch_bounds() {
    use super::super::super::{MUTATION_DISPATCH_TIMEOUT, READ_DISPATCH_TIMEOUT};
    assert_eq!(READ_TIMEOUT, Duration::from_secs(8));
    assert_eq!(MUTATION_TIMEOUT, Duration::from_secs(12));
    assert_eq!(GRACEFUL_EXIT, Duration::from_secs(2));
    assert_eq!(TERMINATION, Duration::from_secs(2));
    assert_eq!(READ_DISPATCH_TIMEOUT, Duration::from_secs(10));
    assert_eq!(MUTATION_DISPATCH_TIMEOUT, Duration::from_secs(15));
    // A hung exchange times out and its termination is confirmed before the
    // pipe server stops waiting for the dispatch, so its reply is the
    // client's own and never the server's.
    assert!(MUTATION_TIMEOUT + TERMINATION <= MUTATION_DISPATCH_TIMEOUT);
    assert!(READ_TIMEOUT + TERMINATION <= READ_DISPATCH_TIMEOUT);
}
