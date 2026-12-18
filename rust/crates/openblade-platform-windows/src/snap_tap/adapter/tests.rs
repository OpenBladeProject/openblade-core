use super::*;
use crate::snap_tap::{Batch, Key, Observation, Stroke, Submission};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

mod supervisor;

const TIMER: usize = 7;
const TARGET: Context = Context {
    foreground: 5,
    layout: 9,
};

#[derive(Clone, Copy)]
enum Step {
    Key {
        scan: u32,
        flags: u32,
        message: usize,
    },
    Tick {
        id: usize,
        at: u64,
    },
    Cancel,
    SignalStop,
    WaitForSupervisorStop,
    Disconnect,
    RevokeAtStop,
    Revoke,
    ReceiveError,
    Quit,
    /// A physical edge Windows delivers while this thread waits inside a
    /// later `SendInput`, after `skip` others: the hook finds no lease and
    /// passes it on.
    DuringSubmit {
        skip: usize,
        scan: u32,
        message: usize,
    },
    /// The state changes while the next `SendInput` waits, as when the
    /// supervisor requests the stop.
    ChangeDuringNextSubmit(fn(&mut State)),
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Install,
    StartTimer,
    Forward(u32, u32, usize),
    Suppress(u32, usize),
    Dispatch(usize),
    Submit(Batch),
    Unhook,
    KillTimer,
}

struct State {
    at: u64,
    stop: bool,
    console: bool,
    competing: bool,
    observed: usize,
    install_error: bool,
    timer_setup_error: bool,
    retirement_errors: bool,
    results: VecDeque<Submission>,
    events: Vec<Event>,
    publisher_failed: bool,
    published: Vec<(Status, Option<Failure>)>,
    /// Time the marker acquisition takes.
    marker_delay: u64,
    during_submit: Vec<(usize, HookEvent)>,
    change_during_submit: Option<fn(&mut State)>,
    unleased: Pending,
}

impl Default for State {
    fn default() -> Self {
        Self {
            at: 0,
            stop: false,
            console: true,
            competing: false,
            observed: 0,
            install_error: false,
            timer_setup_error: false,
            retirement_errors: false,
            results: VecDeque::new(),
            events: Vec::new(),
            publisher_failed: false,
            published: Vec::new(),
            marker_delay: 0,
            during_submit: Vec::new(),
            change_during_submit: None,
            unleased: Pending::default(),
        }
    }
}

#[derive(Clone)]
struct Fake(Rc<RefCell<State>>);

impl Output for Fake {
    fn observe(&mut self) -> Observation {
        let mut state = self.0.borrow_mut();
        state.observed += 1;
        Observation {
            at: state.at,
            context: TARGET,
            active_console: state.console,
            stop_requested: state.stop,
        }
    }

    fn submit(&mut self, batch: Batch) -> Submission {
        let mut state = self.0.borrow_mut();
        state.events.push(Event::Submit(batch));
        if let Some(change) = state.change_during_submit.take() {
            change(&mut *state);
        }
        let (now, later) = std::mem::take(&mut state.during_submit)
            .into_iter()
            .partition::<Vec<_>, _>(|(skip, _)| *skip == 0);
        state.during_submit = later
            .into_iter()
            .map(|(skip, event)| (skip - 1, event))
            .collect();
        for (_, event) in now {
            state.unleased.record(event);
            state
                .events
                .push(Event::Forward(event.scan, event.flags, event.message));
        }
        state.results.pop_front().unwrap_or(Submission::Count {
            accepted: batch.count(),
            completed_at: state.at,
        })
    }
}

