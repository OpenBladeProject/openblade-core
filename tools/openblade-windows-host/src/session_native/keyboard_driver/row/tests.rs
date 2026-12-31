//! The driver worker's function-row parts over injected relays, input and
//! clocks: managed vectors from the real `FunctionRowInputPump`,
//! `FunctionRowActionExecutor` and `FunctionRowDriverActionGuard`, then the
//! relay failures managed has no counterpart for.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use openblade_domain::function_row::{Action, Device, Event, Phase, PrimaryMode};
use openblade_platform_windows::{
    function_row_hook::executor::{Leftover, MediaEffect, RELEASE_RETRY},
    key_input::{Inject, Sent, Sequence},
    reactive_input::{Event as InputEvent, Hid, Key, Report, Reset},
    snap_tap::driver::{
        delivery::{DEADLINE, MINIMUM_PUMPS, Tracker, feed},
        protocol::Stroke,
    },
};

use super::{
    actions::{Actions, Leased, Relay},
    observer::{
        Clock, FnKey, Lease, RowObserver, SourceEnd, blade18_input, feed_input, fn_input, opened,
        report_key,
    },
    pump::ThreadPump,
    queue::{Queue, Work},
};
use crate::session_native::{
    function_row::media_sequence,
    keyboard_driver::{
        context::{ActionGuard, Context, Observer, Outcome, Pump, STOP_STEP_BOUND},
        relay::{
            client::{Client, End, Shared},
            wire::{self, DriverMode, Operation, Outcome as Answer, Panel, RowStatus},
        },
        worker::FunctionRow,
    },
};

mod blade18;

const VECTORS: &str = include_str!("../../../../tests/data/function-row-driver-pump-vectors.txt");
const CONTEXT_VECTORS: &str =
    include_str!("../../../../tests/data/function-row-driver-context-vectors.txt");
/// Every wait in these tests ends by this bound, so a regression fails.
const WAIT: Duration = Duration::from_secs(10);
const APPLIED: u8 = 1;
const STORED: u8 = 0;
const BLOCKED: u8 = 2;
const FAILED: u8 = 3;

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> + '_ {
    rows_of(VECTORS, kind)
}

fn rows_of<'a>(
    vectors: &'static str,
    kind: &'a str,
) -> impl Iterator<Item = Vec<&'static str>> + 'a {
    vectors.lines().filter_map(move |line| {
        let fields: Vec<&str> = line.split(' ').collect();
        (fields[0] == kind).then(|| fields[1..].to_vec())
    })
}

// The managed recording.

fn queue_event(code: u8) -> Event {
    Event {
        scan_code: if code.is_ascii_uppercase() {
            0x41
        } else {
            0x42
        },
        action: Action::VolumeUp,
        phase: match code.to_ascii_uppercase() {
            b'D' => Phase::Down,
            b'R' => Phase::Repeat,
            _ => Phase::Up,
        },
    }
}

fn queue_code(work: Work) -> char {
    match work {
        Work::Reset => 'x',
        Work::Execute(event) => {
            let code = match event.phase {
                Phase::Down => 'D',
                Phase::Repeat => 'R',
                Phase::Up => 'U',
            };
            if event.scan_code == 0x41 {
                code
            } else {
                code.to_ascii_lowercase()
            }
        }
    }
}

/// The pump's thread as the recording observed it: idle work starts at
/// once, and a completion starts the next.
struct QueueRun {
    queue: Queue,
    in_flight: bool,
    log: String,
}

impl QueueRun {
    fn start(&mut self) {
        if !self.in_flight
            && let Some(work) = self.queue.next()
        {
            self.log.push(queue_code(work));
            self.in_flight = true;
        }
    }
}

#[test]
fn the_queue_matches_managed_function_row_input_pump() {
    let mut count = 0;
    for row in rows("queue") {
        let (ops, expected_results, expected_log) = (row[0], row[1], row[2]);
        let mut run = QueueRun {
            queue: Queue::new(2),
            in_flight: false,
            log: String::new(),
        };
        let mut results = String::new();
        let mut closed = false;
        for op in ops.bytes() {
            match op {
                b'c' => {
                    run.in_flight = false;
                    results.push('-');
                }
                b'x' => {
                    run.queue.reset();
                    results.push('-');
                }
                b'z' => {
                    if !std::mem::replace(&mut closed, true) {
                        run.queue.close();
                    }
                    results.push('-');
                }
                _ => results.push(if run.queue.try_enqueue(queue_event(op)) {
                    '1'
                } else {
                    '0'
                }),
            }
            run.start();
        }
        run.log.push('|');
        if !closed {
            run.queue.close();
        }
        run.start();
        while run.in_flight {
            run.in_flight = false;
            run.start();
        }
        assert!(run.queue.done(), "{ops}");
        assert_eq!(
            (results.as_str(), run.log.as_str()),
            (expected_results, expected_log),
            "{ops}"
        );
        count += 1;
    }
    assert_eq!(count, 7380);
}

/// What the fakes saw, in managed's call names.
type Calls = Arc<Mutex<Vec<String>>>;

fn take(calls: &Calls) -> Vec<String> {
    std::mem::take(&mut *calls.lock().unwrap_or_else(PoisonError::into_inner))
}

struct RelayState {
    answers: Mutex<VecDeque<Answer>>,
    /// Every request after the relay was lost is not sent.
    lost: Mutex<bool>,
    /// The next request waits for this before it answers.
    gate: Mutex<Option<Receiver<()>>>,
    /// The leased status the actions read.
    status: Mutex<Option<RowStatus>>,
    /// Each panel step's press flag, in order.
    presses: Mutex<Vec<bool>>,
    /// The next panel step waits for this before it answers.
    step_gate: Mutex<Option<Receiver<()>>>,
    /// The next request panics.
    panic: Mutex<bool>,
}

impl Default for RelayState {
    fn default() -> Self {
        Self {
            answers: Mutex::default(),
            lost: Mutex::default(),
            gate: Mutex::default(),
            status: Mutex::new(Some(status(Device::Rz09_0581, DriverMode::Active))),
            presses: Mutex::default(),
            step_gate: Mutex::default(),
            panic: Mutex::default(),
        }
    }
}

/// The relay standing for the Agent: Applied for a Service request and a
/// change to 60 for a panel step unless scripted. A changed panel shows
/// the Agent's OSD, which it records as managed's `o<level>`.
#[derive(Clone)]
struct ScriptRelay {
    calls: Calls,
    state: Arc<RelayState>,
}

impl ScriptRelay {
    fn new(calls: &Calls) -> Self {
        Self {
            calls: Arc::clone(calls),
            state: Arc::default(),
        }
    }

    fn offer(&self, status: Option<RowStatus>) {
        *self.state.status.lock().unwrap() = status;
    }

    fn presses(&self) -> Vec<bool> {
        std::mem::take(&mut *self.state.presses.lock().unwrap())
    }

    fn answer(&self, answer: Answer) {
        self.state.answers.lock().unwrap().push_back(answer);
    }

    fn lose(&self) {
        *self.state.lost.lock().unwrap() = true;
    }
}

fn wire_name(operation: Operation) -> &'static str {
    use wire::{Direction::*, Usage::*};
    match operation {
        Operation::KeyboardBrightness(Decrease) => "k-",
        Operation::KeyboardBrightness(Increase) => "k+",
        Operation::DisplayUsage(Held(Decrease)) => "u-",
        Operation::DisplayUsage(Held(Increase)) => "u+",
        Operation::DisplayUsage(Released) => "u0",
        Operation::PanelStep {
            direction: Decrease,
            ..
        } => "w-",
        Operation::PanelStep {
            direction: Increase,
            ..
        } => "w+",
    }
}

