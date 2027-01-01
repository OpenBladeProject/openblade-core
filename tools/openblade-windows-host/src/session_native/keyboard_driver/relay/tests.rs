//! The relay over in-process streams: the frames, the Agent's endpoint with
//! a scripted Service, the worker's client with a scripted Agent, both real
//! ends together, the Agent's pipe on a plain thread under a test name, the
//! bound after a stop, and the peer checks.
use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Acquire},
        mpsc,
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use openblade_domain::function_row::{Device, PrimaryMode};
use openblade_platform_windows::function_row_hook::executor::{
    Direction as ServiceDirection, DisplayBrightnessUsage,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf, duplex},
    sync::watch,
};

use super::{
    client::{self, Client, End as ClientEnd, LEASE, Shared},
    endpoint::{self, APPLIED, BLOCKED, End, Endpoint, Hold, Listener, Notice, Port, Reset},
    fence::{self, FINISH, Finish},
    peer::{Facts, Own, own_agent, own_worker},
    server,
    wire::{
        Direction, DriverMode, FRAME_MAX, Frame, Malformed, Nonce, Operation, Outcome, Panel,
        Published, Reader, Request, RowStatus, ToWorker, Usage,
    },
};

const NONCE: Nonce = [7; 16];
const OTHER: Nonce = [9; 16];
const STORED: u8 = 0;
const FAILED: u8 = 3;
const PRESS: Operation = Operation::DisplayUsage(Usage::Held(Direction::Increase));
const RELEASE: Operation = Operation::DisplayUsage(Usage::Released);
const STEP: Operation = Operation::KeyboardBrightness(Direction::Decrease);
const PANEL: Operation = Operation::PanelStep {
    direction: Direction::Increase,
    press: true,
};
const BUFFER: usize = 512;

fn admitted(device: Device) -> RowStatus {
    RowStatus {
        device,
        primary: Some(PrimaryMode::FunctionKeys),
        driver_mode: DriverMode::Active,
        keyboard_brightness: true,
        display_usage: true,
        panel_step: true,
        host_row: false,
    }
}

/// `status` with no Fn reset so far.
fn published(status: Option<RowStatus>) -> Published {
    Published { resets: 0, status }
}

const ALL_OPERATIONS: [Operation; 9] = [
    Operation::KeyboardBrightness(Direction::Decrease),
    Operation::KeyboardBrightness(Direction::Increase),
    Operation::DisplayUsage(Usage::Released),
    Operation::DisplayUsage(Usage::Held(Direction::Decrease)),
    Operation::DisplayUsage(Usage::Held(Direction::Increase)),
    Operation::PanelStep {
        direction: Direction::Decrease,
        press: false,
    },
    Operation::PanelStep {
        direction: Direction::Increase,
        press: false,
    },
    Operation::PanelStep {
        direction: Direction::Decrease,
        press: true,
    },
    Operation::PanelStep {
        direction: Direction::Increase,
        press: true,
    },
];

fn panels() -> Vec<Outcome> {
    vec![
        Outcome::Panel(Panel::Changed(0)),
        Outcome::Panel(Panel::Changed(100)),
        Outcome::Panel(Panel::Changed(u8::MAX)),
        Outcome::Panel(Panel::Unchanged),
        Outcome::Panel(Panel::NotApplied),
    ]
}

fn outcomes() -> Vec<Outcome> {
    let mut all: Vec<Outcome> = (0..=4).map(Outcome::Answered).collect();
    all.extend([
        Outcome::Refused,
        Outcome::NotSent,
        Outcome::Uncertain,
        Outcome::Denied,
    ]);
    all.extend(panels());
    all
}

/// `future`, which a broken relay could leave waiting forever: a scripted
/// peer fails instead of hanging. The bound is past every relay timeout.
async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .expect("the other end did not answer in time")
}

// ---- Frames ----

#[test]
fn the_pipe_names_both_ends_of_one_helper_generation() {
    assert_eq!(
        super::pipe_name(4_012, 77),
        r"\\.\pipe\OpenBlade.FunctionRow.DriverRelay.v1.4012.77"
    );
    assert_ne!(super::pipe_name(1, 23), super::pipe_name(12, 3));
}

fn statuses() -> Vec<Option<RowStatus>> {
    let mut all = vec![None];
    for device in [Device::Rz09_0581, Device::Rz09_0528, Device::Rz09_0484] {
        for primary in [
            None,
            Some(PrimaryMode::FunctionKeys),
            Some(PrimaryMode::MultimediaKeys),
        ] {
            for driver_mode in [
                DriverMode::Unknown,
                DriverMode::Inactive,
                DriverMode::Active,
            ] {
                for bits in 0..16 {
                    all.push(Some(RowStatus {
                        device,
                        primary,
                        driver_mode,
                        keyboard_brightness: bits & 1 != 0,
                        display_usage: bits & 2 != 0,
                        panel_step: bits & 4 != 0,
                        host_row: bits & 8 != 0,
                    }));
                }
            }
        }
    }
    all
}

#[test]
fn every_message_round_trips_with_its_nonce() {
    let mut messages = vec![ToWorker::Hello];
    for status in statuses() {
        for resets in [0, 0x0506_0708, u32::MAX] {
            messages.push(ToWorker::Status {
                sequence: 0x0102_0304,
                published: Published { resets, status },
            });
        }
    }
    for outcome in outcomes() {
        messages.push(ToWorker::Reply {
            sequence: u32::MAX,
            outcome,
        });
    }
    for message in messages {
        let frame = message.encode(&NONCE);
        assert!(frame.as_bytes().len() <= FRAME_MAX);
        assert_eq!(ToWorker::decode(&frame), Ok((message, NONCE)));
        assert_eq!(Request::decode(&frame), Err(Malformed), "{message:?}");
    }
    for device in [Device::Rz09_0581, Device::Rz09_0528, Device::Rz09_0484] {
        for operation in ALL_OPERATIONS {
            let request = Request {
                sequence: 42,
                device,
                operation,
            };
            let frame = request.encode(&OTHER);
            assert_eq!(Request::decode(&frame), Ok((request, OTHER)));
            assert_eq!(ToWorker::decode(&frame), Err(Malformed));
        }
    }
}

/// A frame from raw bytes, through the reader.
async fn frame_of(bytes: &[u8]) -> std::io::Result<Frame> {
    let (mut near, mut far) = duplex(BUFFER);
    far.write_all(bytes).await.unwrap();
    drop(far);
    Reader::default().frame(&mut near).await
}

#[tokio::test]
async fn a_frame_outside_the_closed_set_is_malformed() {
    let request = Request {
        sequence: 1,
        device: Device::Rz09_0581,
        operation: PRESS,
    }
    .encode(&NONCE);
    let good = request.as_bytes().to_vec();
    assert!(Request::decode(&frame_of(&good).await.unwrap()).is_ok());
    let mutated = |index: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[index] = value;
        bytes
    };
    // Version (the one before the Fn resets, and a later one), kind, device
    // and both operation bytes.
    for (index, value) in [
        (1, 2),
        (1, 4),
        (2, 0x82),
        (23, 0),
        (23, 4),
        (24, 4),
        (25, 3),
    ] {
        let frame = frame_of(&mutated(index, value)).await.unwrap();
        assert_eq!(Request::decode(&frame), Err(Malformed), "{index}={value}");
    }
    // A longer body for the same kind.
    let mut longer = good.clone();
    longer[0] += 1;
    longer.push(0);
    assert_eq!(
        Request::decode(&frame_of(&longer).await.unwrap()),
        Err(Malformed)
    );
    // Lengths beyond the bound, or below the header, never reach a decoder.
    for length in [0u8, 17, FRAME_MAX as u8, u8::MAX] {
        let error = frame_of(&[length; 40]).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{length}");
    }
    // Defined fields of a reply and a status, out of range.
    let reply = ToWorker::Reply {
        sequence: 1,
        outcome: Outcome::Refused,
    }
    .encode(&NONCE);
    let mut bytes = reply.as_bytes().to_vec();
    bytes[24] = 1;
    assert_eq!(
        ToWorker::decode(&frame_of(&bytes).await.unwrap()),
        Err(Malformed)
    );
    // A panel answer of no change or no step carries no level.
    for code in [7, 8, 9] {
        let mut bytes = reply.as_bytes().to_vec();
        bytes[23] = code;
        bytes[24] = 1;
        assert_eq!(
            ToWorker::decode(&frame_of(&bytes).await.unwrap()),
            Err(Malformed),
            "{code}"
        );
    }
    // A panel step beyond its two flags.
    let panel = Request {
        sequence: 1,
        device: Device::Rz09_0581,
        operation: PANEL,
    }
    .encode(&NONCE);
    let mut bytes = panel.as_bytes().to_vec();
    assert_eq!(&bytes[24..26], [3, 3]);
    bytes[25] = 4;
    assert_eq!(
        Request::decode(&frame_of(&bytes).await.unwrap()),
        Err(Malformed)
    );
    let status = ToWorker::Status {
        sequence: 1,
        published: published(Some(admitted(Device::Rz09_0581))),
    }
    .encode(&NONCE);
    // Device, primary mode, Driver mode, and each undefined flag.
    for (index, value) in [
        (27, 4),
        (28, 3),
        (29, 3),
        (30, 1 << 4),
        (30, 1 << 5),
        (30, 1 << 6),
        (30, 1 << 7),
    ] {
        let mut bytes = status.as_bytes().to_vec();
        bytes[index] = value;
        assert_eq!(
            ToWorker::decode(&frame_of(&bytes).await.unwrap()),
            Err(Malformed),
            "{index}={value}"
        );
    }
}

#[tokio::test]
async fn the_reader_reassembles_split_and_joined_frames() {
    let first = ToWorker::Hello.encode(&NONCE);
    let second = ToWorker::Reply {
        sequence: 9,
        outcome: Outcome::Answered(APPLIED),
    }
    .encode(&NONCE);
    let mut joined = first.as_bytes().to_vec();
    joined.extend_from_slice(second.as_bytes());
    let (mut near, mut far) = duplex(BUFFER);
    let writer = tokio::spawn(async move {
        for byte in joined {
            far.write_all(&[byte]).await.unwrap();
            tokio::task::yield_now().await;
        }
    });
    let mut reader = Reader::default();
    assert_eq!(reader.frame(&mut near).await.unwrap(), first);
    assert_eq!(reader.frame(&mut near).await.unwrap(), second);
    bounded(writer).await.unwrap();
    let end = reader.frame(&mut near).await.unwrap_err();
    assert_eq!(end.kind(), std::io::ErrorKind::UnexpectedEof);
}

// ---- The Agent's endpoint ----

/// The Windows hook's classification of a display-brightness reply, spelled
/// out: the Service's Blocked and anything never sent are certainly not
/// submitted, Applied is confirmed, and anything else may have been.
fn certainly_unsent(outcome: Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Answered(BLOCKED) | Outcome::NotSent | Outcome::Denied
    )
}