impl Input for Fake {
    fn admission(&mut self) -> Admission<'_> {
        let state = self.0.borrow();
        Admission {
            bios_manufacturer: "Razer",
            bios_product: "Blade 16 - RZ09-0581",
            system_manufacturer: "Razer",
            system_product: "Blade 16 - RZ09-0581",
            active_console: state.console,
            controllers_complete: true,
            competing_controller: state.competing,
        }
    }

    fn stop_requested(&self) -> bool {
        self.0.borrow().stop
    }

    fn keyboard_speed(&self) -> Option<u32> {
        Some(31)
    }

    fn released(&self, context: Context) -> (bool, bool) {
        assert_eq!(context, TARGET);
        (true, true)
    }

    fn publisher_failed(&self) -> bool {
        self.0.borrow().publisher_failed
    }

    fn publish(&mut self, status: Status, failure: Option<Failure>) {
        self.0.borrow_mut().published.push((status, failure));
    }

    fn unleased(&mut self) -> Pending {
        std::mem::take(&mut self.0.borrow_mut().unleased)
    }
}

struct FakeMessages {
    state: Fake,
    steps: VecDeque<Step>,
}

impl Messages for FakeMessages {
    type Hook = u32;
    type Message = usize;

    fn install(&mut self) -> Result<u32, u32> {
        let mut state = self.state.0.borrow_mut();
        state.events.push(Event::Install);
        if state.install_error { Err(11) } else { Ok(1) }
    }

    fn start_timer(&mut self) -> Result<usize, u32> {
        let mut state = self.state.0.borrow_mut();
        state.events.push(Event::StartTimer);
        if state.timer_setup_error {
            Err(12)
        } else {
            Ok(TIMER)
        }
    }

    fn receive(&mut self, route: &mut Route<'_>) -> Result<Option<usize>, u32> {
        // GetMessage may deliver several sent hook callbacks before a queued
        // message is retrieved. Preserve that distinction in the script.
        loop {
            match self.steps.pop_front().expect("script must terminate") {
                Step::Key {
                    scan,
                    flags,
                    message,
                } => {
                    let event = HookEvent {
                        scan,
                        flags,
                        message,
                    };
                    let bypass = flags & 0x12 != 0 || event.stroke().is_none();
                    let before = self.state.0.borrow().observed;
                    let suppress = route(event);
                    let mut state = self.state.0.borrow_mut();
                    if bypass {
                        assert_eq!(state.observed, before);
                        assert!(!suppress);
                    }
                    state.events.push(if suppress {
                        Event::Suppress(scan, message)
                    } else {
                        Event::Forward(scan, flags, message)
                    });
                }
                Step::Tick { id, at } => {
                    self.state.0.borrow_mut().at = at;
                    return Ok(Some(id));
                }
                Step::SignalStop => self.state.0.borrow_mut().stop = true,
                Step::WaitForSupervisorStop => {
                    let mut byte = [0];
                    assert_eq!(
                        std::io::Read::read(&mut std::io::stdin(), &mut byte).unwrap(),
                        0
                    );
                    self.state.0.borrow_mut().stop = true;
                    return Ok(Some(TIMER));
                }
                Step::Cancel => {
                    self.state.0.borrow_mut().stop = true;
                    return Ok(Some(TIMER));
                }
                Step::RevokeAtStop => {
                    let mut state = self.state.0.borrow_mut();
                    state.competing = true;
                    state.stop = true;
                    return Ok(Some(TIMER));
                }
                Step::Disconnect => {
                    self.state.0.borrow_mut().console = false;
                    self.state.0.borrow_mut().stop = true;
                    return Ok(Some(TIMER));
                }
                Step::Revoke => {
                    let mut state = self.state.0.borrow_mut();
                    state.at = 2_500_000;
                    state.competing = true;
                    return Ok(Some(TIMER));
                }
                Step::ReceiveError => return Err(13),
                Step::ChangeDuringNextSubmit(change) => {
                    self.state.0.borrow_mut().change_during_submit = Some(change);
                }
                Step::DuringSubmit {
                    skip,
                    scan,
                    message,
                } => {
                    self.state.0.borrow_mut().during_submit.push((
                        skip,
                        HookEvent {
                            scan,
                            flags: 0,
                            message,
                        },
                    ));
                }
                Step::Quit => return Ok(None),
            }
        }
    }

    fn timer_id(message: &usize) -> Option<usize> {
        Some(*message)
    }

    fn dispatch(&mut self, message: usize, _route: &mut Route<'_>) {
        self.state
            .0
            .borrow_mut()
            .events
            .push(Event::Dispatch(message));
    }