impl Relay for ScriptRelay {
    fn request(&self, operation: Operation) -> Answer {
        if std::mem::take(&mut *self.state.panic.lock().unwrap()) {
            panic!("a scripted panic in the relay");
        }
        if *self.state.lost.lock().unwrap() {
            // A request the relay could not even queue: never shown to the Agent.
            return Answer::NotSent;
        }
        // Seen as it is written; its answer may wait.
        self.calls
            .lock()
            .unwrap()
            .push(wire_name(operation).to_owned());
        let gate = if matches!(operation, Operation::PanelStep { .. }) {
            self.state.step_gate.lock().unwrap().take()
        } else {
            self.state.gate.lock().unwrap().take()
        };
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(WAIT);
        }
        let panel = if let Operation::PanelStep { press, .. } = operation {
            self.state.presses.lock().unwrap().push(press);
            true
        } else {
            false
        };
        let answer = self
            .state
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(if panel {
                Answer::Panel(Panel::Changed(60))
            } else {
                Answer::Answered(APPLIED)
            });
        if let Answer::Panel(Panel::Changed(level)) = answer {
            self.calls.lock().unwrap().push(format!("o{level}"));
        }
        answer
    }

    fn status(&self) -> Option<RowStatus> {
        *self.state.status.lock().unwrap()
    }
}

/// Managed's name for a key sequence it sends.
fn sequence_name(sequence: &Sequence) -> String {
    use MediaEffect::*;
    let named = [
        (VolumeMute, "mVolumeMute"),
        (VolumeDown, "mVolumeDown"),
        (VolumeUp, "mVolumeUp"),
        (PreviousTrack, "mMediaPreviousTrack"),
        (PlayPause, "mMediaPlayPause"),
        (NextTrack, "mMediaNextTrack"),
        (Project, "sWin+P"),
        (PrintScreen, "sPrintScreen"),
    ];
    named
        .iter()
        .find(|(effect, _)| media_sequence(*effect) == *sequence)
        .map_or_else(|| format!("{sequence:?}"), |(_, name)| (*name).to_owned())
}

/// The input stream: takes every sequence unless told to refuse.
struct ScriptInput {
    calls: Calls,
    result: Arc<Mutex<Sent>>,
}

impl ScriptInput {
    fn new(calls: &Calls) -> (Self, Arc<Mutex<Sent>>) {
        let result = Arc::new(Mutex::new(Sent::All));
        (
            Self {
                calls: Arc::clone(calls),
                result: Arc::clone(&result),
            },
            result,
        )
    }
}

impl Inject for ScriptInput {
    fn send(&mut self, sequence: &Sequence) -> Sent {
        self.calls.lock().unwrap().push(sequence_name(sequence));
        *self.result.lock().unwrap()
    }
}

fn action(name: &str) -> Action {
    use Action::*;
    match name {
        "VolumeMute" => VolumeMute,
        "VolumeDown" => VolumeDown,
        "VolumeUp" => VolumeUp,
        "Project" => Project,
        "PreviousTrack" => PreviousTrack,
        "PlayPause" => PlayPause,
        "NextTrack" => NextTrack,
        "DisplayBrightnessDown" => DisplayBrightnessDown,
        "DisplayBrightnessUp" => DisplayBrightnessUp,
        "KeyboardBrightnessDown" => KeyboardBrightnessDown,
        "KeyboardBrightnessUp" => KeyboardBrightnessUp,
        "PrintScreen" => PrintScreen,
        _ => panic!("action {name}"),
    }
}

fn phase(name: &str) -> Phase {
    match name {
        "Down" => Phase::Down,
        "Repeat" => Phase::Repeat,
        "Up" => Phase::Up,
        _ => panic!("phase {name}"),
    }
}

fn joined(calls: &[String]) -> String {
    if calls.is_empty() {
        "-".to_owned()
    } else {
        calls.join(",")
    }
}

#[test]
fn each_edge_does_what_managed_function_row_action_executor_does() {
    let mut count = 0;
    for row in rows("map") {
        let calls = Calls::default();
        let (input, _) = ScriptInput::new(&calls);
        let mut actions = Actions::new(ScriptRelay::new(&calls), input);
        let event = Event {
            scan_code: 0x41,
            action: action(row[0]),
            phase: phase(row[1]),
        };
        assert_eq!(actions.execute(event), Ok(()), "{row:?}");
        assert_eq!(joined(&take(&calls)), row[2], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 36);
}

fn exec_event(op: u8) -> Event {
    // Display presses: the leased status offers both the usage and the step.
    let (scan_code, action, phase) = match op {
        b'D' => (0x41, Action::DisplayBrightnessUp, Phase::Down),
        b'R' => (0x41, Action::DisplayBrightnessUp, Phase::Repeat),
        b'U' => (0x41, Action::DisplayBrightnessUp, Phase::Up),
        b'K' => (0x42, Action::KeyboardBrightnessUp, Phase::Down),
        _ => (0x42, Action::VolumeUp, Phase::Down),
    };
    Event {
        scan_code,
        action,
        phase,
    }
}

/// The relay outcome standing for each answer managed's Service gave.
fn scripted(answer: u8) -> Answer {
    match answer {
        b'a' => Answer::Answered(APPLIED),
        b's' => Answer::Answered(STORED),
        b'f' => Answer::Answered(FAILED),
        b'b' => Answer::Answered(BLOCKED),
        // A request that threw: written, with no verified reply.
        _ => Answer::Uncertain,
    }
}

fn bit(value: bool) -> char {
    if value { '1' } else { '0' }
}

#[test]
fn the_guard_latches_and_releases_as_managed_function_row_driver_action_guard() {
    let mut count = 0;
    for row in rows("exec") {
        let calls = Calls::default();
        let relay = ScriptRelay::new(&calls);
        let (input, sent) = ScriptInput::new(&calls);
        let mut actions = Actions::new(relay.clone(), input);
        let guard = ActionGuard::default();
        let mut trace = Vec::new();
        for token in row[0].split('.') {
            let token = token.as_bytes();
            *sent.lock().unwrap() = if token == b"Mx" {
                Sent::Nothing(5)
            } else {
                Sent::All
            };
            if token.len() > 1 && token[0] != b'M' {
                relay.answer(scripted(token[1]));
            }
            let result = if token == b"s" {
                guard.reset(|| actions.reset())
            } else {
                let event = exec_event(token[0]);
                guard.execute(event.phase, || actions.execute(event))
            };
            // An answer the edge never asked for is not carried to the next.
            relay.state.answers.lock().unwrap().clear();
            trace.push(format!(
                "{}:{}{}{}",
                joined(&take(&calls)),
                bit(result.is_err()),
                bit(guard.failed()),
                bit(guard.reset_uncertain())
            ));
        }
        assert_eq!(trace, row[1..], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 2426);
}

// What managed has no counterpart for: the relay's own outcomes.

fn display(phase: Phase) -> Event {
    Event {
        scan_code: 0x41,
        action: Action::DisplayBrightnessUp,
        phase,
    }
}

fn keyboard() -> Event {
    Event {
        scan_code: 0x42,
        action: Action::KeyboardBrightnessUp,
        phase: Phase::Down,
    }
}

#[test]
fn an_uncertain_denied_or_unsent_request_latches_the_guard() {
    for (answer, inner) in [
        (Answer::Uncertain, "RelayUncertain"),
        (Answer::Denied, "RelayDenied"),
        (Answer::NotSent, "RelayNotSent"),
        (Answer::Refused, "RelayRefused"),
        (Answer::Answered(FAILED), "NotApplied"),
    ] {
        let calls = Calls::default();
        let relay = ScriptRelay::new(&calls);
        let (input, _) = ScriptInput::new(&calls);
        let mut actions = Actions::new(relay.clone(), input);
        let guard = ActionGuard::default();
        relay.answer(answer);
        let result = guard.execute(Phase::Down, || actions.execute(keyboard()));
        assert_eq!(
            result.map_err(|cause| cause.inner),
            Err(Some(inner)),
            "{answer:?}"
        );
        assert!(guard.failed(), "{answer:?}");
        // A latched guard starts nothing more.
        assert_eq!(
            guard.execute(Phase::Down, || actions.execute(keyboard())),
            Ok(())
        );
        assert_eq!(take(&calls), ["k+"], "{answer:?}");
        assert_eq!(actions.leftover(), Leftover::default(), "{answer:?}");
    }
}

#[test]
fn a_display_press_the_agent_denied_holds_nothing_and_latches() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (input, _) = ScriptInput::new(&calls);
    let mut actions = Actions::new(relay.clone(), input);
    let guard = ActionGuard::default();
    relay.answer(Answer::Denied);
    assert!(
        guard
            .execute(Phase::Down, || actions.execute(display(Phase::Down)))
            .is_err()
    );
    assert!(guard.failed());
    // Nothing reached the Service: nothing to neutralize or release.
    assert_eq!(
        guard.execute(Phase::Up, || actions.execute(display(Phase::Up))),
        Ok(())
    );
    assert_eq!(guard.reset(|| actions.reset()), Ok(()));
    assert_eq!(take(&calls), ["u+"]);
    assert_eq!(actions.leftover(), Leftover::default());
}

#[test]
fn a_press_the_relay_answered_uncertain_is_neutralized_once() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (input, _) = ScriptInput::new(&calls);
    let mut actions = Actions::new(relay.clone(), input);
    let guard = ActionGuard::default();
    relay.answer(Answer::Uncertain);
    assert!(
        guard
            .execute(Phase::Down, || actions.execute(display(Phase::Down)))
            .is_err()
    );
    assert_eq!(take(&calls), ["u+", "u0"]);
    assert_eq!(
        guard.execute(Phase::Up, || actions.execute(display(Phase::Up))),
        Ok(())
    );
    assert_eq!(guard.reset(|| actions.reset()), Ok(()));
    assert!(take(&calls).is_empty());
    assert_eq!(actions.leftover(), Leftover::default());
}