#[test]
fn the_hold_follows_what_the_service_may_have_kept() {
    let device = Device::Rz09_0581;
    let owed = Hold::Owed(device);
    for hold in [Hold::Clear, owed, Hold::Doubtful] {
        for outcome in outcomes() {
            for operation in ALL_OPERATIONS {
                let after = hold.after(device, operation, outcome);
                let expected = match operation {
                    Operation::KeyboardBrightness(_) | Operation::PanelStep { .. } => hold,
                    Operation::DisplayUsage(Usage::Held(_)) => {
                        if certainly_unsent(outcome) {
                            hold
                        } else {
                            owed
                        }
                    }
                    Operation::DisplayUsage(Usage::Released) => {
                        if outcome == Outcome::Answered(APPLIED) {
                            Hold::Clear
                        } else if certainly_unsent(outcome) || hold == Hold::Clear {
                            hold
                        } else {
                            Hold::Doubtful
                        }
                    }
                };
                assert_eq!(after, expected, "{hold:?} {operation:?} {outcome:?}");
            }
        }
    }
    // The edges that matter most, spelled out.
    assert_eq!(
        Hold::Clear.after(device, PRESS, Outcome::Uncertain),
        owed,
        "an uncertain press is owed a release"
    );
    assert_eq!(
        owed.after(device, RELEASE, Outcome::Uncertain),
        Hold::Doubtful,
        "an uncertain release is never repeated"
    );
    for unsent in [Outcome::Answered(BLOCKED), Outcome::NotSent] {
        assert_eq!(
            owed.after(device, RELEASE, unsent),
            owed,
            "a release certainly not submitted stays owed"
        );
    }
}

#[test]
fn an_outcome_in_doubt_is_ambiguous() {
    for outcome in outcomes() {
        for operation in ALL_OPERATIONS {
            let expected = match operation {
                Operation::KeyboardBrightness(_) => {
                    matches!(outcome, Outcome::Uncertain | Outcome::Refused)
                }
                Operation::DisplayUsage(_) => {
                    outcome != Outcome::Answered(APPLIED) && !certainly_unsent(outcome)
                }
                // The Display endpoint's recovery record holds a step in doubt.
                Operation::PanelStep { .. } => false,
            };
            assert_eq!(
                endpoint::ambiguous(operation, outcome),
                expected,
                "{operation:?} {outcome:?}"
            );
        }
    }
}

#[test]
fn each_operation_becomes_the_hooks_own_typed_request() {
    use crate::session_native::function_row::Request as ServiceRequest;
    for (operation, request) in [
        (
            Operation::KeyboardBrightness(Direction::Decrease),
            ServiceRequest::KeyboardBrightness(ServiceDirection::Decrease),
        ),
        (
            Operation::KeyboardBrightness(Direction::Increase),
            ServiceRequest::KeyboardBrightness(ServiceDirection::Increase),
        ),
        (
            Operation::DisplayUsage(Usage::Released),
            ServiceRequest::DisplayUsage(DisplayBrightnessUsage::Released),
        ),
        (
            Operation::DisplayUsage(Usage::Held(Direction::Decrease)),
            ServiceRequest::DisplayUsage(DisplayBrightnessUsage::Held(ServiceDirection::Decrease)),
        ),
        (
            Operation::DisplayUsage(Usage::Held(Direction::Increase)),
            ServiceRequest::DisplayUsage(DisplayBrightnessUsage::Held(ServiceDirection::Increase)),
        ),
    ] {
        assert_eq!(endpoint::service_request(operation), Some(request));
    }
    // A panel step is the Agent's own, never a Service request.
    assert_eq!(endpoint::service_request(PANEL), None);
}

#[test]
fn a_panel_step_answers_what_the_hooks_route_did() {
    use openblade_platform_windows::function_row_hook::executor::EffectOutcome;
    for (route, panel) in [
        (EffectOutcome::Confirmed(42), Panel::Changed(42)),
        (EffectOutcome::NoOp, Panel::Unchanged),
        (EffectOutcome::Unsupported, Panel::NotApplied),
        (EffectOutcome::NotSubmitted, Panel::NotApplied),
        (EffectOutcome::PossiblySubmitted, Panel::NotApplied),
    ] {
        assert_eq!(endpoint::panel(route), panel, "{route:?}");
    }
}

#[test]
fn only_a_panel_step_takes_a_panel_answer() {
    for outcome in outcomes() {
        for operation in ALL_OPERATIONS {
            let panel_answer = matches!(outcome, Outcome::Panel(_));
            let panel_step = matches!(operation, Operation::PanelStep { .. });
            let either = matches!(
                outcome,
                Outcome::NotSent | Outcome::Uncertain | Outcome::Denied
            );
            assert_eq!(
                outcome.answers(operation),
                either || panel_answer == panel_step,
                "{operation:?} {outcome:?}"
            );
        }
    }
}

#[test]
fn an_owed_release_needs_only_no_other_devices_status() {
    let status = admitted(Device::Rz09_0581);
    assert!(endpoint::releases(Some(status), Device::Rz09_0581));
    assert!(endpoint::releases(
        Some(RowStatus {
            display_usage: false,
            ..status
        }),
        Device::Rz09_0581
    ));
    assert!(endpoint::releases(None, Device::Rz09_0581));
    assert!(!endpoint::releases(Some(status), Device::Rz09_0528));
}

#[test]
fn only_the_exact_device_and_an_offered_operation_are_admitted() {
    let status = admitted(Device::Rz09_0581);
    assert!(endpoint::admits(Some(status), Device::Rz09_0581, PRESS));
    assert!(endpoint::admits(Some(status), Device::Rz09_0581, STEP));
    assert!(!endpoint::admits(None, Device::Rz09_0581, STEP));
    assert!(!endpoint::admits(Some(status), Device::Rz09_0528, STEP));
    assert!(!endpoint::admits(Some(status), Device::Rz09_0484, RELEASE));
    let no_usage = RowStatus {
        display_usage: false,
        ..status
    };
    assert!(!endpoint::admits(
        Some(no_usage),
        Device::Rz09_0581,
        RELEASE
    ));
    assert!(endpoint::admits(Some(no_usage), Device::Rz09_0581, STEP));
    let no_step = RowStatus {
        keyboard_brightness: false,
        ..status
    };
    assert!(!endpoint::admits(Some(no_step), Device::Rz09_0581, STEP));
    assert!(endpoint::admits(Some(no_step), Device::Rz09_0581, PRESS));
    // A panel step needs the exact device only: the route answers for itself.
    let no_panel = RowStatus {
        panel_step: false,
        ..status
    };
    assert!(endpoint::admits(Some(no_panel), Device::Rz09_0581, PANEL));
    assert!(!endpoint::admits(Some(status), Device::Rz09_0528, PANEL));
    assert!(!endpoint::admits(None, Device::Rz09_0581, PANEL));
}

/// The Agent's Service, panel route and admission, scripted.
struct Service {
    status: Option<RowStatus>,
    outcomes: VecDeque<Outcome>,
    sent: Vec<Operation>,
    panels: VecDeque<Panel>,
    stepped: Vec<(Direction, bool)>,
}

impl Service {
    fn admitting(outcomes: &[Outcome]) -> Self {
        Self {
            status: Some(admitted(Device::Rz09_0581)),
            outcomes: outcomes.iter().copied().collect(),
            sent: Vec::new(),
            panels: VecDeque::new(),
            stepped: Vec::new(),
        }
    }
}

impl Port for Service {
    fn published(&self) -> Published {
        published(self.status)
    }

    async fn reset(&mut self) {
        std::future::pending().await
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        self.sent.push(operation);
        self.outcomes
            .pop_front()
            .unwrap_or(Outcome::Answered(APPLIED))
    }

    async fn step(&mut self, direction: Direction, press: bool) -> Panel {
        self.stepped.push((direction, press));
        self.panels.pop_front().unwrap_or(Panel::Changed(60))
    }
}

/// The worker's end of a connection, scripted by hand.
struct Worker {
    stream: DuplexStream,
    frames: Reader,
}

impl Worker {
    async fn next(&mut self) -> (ToWorker, Nonce) {
        let frame = bounded(self.frames.frame(&mut self.stream)).await.unwrap();
        ToWorker::decode(&frame).unwrap()
    }

    /// The hello's nonce.
    async fn greeted(&mut self) -> Nonce {
        let (hello, nonce) = self.next().await;
        assert_eq!(hello, ToWorker::Hello);
        nonce
    }

    async fn send(&mut self, nonce: &Nonce, sequence: u32, device: Device, operation: Operation) {
        let frame = Request {
            sequence,
            device,
            operation,
        }
        .encode(nonce);
        self.stream.write_all(frame.as_bytes()).await.unwrap();
    }

    /// The reply to `sequence`, past any status.
    async fn reply(&mut self, sequence: u32) -> Outcome {
        loop {
            match self.next().await {
                (ToWorker::Status { .. }, _) => {}
                (
                    ToWorker::Reply {
                        sequence: got,
                        outcome,
                    },
                    nonce,
                ) => {
                    assert_eq!((got, nonce), (sequence, NONCE));
                    return outcome;
                }
                other => panic!("{other:?}"),
            }
        }
    }

    /// Reads until the Agent ends the connection.
    async fn ended(mut self) {
        bounded(async { while self.frames.frame(&mut self.stream).await.is_ok() {} }).await;
    }
}

fn pair() -> (DuplexStream, Worker) {
    let (agent, worker) = duplex(BUFFER);
    (
        agent,
        Worker {
            stream: worker,
            frames: Reader::default(),
        },
    )
}

/// Serves one connection beside a worker script.
async fn serve<F: Future<Output = ()>>(
    endpoint: &mut Endpoint,
    service: &mut Service,
    script: impl FnOnce(Worker) -> F,
) -> (End, Reset) {
    let (agent, worker) = pair();
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            service,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        script(worker)
    );
    served
}

#[tokio::test]
async fn a_request_is_relayed_once_with_its_outcome() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(STORED), Outcome::Answered(APPLIED)]);
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        assert_eq!(nonce, NONCE);
        // The status follows the hello at once.
        assert_eq!(
            worker.next().await,
            (
                ToWorker::Status {
                    sequence: 1,
                    published: published(Some(admitted(Device::Rz09_0581)))
                },
                NONCE
            )
        );
        worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(1).await, Outcome::Answered(STORED));
        worker.send(&nonce, 2, Device::Rz09_0581, PRESS).await;
        assert_eq!(worker.reply(2).await, Outcome::Answered(APPLIED));
        worker.send(&nonce, 3, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(3).await, Outcome::Answered(APPLIED));
    })
    .await;
    assert_eq!(served, (End::Closed, Reset::NotOwed));
    assert_eq!(service.sent, [STEP, PRESS, RELEASE]);
    assert_eq!(endpoint.hold(), Hold::Clear);
}