    fn unhook(&mut self, hook: u32) -> Result<(), u32> {
        assert_eq!(hook, 1);
        let mut state = self.state.0.borrow_mut();
        state.events.push(Event::Unhook);
        if state.retirement_errors {
            Err(14)
        } else {
            Ok(())
        }
    }

    fn kill_timer(&mut self, timer: usize) -> Result<(), u32> {
        assert_eq!(timer, TIMER);
        let mut state = self.state.0.borrow_mut();
        state.events.push(Event::KillTimer);
        if state.retirement_errors {
            Err(15)
        } else {
            Ok(())
        }
    }
}

fn run_fake(
    state: State,
    steps: impl IntoIterator<Item = Step>,
) -> (Result<Option<Retirement>, Reason>, Vec<Event>) {
    let (result, state) = run_state(state, steps);
    (result, state.events)
}

fn run_state(
    state: State,
    steps: impl IntoIterator<Item = Step>,
) -> (Result<Option<Retirement>, Reason>, State) {
    let fake = Fake(Rc::new(RefCell::new(state)));
    let result = run(
        fake.clone(),
        FakeMessages {
            state: fake.clone(),
            steps: steps.into_iter().collect(),
        },
        OwnershipAdmission {
            driver_marker_clear: true,
            acquire_windows_marker: || {
                let mut state = fake.0.borrow_mut();
                state.at += state.marker_delay;
                true
            },
        },
    );
    (result, Rc::try_unwrap(fake.0).ok().unwrap().into_inner())
}

fn key(scan: u32, message: usize) -> Step {
    Step::Key {
        scan,
        flags: 0,
        message,
    }
}

fn stroke(key: Key, down: bool) -> Stroke {
    Stroke { key, down }
}

const ARM: Step = Step::Tick { id: TIMER, at: 0 };