#[test]
fn a_relay_lost_mid_press_owes_the_release_and_says_so() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (input, _) = ScriptInput::new(&calls);
    let mut actions = Actions::new(relay.clone(), input);
    let guard = ActionGuard::default();
    assert_eq!(
        guard.execute(Phase::Down, || actions.execute(display(Phase::Down))),
        Ok(())
    );
    relay.lose();
    // The release never reached the Agent: the hold stays owed, and only the
    // final reset, after which nothing asks again, fails.
    assert_eq!(
        guard.execute(Phase::Up, || actions.execute(display(Phase::Up))),
        Ok(())
    );
    assert_eq!(guard.reset(|| actions.cancel()), Ok(()));
    assert!(!guard.failed());
    assert!(actions.retry_at(None).is_some());
    assert_eq!(
        actions.leftover(),
        Leftover {
            release_lost: true,
            output_uncertain: false,
        }
    );
    // The final reset still owes it; nothing was sent, so asking again replays nothing.
    assert_eq!(
        guard.reset(|| actions.reset()).map_err(|cause| cause.inner),
        Err(Some("RelayNotSent"))
    );
    assert!(guard.reset_uncertain());
    assert_eq!(take(&calls), ["u+"]);
    assert!(actions.leftover().release_lost);
}

#[test]
fn a_release_the_relay_lost_after_writing_it_is_never_sent_again() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (input, _) = ScriptInput::new(&calls);
    let mut actions = Actions::new(relay.clone(), input);
    let guard = ActionGuard::default();
    assert_eq!(
        guard.execute(Phase::Down, || actions.execute(display(Phase::Down))),
        Ok(())
    );
    relay.answer(Answer::Uncertain);
    assert!(
        guard
            .execute(Phase::Up, || actions.execute(display(Phase::Up)))
            .is_err()
    );
    // Neither the reset nor a later press sends it again.
    assert!(guard.reset(|| actions.reset()).is_err());
    assert!(
        guard
            .execute(Phase::Up, || actions.execute(display(Phase::Up)))
            .is_err()
    );
    assert_eq!(take(&calls), ["u+", "u0"]);
    assert_eq!(
        actions.leftover(),
        Leftover {
            release_lost: true,
            output_uncertain: true,
        }
    );
}

#[test]
fn a_partly_sent_media_key_leaves_output_uncertain() {
    let calls = Calls::default();
    let (input, sent) = ScriptInput::new(&calls);
    let mut actions = Actions::new(ScriptRelay::new(&calls), input);
    *sent.lock().unwrap() = Sent::Partly {
        inserted: 1,
        error: 5,
    };
    let event = Event {
        scan_code: 0x30,
        action: Action::Project,
        phase: Phase::Down,
    };
    assert_eq!(
        actions.execute(event).map_err(|cause| cause.inner),
        Err(Some("InputPartial"))
    );
    assert_eq!(
        actions.leftover(),
        Leftover {
            release_lost: false,
            output_uncertain: true,
        }
    );
}

fn offered(display_usage: bool, panel_step: bool) -> Option<RowStatus> {
    Some(RowStatus {
        display_usage,
        panel_step,
        ..status(Device::Rz09_0581, DriverMode::Active)
    })
}

fn actions_with(calls: &Calls) -> (ScriptRelay, Actions<ScriptRelay, ScriptInput>) {
    let relay = ScriptRelay::new(calls);
    let (input, _) = ScriptInput::new(calls);
    let actions = Actions::new(relay.clone(), input);
    (relay, actions)
}

#[test]
fn a_press_the_service_blocks_steps_the_panel_once_per_press_and_repeat() {
    let calls = Calls::default();
    let (relay, mut actions) = actions_with(&calls);
    relay.answer(Answer::Answered(BLOCKED));
    assert_eq!(actions.execute(display(Phase::Down)), Ok(()));
    assert_eq!(take(&calls), ["u+", "w+", "o60"]);
    relay.answer(Answer::Panel(Panel::Changed(70)));
    assert_eq!(actions.execute(display(Phase::Repeat)), Ok(()));
    assert_eq!(take(&calls), ["w+", "o70"]);
    // At the end of the range: no change, no OSD.
    relay.answer(Answer::Panel(Panel::Unchanged));
    assert_eq!(actions.execute(display(Phase::Repeat)), Ok(()));
    assert_eq!(take(&calls), ["w+"]);
    // The release ends the route; nothing is held, nothing is sent.
    assert_eq!(actions.execute(display(Phase::Up)), Ok(()));
    assert_eq!(actions.execute(display(Phase::Repeat)), Ok(()));
    assert!(take(&calls).is_empty());
    // Only the press's first step starts the Agent's route afresh.
    assert_eq!(relay.presses(), [true, false, false]);
    assert_eq!(actions.leftover(), Leftover::default());
}