#[tokio::test]
async fn a_request_for_another_device_or_unoffered_is_denied_unsent() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    service.status = Some(RowStatus {
        keyboard_brightness: false,
        ..admitted(Device::Rz09_0581)
    });
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0528, PRESS).await;
        assert_eq!(worker.reply(1).await, Outcome::Denied);
        worker.send(&nonce, 2, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(2).await, Outcome::Denied);
    })
    .await;
    assert_eq!(served, (End::Closed, Reset::NotOwed));
    assert!(service.sent.is_empty());
}

#[tokio::test]
async fn a_stale_nonce_ends_the_connection_unanswered() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        worker.greeted().await;
        worker.send(&OTHER, 1, Device::Rz09_0581, PRESS).await;
        worker.ended().await;
    })
    .await;
    assert_eq!(served, (End::StaleNonce, Reset::NotOwed));
    assert!(service.sent.is_empty());
}

#[tokio::test]
async fn a_duplicated_or_replayed_request_ends_the_connection_unsent() {
    for replayed in [1u32, 0, 3] {
        let mut endpoint = Endpoint::default();
        let mut service = Service::admitting(&[]);
        let served = serve(&mut endpoint, &mut service, async |mut worker| {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
            assert_eq!(worker.reply(1).await, Outcome::Answered(APPLIED));
            worker.send(&nonce, replayed, Device::Rz09_0581, STEP).await;
            worker.ended().await;
        })
        .await;
        assert_eq!(served, (End::OutOfSequence, Reset::NotOwed), "{replayed}");
        assert_eq!(service.sent, [STEP], "{replayed}");
    }
}

#[tokio::test]
async fn a_malformed_frame_ends_the_connection() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        worker.greeted().await;
        // A status frame is not a request.
        let frame = ToWorker::Hello.encode(&NONCE);
        worker.stream.write_all(frame.as_bytes()).await.unwrap();
        worker.ended().await;
    })
    .await;
    assert_eq!(served, (End::Malformed, Reset::NotOwed));
}

#[tokio::test]
async fn a_lost_channel_mid_request_leaves_the_agent_one_release() {
    let mut endpoint = Endpoint::default();
    // The press may have been applied; the worker dies before the reply.
    let mut service = Service::admitting(&[Outcome::Uncertain, Outcome::Answered(APPLIED)]);
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
        drop(worker);
    })
    .await;
    assert_eq!(served, (End::Closed, Reset::Released));
    assert_eq!(service.sent, [PRESS, RELEASE]);
    assert_eq!(endpoint.hold(), Hold::Clear);
    // The next connection's end owes nothing more.
    let served = serve(&mut endpoint, &mut service, async |worker| drop(worker)).await;
    assert_eq!(served, (End::Closed, Reset::NotOwed));
    assert_eq!(service.sent, [PRESS, RELEASE]);
}

#[tokio::test]
async fn an_uncertain_press_then_worker_death_resets_exactly_once() {
    // An applied or possibly submitted reset is the only one.
    for (reset, expected, hold) in [
        (Outcome::Answered(APPLIED), Reset::Released, Hold::Clear),
        (
            Outcome::Uncertain,
            Reset::Unconfirmed(Outcome::Uncertain),
            Hold::Doubtful,
        ),
        (
            Outcome::Refused,
            Reset::Unconfirmed(Outcome::Refused),
            Hold::Doubtful,
        ),
        (
            Outcome::Answered(FAILED),
            Reset::Unconfirmed(Outcome::Answered(FAILED)),
            Hold::Doubtful,
        ),
    ] {
        let mut endpoint = Endpoint::default();
        let mut service = Service::admitting(&[Outcome::Uncertain, reset]);
        let served = serve(&mut endpoint, &mut service, async |mut worker| {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            assert_eq!(worker.reply(1).await, Outcome::Uncertain);
        })
        .await;
        assert_eq!(served, (End::Closed, expected), "{reset:?}");
        assert_eq!(service.sent, [PRESS, RELEASE], "{reset:?}");
        assert_eq!(endpoint.hold(), hold, "{reset:?}");
        // Whatever came of it, it is never sent again.
        let served = serve(&mut endpoint, &mut service, async |worker| drop(worker)).await;
        assert_eq!(served.1, Reset::NotOwed, "{reset:?}");
        assert_eq!(service.sent.len(), 2, "{reset:?}");
    }
}

#[tokio::test]
async fn a_reset_certainly_not_submitted_stays_owed_and_is_tried_again() {
    for unsent in [Outcome::NotSent, Outcome::Answered(BLOCKED)] {
        let mut endpoint = Endpoint::default();
        let mut service = Service::admitting(&[
            Outcome::Answered(APPLIED),
            unsent,
            Outcome::Answered(APPLIED),
        ]);
        let served = serve(&mut endpoint, &mut service, async |mut worker| {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
        })
        .await;
        assert_eq!(served, (End::Closed, Reset::Lost(unsent)), "{unsent:?}");
        assert_eq!(endpoint.hold(), Hold::Owed(Device::Rz09_0581));
        // The next connection's end tries it again, and only until applied.
        let served = serve(&mut endpoint, &mut service, async |worker| drop(worker)).await;
        assert_eq!(served.1, Reset::Released, "{unsent:?}");
        let served = serve(&mut endpoint, &mut service, async |worker| drop(worker)).await;
        assert_eq!(served.1, Reset::NotOwed, "{unsent:?}");
        assert_eq!(service.sent, [PRESS, RELEASE, RELEASE], "{unsent:?}");
        assert_eq!(endpoint.latched(), None, "{unsent:?}");
    }
}

#[tokio::test]
async fn a_release_in_doubt_is_never_sent_again_and_one_unadmitted_waits() {
    // The worker's own release was uncertain: the Agent does not repeat it.
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED), Outcome::Uncertain]);
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
        worker.reply(1).await;
        worker.send(&nonce, 2, Device::Rz09_0581, RELEASE).await;
        worker.reply(2).await;
        // Nor does the latched endpoint take the worker's second try.
        worker.send(&nonce, 3, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(3).await, Outcome::Denied);
    })
    .await;
    assert_eq!(served, (End::Closed, Reset::NotOwed));
    assert_eq!(service.sent, [PRESS, RELEASE]);
    assert_eq!(endpoint.hold(), Hold::Doubtful);
    assert_eq!(endpoint.latched(), Some(Outcome::Uncertain));

    // The admission moved to another device before the loss: nothing is
    // sent, and the release waits for a status that does not name another.
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED)]);
    let (agent, mut worker) = pair();
    let mut port = Withdrawing(&mut service, false);
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut port,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        async move {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
        }
    );
    assert_eq!(served, (End::Closed, Reset::NotAdmitted));
    assert_eq!(service.sent, [PRESS]);
    assert_eq!(endpoint.hold(), Hold::Owed(Device::Rz09_0581));
    let served = serve(&mut endpoint, &mut service, async |worker| drop(worker)).await;
    assert_eq!(served.1, Reset::Released);
    assert_eq!(service.sent, [PRESS, RELEASE]);
}

#[tokio::test]
async fn an_ambiguous_outcome_latches_the_endpoint_for_every_connection() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Uncertain, Outcome::Answered(APPLIED)]);
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
        assert_eq!(worker.reply(1).await, Outcome::Uncertain);
        // Nothing but the owed release.
        worker.send(&nonce, 2, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(2).await, Outcome::Denied);
        worker.send(&nonce, 3, Device::Rz09_0581, PRESS).await;
        assert_eq!(worker.reply(3).await, Outcome::Denied);
        worker.send(&nonce, 4, Device::Rz09_0528, RELEASE).await;
        assert_eq!(worker.reply(4).await, Outcome::Denied);
        worker.send(&nonce, 5, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(5).await, Outcome::Answered(APPLIED));
        // Released, it is owed nothing more.
        worker.send(&nonce, 6, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(6).await, Outcome::Denied);
    })
    .await;
    // A worker the helper restarts finds the endpoint still latched.
    let served = serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(1).await, Outcome::Denied);
        worker.send(&nonce, 2, Device::Rz09_0581, PRESS).await;
        assert_eq!(worker.reply(2).await, Outcome::Denied);
    })
    .await;
    assert_eq!(served, (End::Closed, Reset::NotOwed));
    assert_eq!(service.sent, [PRESS, RELEASE]);
    assert_eq!(endpoint.latched(), Some(Outcome::Uncertain));
}

#[tokio::test]
async fn a_keyboard_step_in_doubt_latches_and_a_certain_answer_does_not() {
    for (first, latched) in [
        (Outcome::Uncertain, true),
        (Outcome::Refused, true),
        (Outcome::Answered(FAILED), false),
        (Outcome::Answered(BLOCKED), false),
        (Outcome::NotSent, false),
    ] {
        let mut endpoint = Endpoint::default();
        let mut service = Service::admitting(&[first]);
        serve(&mut endpoint, &mut service, async |mut worker| {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
            assert_eq!(worker.reply(1).await, first);
            worker.send(&nonce, 2, Device::Rz09_0581, STEP).await;
            let second = worker.reply(2).await;
            assert_eq!(second == Outcome::Denied, latched, "{first:?}");
        })
        .await;
        assert_eq!(endpoint.latched(), latched.then_some(first), "{first:?}");
        assert_eq!(service.sent.len(), if latched { 1 } else { 2 }, "{first:?}");
    }
    // A press the Service blocked submitted nothing either.
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(BLOCKED)]);
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
        worker.reply(1).await;
        worker.send(&nonce, 2, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(2).await, Outcome::Answered(APPLIED));
    })
    .await;
    assert_eq!(endpoint.latched(), None);
}

/// A Service whose admission is withdrawn after the first send.
struct Withdrawing<'a>(&'a mut Service, bool);

impl Port for Withdrawing<'_> {
    fn published(&self) -> Published {
        published(self.0.status.map(|status| RowStatus {
            device: if self.1 {
                Device::Rz09_0528
            } else {
                status.device
            },
            ..status
        }))
    }

    async fn reset(&mut self) {
        std::future::pending().await
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        self.1 = true;
        self.0.send(operation).await
    }

    async fn step(&mut self, direction: Direction, press: bool) -> Panel {
        self.0.step(direction, press).await
    }
}

#[tokio::test]
async fn a_stop_while_a_press_is_held_settles_it() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    let (agent, mut worker) = pair();
    let (stop, mut stopped) = watch::channel(false);
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut service,
            async move {
                let _ = stopped.wait_for(|stop| *stop).await;
            },
            super::PERIOD,
            |_| {}
        ),
        async {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
            stop.send_replace(true);
        }
    );
    assert_eq!(served, (End::Stopped, Reset::Released));
    assert_eq!(service.sent, [PRESS, RELEASE]);
}