#[test]
fn handoff_restoration_and_owned_timer_preserve_message_order() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            key(0x12, 0x100),
            Step::Key {
                scan: 0x20,
                flags: 0x10,
                message: 0x100,
            },
            Step::Key {
                scan: 0x20,
                flags: 0x02,
                message: 0x104,
            },
            Step::Key {
                scan: 0x20,
                flags: 0x01,
                message: 0x104,
            },
            key(0x20, 0x104),
            key(0x20, 0x105),
            Step::Tick { id: 8, at: 350_000 },
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
            Step::Cancel,
        ],
    );

    assert_eq!(
        result,
        Ok(Some(Retirement {
            policy_status: Status::Off,
            policy_failure: None,
            loop_failure: None,
            unhook_error: None,
            timer_error: None,
        }))
    );
    assert_eq!(
        events,
        [
            Event::Install,
            Event::StartTimer,
            Event::Dispatch(TIMER),
            Event::Forward(0x1e, 0, 0x100),
            Event::Forward(0x12, 0, 0x100),
            Event::Forward(0x20, 0x10, 0x100),
            Event::Forward(0x20, 0x02, 0x104),
            Event::Forward(0x20, 0x01, 0x104),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x20, 0, 0x104),
            Event::Submit(Batch::Pair(stroke(Key::D, false), stroke(Key::A, true))),
            Event::Suppress(0x20, 0x105),
            Event::Dispatch(8),
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Dispatch(TIMER),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

#[test]
fn short_or_ambiguous_restoration_never_replays_and_original_release_passes() {
    for (submission, reason) in [
        (
            Submission::Count {
                accepted: 0,
                completed_at: 0,
            },
            Reason::OutputCountMismatch,
        ),
        (
            Submission::Count {
                accepted: 1,
                completed_at: 0,
            },
            Reason::OutputCountMismatch,
        ),
        (Submission::Uncertain, Reason::OutputFailed),
    ] {
        let (result, events) = run_fake(
            State {
                results: [
                    Submission::Count {
                        accepted: 1,
                        completed_at: 0,
                    },
                    submission,
                ]
                .into(),
                ..State::default()
            },
            [
                ARM,
                key(0x1e, 0x100),
                key(0x20, 0x100),
                key(0x20, 0x101),
                Step::Cancel,
            ],
        );

        let report = result.unwrap().unwrap();
        assert_eq!(report.policy_status, Status::Failed);
        assert_eq!(
            report.policy_failure,
            Some(Failure {
                reason,
                output_uncertain: true
            })
        );
        assert_eq!(
            &events[6..],
            [
                Event::Submit(Batch::Pair(stroke(Key::D, false), stroke(Key::A, true))),
                Event::Forward(0x20, 0, 0x101),
                Event::Unhook,
                Event::KillTimer,
            ]
        );
    }
}

#[test]
fn disconnect_or_revoked_admission_retires_without_sending_a_release() {
    for (end, reason) in [
        (Step::Disconnect, Reason::HeldOutputUncertain),
        (Step::RevokeAtStop, Reason::HeldOutputUncertain),
        (Step::Revoke, Reason::CompetingController),
    ] {
        let (result, events) = run_fake(State::default(), [ARM, key(0x1e, 0x100), end]);
        let report = result.unwrap().unwrap();
        assert_eq!(
            report.policy_failure,
            Some(Failure {
                reason,
                output_uncertain: true
            })
        );
        assert_eq!(&events[4..], [Event::Unhook, Event::KillTimer]);
    }
}

#[test]
fn startup_and_message_failures_retire_only_acquired_resources() {
    let (result, events) = run_fake(
        State {
            install_error: true,
            ..State::default()
        },
        [],
    );
    assert_eq!(
        result.unwrap().unwrap().loop_failure,
        Some(LoopFailure::Install(11))
    );
    assert_eq!(events, [Event::Install]);

    let (result, events) = run_fake(
        State {
            timer_setup_error: true,
            ..State::default()
        },
        [],
    );
    assert_eq!(
        result.unwrap().unwrap().loop_failure,
        Some(LoopFailure::TimerSetup(12))
    );
    assert_eq!(events, [Event::Install, Event::StartTimer, Event::Unhook]);

    let (result, events) = run_fake(
        State {
            retirement_errors: true,
            ..State::default()
        },
        [Step::ReceiveError],
    );
    assert_eq!(
        result.unwrap().unwrap(),
        Retirement {
            policy_status: Status::Failed,
            policy_failure: Some(Failure {
                reason: Reason::HookLoopFailed,
                output_uncertain: false,
            }),
            loop_failure: Some(LoopFailure::Receive(13)),
            unhook_error: Some(14),
            timer_error: Some(15),
        }
    );
    assert_eq!(
        events,
        [
            Event::Install,
            Event::StartTimer,
            Event::Unhook,
            Event::KillTimer
        ]
    );
}

#[test]
fn initial_cancellation_or_competing_controller_does_not_install() {
    let (result, events) = run_fake(
        State {
            stop: true,
            ..State::default()
        },
        [],
    );
    assert_eq!(result, Ok(None));
    assert!(events.is_empty());

    let (result, events) = run_fake(
        State {
            competing: true,
            ..State::default()
        },
        [],
    );
    assert_eq!(result, Err(Reason::CompetingController));
    assert!(events.is_empty());
}

#[test]
fn quit_releases_confirmed_output_before_retirement() {
    let (result, events) = run_fake(State::default(), [ARM, key(0x1e, 0x100), Step::Quit]);
    assert_eq!(result.unwrap().unwrap().policy_status, Status::Off);
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

#[test]
fn failed_handoff_suppresses_the_new_press_and_retires_without_replay() {
    let (result, events) = run_fake(
        State {
            results: [Submission::Count {
                accepted: 0,
                completed_at: 0,
            }]
            .into(),
            ..State::default()
        },
        [ARM, key(0x1e, 0x100), key(0x20, 0x100), Step::Cancel],
    );
    assert_eq!(
        result.unwrap().unwrap().policy_failure,
        Some(Failure {
            reason: Reason::OutputCountMismatch,
            output_uncertain: true
        }),
    );
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Suppress(0x20, 0x100),
            Event::Unhook,
            Event::KillTimer,
        ],
    );
}