#[test]
fn a_press_without_the_usage_steps_the_panel_without_asking_the_service() {
    let calls = Calls::default();
    let (relay, mut actions) = actions_with(&calls);
    relay.offer(offered(false, true));
    assert_eq!(actions.execute(display(Phase::Down)), Ok(()));
    assert_eq!(actions.execute(display(Phase::Repeat)), Ok(()));
    assert_eq!(actions.execute(display(Phase::Up)), Ok(()));
    assert_eq!(take(&calls), ["w+", "o60", "w+", "o60"]);
    assert_eq!(relay.presses(), [true, false]);
}

#[test]
fn without_the_agent_s_panel_step_a_blocked_or_unoffered_press_does_nothing() {
    let calls = Calls::default();
    // Blocked by the Service: no route, the run goes on.
    let (relay, mut actions) = actions_with(&calls);
    relay.offer(offered(true, false));
    relay.answer(Answer::Answered(BLOCKED));
    let guard = ActionGuard::default();
    for phase in [Phase::Down, Phase::Repeat, Phase::Up] {
        assert_eq!(
            guard.execute(phase, || actions.execute(display(phase))),
            Ok(())
        );
    }
    assert_eq!(take(&calls), ["u+"]);
    // Neither the usage nor the step offered (a status lapsed, or another
    // device's): nothing is sent at all.
    for status in [offered(false, false), None] {
        let (relay, mut actions) = actions_with(&calls);
        relay.offer(status);
        for phase in [Phase::Down, Phase::Repeat, Phase::Up] {
            assert_eq!(actions.execute(display(phase)), Ok(()), "{status:?}");
        }
        assert!(take(&calls).is_empty(), "{status:?}");
    }
    assert!(!guard.failed());
}

#[test]
fn a_refused_or_doubtful_step_ends_nothing_but_the_agent_s_repeats() {
    let calls = Calls::default();
    let (relay, mut actions) = actions_with(&calls);
    let guard = ActionGuard::default();
    relay.answer(Answer::Answered(BLOCKED));
    relay.answer(Answer::Panel(Panel::NotApplied));
    assert_eq!(
        guard.execute(Phase::Down, || actions.execute(display(Phase::Down))),
        Ok(())
    );
    // The repeat goes to the Agent, whose route halted this press's repeats.
    relay.answer(Answer::Panel(Panel::NotApplied));
    assert_eq!(
        guard.execute(Phase::Repeat, || actions.execute(display(Phase::Repeat))),
        Ok(())
    );
    assert_eq!(take(&calls), ["u+", "w+", "w+"]);
    assert!(!guard.failed());
    // The next press starts afresh.
    assert_eq!(
        guard.execute(Phase::Up, || actions.execute(display(Phase::Up))),
        Ok(())
    );
    relay.answer(Answer::Answered(BLOCKED));
    assert_eq!(
        guard.execute(Phase::Down, || actions.execute(display(Phase::Down))),
        Ok(())
    );
    assert_eq!(take(&calls), ["u+", "w+", "o60"]);
    assert_eq!(relay.presses(), [true, false, true]);
}

#[test]
fn a_step_the_relay_lost_latches_and_is_never_sent_again() {
    for (answer, inner) in [
        (Answer::Uncertain, "RelayUncertain"),
        (Answer::NotSent, "RelayNotSent"),
        (Answer::Denied, "RelayDenied"),
    ] {
        let calls = Calls::default();
        let (relay, mut actions) = actions_with(&calls);
        let guard = ActionGuard::default();
        relay.answer(Answer::Answered(BLOCKED));
        relay.answer(answer);
        let pressed = guard.execute(Phase::Down, || actions.execute(display(Phase::Down)));
        assert_eq!(pressed.map_err(|cause| cause.inner), Err(Some(inner)));
        assert!(guard.failed(), "{answer:?}");
        // The latched guard runs no repeat, and the release holds nothing.
        assert_eq!(
            guard.execute(Phase::Repeat, || actions.execute(display(Phase::Repeat))),
            Ok(())
        );
        assert_eq!(
            guard.execute(Phase::Up, || actions.execute(display(Phase::Up))),
            Ok(())
        );
        assert_eq!(guard.reset(|| actions.reset()), Ok(()));
        assert_eq!(take(&calls), ["u+", "w+"], "{answer:?}");
        assert_eq!(actions.leftover(), Leftover::default(), "{answer:?}");
    }
}

#[test]
fn a_stop_during_a_step_waits_its_bound_and_sends_no_other() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    relay.answer(Answer::Answered(BLOCKED));
    let (release, gate) = channel();
    *relay.state.step_gate.lock().unwrap() = Some(gate);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 2);
    assert!(pump.try_enqueue(display(Phase::Repeat)));
    // The press's step waits on the Agent; the stop drops the queued repeat.
    assert_eq!(pump.stop(), Outcome::TimedOut);
    release.send(()).unwrap();
    assert_eq!(pump.stop(), Outcome::Completed);
    // The final reset holds nothing native, so it sends nothing.
    assert_eq!(take(&calls), ["u+", "w+", "o60"]);
    assert!(!pump.guard().failed());
}

// The pump's thread.

fn clock(at: &Arc<Mutex<Instant>>) -> Clock {
    let at = Arc::clone(at);
    Arc::new(move || *at.lock().unwrap())
}

fn status(device: Device, driver_mode: DriverMode) -> RowStatus {
    RowStatus {
        device,
        primary: Some(PrimaryMode::MultimediaKeys),
        driver_mode,
        keyboard_brightness: true,
        display_usage: true,
        panel_step: true,
        host_row: device == Device::Rz09_0484,
    }
}

struct Relayed {
    shared: Arc<Shared>,
    now: Arc<Mutex<Instant>>,
    lease: Lease,
}

impl Relayed {
    fn new(expected: Device) -> Self {
        let epoch = Instant::now();
        let shared = Arc::new(Shared::new(epoch));
        let now = Arc::new(Mutex::new(epoch));
        let lease = Lease::new(Arc::clone(&shared), expected, clock(&now));
        Self { shared, now, lease }
    }