#[tokio::test]
async fn a_stop_ends_a_connection_whose_worker_stopped_reading() {
    // Room for the hello and one status: the next write waits.
    let (agent, _worker) = duplex(64);
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    let (stop, mut stopped) = watch::channel(false);
    let serving = endpoint.serve(
        agent,
        NONCE,
        &mut service,
        async move {
            let _ = stopped.wait_for(|stop| *stop).await;
        },
        Duration::from_millis(1),
        |_| {},
    );
    tokio::pin!(serving);
    // The statuses fill the stream until the Agent's write waits.
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut serving)
            .await
            .is_err()
    );
    stop.send_replace(true);
    assert_eq!(bounded(serving).await, (End::Stopped, Reset::NotOwed));
}

/// Connections handed out in order, each marked own or refused.
struct Clients {
    queue: VecDeque<(DuplexStream, bool)>,
    nonces: VecDeque<Nonce>,
}

impl Listener for Clients {
    type Stream = DuplexStream;

    async fn accept(&mut self) -> std::io::Result<(DuplexStream, bool)> {
        match self.queue.pop_front() {
            Some(next) => Ok(next),
            None => std::future::pending().await,
        }
    }

    fn nonce(&mut self) -> std::io::Result<Nonce> {
        Ok(self.nonces.pop_front().unwrap())
    }
}

#[tokio::test]
async fn a_refused_peer_is_dropped_and_the_own_worker_served() {
    let (stranger_agent, stranger) = duplex(BUFFER);
    let (own_agent_side, own) = pair();
    let mut clients = Clients {
        queue: VecDeque::from([(stranger_agent, false), (own_agent_side, true)]),
        nonces: VecDeque::from([NONCE]),
    };
    let mut service = Service::admitting(&[]);
    let mut endpoint = Endpoint::default();
    let (stop, stopped) = watch::channel(false);
    let mut notices = Vec::new();
    let (result, ()) = tokio::join!(
        endpoint::run(
            &mut clients,
            &mut service,
            &mut endpoint,
            stopped,
            super::PERIOD,
            |notice| notices.push(notice)
        ),
        async {
            // The stranger hears nothing at all.
            let mut stranger = stranger;
            let mut byte = [0u8; 1];
            use tokio::io::AsyncReadExt as _;
            assert_eq!(bounded(stranger.read(&mut byte)).await.unwrap(), 0);
            let mut own = own;
            let nonce = own.greeted().await;
            own.send(&nonce, 1, Device::Rz09_0581, STEP).await;
            assert_eq!(own.reply(1).await, Outcome::Answered(APPLIED));
            stop.send_replace(true);
            own.ended().await;
        }
    );
    result.unwrap();
    assert_eq!(
        notices,
        [
            Notice::PeerRefused,
            Notice::Ended(End::Stopped, Reset::NotOwed)
        ]
    );
    assert_eq!(service.sent, [STEP]);
}

#[tokio::test]
async fn after_an_agent_restart_the_old_nonce_is_stale() {
    // The first Agent's connection.
    let mut service = Service::admitting(&[]);
    let mut endpoint = Endpoint::default();
    serve(&mut endpoint, &mut service, async |mut worker| {
        worker.greeted().await;
    })
    .await;
    // A new Agent greets with its own nonce; the old one is refused.
    let mut restarted = Endpoint::default();
    let (agent, mut worker) = pair();
    let (served, ()) = tokio::join!(
        restarted.serve(
            agent,
            OTHER,
            &mut service,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        async {
            assert_eq!(worker.greeted().await, OTHER);
            worker.send(&NONCE, 1, Device::Rz09_0581, PRESS).await;
            worker.ended().await;
        }
    );
    assert_eq!(served, (End::StaleNonce, Reset::NotOwed));
    assert!(service.sent.is_empty());
}

#[tokio::test]
async fn the_relay_reports_its_latch_once() {
    let (first_agent, mut first) = pair();
    let (second_agent, mut second) = pair();
    let mut clients = Clients {
        queue: VecDeque::from([(first_agent, true), (second_agent, true)]),
        nonces: VecDeque::from([NONCE, NONCE]),
    };
    let mut service = Service::admitting(&[Outcome::Uncertain]);
    let mut endpoint = Endpoint::default();
    let (stop, stopped) = watch::channel(false);
    let notices = RefCell::new(Vec::new());
    let (result, ()) = tokio::join!(
        endpoint::run(
            &mut clients,
            &mut service,
            &mut endpoint,
            stopped,
            super::PERIOD,
            |notice| notices.borrow_mut().push(notice)
        ),
        async {
            let nonce = first.greeted().await;
            first.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            assert_eq!(first.reply(1).await, Outcome::Uncertain);
            // Reported as it is set, while the connection is still open.
            assert_eq!(*notices.borrow(), [Notice::Latched(Outcome::Uncertain)]);
            drop(first);
            let nonce = second.greeted().await;
            second.send(&nonce, 1, Device::Rz09_0581, STEP).await;
            assert_eq!(second.reply(1).await, Outcome::Denied);
            stop.send_replace(true);
            second.ended().await;
        }
    );
    result.unwrap();
    assert_eq!(
        notices.into_inner(),
        [
            Notice::Latched(Outcome::Uncertain),
            Notice::Ended(End::Closed, Reset::Released),
            Notice::Ended(End::Stopped, Reset::NotOwed),
        ]
    );
    assert_eq!(service.sent, [PRESS, RELEASE]);
}

#[tokio::test]
async fn a_stop_between_workers_tries_the_owed_release_once_more() {
    let (agent, mut worker) = pair();
    let mut clients = Clients {
        queue: VecDeque::from([(agent, true)]),
        nonces: VecDeque::from([NONCE]),
    };
    // The press applies; the loss reset is blocked and stays owed.
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED), Outcome::Answered(BLOCKED)]);
    let mut endpoint = Endpoint::default();
    let (stop, stopped) = watch::channel(false);
    let mut notices = Vec::new();
    let (result, ()) = tokio::join!(
        endpoint::run(
            &mut clients,
            &mut service,
            &mut endpoint,
            stopped,
            super::PERIOD,
            |notice| notices.push(notice)
        ),
        async {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
            drop(worker);
            // The relay settles the loss, then waits for the next worker.
            tokio::time::sleep(Duration::from_millis(100)).await;
            stop.send_replace(true);
        }
    );
    result.unwrap();
    assert_eq!(
        notices,
        [
            Notice::Ended(End::Closed, Reset::Lost(Outcome::Answered(BLOCKED))),
            Notice::Settled(Reset::Released),
        ]
    );
    assert_eq!(service.sent, [PRESS, RELEASE, RELEASE]);
    assert_eq!(endpoint.hold(), Hold::Clear);
}

/// Hands out one connection, then fails.
struct OneThenFails(Option<DuplexStream>);

impl Listener for OneThenFails {
    type Stream = DuplexStream;

    async fn accept(&mut self) -> io::Result<(DuplexStream, bool)> {
        self.0
            .take()
            .map(|stream| (stream, true))
            .ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }

    fn nonce(&mut self) -> io::Result<Nonce> {
        Ok(NONCE)
    }
}

#[tokio::test]
async fn a_failed_accept_tries_the_owed_release_once_more() {
    let (agent, mut worker) = pair();
    let mut listener = OneThenFails(Some(agent));
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED), Outcome::NotSent]);
    let mut endpoint = Endpoint::default();
    let (_stop, stopped) = watch::channel(false);
    let mut notices = Vec::new();
    let (result, ()) = bounded(async {
        tokio::join!(
            endpoint::run(
                &mut listener,
                &mut service,
                &mut endpoint,
                stopped,
                super::PERIOD,
                |notice| notices.push(notice)
            ),
            async {
                let nonce = worker.greeted().await;
                worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
                worker.reply(1).await;
                drop(worker);
            }
        )
    })
    .await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(
        notices,
        [
            Notice::Ended(End::Closed, Reset::Lost(Outcome::NotSent)),
            Notice::Settled(Reset::Released),
        ]
    );
    assert_eq!(service.sent, [PRESS, RELEASE, RELEASE]);
}

#[tokio::test]
async fn a_stop_with_nothing_owed_settles_nothing() {
    let (agent, mut worker) = pair();
    let mut clients = Clients {
        queue: VecDeque::from([(agent, true)]),
        nonces: VecDeque::from([NONCE]),
    };
    let mut service = Service::admitting(&[]);
    let mut endpoint = Endpoint::default();
    let (stop, stopped) = watch::channel(false);
    let mut notices = Vec::new();
    let (result, ()) = tokio::join!(
        endpoint::run(
            &mut clients,
            &mut service,
            &mut endpoint,
            stopped,
            super::PERIOD,
            |notice| notices.push(notice)
        ),
        async {
            worker.greeted().await;
            drop(worker);
            tokio::time::sleep(Duration::from_millis(100)).await;
            stop.send_replace(true);
        }
    );
    result.unwrap();
    assert_eq!(notices, [Notice::Ended(End::Closed, Reset::NotOwed)]);
    assert!(service.sent.is_empty());
}

// ---- The bound after a stop ----

/// A Service whose exchanges each take `delay`, and which records whether
/// the relay's cancel flag was up as each began and as it ended.
struct Slow {
    service: Service,
    delay: Duration,
    canceled: Arc<AtomicBool>,
    seen: Vec<(bool, bool)>,
    started: Option<mpsc::Sender<()>>,
}

impl Slow {
    fn new(outcomes: &[Outcome], delay: Duration) -> (Self, Arc<AtomicBool>) {
        let canceled = Arc::new(AtomicBool::new(false));
        let slow = Self {
            service: Service::admitting(outcomes),
            delay,
            canceled: Arc::clone(&canceled),
            seen: Vec::new(),
            started: None,
        };
        (slow, canceled)
    }
}

impl Port for Slow {
    fn published(&self) -> Published {
        self.service.published()
    }

    async fn reset(&mut self) {
        std::future::pending().await
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        self.wait().await;
        self.service.send(operation).await
    }

    async fn step(&mut self, direction: Direction, press: bool) -> Panel {
        self.wait().await;
        self.service.step(direction, press).await
    }
}

impl Slow {
    /// Records the cancel flag as the exchange begins and ends.
    async fn wait(&mut self) {
        let began = self.canceled.load(Acquire);
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        tokio::time::sleep(self.delay).await;
        self.seen.push((began, self.canceled.load(Acquire)));
    }
}

/// The finished port's record: what it sent and the cancel flag each time.
type Record = Arc<Mutex<(Vec<Operation>, Vec<(bool, bool)>)>>;