#[test]
fn forwarded_edges_after_cancellation_cannot_be_released_by_retirement() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            Step::SignalStop,
            key(0x1e, 0x101),
            key(0x1e, 0x100),
            Step::Cancel,
        ],
    );
    assert_eq!(result.unwrap().unwrap().policy_status, Status::Off);
    assert_eq!(
        &events[4..],
        [
            Event::Forward(0x1e, 0, 0x101),
            Event::Forward(0x1e, 0, 0x100),
            Event::Unhook,
            Event::KillTimer,
        ],
    );
}

#[test]
fn message_failure_with_a_winner_poisons_output_before_retirement() {
    let (result, events) = run_fake(
        State::default(),
        [ARM, key(0x1e, 0x100), Step::ReceiveError],
    );
    let report = result.unwrap().unwrap();
    assert_eq!(report.loop_failure, Some(LoopFailure::Receive(13)));
    assert_eq!(
        report.policy_failure,
        Some(Failure {
            reason: Reason::HookLoopFailed,
            output_uncertain: true
        }),
    );
    assert_eq!(&events[4..], [Event::Unhook, Event::KillTimer]);
}

/// Managed publishes WaitingForRelease before the hook, then the policy status
/// after each message, and fails the run once a status write has failed.
#[test]
fn status_follows_each_message_and_a_failed_write_ends_the_run() {
    let (result, state) = run_state(State::default(), [ARM, key(0x1e, 0x100), ARM, Step::Quit]);
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        state.published,
        [
            (Status::WaitingForRelease, None),
            (Status::Armed, None),
            (Status::Active, None),
        ]
    );

    let (result, state) = run_state(
        State {
            publisher_failed: true,
            ..State::default()
        },
        [ARM, key(0x1e, 0x100)],
    );
    let failure = Some(Failure {
        reason: Reason::StatusWriteFailed,
        output_uncertain: false,
    });
    assert_eq!(result.unwrap().unwrap().policy_failure, failure);
    assert_eq!(
        state.published,
        [(Status::WaitingForRelease, None), (Status::Failed, failure)]
    );
    assert!(!state.events.contains(&Event::Forward(0x1e, 0, 0x100)));
}

fn during_next_submit(scan: u32, message: usize) -> Step {
    Step::DuringSubmit {
        skip: 0,
        scan,
        message,
    }
}

/// Hold A, tap D: A is restored and repeats. The physical A release arrives
/// while the timer's repeat waits inside SendInput, so the hook passes it on
/// unleased. Settling it ends the hold and the repeats, and releases A once
/// more because the repeated down may have landed after the release.
#[test]
fn a_release_during_a_repeat_ends_the_hold_and_its_repeats() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            key(0x20, 0x100),
            key(0x20, 0x101),
            during_next_submit(0x1e, 0x101),
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
            Step::Tick {
                id: TIMER,
                at: 800_000,
            },
            Step::Tick {
                id: TIMER,
                at: 1_200_000,
            },
            Step::Cancel,
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x20, 0, 0x100),
            Event::Submit(Batch::Pair(stroke(Key::D, false), stroke(Key::A, true))),
            Event::Suppress(0x20, 0x101),
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Dispatch(TIMER),
            Event::Dispatch(TIMER),
            Event::Dispatch(TIMER),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// The same edge during a callback's own submission: A held, D pressed, and
/// A released while the hand-off's release of A waits inside SendInput.
/// Settling it keeps the tracked hold right, so D's release restores nothing.
#[test]
fn a_release_during_a_hand_off_is_tracked_before_the_next_decision() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            during_next_submit(0x1e, 0x101),
            key(0x20, 0x100),
            key(0x20, 0x101),
            Step::Cancel,
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Forward(0x20, 0, 0x100),
            Event::Forward(0x20, 0, 0x101),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

#[test]
fn edges_beyond_the_unleased_queue_fail_the_run() {
    let mut steps = vec![ARM, key(0x1e, 0x100)];
    for _ in 0..=PENDING / 2 {
        steps.push(during_next_submit(0x20, 0x100));
        steps.push(during_next_submit(0x20, 0x101));
    }
    steps.extend([key(0x20, 0x100), Step::Cancel]);
    let (result, _) = run_fake(State::default(), steps);
    assert_eq!(
        result.unwrap().unwrap().policy_failure,
        Some(Failure {
            reason: Reason::HeldOutputUncertain,
            output_uncertain: true,
        })
    );
}