    /// The Agent pushes `status`, leased for a second from now.
    fn push(&self, status: Option<RowStatus>) {
        let now = *self.now.lock().unwrap();
        self.shared.lease(status, now + Duration::from_secs(1));
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

fn pump(calls: &Calls, relay: &ScriptRelay, lease: &Lease) -> ThreadPump<ScriptRelay, ScriptInput> {
    let (input, _) = ScriptInput::new(calls);
    ThreadPump::start(Actions::new(relay.clone(), input), lease.clone()).unwrap()
}

/// Waits until the fakes saw `count` calls.
fn calls_reach(calls: &Calls, count: usize) {
    let deadline = Instant::now() + WAIT;
    while calls.lock().unwrap().len() < count {
        assert!(
            Instant::now() < deadline,
            "calls: {:?}",
            calls.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_pump_runs_edges_in_order_and_its_stop_ends_with_the_final_release() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    assert!(pump.try_enqueue(display(Phase::Repeat)));
    calls_reach(&calls, 2);
    assert_eq!(pump.stop(), Outcome::Completed);
    assert_eq!(take(&calls), ["u+", "u+", "u0"]);
    assert!(!pump.guard().failed());
    assert_eq!(pump.leftover(), Leftover::default());
    // A stopped pump takes nothing more.
    assert!(!pump.try_enqueue(display(Phase::Down)));
    assert_eq!(pump.stop_action_client(), Outcome::Completed);
}

/// A key's release the Service refused is asked for again once every
/// `RELEASE_RETRY` until it is taken, and the row stays usable meanwhile.
#[test]
fn the_pump_asks_again_for_a_refused_release_and_does_not_latch() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 1);
    relay.answer(Answer::Answered(BLOCKED));
    relay.answer(Answer::Answered(APPLIED));
    relay.answer(Answer::Answered(BLOCKED));
    assert!(pump.try_enqueue(display(Phase::Up)));
    calls_reach(&calls, 2);
    let refused = Instant::now();
    assert!(pump.try_enqueue(keyboard()));
    calls_reach(&calls, 4);
    let again = Instant::now();
    // `refused` was read up to one poll after the release was asked for.
    let pace = RELEASE_RETRY - Duration::from_millis(200);
    assert!(again - refused >= pace);
    calls_reach(&calls, 5);
    assert!(again.elapsed() >= pace);
    assert_eq!(pump.stop(), Outcome::Completed);
    assert_eq!(take(&calls), ["u+", "u0", "k+", "u0", "u0"]);
    assert!(!pump.guard().failed());
    assert_eq!(pump.leftover(), Leftover::default());
}

/// The Service or the Agent went away while the key was held: a refresh that
/// was not sent keeps the hold and the row, and the key's release is asked
/// for until it is taken.
#[test]
fn the_pump_keeps_the_hold_of_a_refresh_that_was_not_sent() {
    for unsent in [Answer::NotSent, Answer::Denied, Answer::Answered(BLOCKED)] {
        let relayed = Relayed::new(Device::Rz09_0581);
        let calls = Calls::default();
        let relay = ScriptRelay::new(&calls);
        let mut pump = pump(&calls, &relay, &relayed.lease);
        assert!(pump.try_enqueue(display(Phase::Down)));
        calls_reach(&calls, 1);
        relay.answer(unsent);
        relay.answer(unsent);
        relay.answer(Answer::NotSent);
        relay.answer(Answer::Answered(APPLIED));
        for phase in [Phase::Repeat, Phase::Repeat, Phase::Up] {
            assert!(pump.try_enqueue(display(phase)));
        }
        calls_reach(&calls, 5);
        assert_eq!(pump.stop(), Outcome::Completed);
        assert_eq!(take(&calls), ["u+", "u+", "u+", "u0", "u0"], "{unsent:?}");
        assert!(!pump.guard().failed(), "{unsent:?}");
        assert_eq!(pump.leftover(), Leftover::default(), "{unsent:?}");
    }
}

/// Keys queued behind a slow action wait for a release that is due by then.
#[test]
fn other_keys_do_not_postpone_a_release_the_pump_owes() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 1);
    relay.answer(Answer::Answered(BLOCKED));
    assert!(pump.try_enqueue(display(Phase::Up)));
    calls_reach(&calls, 2);
    let (release, gate) = channel();
    *relay.state.gate.lock().unwrap() = Some(gate);
    for _ in 0..3 {
        assert!(pump.try_enqueue(keyboard()));
    }
    calls_reach(&calls, 3);
    std::thread::sleep(RELEASE_RETRY);
    release.send(()).unwrap();
    calls_reach(&calls, 6);
    assert_eq!(take(&calls), ["u+", "u0", "k+", "u0", "k+", "k+"]);
    assert_eq!(pump.stop(), Outcome::Completed);
    assert!(!pump.guard().failed());
}

/// The release asked for again may have been submitted: the guard latches as
/// at a key's release, and nothing sends it again.
#[test]
fn a_retried_release_in_doubt_latches_the_pump_and_is_never_sent_again() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 1);
    relay.answer(Answer::Answered(BLOCKED));
    relay.answer(Answer::Uncertain);
    assert!(pump.try_enqueue(display(Phase::Up)));
    let deadline = Instant::now() + WAIT;
    while !pump.guard().failed() {
        assert!(Instant::now() < deadline, "the doubt latches");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        pump.guard().failure().map(|cause| cause.inner),
        Some(Some("RelayUncertain"))
    );
    assert_eq!(pump.stop(), Outcome::Completed);
    assert_eq!(take(&calls), ["u+", "u0", "u0"]);
    assert!(pump.leftover().release_lost && pump.leftover().output_uncertain);
}

/// A stop does not wait for the next ask: its final reset sends the release
/// that is due, and one refused there is left to recovery.
#[test]
fn a_stop_sends_a_release_that_is_due_at_once() {
    for (answer, taken) in [(APPLIED, true), (BLOCKED, false)] {
        let relayed = Relayed::new(Device::Rz09_0581);
        let calls = Calls::default();
        let relay = ScriptRelay::new(&calls);
        let mut pump = pump(&calls, &relay, &relayed.lease);
        assert!(pump.try_enqueue(display(Phase::Down)));
        calls_reach(&calls, 1);
        relay.answer(Answer::Answered(BLOCKED));
        relay.answer(Answer::Answered(answer));
        // A reset while the pump runs leaves its release due, as a key's
        // release does.
        pump.reset();
        calls_reach(&calls, 2);
        assert_eq!(pump.stop(), Outcome::Completed);
        assert_eq!(take(&calls), ["u+", "u0", "u0"]);
        assert_eq!(pump.guard().failed(), !taken);
        assert_eq!(pump.guard().reset_uncertain(), !taken);
        assert_eq!(pump.leftover().release_lost, !taken);
    }
}

#[test]
fn a_pump_whose_release_is_still_waiting_keeps_its_relay() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 1);
    let (release, gate) = channel();
    *relay.state.gate.lock().unwrap() = Some(gate);
    let started = Instant::now();
    assert_eq!(pump.stop(), Outcome::TimedOut);
    assert!(started.elapsed() >= STOP_STEP_BOUND && started.elapsed() < WAIT);
    // The thread still holds a relay handle; the release then completes.
    assert!(Arc::strong_count(&relay.state) > 1);
    release.send(()).unwrap();
    calls_reach(&calls, 2);
    assert_eq!(take(&calls), ["u+", "u0"]);
    assert_eq!(pump.stop(), Outcome::Completed);
}

#[test]
fn the_pump_performs_what_the_leased_status_of_its_own_device_serves() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let mut pump = pump(&calls, &ScriptRelay::new(&calls), &relayed.lease);
    let media = crate::session_native::function_row::performable(false);
    assert_eq!(pump.performable(), media);
    relayed.push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    let all_served = pump.performable();
    assert!(all_served.contains(Action::KeyboardBrightnessUp));
    assert!(all_served.contains(Action::DisplayBrightnessUp));
    // Another device's status serves nothing here.
    relayed.push(Some(status(Device::Rz09_0528, DriverMode::Active)));
    assert_eq!(pump.performable(), media);
    // Nor does a lapsed lease.
    relayed.push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    relayed.advance(Duration::from_secs(1));
    assert_eq!(pump.performable(), media);
    // The panel step alone makes the display keys performable, the usage
    // alone too; neither leaves them to pass through.
    for (display_usage, panel_step) in [(false, true), (true, false), (false, false)] {
        relayed.push(Some(RowStatus {
            display_usage,
            panel_step,
            ..status(Device::Rz09_0581, DriverMode::Active)
        }));
        let performable = pump.performable();
        assert_eq!(
            performable.contains(Action::DisplayBrightnessDown),
            display_usage || panel_step,
            "{display_usage} {panel_step}"
        );
        assert_eq!(
            performable.contains(Action::DisplayBrightnessUp),
            display_usage || panel_step
        );
        assert!(performable.contains(Action::KeyboardBrightnessUp));
    }
    assert_eq!(pump.stop(), Outcome::Completed);
}