#[test]
fn a_stop_cancels_the_exchange_in_flight_and_lets_no_other_follow() {
    let (handle, fence) = fence::fence();
    let (started, began) = mpsc::channel();
    let record: Record = Arc::default();
    let kept = Arc::clone(&record);
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let (mut slow, canceled) = Slow::new(&[], Duration::from_millis(200));
            slow.started = Some(started);
            let mut port = fence.port(slow, canceled);
            let outcomes = [port.send(RELEASE).await, port.send(RELEASE).await];
            assert_eq!(outcomes, [Outcome::Answered(APPLIED), Outcome::NotSent]);
            let slow = port.into_inner();
            *kept.lock().unwrap() = (slow.service.sent.clone(), slow.seen.clone());
        });
    });
    began.recv().unwrap();
    assert_eq!(handle.stop(Duration::from_secs(5)), Finish::Finished);
    thread.join().unwrap();
    // The release went out once: not canceled as it began, and canceled by
    // the stop before it ended.
    assert_eq!(
        *record.lock().unwrap(),
        (vec![RELEASE], vec![(false, true)])
    );
}

#[tokio::test]
async fn a_port_stopped_before_it_sends_runs_one_canceled_exchange() {
    let (handle, fence) = fence::fence();
    let (slow, canceled) = Slow::new(&[], Duration::ZERO);
    let mut port = fence.port(slow, canceled);
    drop(handle);
    assert_eq!(port.send(PRESS).await, Outcome::Answered(APPLIED));
    assert_eq!(port.send(RELEASE).await, Outcome::NotSent);
    let slow = port.into_inner();
    assert_eq!(
        (slow.service.sent, slow.seen),
        (vec![PRESS], vec![(true, true)])
    );
}

#[tokio::test]
async fn an_unstopped_port_sends_each_request_uncanceled() {
    let (_handle, fence) = fence::fence();
    let (slow, canceled) = Slow::new(&[], Duration::ZERO);
    let mut port = fence.port(slow, canceled);
    for operation in [PRESS, RELEASE, STEP] {
        assert_eq!(port.send(operation).await, Outcome::Answered(APPLIED));
    }
    let slow = port.into_inner();
    assert_eq!(slow.service.sent, [PRESS, RELEASE, STEP]);
    assert_eq!(slow.seen, [(false, false); 3]);
}

#[test]
fn a_relay_thread_that_outlives_the_wait_is_retired() {
    let (handle, fence) = fence::fence();
    let (resume, resumed) = mpsc::channel::<()>();
    let thread = std::thread::spawn(move || {
        let (slow, canceled) = Slow::new(&[], Duration::ZERO);
        let mut port = fence.port(slow, canceled);
        // Held past the handle's wait.
        resumed.recv().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let outcome = runtime.block_on(port.send(RELEASE));
        (outcome, port.into_inner().service.sent)
    });
    assert_eq!(handle.stop(Duration::from_millis(50)), Finish::Retired);
    resume.send(()).unwrap();
    assert_eq!(thread.join().unwrap(), (Outcome::NotSent, Vec::new()));
}

#[test]
fn stopping_a_relay_waits_for_its_thread() {
    let (handle, fence) = fence::fence();
    let done = Arc::new(AtomicBool::new(false));
    let marked = Arc::clone(&done);
    let thread = std::thread::spawn(move || {
        let _fence = fence;
        std::thread::sleep(Duration::from_millis(100));
        marked.store(true, std::sync::atomic::Ordering::Release);
    });
    assert_eq!(handle.stop(Duration::from_secs(5)), Finish::Finished);
    assert!(done.load(Acquire), "the thread ended first");
    thread.join().unwrap();
}

#[test]
fn the_wait_covers_one_exchange_under_stop() {
    use crate::session_native::{
        function_row::STOP_REPLY_GRACE, service_client::REPORT_CONNECT_BUDGET,
    };
    assert!(
        FINISH > REPORT_CONNECT_BUDGET + STOP_REPLY_GRACE,
        "{FINISH:?}"
    );
}

/// The worker's release and then the settle's own, each as slow as a
/// connect that runs out its budget: only the first runs after the stop.
#[tokio::test(start_paused = true)]
async fn one_stop_is_followed_by_one_exchange() {
    let (agent, mut worker) = pair();
    let (handle, fence) = fence::fence();
    let stop = fence.stopped();
    let (slow, canceled) = Slow::new(
        &[
            Outcome::Answered(APPLIED),
            Outcome::NotSent,
            Outcome::NotSent,
        ],
        Duration::from_secs(2),
    );
    let mut port = fence.port(slow, canceled);
    let mut endpoint = Endpoint::default();
    let stopped_at = std::cell::Cell::new(None);
    let mut handle = Some(handle);
    let served = {
        let mut watched = stop.clone();
        let serving = endpoint.serve(
            agent,
            NONCE,
            &mut port,
            async move {
                let _ = watched.wait_for(|stop| *stop).await;
            },
            super::PERIOD,
            |_| {},
        );
        let script = async {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
            worker.send(&nonce, 2, Device::Rz09_0581, RELEASE).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            stopped_at.set(Some(tokio::time::Instant::now()));
            // The Agent's drop of the relay, without its blocking wait.
            drop(handle.take());
            std::future::pending::<()>().await;
        };
        tokio::pin!(serving, script);
        tokio::select! {
            served = &mut serving => served,
            () = &mut script => unreachable!(),
        }
    };
    let after = tokio::time::Instant::now() - stopped_at.get().unwrap();
    assert_eq!(
        served,
        (End::Stopped, Reset::Lost(Outcome::NotSent)),
        "{after:?}"
    );
    assert!(after < Duration::from_secs(3), "{after:?}");
    let slow = port.into_inner();
    assert_eq!(slow.service.sent, [PRESS, RELEASE]);
}

// ---- The worker's client ----

/// The Agent's end of a connection, scripted by hand.
struct Agent {
    stream: DuplexStream,
    frames: Reader,
    nonce: Nonce,
}

impl Agent {
    async fn push(&mut self, message: ToWorker) {
        self.push_as(message, self.nonce).await;
    }

    async fn push_as(&mut self, message: ToWorker, nonce: Nonce) {
        self.stream
            .write_all(message.encode(&nonce).as_bytes())
            .await
            .unwrap();
    }

    async fn request(&mut self) -> Request {
        let frame = bounded(self.frames.frame(&mut self.stream)).await.unwrap();
        let (request, nonce) = Request::decode(&frame).unwrap();
        assert_eq!(nonce, self.nonce);
        request
    }
}

/// A client connection for the RZ09-0581 on its own thread's runtime, and
/// the Agent's end of it, greeted.
async fn connected() -> (
    Client,
    std::sync::Arc<Shared>,
    tokio::task::JoinHandle<ClientEnd>,
    Agent,
) {
    let (worker_side, agent_side) = duplex(BUFFER);
    let (client, requests) = Client::channel();
    let shared = std::sync::Arc::new(Shared::new(Instant::now()));
    let task_shared = std::sync::Arc::clone(&shared);
    let task = tokio::spawn(async move {
        client::run(worker_side, requests, &task_shared, Device::Rz09_0581).await
    });
    let mut agent = Agent {
        stream: agent_side,
        frames: Reader::default(),
        nonce: NONCE,
    };
    agent.push(ToWorker::Hello).await;
    (client, shared, task, agent)
}

/// One blocking request from a pool thread.
fn request(client: &Client, operation: Operation) -> tokio::task::JoinHandle<Outcome> {
    let client = client.clone();
    tokio::task::spawn_blocking(move || client.request(operation))
}

#[tokio::test]
async fn a_request_gets_its_own_reply() {
    let (client, shared, task, mut agent) = connected().await;
    let pending = request(&client, PRESS);
    let sent = agent.request().await;
    assert_eq!(
        sent,
        Request {
            sequence: 1,
            device: Device::Rz09_0581,
            operation: PRESS
        }
    );
    // A status between the request and its reply is taken.
    agent
        .push(ToWorker::Status {
            sequence: 1,
            published: published(Some(admitted(Device::Rz09_0581))),
        })
        .await;
    agent
        .push(ToWorker::Reply {
            sequence: 1,
            outcome: Outcome::Answered(BLOCKED),
        })
        .await;
    assert_eq!(bounded(pending).await.unwrap(), Outcome::Answered(BLOCKED));
    assert_eq!(
        shared.status(Instant::now()),
        Some(admitted(Device::Rz09_0581))
    );
    let pending = request(&client, RELEASE);
    assert_eq!(agent.request().await.sequence, 2);
    agent
        .push(ToWorker::Reply {
            sequence: 2,
            outcome: Outcome::Answered(APPLIED),
        })
        .await;
    assert_eq!(bounded(pending).await.unwrap(), Outcome::Answered(APPLIED));
    drop(client);
    assert_eq!(bounded(task).await.unwrap(), ClientEnd::Stopped);
    assert_eq!(shared.end(), Some(ClientEnd::Stopped));
}

#[tokio::test]
async fn a_lost_channel_mid_request_is_uncertain_and_never_replayed() {
    let (client, shared, task, mut agent) = connected().await;
    agent
        .push(ToWorker::Status {
            sequence: 1,
            published: published(Some(admitted(Device::Rz09_0581))),
        })
        .await;
    let pending = request(&client, PRESS);
    agent.request().await;
    drop(agent);
    assert_eq!(bounded(pending).await.unwrap(), Outcome::Uncertain);
    assert_eq!(bounded(task).await.unwrap(), ClientEnd::Closed);
    // The connection is gone: nothing more is written, and the status is
    // unknown at once.
    assert_eq!(
        bounded(request(&client, RELEASE)).await.unwrap(),
        Outcome::NotSent
    );
    assert_eq!(shared.status(Instant::now()), None);
    assert_eq!(shared.end(), Some(ClientEnd::Closed));
}

#[tokio::test]
async fn a_full_queue_refuses_unsent() {
    // No connection serves the queue: the first request takes its one slot.
    let (client, requests) = Client::channel();
    let waiting = request(&client, STEP);
    while requests.is_empty() {
        tokio::task::yield_now().await;
    }
    // Refused at once, not queued behind it.
    let refused = tokio::time::timeout(Duration::from_secs(5), request(&client, PRESS))
        .await
        .expect("a full queue answers at once");
    assert_eq!(refused.unwrap(), Outcome::NotSent);
    drop(requests);
    // The queued request was never written either.
    assert_eq!(bounded(waiting).await.unwrap(), Outcome::NotSent);
}

#[tokio::test]
async fn a_reply_with_a_stale_nonce_or_another_number_is_uncertain() {
    for (nonce, sequence, end) in [
        (OTHER, 1, ClientEnd::StaleNonce),
        (NONCE, 2, ClientEnd::OutOfSequence),
        (NONCE, 0, ClientEnd::OutOfSequence),
    ] {
        let (client, _shared, task, mut agent) = connected().await;
        let pending = request(&client, PRESS);
        agent.request().await;
        agent
            .push_as(
                ToWorker::Reply {
                    sequence,
                    outcome: Outcome::Answered(APPLIED),
                },
                nonce,
            )
            .await;
        assert_eq!(
            bounded(pending).await.unwrap(),
            Outcome::Uncertain,
            "{end:?}"
        );
        assert_eq!(bounded(task).await.unwrap(), end);
        assert_eq!(
            bounded(request(&client, RELEASE)).await.unwrap(),
            Outcome::NotSent
        );
    }
}