/// After retirement an edge belongs to Windows: a press during the final
/// release is passed on and not settled.
#[test]
fn an_edge_during_the_retirement_release_is_left_to_windows() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            during_next_submit(0x1e, 0x100),
            Step::Quit,
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x1e, 0, 0x100),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// A repeat of the held key forwarded after cancellation keeps the hold, so
/// retirement still releases it.
#[test]
fn a_held_repeat_after_cancellation_is_still_released_at_retirement() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            Step::SignalStop,
            key(0x1e, 0x100),
            Step::Cancel,
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[4..],
        [
            Event::Forward(0x1e, 0, 0x100),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// Managed starts the admission's age when its input loop exists, after the
/// marker: a slow marker write cannot expire the first edge.
#[test]
fn the_admission_age_starts_once_the_marker_is_held() {
    let (result, events) = run_fake(
        State {
            marker_delay: 6_000_000,
            ..State::default()
        },
        [key(0x1e, 0x100), Step::Quit],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(&events[2..3], [Event::Forward(0x1e, 0, 0x100)]);
}

#[test]
fn the_unleased_queue_keeps_order_and_marks_a_loss() {
    let edge = |scan, flags, message| HookEvent {
        scan,
        flags,
        message,
    };
    let mut pending = Pending::default();
    pending.record(edge(0x1e, 0, 0x100));
    pending.record(edge(0x1e, 0x10, 0x101)); // injected
    pending.record(edge(0x1e, 0x02, 0x101)); // lower-integrity injected
    pending.record(edge(0x12, 0, 0x100)); // not A or D
    pending.record(edge(0x20, 0x01, 0x100)); // extended
    pending.record(edge(0x20, 0, 0x101));
    let scans = |pending: &Pending| -> Vec<_> {
        pending
            .edges()
            .iter()
            .map(|event| (event.scan, event.message))
            .collect()
    };
    assert_eq!(scans(&pending), [(0x1e, 0x100), (0x20, 0x101)]);
    assert!(!pending.lost);

    for _ in 0..PENDING {
        pending.record(edge(0x20, 0, 0x100));
    }
    assert!(pending.lost);
    assert_eq!(
        pending.edges().len(),
        PENDING,
        "the kept edges still settle"
    );
    assert!(!pending.is_empty());
    assert!(Pending::default().is_empty());
}

/// The stop can arrive while the repeat waits too: the release of the key the
/// forwarded edge released is still sent, as retirement's own release is.
#[test]
fn a_release_during_a_repeat_is_released_even_while_stopping() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            key(0x20, 0x100),
            key(0x20, 0x101),
            during_next_submit(0x1e, 0x101),
            Step::ChangeDuringNextSubmit(|state| state.stop = true),
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[8..],
        [
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Dispatch(TIMER),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// Hold A, tap D: A is restored and repeats.
const RESTORED_A: [Step; 4] = [
    ARM,
    Step::Key {
        scan: 0x1e,
        flags: 0,
        message: 0x100,
    },
    Step::Key {
        scan: 0x20,
        flags: 0,
        message: 0x100,
    },
    Step::Key {
        scan: 0x20,
        flags: 0,
        message: 0x101,
    },
];

fn during_submit(skip: usize, scan: u32, message: usize) -> Step {
    Step::DuringSubmit {
        skip,
        scan,
        message,
    }
}

fn restored_a_then(steps: impl IntoIterator<Item = Step>) -> Vec<Step> {
    RESTORED_A.into_iter().chain(steps).collect()
}

/// A tapped again within one repeat: Windows ends with A down whatever the
/// order, so no extra release follows, and the policy holds A again until
/// retirement releases it.
#[test]
fn a_release_and_press_during_one_repeat_keep_a_held() {
    let (result, events) = run_fake(
        State::default(),
        restored_a_then([
            during_next_submit(0x1e, 0x101),
            during_next_submit(0x1e, 0x100),
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
            Step::Tick {
                id: TIMER,
                at: 800_000,
            },
            Step::Cancel,
        ]),
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[8..],
        [
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Forward(0x1e, 0, 0x100),
            Event::Dispatch(TIMER),
            Event::Dispatch(TIMER),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// The remaining race: the press arrives during the extra release itself.
/// It is settled as a press after that release, so the policy holds A again;
/// if Windows took the release last, A stays up until its next typematic
/// repeat presses it again.
#[test]
fn a_press_during_the_extra_release_is_settled_after_it() {
    let (result, events) = run_fake(
        State::default(),
        restored_a_then([
            during_next_submit(0x1e, 0x101),
            during_submit(1, 0x1e, 0x100),
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
            Step::Cancel,
        ]),
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[8..],
        [
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x1e, 0, 0x100),
            Event::Dispatch(TIMER),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// Hold A, press D, and release D while the hand-off's release of A waits:
/// settling D's release restores A, which supersedes an extra release of D.
#[test]
fn a_restore_while_settling_supersedes_the_extra_release() {
    let (result, events) = run_fake(
        State::default(),
        [
            ARM,
            key(0x1e, 0x100),
            during_next_submit(0x20, 0x101),
            key(0x20, 0x100),
            Step::Cancel,
        ],
    );
    assert!(result.unwrap().unwrap().clean());
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x20, 0, 0x101),
            Event::Submit(Batch::Pair(stroke(Key::D, false), stroke(Key::A, true))),
            Event::Forward(0x20, 0, 0x100),
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// The same restore failing ends the run; no extra release follows.
#[test]
fn a_failed_restore_while_settling_sends_no_extra_release() {
    let (result, events) = run_fake(
        State {
            results: VecDeque::from([
                Submission::Count {
                    accepted: 1,
                    completed_at: 0,
                },
                Submission::Uncertain,
            ]),
            ..State::default()
        },
        [
            ARM,
            key(0x1e, 0x100),
            during_next_submit(0x20, 0x101),
            key(0x20, 0x100),
            Step::Cancel,
        ],
    );
    assert_eq!(
        result.unwrap().unwrap().policy_failure,
        Some(Failure {
            reason: Reason::OutputFailed,
            output_uncertain: true,
        })
    );
    assert_eq!(
        &events[4..],
        [
            Event::Submit(Batch::One(stroke(Key::A, false))),
            Event::Forward(0x20, 0, 0x101),
            Event::Submit(Batch::Pair(stroke(Key::D, false), stroke(Key::A, true))),
            Event::Forward(0x20, 0, 0x100),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// The key may still be down when its extra release is refused.
#[test]
fn a_refused_extra_release_leaves_the_output_uncertain() {
    let (result, events) = run_fake(
        State::default(),
        restored_a_then([
            during_next_submit(0x1e, 0x101),
            Step::ChangeDuringNextSubmit(|state| {
                state.stop = true;
                state.at += 6_000_000;
            }),
            Step::Tick {
                id: TIMER,
                at: 360_000,
            },
        ]),
    );
    assert_eq!(
        result.unwrap().unwrap().policy_failure,
        Some(Failure {
            reason: Reason::OutputAdmissionRejected,
            output_uncertain: true,
        })
    );
    assert_eq!(
        &events[8..],
        [
            Event::Submit(Batch::One(stroke(Key::A, true))),
            Event::Forward(0x1e, 0, 0x101),
            Event::Dispatch(TIMER),
            Event::Unhook,
            Event::KillTimer,
        ]
    );
}

/// Edges lost during the retirement release belong to Windows too: the
/// completed stop stays clean.
#[test]
fn edges_lost_during_the_retirement_release_leave_it_clean() {
    let mut steps = vec![ARM, key(0x1e, 0x100)];
    steps.extend((0..=PENDING).map(|_| during_next_submit(0x20, 0x100)));
    steps.push(Step::Quit);
    let (result, _) = run_fake(State::default(), steps);
    assert!(result.unwrap().unwrap().clean());
}