// The observer.

struct Watches(Option<Receiver<()>>);

impl Drop for Watches {
    fn drop(&mut self) {
        if let Some(blocked) = self.0.take() {
            let _ = blocked.recv_timeout(WAIT);
        }
    }
}

struct Observed {
    relayed: Relayed,
    key: FnKey,
    /// The report-4 observation's, none on a RZ09-0484.
    generation: u64,
    source: Arc<SourceEnd>,
    observer: RowObserver,
    feed: openblade_platform_windows::snap_tap::driver::delivery::FeedSender,
}

fn observed(device: Device, watches: Watches) -> Observed {
    let relayed = Relayed::new(device);
    let (key, generation) = match device {
        Device::Rz09_0484 => (FnKey::Blade18(blade18::key(&relayed.lease).0), 0),
        _ => {
            let (key, generation) = report_key(&relayed.lease);
            (FnKey::Report(key), generation)
        }
    };
    let source = Arc::new(SourceEnd::default());
    let (sender, delivery) = feed();
    let observer = RowObserver::new(
        relayed.lease.clone(),
        key.clone(),
        Arc::clone(&source),
        delivery,
        Box::new(watches),
    );
    Observed {
        relayed,
        key,
        generation,
        source,
        observer,
        feed: sender,
    }
}

fn fn_report(device: Device, held: bool) -> InputEvent<Device> {
    InputEvent::Hid(Hid {
        device,
        handle: 1,
        report: Report::new(&[0x04, if held { 0x0A } else { 0x00 }, 0x00]),
    })
}

#[test]
fn the_status_counts_only_for_the_exact_device_while_its_lease_holds() {
    let mut row = observed(Device::Rz09_0581, Watches(None));
    let observer = &mut row.observer;
    assert_eq!(observer.verified_device(), None);
    assert!(!observer.driver_mode_allows());
    row.relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    assert_eq!(observer.verified_device(), Some(Device::Rz09_0581));
    assert_eq!(observer.primary_mode(), Some(PrimaryMode::MultimediaKeys));
    assert!(observer.driver_mode_allows());
    // A stale device: seen as changed, admitting nothing.
    row.relayed
        .push(Some(status(Device::Rz09_0528, DriverMode::Active)));
    assert_eq!(observer.verified_device(), Some(Device::Rz09_0528));
    assert_eq!(observer.primary_mode(), None);
    assert!(!observer.driver_mode_allows());
    // Driver mode not active, then unknown.
    row.relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Inactive)));
    assert!(!observer.driver_mode_allows());
    row.relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Unknown)));
    assert!(!observer.driver_mode_allows());
    // A lease ages out a millisecond short of nothing.
    row.relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    row.relayed.advance(Duration::from_millis(999));
    assert!(observer.driver_mode_allows());
    row.relayed.advance(Duration::from_millis(1));
    assert!(!observer.driver_mode_allows());
    assert_eq!(observer.primary_mode(), None);
    // The verified device outlives the lease, as managed keeps it across a
    // failed status read; the Agent's status of none clears it.
    assert_eq!(observer.verified_device(), Some(Device::Rz09_0581));
    row.relayed.push(None);
    assert_eq!(observer.verified_device(), None);
}

#[test]
fn a_relay_that_ended_on_its_own_faults_the_observation() {
    for (end, fault) in [
        (End::Stopped, None),
        (End::Closed, Some("IOException")),
        (End::TimedOut, Some("TimeoutException")),
        (End::Malformed, Some("InvalidDataException")),
        (End::StaleNonce, Some("InvalidDataException")),
        (End::OutOfSequence, Some("InvalidDataException")),
    ] {
        let row = observed(Device::Rz09_0528, Watches(None));
        row.relayed
            .push(Some(status(Device::Rz09_0528, DriverMode::Active)));
        assert_eq!(row.observer.observation_fault(), None);
        row.relayed.shared.close(end);
        assert_eq!(
            row.observer.observation_fault().map(|cause| cause.kind),
            fault,
            "{end:?}"
        );
        // An ended relay has no status.
        assert!(!row.observer.driver_mode_allows(), "{end:?}");
    }
}

#[test]
fn fn_comes_from_each_model_s_own_report() {
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        let row = observed(device, Watches(None));
        let FnKey::Report(key) = &row.key else {
            panic!("{device:?}");
        };
        let publish = fn_input(Arc::clone(key), row.generation, Arc::clone(&row.source));
        // A new subscription starts released.
        assert_eq!(row.observer.function_key(), Some(false), "{device:?}");
        publish(fn_report(device, true));
        assert_eq!(row.observer.function_key(), Some(true), "{device:?}");
        // A key packet says nothing about Fn.
        publish(InputEvent::Key(Key {
            device,
            make_code: 0x3B,
            flags: 0,
            virtual_key: 0x70,
            message_time: 0,
            observed: 0,
        }));
        assert_eq!(row.observer.function_key(), Some(true), "{device:?}");
        publish(InputEvent::Reset(Reset::PacketFailed));
        assert_eq!(row.observer.function_key(), None, "{device:?}");
        publish(fn_report(device, false));
        assert_eq!(row.observer.function_key(), Some(false), "{device:?}");
        publish(InputEvent::Reset(Reset::DeviceChanged));
        assert_eq!(row.observer.function_key(), Some(false), "{device:?}");
        assert_eq!(row.observer.source_end(), None);
        publish(InputEvent::Ended);
        assert_eq!(row.observer.source_end(), Some(None), "{device:?}");
    }
}

/// The Agent's Fn reset, as the helper's own managed loop does it
/// (`FunctionKeyObservation.AssumeReleased`): a missed release cannot stick.
#[test]
fn an_agent_s_reset_releases_the_shared_fn_until_the_next_report() {
    for device in [Device::Rz09_0581, Device::Rz09_0528] {
        let row = observed(device, Watches(None));
        let FnKey::Report(key) = &row.key else {
            panic!("{device:?}");
        };
        let publish = fn_input(Arc::clone(key), row.generation, Arc::clone(&row.source));
        let read = || row.observer.function_key();
        row.relayed.push(Some(status(device, DriverMode::Active)));
        publish(fn_report(device, true));
        // A status with the same count is no reset.
        row.relayed.push(Some(status(device, DriverMode::Active)));
        assert_eq!(read(), Some(true), "{device:?}");
        row.relayed.shared.reset();
        assert_eq!(read(), Some(false), "{device:?}");
        // The next report wins, over the statuses that repeat the count too.
        publish(fn_report(device, true));
        assert_eq!(read(), Some(true), "{device:?}");
        row.relayed.push(Some(status(device, DriverMode::Active)));
        row.relayed.push(None);
        assert_eq!(read(), Some(true), "{device:?}");
        // An unreadable Fn is assumed released too, as managed's is.
        publish(InputEvent::Reset(Reset::PacketFailed));
        assert_eq!(read(), None, "{device:?}");
        row.relayed.shared.reset();
        assert_eq!(read(), Some(false), "{device:?}");
        // The stopped observer stays unknown.
        key.gone();
        row.relayed.shared.reset();
        assert_eq!(read(), None, "{device:?}");
    }
}