#[tokio::test]
async fn an_unsolicited_or_replayed_frame_ends_the_connection() {
    let status = |sequence| ToWorker::Status {
        sequence,
        published: published(Some(admitted(Device::Rz09_0581))),
    };
    let reply = ToWorker::Reply {
        sequence: 1,
        outcome: Outcome::Answered(APPLIED),
    };
    for (frames, end) in [
        (vec![(reply, NONCE)], ClientEnd::Malformed),
        (vec![(ToWorker::Hello, NONCE)], ClientEnd::Malformed),
        (vec![(status(1), OTHER)], ClientEnd::StaleNonce),
        (
            vec![(status(2), NONCE), (status(2), NONCE)],
            ClientEnd::OutOfSequence,
        ),
        (
            vec![(status(2), NONCE), (status(1), NONCE)],
            ClientEnd::OutOfSequence,
        ),
    ] {
        let (client, shared, task, mut agent) = connected().await;
        for (frame, nonce) in frames {
            agent.push_as(frame, nonce).await;
        }
        assert_eq!(bounded(task).await.unwrap(), end);
        assert_eq!(shared.end(), Some(end));
        drop(client);
    }
}

#[tokio::test(start_paused = true)]
async fn a_status_ages_out_after_its_lease() {
    let (_client, shared, _task, mut agent) = connected().await;
    agent
        .push(ToWorker::Status {
            sequence: 1,
            published: published(Some(admitted(Device::Rz09_0528))),
        })
        .await;
    // Let the connection take it.
    tokio::time::sleep(Duration::from_millis(1)).await;
    let arrived = tokio::time::Instant::now().into_std();
    assert_eq!(shared.status(arrived), Some(admitted(Device::Rz09_0528)));
    assert_eq!(shared.status(arrived + LEASE), None);
    // A status the Agent no longer admits replaces it at once.
    agent
        .push(ToWorker::Status {
            sequence: 2,
            published: published(None),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert_eq!(shared.status(tokio::time::Instant::now().into_std()), None);
}

#[tokio::test(start_paused = true)]
async fn a_missing_hello_or_reply_times_out() {
    let (worker_side, _agent_side) = duplex(BUFFER);
    let (_client, requests) = Client::channel();
    let shared = Shared::new(Instant::now());
    let end = bounded(client::run(
        worker_side,
        requests,
        &shared,
        Device::Rz09_0581,
    ))
    .await;
    assert_eq!(end, ClientEnd::TimedOut);

    let (client, shared, task, mut agent) = connected().await;
    let (outcome, sent) = tokio::join!(client.request_async(PRESS), agent.request());
    assert_eq!(sent.operation, PRESS);
    assert_eq!(outcome, Outcome::Uncertain);
    assert_eq!(bounded(task).await.unwrap(), ClientEnd::TimedOut);
    assert_eq!(shared.end(), Some(ClientEnd::TimedOut));
}

#[tokio::test]
async fn a_second_hello_from_a_restarted_agent_ends_the_connection() {
    let (client, _shared, task, mut agent) = connected().await;
    agent.nonce = OTHER;
    agent.push(ToWorker::Hello).await;
    assert_eq!(bounded(task).await.unwrap(), ClientEnd::Malformed);
    assert_eq!(
        bounded(request(&client, PRESS)).await.unwrap(),
        Outcome::NotSent
    );
}

/// Reads from the Agent and fails every write.
struct Unwritable(DuplexStream);

impl AsyncRead for Unwritable {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(context, buffer)
    }
}

impl AsyncWrite for Unwritable {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_failed_write_is_uncertain_and_ends_the_connection() {
    let (worker_side, agent_side) = duplex(BUFFER);
    let (client, requests) = Client::channel();
    let shared = Shared::new(Instant::now());
    let mut agent = Agent {
        stream: agent_side,
        frames: Reader::default(),
        nonce: NONCE,
    };
    agent.push(ToWorker::Hello).await;
    let (outcome, end) = bounded(async {
        tokio::join!(
            client.request_async(PRESS),
            client::run(
                Unwritable(worker_side),
                requests,
                &shared,
                Device::Rz09_0581
            )
        )
    })
    .await;
    assert_eq!((outcome, end), (Outcome::Uncertain, ClientEnd::Closed));
    assert_eq!(client.request_async(RELEASE).await, Outcome::NotSent);
}

#[tokio::test(start_paused = true)]
async fn a_status_holds_its_lease_on_a_connection_months_old() {
    let (_client, shared, _task, mut agent) = connected().await;
    for (sequence, days) in [(1, 49), (2, 1), (3, 10)] {
        tokio::time::advance(Duration::from_secs(days * 24 * 3600)).await;
        agent
            .push(ToWorker::Status {
                sequence,
                published: published(Some(admitted(Device::Rz09_0581))),
            })
            .await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        let now = tokio::time::Instant::now().into_std();
        assert_eq!(
            shared.status(now),
            Some(admitted(Device::Rz09_0581)),
            "{sequence}"
        );
        assert_eq!(shared.status(now + LEASE), None, "{sequence}");
    }
}

#[test]
fn a_status_word_round_trips_and_names_no_device_without_one() {
    for status in statuses().into_iter().flatten() {
        assert_eq!(client::unpack(client::pack(status)), Some(status));
    }
    let word = client::pack(admitted(Device::Rz09_0581));
    assert_eq!(client::unpack(word & !3), None);
    assert_eq!(client::unpack(0), None);
}

/// The real client against the real endpoint at the production cadence, on
/// the paused clock.
#[tokio::test(start_paused = true)]
async fn the_real_ends_keep_the_status_and_relay_each_request() {
    let (agent_side, worker_side) = duplex(BUFFER);
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    let (client, requests) = Client::channel();
    let shared = std::sync::Arc::new(Shared::new(tokio::time::Instant::now().into_std()));
    let task_shared = std::sync::Arc::clone(&shared);
    let worker = tokio::spawn(async move {
        client::run(worker_side, requests, &task_shared, Device::Rz09_0581).await
    });
    let (stop, mut stopped) = watch::channel(false);
    let agent = endpoint.serve(
        agent_side,
        NONCE,
        &mut service,
        async move {
            let _ = stopped.wait_for(|stop| *stop).await;
        },
        super::PERIOD,
        |_| {},
    );
    let script = async {
        // Five leases: the status never lapses while the Agent pushes.
        for sample in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let now = tokio::time::Instant::now().into_std();
            assert_eq!(
                shared.status(now),
                Some(admitted(Device::Rz09_0581)),
                "{sample}"
            );
            assert_eq!(shared.end(), None, "{sample}");
        }
        for operation in [STEP, PRESS, RELEASE] {
            assert_eq!(
                client.request_async(operation).await,
                Outcome::Answered(APPLIED)
            );
        }
        stop.send_replace(true);
    };
    let (served, ()) = tokio::join!(agent, script);
    assert_eq!(served, (End::Stopped, Reset::NotOwed));
    assert_eq!(service.sent, [STEP, PRESS, RELEASE]);
    drop(client);
    assert_eq!(bounded(worker).await.unwrap(), ClientEnd::Closed);
}

// ---- The Agent's pipe ----

/// A pipe name of this test run's own.
fn test_pipe(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!(
        r"\\.\pipe\OpenBlade.Test.FunctionRowRelay.{}.{tag}.{nanos:x}",
        std::process::id()
    )
}

#[test]
fn the_pipe_is_created_inside_the_relay_threads_own_runtime() {
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    let path = test_pipe("serve");
    // A plain thread, as the Agent's relay runs on.
    let served = std::thread::spawn(move || {
        server::serve_on_this_thread(path.clone(), async move |mut instances| {
            let client = ClientOptions::new()
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&path)?;
            let connection = instances.next().await?;
            connection.connect().await?;
            assert!(
                instances.authorize(&connection),
                "the client is this process"
            );
            drop(client);
            Ok(())
        })
    })
    .join()
    .expect("the relay thread does not panic");
    served.unwrap();
}

#[test]
fn a_second_relay_for_the_same_helper_is_refused() {
    let path = test_pipe("held");
    let first_path = path.clone();
    let (created, ready) = std::sync::mpsc::channel();
    let (finished, done) = std::sync::mpsc::channel::<()>();
    let first = std::thread::spawn(move || {
        server::serve_on_this_thread(first_path, async move |_instances| {
            created.send(()).unwrap();
            let _ = done.recv();
            Ok(())
        })
    });
    ready.recv().unwrap();
    let second =
        std::thread::spawn(move || server::serve_on_this_thread(path, async |_instances| Ok(())))
            .join()
            .expect("the second relay thread does not panic");
    finished.send(()).unwrap();
    first
        .join()
        .expect("the first relay thread does not panic")
        .unwrap();
    assert!(second.is_err());
}

/// Each worker connection takes the next instance, as a helper's restarted
/// workers do.
#[test]
fn the_pipe_serves_connections_one_after_another() {
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    let path = test_pipe("rounds");
    let served = std::thread::spawn(move || {
        server::serve_on_this_thread(path.clone(), async move |mut instances| {
            for round in 0..3 {
                let connection = instances.next().await?;
                let client = ClientOptions::new()
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(&path)?;
                connection.connect().await?;
                assert!(instances.authorize(&connection), "round {round}");
                drop(connection);
                drop(client);
            }
            Ok(())
        })
    })
    .join()
    .expect("the relay thread does not panic");
    served.unwrap();
}

/// A worker that keeps its end open after the Agent closed its own: the
/// next instance waits for it instead of failing.
#[test]
fn the_next_instance_waits_for_a_lingering_client() {
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    let path = test_pipe("linger");
    let served = std::thread::spawn(move || {
        server::serve_on_this_thread(path.clone(), async move |mut instances| {
            let connection = instances.next().await?;
            let client = ClientOptions::new()
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(&path)?;
            connection.connect().await?;
            drop(connection);
            let linger = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                drop(client);
            });
            let started = std::time::Instant::now();
            let second = instances.next().await?;
            let waited = started.elapsed();
            assert!(waited < Duration::from_millis(1900), "{waited:?}");
            drop(second);
            bounded(linger).await.unwrap();
            Ok(())
        })
    })
    .join()
    .expect("the relay thread does not panic");
    served.unwrap();
}

#[test]
fn a_panicking_relay_thread_becomes_an_error() {
    let error = server::unwound(|| panic!("a scripted panic")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(server::unwound(|| Ok(())).is_ok());
}

// ---- Peers ----

const AGENT: u32 = 100;
const SUPERVISOR: u32 = 200;
const WORKER: u32 = 300;
const IMAGE: &str = r"C:\Program Files\OpenBlade\OpenBlade.SessionAgent.exe";

fn process(id: u32, parent: u32, created: u64) -> Facts {
    Facts {
        id,
        parent: Some(parent),
        created: Some(created),
        running: true,
        session: Some(1),
        image: Some(IMAGE.to_owned()),
        user: Some("S-1-5-21-1".to_owned()),
    }
}

fn own() -> Own<'static> {
    Own {
        session: Some(1),
        image: Some(IMAGE),
        user: Some("S-1-5-21-1"),
    }
}

