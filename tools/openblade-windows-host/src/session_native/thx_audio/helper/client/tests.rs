//! The helper client over scripted children: start and containment
//! failures, crash, hang, malformed and abnormal replies, the unresolved
//! child block, mutation refusal and shutdown. No process is started.
use super::super::super::{
    admission::{Admission, PROFILES},
    wire::{Endpoint, Mutation, State},
};
use super::*;
use serde_json::json;
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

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

/// The mutation refusal's fresh admission, counted.
struct Fixed(Admission, AtomicUsize);

impl AdmissionSource for Fixed {
    fn check(&self) -> Admission {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.clone()
    }
}

fn admitted() -> Admission {
    Admission {
        availability: Availability::AvailableReadOnly,
        error: None,
        profile: Some(&PROFILES[0]),
        mutation_allowed: false,
        requires_endpoint_probe: true,
        driver_stack_identity: "stack".into(),
    }
}

fn make_client(
    starts: impl IntoIterator<Item = Result<Script, &'static str>>,
    admission: Admission,
) -> (Client<Children, Fixed>, Arc<Fixed>) {
    let admission = Arc::new(Fixed(admission, AtomicUsize::new(0)));
    let factory = Children {
        queue: starts.into_iter().collect(),
        starts: 0,
    };
    (Client::new(factory, admission.clone()), admission)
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

async fn read(client: &mut Client<Children, Fixed>, endpoint: Endpoint) -> WorkerResult {
    let (_sender, cancel) = Cancel::new();
    client.execute(HelperRequest::Read(endpoint), &cancel).await
}

fn events(events: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
    events.borrow_mut().drain(..).collect()
}

const READ_0: &str = r#"exchange:{"version":2,"endpoint":0}"#;
const READ_1: &str = r#"exchange:{"version":2,"endpoint":1}"#;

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
    let (mut client, _) = make_client([Ok(script)], admitted());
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
    let (mut client, _) = make_client([Ok(first), Ok(second)], admitted());
    read(&mut client, Endpoint::Speakers).await;
    *exited.borrow_mut() = true;
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.status, Status::Succeeded);
    assert_eq!(client.factory().starts, 2);
}

#[tokio::test]
async fn start_and_containment_failures_are_component_failures() {
    let (mut client, _) = make_client([Err("Win32Exception")], admitted());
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
    let (mut client, _) = make_client([Ok(uncontained)], admitted());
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
    let (mut client, admission) = make_client([Ok(stuck), Ok(next)], admitted());
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(
        result.error.as_deref(),
        Some("The THX helper lifetime could not be contained or confirmed.")
    );
    for request in [
        HelperRequest::Read(Endpoint::Headphones),
        HelperRequest::Mutation(Mutation::SetSpatial {
            endpoint: Endpoint::Speakers,
            enabled: true,
        }),
    ] {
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
    assert_eq!(admission.1.load(Ordering::SeqCst), 0);
    *exited.borrow_mut() = true;
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.status, Status::Succeeded);
    assert_eq!(client.factory().starts, 2);
}

#[tokio::test(start_paused = true)]
async fn a_hung_helper_times_out_and_is_terminated() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let (mut client, _) = make_client([Ok(hung)], admitted());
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
    let (client, _) = make_client([Ok(stuck)], admitted());
    let mut client = client.with_read_timeout(Duration::from_millis(10));
    let result = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(result.availability, Availability::ComponentsUnavailable);
    let blocked = read(&mut client, Endpoint::Speakers).await;
    assert_eq!(blocked.error.as_deref(), Some(BLOCKED));
}

#[tokio::test]
async fn cancellation_retires_the_helper_like_a_timeout() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let hung = Script::new(&log, [Reply::Hang]);
    let (mut client, _) = make_client([Ok(hung)], admitted());
    let (sender, cancel) = Cancel::new();
    let (result, ()) = tokio::join!(
        client.execute(HelperRequest::Read(Endpoint::Speakers), &cancel),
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
        (
            Reply::Line(b"not json".to_vec()),
            None,
            "InvalidDataException",
        ),
        (
            Reply::Line(
                br#"{"version":2,"status":0,"availability":5,"error":null,"state":null,"extra":1}"#
                    .to_vec(),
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
    ];
    for (reply, exit_code, name) in cases {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut script = Script::new(&log, [reply]);
        script.exits_on_reply = exit_code;
        let (mut client, _) = make_client([Ok(script)], admitted());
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
    let (mut client, _) = make_client([Ok(script)], admitted());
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
    let (mut client, _) = make_client([Ok(stuck)], admitted());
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
async fn mutations_are_refused_without_reaching_a_helper() {
    let spatial = HelperRequest::Mutation(Mutation::SetSpatial {
        endpoint: Endpoint::Speakers,
        enabled: true,
    });
    // Admitted: the read-only stack refuses the write.
    let log = Rc::new(RefCell::new(Vec::new()));
    let script = Script::new(&log, [succeeded(Endpoint::Speakers)]);
    let (mut client, admission) = make_client([Ok(script)], admitted());
    read(&mut client, Endpoint::Speakers).await;
    events(&log);
    let (_sender, cancel) = Cancel::new();
    let result = client.execute(spatial.clone(), &cancel).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Unavailable,
            Availability::AvailableReadOnly,
            WRITE_VALIDATION
        )
    );
    assert_eq!(admission.1.load(Ordering::SeqCst), 1);
    // The active helper is retired as after any non-success.
    assert_eq!(events(&log), ["close", "confirm"]);
    assert_eq!(client.factory().starts, 1);

    // Refused admission answers with its own availability and error.
    let mut refused = admitted();
    refused.availability = Availability::ControllerActive;
    refused.error = Some("Razer Synapse is active.".into());
    let (mut client, _) = make_client([], refused);
    let result = client.execute(spatial.clone(), &cancel).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Unavailable,
            Availability::ControllerActive,
            "Razer Synapse is active.",
        )
    );
    let mut unverified = admitted();
    unverified.profile = None;
    let (mut client, _) = make_client([], unverified);
    let result = client.execute(spatial, &cancel).await;
    assert_eq!(
        result,
        WorkerResult::refused(
            Status::Unavailable,
            Availability::AvailableReadOnly,
            "THX audio is unavailable.",
        )
    );
    assert_eq!(client.factory().starts, 0);
}

#[tokio::test]
async fn shutdown_terminates_an_unresolved_helper() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut stuck = Script::new(&log, []);
    stuck.assign = false;
    stuck.terminates = false;
    let (mut client, _) = make_client([Ok(stuck)], admitted());
    read(&mut client, Endpoint::Speakers).await;
    events(&log);
    client.shutdown().await;
    assert_eq!(events(&log), ["terminate"]);
}

#[test]
fn the_request_line_is_the_private_read_shape() {
    let line = ReadLine {
        version: VERSION,
        endpoint: Endpoint::Headphones,
    };
    assert_eq!(
        serde_json::to_string(&line).unwrap(),
        r#"{"version":2,"endpoint":1}"#
    );
}