#[test]
fn the_rz09_0484_s_own_source_never_serves_as_the_shared_report() {
    let row = observed(Device::Rz09_0484, Watches(None));
    let observer = &row.observer;
    let FnKey::Blade18(key) = &row.key else {
        panic!("own source");
    };
    let publish = blade18_input(Arc::clone(key), Arc::clone(&row.source));
    assert!(!observer.blade18_admitted() && !observer.blade18_known());
    row.relayed
        .push(Some(status(Device::Rz09_0484, DriverMode::Unknown)));
    assert!(observer.blade18_admitted());
    // Its Fn starts unknown.
    assert_eq!(observer.blade18_function_key(), None);
    publish(blade18::fn_report(blade18::COLLECTION, true));
    assert_eq!(observer.blade18_function_key(), Some(true));
    assert!(observer.blade18_known());
    assert_eq!(observer.function_key(), None);
    assert!(!observer.blade18_reset_requested());
    row.relayed.shared.reset();
    assert!(observer.blade18_reset_requested());
    // Its row never waits on Driver mode, which this model does not have.
    assert!(!observer.driver_mode_allows());
    row.relayed.advance(Duration::from_secs(1));
    assert!(!observer.blade18_admitted());
    assert_eq!(observer.source_end(), None);
    publish(InputEvent::Ended);
    assert_eq!(observer.source_end(), Some(None));
    // The other two models read nothing from such a source.
    let row = observed(Device::Rz09_0581, Watches(None));
    row.relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    assert!(!row.observer.blade18_admitted() && !row.observer.blade18_known());
    assert_eq!(row.observer.blade18_function_key(), None);
    row.relayed.shared.reset();
    assert!(!row.observer.blade18_reset_requested());
}

#[test]
fn a_subscription_that_cannot_open_or_ends_ends_the_source() {
    let row = observed(Device::Rz09_0581, Watches(None));
    opened(Arc::clone(&row.source))(Ok(()));
    assert_eq!(row.observer.source_end(), None);
    opened(Arc::clone(&row.source))(Err(5));
    assert_eq!(
        row.observer
            .source_end()
            .map(|fault| fault.map(|cause| cause.kind)),
        Some(Some("Win32Exception"))
    );
    let row = observed(Device::Rz09_0581, Watches(None));
    let publish = feed_input(row.feed.clone(), Arc::clone(&row.source));
    publish(InputEvent::Ended);
    assert_eq!(row.observer.source_end(), Some(None));
}

#[test]
fn packets_before_the_caught_up_mark_never_count_as_a_pump() {
    let mut row = observed(Device::Rz09_0581, Watches(None));
    let mut delivery = row.observer.take_delivery_feed().unwrap();
    assert!(row.observer.take_delivery_feed().is_none());
    let publish = feed_input(row.feed.clone(), Arc::clone(&row.source));
    let packet = |make_code| {
        InputEvent::Key(Key {
            device: (),
            make_code,
            flags: 0,
            virtual_key: 0,
            message_time: 0,
            observed: 0,
        })
    };
    let mut tracker = Tracker::default();
    tracker.expect(
        Stroke {
            scan: 0x1E,
            down: true,
        },
        0,
    );
    let late = DEADLINE + 1;
    // Packets of other keys flow, but the sink never caught up: no pump.
    for _ in 0..MINIMUM_PUMPS {
        publish(packet(0x20));
        delivery.drain(&mut tracker);
    }
    assert_eq!(tracker.check(late), None);
    // Each caught-up mark with an emptied queue counts once.
    for _ in 0..MINIMUM_PUMPS {
        publish(packet(0x20));
        row.feed.mark_caught_up();
        delivery.drain(&mut tracker);
    }
    assert_eq!(
        tracker.check(late).map(|lost| lost.pumps),
        Some(MINIMUM_PUMPS)
    );
    // The expected key's own packet delivers it.
    publish(packet(0x1E));
    delivery.drain(&mut tracker);
    assert_eq!(tracker.pending(), 0);
}

#[test]
fn the_observer_s_stop_is_bounded_and_forgets_fn() {
    let mut row = observed(Device::Rz09_0581, Watches(None));
    assert_eq!(row.observer.stop_observation(), Outcome::Completed);
    assert_eq!(row.observer.stop_observer(), Outcome::Completed);
    assert_eq!(row.observer.function_key(), None);
    assert_eq!(row.observer.stop_observer(), Outcome::Completed);
    // A sink whose leaving hangs outlives the step's bound.
    let (_release, blocked) = channel();
    let mut row = observed(Device::Rz09_0528, Watches(Some(blocked)));
    let started = Instant::now();
    assert_eq!(row.observer.stop_observer(), Outcome::TimedOut);
    assert!(started.elapsed() < WAIT);
}

#[test]
fn the_status_client_stops_when_the_relay_ended() {
    let mut row = observed(Device::Rz09_0581, Watches(None));
    let started = Instant::now();
    assert_eq!(row.observer.stop_status_client(), Outcome::TimedOut);
    assert!(started.elapsed() >= STOP_STEP_BOUND && started.elapsed() < WAIT);
    row.relayed.shared.close(End::Stopped);
    assert_eq!(row.observer.stop_status_client(), Outcome::Completed);
}

// The context over these parts.

type Row = Context<RowObserver, ThreadPump<ScriptRelay, ScriptInput>>;

fn row(device: Device, calls: &Calls, relay: &ScriptRelay) -> (Row, Observed) {
    let mut parts = observed(device, Watches(None));
    let pump = pump(calls, relay, &parts.relayed.lease);
    let observer = std::mem::replace(
        &mut parts.observer,
        RowObserver::new(
            parts.relayed.lease.clone(),
            parts.key.clone(),
            Arc::default(),
            feed().1,
            Box::new(()),
        ),
    );
    (Context::new(device, observer, pump), parts)
}

#[test]
fn a_lapsed_lease_mid_hold_unreadies_the_row_and_its_release_still_runs() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (mut row, parts) = row(Device::Rz09_0581, &calls, &relay);
    assert!(!row.ready());
    parts
        .relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    assert!(row.ready());
    assert_eq!(row.function_key(), Some(false));
    assert!(row.publish(display(Phase::Down)).is_ok());
    calls_reach(&calls, 1);
    parts.relayed.advance(Duration::from_secs(1));
    // Unknown status: not ready, only the injected keys performable.
    assert!(!row.ready());
    assert!(!row.performable().contains(Action::DisplayBrightnessUp));
    assert!(!row.failed());
    // The verified device stays, as managed keeps it across a failed status
    // read: Fn stays readable and the stop's drain still waits on the held
    // key. A status of none, or another device's, ends it.
    assert_eq!(row.device(), Some(Device::Rz09_0581));
    assert_eq!(row.function_key(), Some(false));
    // The held key's release still goes out.
    assert!(row.publish(display(Phase::Up)).is_ok());
    calls_reach(&calls, 2);
    parts.relayed.shared.close(End::Stopped);
    assert!(row.stop());
    assert!(row.stop_completed());
    assert_eq!(take(&calls), ["u+", "u0"]);
}