/// Every single-field change of a trusted peer.
fn variants(base: &Facts) -> Vec<(&'static str, Facts)> {
    vec![
        (
            "stopped",
            Facts {
                running: false,
                ..base.clone()
            },
        ),
        (
            "session",
            Facts {
                session: Some(2),
                ..base.clone()
            },
        ),
        (
            "no session",
            Facts {
                session: None,
                ..base.clone()
            },
        ),
        (
            "image",
            Facts {
                image: Some(r"C:\Other.exe".to_owned()),
                ..base.clone()
            },
        ),
        (
            "no image",
            Facts {
                image: None,
                ..base.clone()
            },
        ),
        (
            "user",
            Facts {
                user: Some("S-1-5-21-2".to_owned()),
                ..base.clone()
            },
        ),
        (
            "no user",
            Facts {
                user: None,
                ..base.clone()
            },
        ),
        (
            "no start time",
            Facts {
                created: None,
                ..base.clone()
            },
        ),
    ]
}

#[test]
fn the_agent_accepts_only_its_own_supervisors_worker() {
    let supervisor = process(SUPERVISOR, AGENT, 1_000);
    let worker = process(WORKER, SUPERVISOR, 1_000);
    assert!(own_worker(&worker, &supervisor, own()));
    // The image compares as a path, ignoring case.
    let upper = Facts {
        image: Some(IMAGE.to_uppercase()),
        ..worker.clone()
    };
    assert!(own_worker(&upper, &supervisor, own()));
    for (name, worker) in variants(&worker) {
        assert!(!own_worker(&worker, &supervisor, own()), "worker {name}");
    }
    for (name, supervisor) in variants(&supervisor) {
        assert!(
            !own_worker(&worker, &supervisor, own()),
            "supervisor {name}"
        );
    }
    // Another parent, the supervisor itself, a start before the supervisor.
    assert!(!own_worker(
        &process(WORKER, AGENT, 1_000),
        &supervisor,
        own()
    ));
    assert!(!own_worker(&supervisor, &supervisor, own()));
    assert!(!own_worker(
        &process(WORKER, SUPERVISOR, 999),
        &supervisor,
        own()
    ));
    assert!(!own_worker(
        &Facts {
            parent: None,
            ..worker.clone()
        },
        &supervisor,
        own()
    ));
}

#[test]
fn the_worker_accepts_only_its_supervisors_agent() {
    let agent = process(AGENT, 1, 1_000);
    let supervisor = process(SUPERVISOR, AGENT, 1_000);
    assert!(own_agent(AGENT, &agent, &supervisor, own()));
    // Another server, another parent, an Agent that started after the
    // supervisor (a reused id).
    assert!(!own_agent(AGENT + 1, &agent, &supervisor, own()));
    assert!(!own_agent(
        AGENT,
        &agent,
        &process(SUPERVISOR, AGENT + 1, 1_000),
        own()
    ));
    assert!(!own_agent(
        AGENT,
        &process(AGENT, 1, 1_001),
        &supervisor,
        own()
    ));
    assert!(!own_agent(
        AGENT,
        &agent,
        &Facts {
            created: None,
            ..supervisor.clone()
        },
        own()
    ));
    for (name, agent) in variants(&agent) {
        assert!(
            !own_agent(AGENT, &agent, &supervisor, own()),
            "agent {name}"
        );
    }
}

// ---- The Fn resets ----

/// A Service whose Agent resets its Fn input: `resets` counts them, and one
/// more happens while each request runs.
struct Resetting {
    status: Option<RowStatus>,
    resets: watch::Receiver<u32>,
    during: Option<watch::Sender<u32>>,
}

impl Port for Resetting {
    fn published(&self) -> Published {
        Published {
            resets: *self.resets.borrow(),
            status: self.status,
        }
    }

    async fn reset(&mut self) {
        if self.resets.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    async fn send(&mut self, _: Operation) -> Outcome {
        if let Some(resets) = &self.during {
            resets.send_modify(|resets| *resets += 1);
        }
        Outcome::Answered(APPLIED)
    }

    async fn step(&mut self, _: Direction, _: bool) -> Panel {
        Panel::Changed(60)
    }
}

/// The count pushed next, and whether a status came with it.
async fn pushed(worker: &mut Worker) -> (u32, u32, bool) {
    match worker.next().await {
        (
            ToWorker::Status {
                sequence,
                published,
            },
            NONCE,
        ) => (sequence, published.resets, published.status.is_some()),
        other => panic!("{other:?}"),
    }
}

/// Serves `port` with no periodic push after the first, so every other
/// status in `script` is one a reset caused.
async fn pushing<F: Future<Output = ()>>(mut port: Resetting, script: impl FnOnce(Worker) -> F) {
    let (agent, worker) = pair();
    let mut endpoint = Endpoint::default();
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut port,
            std::future::pending(),
            Duration::from_secs(3600),
            |_| {}
        ),
        script(worker)
    );
    assert_eq!(served, (End::Closed, Reset::NotOwed));
}

#[tokio::test]
async fn a_reset_is_pushed_at_once_and_a_run_of_them_by_its_count() {
    let (count, resets) = watch::channel(7);
    let port = Resetting {
        status: Some(admitted(Device::Rz09_0484)),
        resets,
        during: None,
    };
    pushing(port, async move |mut worker| {
        worker.greeted().await;
        // The resets before this connection are in its first status.
        assert_eq!(pushed(&mut worker).await, (1, 7, true));
        count.send_replace(8);
        assert_eq!(pushed(&mut worker).await, (2, 8, true));
        // The worker sees that some were missed, never how many it was sent.
        count.send_replace(9);
        count.send_replace(10);
        assert_eq!(pushed(&mut worker).await, (3, 10, true));
        // The count goes round.
        count.send_replace(u32::MAX);
        assert_eq!(pushed(&mut worker).await, (4, u32::MAX, true));
        count.send_replace(0);
        assert_eq!(pushed(&mut worker).await, (5, 0, true));
    })
    .await;
}

#[tokio::test]
async fn a_reset_with_no_status_left_is_still_pushed() {
    let (count, resets) = watch::channel(0);
    let port = Resetting {
        status: None,
        resets,
        during: None,
    };
    pushing(port, async move |mut worker| {
        worker.greeted().await;
        assert_eq!(pushed(&mut worker).await, (1, 0, false));
        count.send_replace(1);
        assert_eq!(pushed(&mut worker).await, (2, 1, false));
    })
    .await;
}

#[tokio::test]
async fn a_reset_during_a_request_follows_its_reply_before_the_next_request() {
    let (count, resets) = watch::channel(0);
    let port = Resetting {
        status: Some(admitted(Device::Rz09_0581)),
        resets,
        during: Some(count),
    };
    pushing(port, async move |mut worker| {
        let nonce = worker.greeted().await;
        assert_eq!(pushed(&mut worker).await, (1, 0, true));
        // Both requests wait in the pipe before the first is answered.
        worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
        worker.send(&nonce, 2, Device::Rz09_0581, STEP).await;
        for sequence in [1, 2] {
            let (reply, _) = worker.next().await;
            assert_eq!(
                reply,
                ToWorker::Reply {
                    sequence,
                    outcome: Outcome::Answered(APPLIED)
                }
            );
            assert_eq!(pushed(&mut worker).await, (sequence + 1, sequence, true));
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_worker_keeps_the_count_of_a_status_of_none_and_after_the_lease() {
    let (_client, shared, _task, mut agent) = connected().await;
    assert_eq!(shared.resets(), 0);
    for (sequence, resets, status) in [
        (1, 3, Some(admitted(Device::Rz09_0581))),
        (2, 4, None),
        (3, 4, Some(admitted(Device::Rz09_0581))),
    ] {
        agent
            .push(ToWorker::Status {
                sequence,
                published: Published { resets, status },
            })
            .await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(shared.resets(), resets, "{sequence}");
        assert_eq!(shared.latest(), status, "{sequence}");
    }
    tokio::time::sleep(LEASE).await;
    assert_eq!(shared.status(tokio::time::Instant::now().into_std()), None);
    assert_eq!(shared.resets(), 4);
}

/// Each count off the wire against the count before it: a moved one releases
/// the worker's shared Fn, also when it wrapped, was one of a run or came
/// without a status, and a repeated one leaves the held Fn alone.
#[tokio::test(start_paused = true)]
async fn only_a_moved_count_releases_the_worker_s_shared_fn() {
    use crate::session_native::keyboard_driver::row::observer::{Lease, report_key};
    use openblade_platform_windows::reactive_input::{Event, Hid, Report};

    let (_client, shared, _task, mut agent) = connected().await;
    let device = Device::Rz09_0581;
    let lease = Lease::new(
        std::sync::Arc::clone(&shared),
        device,
        std::sync::Arc::new(Instant::now),
    );
    let (key, generation) = report_key(&lease);
    let some = Some(admitted(device));
    for (sequence, resets, status, held) in [
        (1, 0, some, true),
        (2, u32::MAX - 2, some, false),
        (3, u32::MAX - 2, some, true),
        (4, u32::MAX, some, false),
        (5, u32::MAX, None, true),
        (6, 0, None, false),
        (7, 0, some, true),
        (8, 1, some, false),
    ] {
        key.observe(
            generation,
            &Event::Hid(Hid {
                device,
                handle: 1,
                report: Report::new(&[0x04, 0x0A, 0x00]),
            }),
        );
        agent
            .push(ToWorker::Status {
                sequence,
                published: Published { resets, status },
            })
            .await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(key.read(), Some(held), "{sequence}");
    }
}

/// No reader pairs a status with the Fn from before its reset.
#[test]
fn a_reset_is_heard_before_its_status_is_readable() {
    let epoch = Instant::now();
    let shared = std::sync::Arc::new(Shared::new(epoch));
    let heard = std::sync::Arc::new(Mutex::new(Vec::new()));
    let (record, weak) = (
        std::sync::Arc::clone(&heard),
        std::sync::Arc::downgrade(&shared),
    );
    shared.on_reset(Box::new(move || {
        let shared = weak.upgrade().unwrap();
        record
            .lock()
            .unwrap()
            .push((shared.resets(), shared.latest()));
    }));
    let status = Some(admitted(Device::Rz09_0581));
    shared.publish(Published { resets: 1, status }, epoch + LEASE);
    assert_eq!(*heard.lock().unwrap(), [(1, None)]);
    assert_eq!(shared.latest(), status);
}

// ---- Panel steps and the owed release ----

/// A Service whose admission becomes `then` after its first send.
struct Shifting<'a> {
    service: &'a mut Service,
    shifted: bool,
    then: Option<RowStatus>,
}

impl Port for Shifting<'_> {
    fn published(&self) -> Published {
        published(if self.shifted {
            self.then
        } else {
            self.service.status
        })
    }

    async fn reset(&mut self) {
        std::future::pending().await
    }

    async fn send(&mut self, operation: Operation) -> Outcome {
        self.shifted = true;
        self.service.send(operation).await
    }

    async fn step(&mut self, direction: Direction, press: bool) -> Panel {
        self.service.step(direction, press).await
    }
}

/// A press the Service applied, then the worker's release once the Agent's
/// status became `then`, then the worker's loss; what was sent, the reply
/// to the release, and the reset.
async fn release_after(
    then: Option<RowStatus>,
    press: Outcome,
) -> (Vec<Operation>, Outcome, Reset) {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[press]);
    let mut port = Shifting {
        service: &mut service,
        shifted: false,
        then,
    };
    let (agent, mut worker) = pair();
    let (served, released) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut port,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        async move {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
            worker.send(&nonce, 2, Device::Rz09_0581, RELEASE).await;
            worker.reply(2).await
        }
    );
    (service.sent, released, served.1)
}