#[test]
fn a_relay_lost_mid_press_fails_the_row_and_leaves_its_stop_incomplete() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (mut row, parts) = row(Device::Rz09_0581, &calls, &relay);
    parts
        .relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    assert!(row.publish(display(Phase::Down)).is_ok());
    calls_reach(&calls, 1);
    relay.lose();
    parts.relayed.shared.close(End::Closed);
    assert!(row.publish(display(Phase::Up)).is_ok());
    let deadline = Instant::now() + WAIT;
    while !row
        .describe_failure()
        .is_some_and(|failure| failure.contains("ObservationFaulted"))
    {
        assert!(Instant::now() < deadline, "{:?}", row.describe_failure());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(row.failed());
    assert!(!row.ready());
    assert_eq!(
        row.describe_failure().unwrap(),
        "Condition=ObservationFaulted; ExceptionType=IOException; \
         InnerExceptionType=None"
    );
    // The release that was never sent does not fail the row by itself. The
    // stop's final reset does, since nothing asks for it after that.
    assert!(!row.stop());
    assert!(!row.stop_completed());
    assert_eq!(
        row.describe_stop_failure(),
        "Condition=ResetFailed; ExceptionType=InvalidOperationException; \
         InnerExceptionType=RelayNotSent; ReleaseLost"
    );
    assert_eq!(take(&calls), ["u+"]);
}

#[test]
fn every_device_s_row_needs_its_own_status() {
    for device in [Device::Rz09_0581, Device::Rz09_0528, Device::Rz09_0484] {
        let calls = Calls::default();
        let relay = ScriptRelay::new(&calls);
        let (mut row, parts) = row(device, &calls, &relay);
        for other in [Device::Rz09_0581, Device::Rz09_0528, Device::Rz09_0484] {
            parts.relayed.push(Some(status(other, DriverMode::Active)));
            assert_eq!(row.ready(), other == device, "{device:?} {other:?}");
        }
        parts.relayed.push(Some(status(device, DriverMode::Active)));
        parts.relayed.shared.close(End::Stopped);
        assert!(row.stop(), "{device:?}");
    }
}

/// Managed's RZ09-0484 row: ready by the host's admission and its primary
/// mode, whatever Driver mode is, with Fn passing keys through until the
/// laptop's own report names it, and again after a reset.
#[test]
fn the_rz09_0484_s_row_is_the_host_s_and_passes_keys_through_without_fn() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (mut row, parts) = row(Device::Rz09_0484, &calls, &relay);
    let FnKey::Blade18(key) = &parts.key else {
        panic!("own source");
    };
    let host = status(Device::Rz09_0484, DriverMode::Inactive);
    for (host_row, primary, ready) in [
        (true, Some(PrimaryMode::MultimediaKeys), true),
        (true, Some(PrimaryMode::FunctionKeys), true),
        // `FunctionKeyPrimary` is not the host's, or its mode is unknown.
        (false, Some(PrimaryMode::MultimediaKeys), false),
        (true, None, false),
    ] {
        parts.relayed.push(Some(RowStatus {
            host_row,
            primary,
            ..host
        }));
        assert_eq!(row.ready(), ready, "{host_row} {primary:?}");
        assert_eq!(row.primary_mode(), primary);
    }
    // No HID usage on this model: the panel step performs its display keys.
    parts.relayed.push(Some(RowStatus {
        display_usage: false,
        ..host
    }));
    assert!(row.performable().contains(Action::DisplayBrightnessDown));
    assert!(row.performable().contains(Action::DisplayBrightnessUp));
    assert_eq!(row.function_key(), None);
    assert!(!row.function_key_known());
    key.observe(&blade18::fn_report(blade18::COLLECTION, true));
    assert_eq!(row.function_key(), Some(true));
    assert!(row.function_key_known());
    parts.relayed.shared.reset();
    assert_eq!(row.function_key(), None);
    assert!(!row.function_key_known());
    // The row itself stays ready: its keys pass through until Fn is known.
    assert!(row.ready());
    parts.relayed.shared.close(End::Stopped);
    assert!(row.stop());
    assert_eq!(key.snapshot(), None);
}

#[test]
fn a_full_queue_refuses_a_press_and_the_row_fails() {
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let (release, gate) = channel();
    *relay.state.gate.lock().unwrap() = Some(gate);
    let (mut row, parts) = row(Device::Rz09_0581, &calls, &relay);
    parts
        .relayed
        .push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    let press = |scan_code| Event {
        scan_code,
        action: Action::KeyboardBrightnessUp,
        phase: Phase::Down,
    };
    // One in flight behind the relay's gate, then the queue fills.
    let mut refused = false;
    for scan_code in 0..=super::queue::CAPACITY as u16 + 1 {
        refused |= row.publish(press(scan_code)).is_err();
    }
    assert!(refused);
    assert!(row.failed());
    release.send(()).unwrap();
    parts.relayed.shared.close(End::Stopped);
    assert!(!row.stop());
    assert_eq!(row.describe_stop_failure(), "Condition=QueueRejected");
}

#[test]
fn a_full_queue_collapses_into_a_reset_for_an_in_flight_press_s_release() {
    let mut queue = Queue::new(2);
    let edge = |scan_code, phase| Event {
        scan_code,
        action: Action::VolumeUp,
        phase,
    };
    assert!(queue.try_enqueue(edge(0x41, Phase::Down)));
    assert_eq!(queue.next(), Some(Work::Execute(edge(0x41, Phase::Down))));
    // The queue fills with another key's edges, none a repeat.
    assert!(queue.try_enqueue(edge(0x42, Phase::Down)));
    assert!(queue.try_enqueue(edge(0x42, Phase::Up)));
    assert!(!queue.try_enqueue(edge(0x43, Phase::Down)));
    // The in-flight press's release: no repeat to drop, no pending press to
    // cancel, so the queue becomes one reset, which runs next.
    assert!(queue.try_enqueue(edge(0x41, Phase::Up)));
    assert_eq!(queue.next(), Some(Work::Reset));
    assert_eq!(queue.next(), None);
    assert!(queue.try_enqueue(edge(0x41, Phase::Down)));
}

#[test]
fn an_action_that_panics_fails_its_edge_and_the_pump_still_resets() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let calls = Calls::default();
    let relay = ScriptRelay::new(&calls);
    let mut pump = pump(&calls, &relay, &relayed.lease);
    assert!(pump.try_enqueue(display(Phase::Down)));
    calls_reach(&calls, 1);
    *relay.state.panic.lock().unwrap() = true;
    assert!(pump.try_enqueue(keyboard()));
    let deadline = Instant::now() + WAIT;
    while !pump.guard().failed() {
        assert!(Instant::now() < deadline, "the panic never failed the edge");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        pump.guard().failure().map(|cause| cause.inner),
        Some(Some("Panic"))
    );
    // The thread lives on: the stop's final reset releases the held usage.
    assert_eq!(pump.stop(), Outcome::Completed);
    assert_eq!(take(&calls), ["u+", "u0"]);
    assert_eq!(pump.leftover(), Leftover::default());
}

#[test]
fn the_leased_relay_reads_its_device_s_lease_and_sends_through_its_client() {
    let relayed = Relayed::new(Device::Rz09_0581);
    let (client, requests) = Client::channel();
    let leased = Leased::new(client, relayed.lease.clone());
    assert_eq!(leased.status(), None);
    relayed.push(Some(status(Device::Rz09_0581, DriverMode::Active)));
    assert_eq!(
        leased.status(),
        Some(status(Device::Rz09_0581, DriverMode::Active))
    );
    relayed.advance(Duration::from_secs(1));
    assert_eq!(leased.status(), None);
    relayed.push(Some(status(Device::Rz09_0528, DriverMode::Active)));
    assert_eq!(leased.status(), None);
    // With the connection gone, nothing was written.
    drop(requests);
    assert_eq!(
        leased.request(Operation::DisplayUsage(wire::Usage::Released)),
        Answer::NotSent
    );
}