#[tokio::test]
async fn the_owed_release_goes_out_whatever_the_status_says_of_the_usage() {
    let usage_dropped = RowStatus {
        display_usage: false,
        ..admitted(Device::Rz09_0581)
    };
    // The flag dropped mid-hold, or the Agent's status lapsed: the release
    // still reaches the Service, as managed and the hook send it.
    for then in [Some(usage_dropped), None] {
        let (sent, released, reset) = release_after(then, Outcome::Answered(APPLIED)).await;
        assert_eq!(sent, [PRESS, RELEASE], "{then:?}");
        assert_eq!(released, Outcome::Answered(APPLIED), "{then:?}");
        assert_eq!(reset, Reset::NotOwed, "{then:?}");
    }
    // Also on a latched endpoint: it is the release the latch still takes.
    let (sent, released, _) = release_after(None, Outcome::Uncertain).await;
    assert_eq!(sent, [PRESS, RELEASE]);
    assert_eq!(released, Outcome::Answered(APPLIED));
}

#[tokio::test]
async fn a_status_of_another_device_denies_the_owed_release_and_it_stays_owed() {
    let other = Some(admitted(Device::Rz09_0528));
    let (sent, released, reset) = release_after(other, Outcome::Answered(APPLIED)).await;
    assert_eq!(sent, [PRESS]);
    assert_eq!(released, Outcome::Denied);
    assert_eq!(reset, Reset::NotAdmitted);
}

#[tokio::test]
async fn a_release_not_owed_keeps_the_usage_gate() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    service.status = Some(RowStatus {
        display_usage: false,
        ..admitted(Device::Rz09_0581)
    });
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(1).await, Outcome::Denied);
    })
    .await;
    service.status = None;
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, RELEASE).await;
        assert_eq!(worker.reply(1).await, Outcome::Denied);
    })
    .await;
    assert!(service.sent.is_empty());
}

#[tokio::test]
async fn a_lost_worker_s_owed_release_settles_without_a_status() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED)]);
    let mut port = Shifting {
        service: &mut service,
        shifted: false,
        then: None,
    };
    let (agent, mut worker) = pair();
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut port,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        async move {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
        }
    );
    assert_eq!(served, (End::Closed, Reset::Released));
    assert_eq!(service.sent, [PRESS, RELEASE]);
}

#[tokio::test]
async fn a_panel_step_runs_on_the_agent_s_route_and_never_latches() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[]);
    service.status = Some(RowStatus {
        display_usage: false,
        panel_step: false,
        ..admitted(Device::Rz09_0581)
    });
    service.panels = [Panel::Changed(61), Panel::NotApplied, Panel::Unchanged].into();
    let repeat = Operation::PanelStep {
        direction: Direction::Increase,
        press: false,
    };
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, PANEL).await;
        assert_eq!(worker.reply(1).await, Outcome::Panel(Panel::Changed(61)));
        // A refused or doubtful step is the Display endpoint's to hold.
        worker.send(&nonce, 2, Device::Rz09_0581, repeat).await;
        assert_eq!(worker.reply(2).await, Outcome::Panel(Panel::NotApplied));
        worker.send(&nonce, 3, Device::Rz09_0581, repeat).await;
        assert_eq!(worker.reply(3).await, Outcome::Panel(Panel::Unchanged));
        // Another device's step is denied unrun.
        worker.send(&nonce, 4, Device::Rz09_0528, PANEL).await;
        assert_eq!(worker.reply(4).await, Outcome::Denied);
    })
    .await;
    assert_eq!(
        service.stepped,
        [
            (Direction::Increase, true),
            (Direction::Increase, false),
            (Direction::Increase, false)
        ]
    );
    assert!(service.sent.is_empty());
    assert_eq!(endpoint.latched(), None);
    assert_eq!(endpoint.hold(), Hold::Clear);
}

#[tokio::test]
async fn a_latched_endpoint_denies_a_panel_step() {
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Uncertain]);
    serve(&mut endpoint, &mut service, async |mut worker| {
        let nonce = worker.greeted().await;
        worker.send(&nonce, 1, Device::Rz09_0581, STEP).await;
        assert_eq!(worker.reply(1).await, Outcome::Uncertain);
        worker.send(&nonce, 2, Device::Rz09_0581, PANEL).await;
        assert_eq!(worker.reply(2).await, Outcome::Denied);
    })
    .await;
    assert!(service.stepped.is_empty());
}

#[tokio::test]
async fn a_port_stopped_before_it_steps_runs_one_canceled_step() {
    let (handle, fence) = fence::fence();
    let (slow, canceled) = Slow::new(&[], Duration::ZERO);
    let mut port = fence.port(slow, canceled);
    drop(handle);
    // The route reads the flag and submits nothing; no exchange follows.
    assert_eq!(
        port.step(Direction::Decrease, true).await,
        Panel::Changed(60)
    );
    assert_eq!(
        port.step(Direction::Decrease, false).await,
        Panel::NotApplied
    );
    assert_eq!(port.send(RELEASE).await, Outcome::NotSent);
    let slow = port.into_inner();
    assert_eq!(slow.service.stepped, [(Direction::Decrease, true)]);
    assert_eq!(slow.seen, [(true, true)]);
}

#[tokio::test]
async fn a_reply_of_the_other_kind_is_uncertain_and_ends_the_connection() {
    for (operation, outcome) in [
        (PRESS, Outcome::Panel(Panel::Changed(5))),
        (PANEL, Outcome::Answered(APPLIED)),
        (PANEL, Outcome::Refused),
    ] {
        let (client, shared, task, mut agent) = connected().await;
        let pending = request(&client, operation);
        assert_eq!(agent.request().await.operation, operation);
        agent
            .push(ToWorker::Reply {
                sequence: 1,
                outcome,
            })
            .await;
        assert_eq!(bounded(pending).await.unwrap(), Outcome::Uncertain);
        assert_eq!(bounded(task).await.unwrap(), ClientEnd::Malformed);
        assert_eq!(shared.end(), Some(ClientEnd::Malformed));
    }
    // The matching kind is taken.
    let (client, _shared, _task, mut agent) = connected().await;
    let pending = request(&client, PANEL);
    agent.request().await;
    agent
        .push(ToWorker::Reply {
            sequence: 1,
            outcome: Outcome::Panel(Panel::Unchanged),
        })
        .await;
    assert_eq!(
        bounded(pending).await.unwrap(),
        Outcome::Panel(Panel::Unchanged)
    );
}

#[test]
fn the_last_pushed_status_outlives_its_lease_until_a_status_of_none() {
    let epoch = Instant::now();
    let shared = Shared::new(epoch);
    assert_eq!(shared.latest(), None);
    let status = admitted(Device::Rz09_0528);
    shared.lease(Some(status), epoch + LEASE);
    assert_eq!(shared.status(epoch + LEASE), None);
    assert_eq!(shared.latest(), Some(status));
    shared.lease(None, epoch + LEASE * 2);
    assert_eq!(shared.latest(), None);
    shared.lease(Some(status), epoch + LEASE);
    shared.close(ClientEnd::Closed);
    assert_eq!(shared.latest(), None);
}

/// The finished port's record: what it stepped and the cancel flag each time.
type StepRecord = Arc<Mutex<(Vec<(Direction, bool)>, Vec<(bool, bool)>)>>;

#[test]
fn a_stop_mid_step_cancels_the_route_before_it_submits() {
    let (handle, fence) = fence::fence();
    let (started, began) = mpsc::channel();
    let record: StepRecord = Arc::default();
    let kept = Arc::clone(&record);
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let (mut slow, canceled) = Slow::new(&[], Duration::from_millis(200));
            slow.started = Some(started);
            let mut port = fence.port(slow, canceled);
            assert_eq!(
                port.step(Direction::Increase, true).await,
                Panel::Changed(60)
            );
            assert_eq!(port.send(RELEASE).await, Outcome::NotSent);
            let slow = port.into_inner();
            *kept.lock().unwrap() = (slow.service.stepped.clone(), slow.seen.clone());
        });
    });
    began.recv().unwrap();
    assert_eq!(handle.stop(Duration::from_secs(5)), Finish::Finished);
    thread.join().unwrap();
    // Not canceled as the step began; the stop set the route's cancel flag
    // before it ended, which a step still waiting for the gate obeys.
    assert_eq!(
        *record.lock().unwrap(),
        (vec![(Direction::Increase, true)], vec![(false, true)])
    );
}

#[tokio::test]
async fn a_release_for_another_device_is_not_the_one_owed() {
    // The RZ09-0581's press is owed a release. With no status, a release
    // naming the RZ09-0528 is not that debt: it keeps the usage gate.
    let mut endpoint = Endpoint::default();
    let mut service = Service::admitting(&[Outcome::Answered(APPLIED)]);
    let mut port = Shifting {
        service: &mut service,
        shifted: false,
        then: None,
    };
    let (agent, mut worker) = pair();
    let (served, ()) = tokio::join!(
        endpoint.serve(
            agent,
            NONCE,
            &mut port,
            std::future::pending(),
            super::PERIOD,
            |_| {}
        ),
        async move {
            let nonce = worker.greeted().await;
            worker.send(&nonce, 1, Device::Rz09_0581, PRESS).await;
            worker.reply(1).await;
            worker.send(&nonce, 2, Device::Rz09_0528, RELEASE).await;
            assert_eq!(worker.reply(2).await, Outcome::Denied);
        }
    );
    // The RZ09-0581's own release still settles it.
    assert_eq!(served, (End::Closed, Reset::Released));
    assert_eq!(service.sent, [PRESS, RELEASE]);
}
