//! The worker's decisions against the managed vectors, and whole runs over a
//! simulated driver, desktop and supervisor.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use openblade_domain::function_row::{Actions, Device, Event, PrimaryMode};
use openblade_platform_windows::snap_tap::{
    driver::{
        delivery::{Feed, Lost, Tracker},
        output::{Decision, function_row_output_decision, output_decision},
        priority::OutputFailure,
        protocol::{
            self, ENABLE_INPUT_HOOK, ENUM_INPUT_HOOK, ENUM_TERMINAL_ERROR, HookRecord,
            NOTIFICATION, NOTIFICATION_LENGTH, Purpose, SEND_INPUT, SET_INPUT_HOOK, Stroke,
        },
        session::{Observer as _, RecordFailed},
        transport::{Check, Fault, Io},
    },
    profile::{PROFILES, Profile},
};

use super::*;
use crate::session_native::{
    driver_journal::Features,
    input_release::{Desktop, desktop_released},
    keyboard_driver::{
        admission::{Endpoint, Failure as AdmissionFailure},
        context::{ActionGuard, Cause, Context, Observer, Outcome, Pump},
    },
    snap_tap::status::{Failure, State},
};

const VECTORS: &str = include_str!("../../../../tests/data/snap-tap-driver-worker-vectors.txt");

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    VECTORS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split(' ').collect::<Vec<_>>())
        .filter(move |fields| fields[0] == kind)
}

fn flag(text: &str) -> bool {
    text == "1"
}

fn bit(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn decision_name(decision: Decision) -> &'static str {
    match decision {
        Decision::Allowed => "Allowed",
        Decision::TargetChanged => "TargetChanged",
        Decision::StopRequested => "StopRequested",
    }
}

#[test]
fn every_recorded_output_decision_matches_managed() {
    let mut count = 0;
    for fields in rows("outdec") {
        let value = |index: usize| fields[index].parse::<usize>().unwrap();
        let decision = output_decision(
            value(1),
            value(2),
            value(3),
            value(4),
            flag(fields[5]),
            flag(fields[6]),
        );
        assert_eq!(decision_name(decision), fields[7], "{fields:?}");
        count += 1;
    }
    for fields in rows("frdec") {
        let decision = function_row_output_decision(flag(fields[1]), flag(fields[2]));
        assert_eq!(decision_name(decision), fields[3], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 328);
}

#[test]
fn every_recorded_pause_decision_matches_managed() {
    let mut count = 0;
    for fields in rows("focus") {
        let read = Cell::new(false);
        let action = decide_focus_loss(
            flag(fields[1]),
            || {
                read.set(true);
                flag(fields[2])
            },
            flag(fields[3]),
        );
        let name = match action {
            FocusLoss::Keep => "Keep",
            FocusLoss::SuspendPriority => "SuspendPriority",
            FocusLoss::DesktopPause => "DesktopPause",
        };
        assert_eq!(
            (name, bit(read.get())),
            (fields[4], fields[5]),
            "{fields:?}"
        );
        count += 1;
    }
    for fields in rows("desktop") {
        let paused = can_take_desktop_pause(
            flag(fields[1]),
            flag(fields[2]),
            flag(fields[3]),
            flag(fields[4]),
            flag(fields[5]),
            fields[6].parse().unwrap(),
        );
        assert_eq!(bit(paused), fields[7], "{fields:?}");
        count += 1;
    }
    for fields in rows("frpause") {
        let paused = can_pause_for_function_row_context(
            flag(fields[1]),
            flag(fields[2]),
            flag(fields[3]),
            flag(fields[4]),
            flag(fields[5]),
            flag(fields[6]),
            fields[7].parse().unwrap(),
            flag(fields[8]),
        );
        assert_eq!(bit(paused), fields[9], "{fields:?}");
        count += 1;
    }
    for fields in rows("loopstate") {
        let state = loop_state(
            flag(fields[1]),
            flag(fields[2]),
            flag(fields[3]),
            flag(fields[4]),
        );
        assert_eq!(format!("{state:?}"), fields[5], "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 8 + 64 + 256 + 16);
}

#[test]
fn every_recorded_setup_decision_matches_managed() {
    let mut count = 0;
    for fields in rows("setup") {
        let display = (fields[1] != "~").then(|| flag(fields[1]));
        let read = Cell::new(false);
        let decision = decide_hook_setup(display, || {
            read.set(true);
            flag(fields[2])
        });
        assert_eq!(
            (format!("{decision:?}").as_str(), bit(read.get())),
            (fields[3], fields[4]),
            "{fields:?}"
        );
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn every_recorded_release_check_reads_as_managed() {
    let mut count = 0;
    for fields in rows("released") {
        let down = i32::from_str_radix(fields[1], 16).unwrap();
        let (desktop_reads, key_reads, ad_read) = (Cell::new(0), Cell::new(0), Cell::new(false));
        let released = all_released(
            |key| {
                key_reads.set(key_reads.get() + 1);
                if key == down { i16::MIN } else { 1 }
            },
            || {
                desktop_reads.set(desktop_reads.get() + 1);
                flag(if desktop_reads.get() == 1 {
                    fields[2]
                } else {
                    fields[3]
                })
            },
            || {
                ad_read.set(true);
                flag(fields[4])
            },
        );
        assert_eq!(
            [
                bit(released).to_owned(),
                desktop_reads.get().to_string(),
                key_reads.get().to_string(),
                bit(ad_read.get()).to_owned(),
            ],
            [fields[5], fields[6], fields[7], fields[8]],
            "{fields:?}"
        );
        count += 1;
    }
    assert_eq!(count, 40);
}

fn describe(failure: &Failure) -> String {
    format!(
        "{};{};{};{};{};{}",
        failure.component,
        failure.operation,
        failure.stage,
        failure.reason,
        bit(failure.may_have_submitted),
        failure.context.as_deref().map_or_else(
            || "-".to_owned(),
            |context| context.replace("; ", "|").replace(' ', "_")
        ),
    )
}

#[test]
fn every_recorded_worker_failure_is_named_as_managed() {
    let mut count = 0;
    for fields in rows("failure") {
        let (failure, expected) = match fields[1] {
            "lost" => {
                // Managed: 1E+ at 0 and 20+ at 3 ms, 20+ observed, seven
                // pumps, checked at 2000.4999 ms.
                let mut tracker = Tracker::default();
                tracker.expect(
                    Stroke {
                        scan: 0x1E,
                        down: true,
                    },
                    0,
                );
                tracker.expect(
                    Stroke {
                        scan: 0x20,
                        down: true,
                    },
                    30_000,
                );
                tracker.observe(0x20, false);
                for _ in 0..7 {
                    tracker.pumped();
                }
                (lost_failure(tracker.check(20_004_999).unwrap()), fields[2])
            }
            "desktop" => (input_desktop_unavailable(flag(fields[2])), fields[3]),
            "deferred" => (subscription_deferred(), fields[2]),
            "context" => (
                function_row_context_failure("Condition=Pump".to_owned(), flag(fields[2])),
                fields[3],
            ),
            other => panic!("{other}"),
        };
        assert_eq!(describe(&failure), expected, "{fields:?}");
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn every_recorded_stop_refusal_exit_matches_managed() {
    let mut count = 0;
    for fields in rows("stop") {
        let snap_failure = match fields[6] {
            "m0" => Some(OutputFailure::CountMismatch {
                any_submitted: false,
            }),
            "m1" => Some(OutputFailure::CountMismatch {
                any_submitted: true,
            }),
            "s" => Some(OutputFailure::SubmissionFailed),
            _ => None,
        };
        let loop_failure = match fields[9] {
            "snap" => Some(LoopFailure::Snap),
            "function" => Some(LoopFailure::FunctionRow),
            "other" => Some(LoopFailure::Other(subscription_deferred())),
            _ => None,
        };
        let exit = StopRefusal {
            snap_stop_refused: flag(fields[1]),
            function_stop_refused: flag(fields[2]),
            publish_failed: flag(fields[3]),
            session_failed: flag(fields[4]),
            snap_faulted: flag(fields[5]),
            snap_failure,
            function_faulted: flag(fields[7]),
            function_failed: flag(fields[8]),
            loop_failure: loop_failure.as_ref(),
            function_keys_settled: flag(fields[10]),
        };
        let clean: String = (0..8)
            .map(|mask| bit(exit.is_clean(mask & 4 != 0, mask & 2 != 0, mask & 1 != 0)))
            .collect();
        assert_eq!(
            (bit(exit.may_release()), clean.as_str()),
            (fields[11], fields[12]),
            "{fields:?}"
        );
        count += 1;
    }
    assert_eq!(count, 600);
}

#[test]
fn lost_failures_name_counts_only() {
    let failure = lost_failure(Lost {
        sent: 3,
        delivered: 1,
        pending: 2,
        oldest_age_ms: 2001,
        pumps: 9,
        overflow: true,
    });
    assert_eq!(
        failure.context.as_deref(),
        Some("Sent=3; Delivered=1; Pending=2; OldestAgeMs=2001; Pumps=9; Overflow=True")
    );
}

// Whole runs over a simulated machine.

const TICKS_PER_MS: u64 = 10_000;
const WINDOW: usize = 0x100;
const LAYOUT: usize = 0x409;

/// A change to the simulated machine at a chosen moment of a run.
type Change = fn(&Sim);

/// The simulated driver, desktop and supervisor of one run.
#[derive(Default)]
struct Sim {
    now: Cell<u64>,
    hooks: RefCell<Vec<HookRecord>>,
    packets: RefCell<VecDeque<Stroke>>,
    /// Strokes the driver accepted, in order.
    sent: RefCell<Vec<String>>,
    /// Accepted strokes Raw Input has not yet observed.
    undelivered: RefCell<Vec<Stroke>>,
    requests: RefCell<Vec<&'static str>>,
    enabled: Cell<bool>,
    closed: Cell<bool>,
    stop: Cell<bool>,
    stop_when_drained: Cell<bool>,
    /// Stop once this many strokes were sent.
    stop_after_sent: Cell<Option<usize>>,
    /// Leave the input desktop once every packet was read.
    leave_desktop_when_drained: Cell<bool>,
    /// Queue these packets at the first stop, for the drain.
    at_stop: RefCell<Vec<Stroke>>,
    /// The send, by index, that times out after it may have run.
    fail_send: Cell<Option<usize>>,
    /// A change that lands as the request with this code and index among
    /// its kind (sends or hook sets) arrives, before the transport's final
    /// check: a stop or focus change racing a submission.
    before_request: Cell<Option<(u32, usize, Change)>>,
    /// A change that lands at this input read, counted from 1.
    at_read: Cell<Option<(usize, Change)>>,
    /// A change that lands with the first stop the supervisor reports.
    on_stop: Cell<Option<Change>>,
    /// Stop once the worker polled the supervisor this often.
    stop_after_polls: Cell<Option<usize>>,
    polls: Cell<usize>,
    /// Input reads so far, and how many had run when the failing send did.
    reads: Cell<usize>,
    reads_at_failure: Cell<Option<usize>>,
    lose_delivery: Cell<bool>,
    /// Raw Input cannot observe the target, as for an elevated window.
    unobservable: Cell<bool>,
    /// A virtual key that goes down once the first hook is set.
    press_after_set: Cell<Option<i32>>,
    keys_down: RefCell<Vec<i32>>,
    foreground: Cell<usize>,
    other_desktop: Cell<bool>,
    statuses: RefCell<Vec<(State, Option<Failure>)>>,
    owned_records: RefCell<Vec<usize>>,
    row_events: RefCell<Vec<Event>>,
    row_not_ready: Cell<bool>,
    row_failed: Cell<bool>,
    /// The device the row context reports instead of the admitted one.
    row_device: Cell<Option<Device>>,
    /// The row context reads Fn as held.
    fn_held: Cell<bool>,
    /// Admissions of the device file, which runs each inside its bracket as
    /// `NativeIo` does: the open's two, then one per mutation.
    admissions: Cell<usize>,
    /// What the link saw of those brackets: closed windows and recorded
    /// admission times.
    windows_closed: Cell<usize>,
    admission_times: Cell<usize>,
    window_open: Cell<bool>,
    /// The worker's own display state once it registered, `None` until
    /// Windows reports one.
    display: Cell<Option<bool>>,
    display_watched: Cell<bool>,
    /// The registration's Win32 error.
    display_error: Cell<Option<u32>>,
    /// A change that lands after this many of the machine's sleeps.
    at_sleep: Cell<Option<(usize, Change)>>,
    sleeps: Cell<usize>,
    heartbeats: Cell<usize>,
    /// A change that lands while the first owned hook is recorded.
    on_record: Cell<Option<Change>>,
    /// The ownership record's write fails.
    record_fails: Cell<bool>,
}

fn strokes(text: &str) -> Vec<Stroke> {
    text.split_whitespace()
        .map(|token| Stroke {
            scan: u16::from_str_radix(&token[..2], 16).unwrap(),
            down: &token[2..] == "+",
        })
        .collect()
}

impl Sim {
    fn new(keys: &str) -> Rc<Self> {
        let sim = Rc::new(Self::default());
        sim.foreground.set(WINDOW);
        sim.stop_when_drained.set(true);
        sim.display.set(Some(true));
        sim.packets.borrow_mut().extend(strokes(keys));
        sim
    }

    fn sent(&self) -> String {
        self.sent.borrow().join(" ")
    }

    fn last(&self) -> (State, Option<Failure>) {
        self.statuses.borrow().last().cloned().unwrap()
    }

    fn failure(&self) -> Failure {
        self.last().1.unwrap()
    }

    /// How many sends or hook sets ran before this one.
    fn earlier_requests(&self, code: u32) -> usize {
        match code {
            SEND_INPUT => self.sent.borrow().len(),
            SET_INPUT_HOOK => self
                .requests
                .borrow()
                .iter()
                .filter(|request| **request == "set")
                .count(),
            ENABLE_INPUT_HOOK => 0,
            _ => usize::MAX,
        }
    }

    fn owned_hooks(&self, purpose: Purpose) -> usize {
        self.hooks
            .borrow()
            .iter()
            .filter(|record| {
                protocol::decode_hook(record.as_slice()).is_some_and(|hook| hook.is_owned(purpose))
            })
            .count()
    }
}

fn notification(stroke: Stroke) -> Vec<u8> {
    let mut packet = vec![0; NOTIFICATION_LENGTH];
    packet[8] = 2;
    packet[16] = 1;
    packet[22..24].copy_from_slice(&stroke.scan.to_le_bytes());
    packet[24] = u8::from(!stroke.down);
    packet
}

struct SimIo(Rc<Sim>, Bracket);

impl SimIo {
    fn admit(&mut self) -> bool {
        let sim = Rc::clone(&self.0);
        (self.1)(&mut || {
            assert!(sim.window_open.get(), "an admission outside its window");
            sim.admissions.set(sim.admissions.get() + 1);
            true
        })
    }
}

impl Io for SimIo {
    fn request(
        &mut self,
        code: u32,
        input: &[u8],
        _output: usize,
        _timeout_ms: u32,
        read_only: bool,
        can_submit: Option<Check<'_>>,
    ) -> Result<Option<Vec<u8>>, Fault> {
        if !read_only && !self.admit() {
            return Err(Fault::AdmissionChanged);
        }
        let sim = &self.0;
        assert!(!sim.window_open.get(), "a driver request inside a window");
        if let Some((kind, index, change)) = sim.before_request.get()
            && kind == code
            && index == sim.earlier_requests(code)
        {
            sim.before_request.set(None);
            change(sim);
        }
        if let Some(check) = can_submit
            && !check()
        {
            return Err(Fault::Deferred);
        }
        match code {
            ENUM_INPUT_HOOK => {
                let index = u32::from_le_bytes(input.try_into().unwrap()) as usize;
                match sim.hooks.borrow().get(index) {
                    Some(record) => Ok(Some(record.to_vec())),
                    None => Err(Fault::Win32(ENUM_TERMINAL_ERROR)),
                }
            }
            SET_INPUT_HOOK => {
                sim.requests.borrow_mut().push("set");
                sim.hooks
                    .borrow_mut()
                    .push(HookRecord::try_from(input).unwrap());
                if let Some(key) = sim.press_after_set.take() {
                    sim.keys_down.borrow_mut().push(key);
                }
                Ok(Some(Vec::new()))
            }
            ENABLE_INPUT_HOOK => {
                sim.requests.borrow_mut().push("enable");
                sim.enabled.set(true);
                Ok(Some(Vec::new()))
            }
            NOTIFICATION => {
                sim.now.set(sim.now.get() + 10 * TICKS_PER_MS);
                sim.reads.set(sim.reads.get() + 1);
                if let Some((read, change)) = sim.at_read.get()
                    && read == sim.reads.get()
                {
                    change(sim);
                }
                // Backstops: a run that waits for a stop gets one, and one that
                // ignores it fails instead of hanging.
                if sim.reads.get() > 1_000 {
                    sim.stop.set(true);
                }
                assert!(sim.reads.get() < 100_000, "the worker never ended");
                let next = sim.packets.borrow_mut().pop_front();
                if sim.packets.borrow().is_empty() {
                    if sim.stop_when_drained.get() && next.is_none() {
                        sim.stop.set(true);
                    }
                    if sim.leave_desktop_when_drained.get() {
                        sim.other_desktop.set(true);
                    }
                }
                Ok(next.map(notification))
            }
            SEND_INPUT => {
                let stroke = Stroke {
                    scan: u16::from_le_bytes([input[10], input[11]]),
                    down: input[12] == 0,
                };
                let index = sim.sent.borrow().len();
                sim.sent.borrow_mut().push(format!(
                    "{:02X}{}",
                    stroke.scan,
                    if stroke.down { '+' } else { '-' }
                ));
                if sim.fail_send.get() == Some(index) {
                    sim.reads_at_failure.set(Some(sim.reads.get()));
                    return Err(Fault::TimedOut);
                }
                if !sim.lose_delivery.get() {
                    sim.undelivered.borrow_mut().push(stroke);
                }
                Ok(Some(Vec::new()))
            }
            other => panic!("unexpected request {other:X}"),
        }
    }

    fn close(&mut self) -> Result<(), Fault> {
        self.0.requests.borrow_mut().push("close");
        self.0.closed.set(true);
        Ok(())
    }
}

struct SimDelivery(Rc<Sim>);

impl Delivery for SimDelivery {
    fn can_observe(&mut self, _target: usize) -> bool {
        !self.0.unobservable.get()
    }

    fn pump(&mut self, tracker: &mut Tracker) {
        for stroke in self.0.undelivered.borrow_mut().drain(..) {
            tracker.observe(stroke.scan, !stroke.down);
        }
        tracker.pumped();
    }
}

/// The worker's function row is the real context over the simulated world:
/// `row_failed` faults its status observation, `row_not_ready` leaves Driver
/// mode inactive, `row_device` replaces its verified device and `fn_held`
/// is its Fn observation.
type SimRow = Context<RowObserver, RowPump>;

struct RowObserver {
    sim: Rc<Sim>,
    device: Device,
}

impl Observer for RowObserver {
    fn verified_device(&self) -> Option<Device> {
        Some(self.sim.row_device.get().unwrap_or(self.device))
    }
    fn primary_mode(&self) -> Option<PrimaryMode> {
        Some(PrimaryMode::MultimediaKeys)
    }
    fn driver_mode_allows(&self) -> bool {
        !self.sim.row_not_ready.get()
    }
    fn blade18_admitted(&self) -> bool {
        !self.sim.row_not_ready.get()
    }
    fn observation_fault(&self) -> Option<Cause> {
        self.sim
            .row_failed
            .get()
            .then_some(Cause::new("IOException", None))
    }
    fn source_end(&self) -> Option<Option<Cause>> {
        None
    }
    fn blade18_reset_requested(&self) -> bool {
        false
    }
    fn function_key(&self) -> Option<bool> {
        Some(self.sim.fn_held.get())
    }
    fn blade18_function_key(&self) -> Option<bool> {
        Some(self.sim.fn_held.get())
    }
    fn blade18_known(&self) -> bool {
        true
    }
    fn take_delivery_feed(&mut self) -> Option<Feed> {
        None
    }
    fn cancel(&mut self) {}
    fn stop_observation(&mut self) -> Outcome {
        Outcome::Canceled
    }
    fn stop_observer(&mut self) -> Outcome {
        Outcome::Completed
    }
    fn stop_status_client(&mut self) -> Outcome {
        Outcome::Completed
    }
}

struct RowPump {
    sim: Rc<Sim>,
    guard: ActionGuard,
}

impl Pump for RowPump {
    fn try_enqueue(&mut self, event: Event) -> bool {
        self.sim.row_events.borrow_mut().push(event);
        true
    }
    fn reset(&mut self) {}
    fn performable(&self) -> Actions {
        Actions::ALL
    }
    fn guard(&self) -> &ActionGuard {
        &self.guard
    }
    fn leftover(&self) -> openblade_platform_windows::function_row_hook::executor::Leftover {
        openblade_platform_windows::function_row_hook::executor::Leftover::default()
    }
    fn stop(&mut self) -> Outcome {
        Outcome::Completed
    }
    fn stop_action_client(&mut self) -> Outcome {
        Outcome::Completed
    }
}

struct SimMachine {
    sim: Rc<Sim>,
    endpoint: Result<&'static Profile, AdmissionFailure>,
}

impl Machine for SimMachine {
    type Io = SimIo;
    type Gate = ();
    type Row = SimRow;
    type Delivery = SimDelivery;

    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure> {
        self.endpoint.map(|profile| Endpoint {
            path: r"\\?\rzcommon".to_owned(),
            identity_token: "00".to_owned(),
            profile,
        })
    }
    fn function_row(&mut self, device: Device) -> Result<SimRow, Unavailable> {
        Ok(Context::new(
            device,
            RowObserver {
                sim: self.sim.clone(),
                device,
            },
            RowPump {
                sim: self.sim.clone(),
                guard: ActionGuard::default(),
            },
        ))
    }
    fn open(&mut self, _endpoint: &Endpoint, bracket: Bracket) -> Result<SimIo, Unavailable> {
        let mut io = SimIo(self.sim.clone(), bracket);
        assert!(io.admit() && io.admit());
        Ok(io)
    }
    fn watch_display(&mut self) -> Result<(), Unavailable> {
        if let Some(code) = self.sim.display_error.get() {
            return Err(Unavailable {
                native_error: Some(code),
            });
        }
        self.sim.display_watched.set(true);
        Ok(())
    }
    fn display_on(&self) -> Option<bool> {
        self.sim
            .display
            .get()
            .filter(|_| self.sim.display_watched.get())
    }
    fn keyboard_speed(&mut self) -> Option<u32> {
        Some(31)
    }
    fn delivery(&mut self, _feed: Option<Feed>) -> Result<SimDelivery, Unavailable> {
        Ok(SimDelivery(self.sim.clone()))
    }
    fn enter_gate(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn sleep(&mut self, milliseconds: u32) {
        let sim = &self.sim;
        sim.now
            .set(sim.now.get() + u64::from(milliseconds) * TICKS_PER_MS);
        sim.sleeps.set(sim.sleeps.get() + 1);
        assert!(sim.sleeps.get() < 10_000, "the worker never left its wait");
        if let Some((sleeps, change)) = sim.at_sleep.get()
            && sleeps == sim.sleeps.get()
        {
            change(sim);
        }
    }
    fn foreground(&self) -> usize {
        self.sim.foreground.get()
    }
    fn window_layout(&self, window: usize) -> usize {
        if window == 0 { 0 } else { LAYOUT }
    }
    fn thread_layout(&self) -> usize {
        LAYOUT
    }
    fn map_scan(&self, scan: u32, _layout: usize) -> u32 {
        match scan {
            0x1E => 0x41,
            0x20 => 0x44,
            _ => 0,
        }
    }
    fn key_state(&self, key: i32) -> i16 {
        if self.sim.keys_down.borrow().contains(&key) {
            i16::MIN
        } else {
            0
        }
    }
    fn receives_input(&self) -> bool {
        !self.sim.other_desktop.get()
    }
}

#[derive(Clone)]
struct SimLink(Rc<Sim>);

impl Link for SimLink {
    fn should_stop(&self) -> bool {
        let sim = &self.0;
        sim.polls.set(sim.polls.get() + 1);
        if sim
            .stop_after_polls
            .get()
            .is_some_and(|polls| sim.polls.get() >= polls)
        {
            sim.stop.set(true);
        }
        if sim
            .stop_after_sent
            .get()
            .is_some_and(|count| sim.sent.borrow().len() >= count)
        {
            sim.stop.set(true);
        }
        if sim.stop.get() {
            let drained: Vec<Stroke> = sim.at_stop.borrow_mut().drain(..).collect();
            sim.packets.borrow_mut().extend(drained);
            if let Some(change) = sim.on_stop.take() {
                change(sim);
            }
        }
        sim.stop.get()
    }
    fn heartbeat(&self) {
        self.0.heartbeats.set(self.0.heartbeats.get() + 1);
    }
    fn progress_window(&self, open: bool) {
        let sim = &self.0;
        sim.window_open.set(open);
        if !open {
            sim.windows_closed.set(sim.windows_closed.get() + 1);
        }
    }
    fn record_owned(&self, owned: &[HookRecord]) -> Result<(), RecordFailed> {
        let sim = &self.0;
        assert!(
            sim.window_open.get(),
            "an ownership record outside its window"
        );
        if let Some(change) = sim.on_record.take() {
            change(sim);
        }
        if sim.record_fails.get() {
            return Err(RecordFailed);
        }
        sim.owned_records.borrow_mut().push(owned.len());
        Ok(())
    }
    fn enter(&self, _stage: &str, _now_ms: i64) {}
    fn hooks_set(&self, _count: usize) {}
    fn admission(&self, _elapsed_ms: i64) {
        let sim = &self.0;
        sim.admission_times.set(sim.admission_times.get() + 1);
    }
}

impl Clock for Rc<Sim> {
    fn now(&self) -> u64 {
        self.now.get()
    }
}

struct SimStatus(Rc<Sim>);

impl Publish for SimStatus {
    fn configure(&mut self, _features: Features) {}
    fn set_profile(&mut self, _profile: &'static Profile) {}
    fn function_row_unsupported(&mut self, _profile: &'static Profile) {}
    fn set_function_key_known(&mut self, _known: bool) {}
    fn publish(&mut self, state: State, failure: Option<Failure>) {
        let mut statuses = self.0.statuses.borrow_mut();
        // Transitions only, as the one-slot publisher coalesces repeats.
        if statuses.last() != Some(&(state, failure.clone())) {
            statuses.push((state, failure));
        }
    }
    fn failed(&self) -> bool {
        false
    }
}

fn profile(product_id: &str) -> &'static Profile {
    PROFILES
        .iter()
        .find(|profile| profile.product_id == product_id)
        .unwrap()
}

fn run_with(
    sim: &Rc<Sim>,
    endpoint: Result<&'static Profile, AdmissionFailure>,
    features: Features,
) -> i32 {
    let mut machine = SimMachine {
        sim: sim.clone(),
        endpoint,
    };
    run(
        &mut machine,
        &SimLink(sim.clone()),
        sim,
        &mut SimStatus(sim.clone()),
        features,
    )
}

fn run_on(sim: &Rc<Sim>, product_id: &str, features: Features) -> i32 {
    run_with(sim, Ok(profile(product_id)), features)
}

#[test]
fn every_device_admission_and_ownership_record_opens_the_progress_window() {
    let sim = Sim::new("1E+ 20+ 20- 1E-");
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    // The open's two admissions, then the hook sets, sends and clears.
    let admissions = sim.admissions.get();
    assert!(admissions > 2, "{admissions}");
    let records = sim.owned_records.borrow().len();
    assert_eq!(records, 2);
    assert_eq!(sim.windows_closed.get(), admissions + records);
    assert_eq!(sim.admission_times.get(), admissions);
    assert!(!sim.window_open.get());
}

#[test]
fn a_clean_run_forwards_by_priority_and_closes_with_its_hooks_owned() {
    let sim = Sim::new("1E+ 20+ 20- 1E-");
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    // D's press releases A, D's release restores A.
    assert_eq!(sim.sent(), "1E+ 1E- 20+ 20- 1E+ 1E-");
    assert_eq!(*sim.requests.borrow(), ["set", "set", "enable", "close"]);
    assert_eq!(*sim.owned_records.borrow(), [1, 2]);
    // The worker closes only its subscription; the guardian clears the
    // evidenced hooks once it proves the exit.
    assert_eq!(sim.owned_hooks(Purpose::SnapTap), 2);
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn a_stop_before_any_hook_ends_cleanly_without_a_mutation() {
    let sim = Sim::new("");
    sim.keys_down.borrow_mut().push(0x41);
    sim.stop.set(true);
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert!(sim.requests.borrow().is_empty());
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn a_failed_admission_reports_unavailable_and_opens_nothing() {
    let sim = Sim::new("");
    let code = run_with(
        &sim,
        Err(AdmissionFailure::CompetingController),
        Features::SNAP_TAP,
    );
    assert_eq!(code, ADMISSION);
    assert_eq!(sim.last().0, State::Unavailable);
    assert_eq!(sim.failure().reason, "CompetingController");
    assert!(sim.requests.borrow().is_empty());
}

#[test]
fn uncertain_output_stops_without_a_replay_or_release() {
    let sim = Sim::new("1E+ 20+ 20- 1E-");
    // A's release before D may have run.
    sim.fail_send.set(Some(1));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    assert_eq!(sim.sent(), "1E+ 1E-", "nothing follows the uncertain send");
    let failure = sim.failure();
    assert_eq!(sim.last().0, State::Failed);
    assert_eq!(failure.reason, "OutputSubmissionFailed");
    assert!(failure.may_have_submitted);
    assert!(sim.closed.get());
    assert_eq!(sim.owned_hooks(Purpose::SnapTap), 2);
}

#[test]
fn an_uncertain_repeat_stops_reading_input() {
    // D's release restores the held A, whose synthetic repeat then fails.
    let sim = Sim::new("1E+ 20+ 20-");
    sim.stop_when_drained.set(false);
    sim.fail_send.set(Some(5));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    assert_eq!(sim.sent(), "1E+ 1E- 20+ 20- 1E+ 1E+");
    assert_eq!(sim.failure().reason, "OutputSubmissionFailed");
    assert_eq!(
        Some(sim.reads.get()),
        sim.reads_at_failure.get(),
        "no input is read after the uncertain repeat"
    );
}

#[test]
fn a_key_windows_never_receives_stops_all_output() {
    let sim = Sim::new("1E+");
    sim.lose_delivery.set(true);
    sim.stop_when_drained.set(false);
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    let failure = sim.failure();
    assert_eq!(failure.reason, "OutputNotDelivered");
    assert!(failure.may_have_submitted);
    assert_eq!(
        failure.context.as_deref(),
        Some("Sent=1; Delivered=0; Pending=1; OldestAgeMs=2000; Pumps=201; Overflow=False")
    );
    assert_eq!(sim.sent(), "1E+", "the held key is never released blind");
}

#[test]
fn losing_the_input_desktop_while_idle_pauses_for_a_rearm() {
    let sim = Sim::new("1E+ 1E-");
    sim.stop_when_drained.set(false);
    sim.leave_desktop_when_drained.set(true);
    sim.foreground.set(0);
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN_PAUSE);
    let failure = sim.failure();
    assert_eq!(sim.last().0, State::Paused);
    assert_eq!(failure.reason, "InputDesktopUnavailable");
    assert_eq!(failure.context.as_deref(), Some("PhysicallyReleased=True"));
    // Without focus priority stays off: each key passes through once.
    assert_eq!(sim.sent(), "1E+ 1E-");
}

#[test]
fn a_key_pressed_during_setup_defers_the_subscription() {
    let sim = Sim::new("");
    sim.press_after_set.set(Some(0x10));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN_PAUSE);
    // The file is dropped without a close request; the guardian clears the
    // two evidenced hooks.
    assert_eq!(*sim.requests.borrow(), ["set", "set"]);
    assert!(!sim.enabled.get());
    assert_eq!(sim.last(), (State::Paused, Some(subscription_deferred())));
}

#[test]
fn a_stop_refusing_new_output_releases_what_was_delivered() {
    let sim = Sim::new("1E+ 20+");
    sim.stop_when_drained.set(false);
    // The stop arrives once A is down: D's press is refused before
    // submission and the delivered A is released.
    sim.stop_after_sent.set(Some(1));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.sent(), "1E+ 1E-");
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn function_row_keys_drain_at_the_stop() {
    let sim = Sim::new("1E+ 1E- 3B+");
    // F1's release arrives only while the worker drains.
    sim.at_stop.borrow_mut().extend(strokes("3B-"));
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), CLEAN);
    assert_eq!(sim.owned_hooks(Purpose::Combined), 14);
    assert_eq!(*sim.owned_records.borrow(), (1..=14).collect::<Vec<_>>());
    // Multimedia mode with Fn up: F1 is its action, never a key.
    assert_eq!(sim.sent(), "1E+ 1E-");
    assert_eq!(sim.row_events.borrow().len(), 2);
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn the_function_row_is_dropped_on_a_model_without_it() {
    let sim = Sim::new("");
    assert_eq!(run_on(&sim, "029F", Features::FUNCTION_ROW), ADMISSION);
    assert!(sim.requests.borrow().is_empty());

    let sim = Sim::new("1E+ 1E-");
    assert_eq!(run_on(&sim, "029F", Features::BOTH), CLEAN);
    assert_eq!(sim.owned_hooks(Purpose::SnapTap), 2);
    assert_eq!(sim.owned_hooks(Purpose::FunctionRow), 0);
}

/// Every signal of a link, in order; its records fail when told to.
#[derive(Default)]
struct Recorder {
    seen: RefCell<Vec<String>>,
    record_fails: bool,
}

impl Link for Recorder {
    fn should_stop(&self) -> bool {
        false
    }
    fn heartbeat(&self) {
        self.seen.borrow_mut().push("heartbeat".to_owned());
    }
    fn progress_window(&self, open: bool) {
        self.seen.borrow_mut().push(format!("window {open}"));
    }
    fn record_owned(&self, owned: &[HookRecord]) -> Result<(), RecordFailed> {
        self.seen
            .borrow_mut()
            .push(format!("record {}", owned.len()));
        if self.record_fails {
            return Err(RecordFailed);
        }
        Ok(())
    }
    fn enter(&self, _stage: &str, _now_ms: i64) {}
    fn hooks_set(&self, count: usize) {
        self.seen.borrow_mut().push(format!("hooks {count}"));
    }
    fn admission(&self, elapsed_ms: i64) {
        self.seen
            .borrow_mut()
            .push(format!("admission {elapsed_ms}"));
    }
}

#[test]
fn a_per_mutation_admission_is_bracketed_by_progress() {
    let sim = Sim::new("");
    let link = Recorder::default();
    let admitted = admit_with_progress(
        || {
            link.seen.borrow_mut().push("admit".to_owned());
            sim.now.set(sim.now.get() + 7 * TICKS_PER_MS);
            false
        },
        &link,
        &sim,
    );
    assert!(!admitted);
    // Progress is signalled before the window closes, so the supervisor
    // never sees a closed window with a stale heartbeat.
    assert_eq!(
        *link.seen.borrow(),
        [
            "heartbeat",
            "window true",
            "admit",
            "admission 7",
            "heartbeat",
            "window false"
        ]
    );
}

#[test]
fn an_ownership_record_is_bracketed_by_progress_even_when_it_fails() {
    let sim = Sim::new("");
    let machine = SimMachine {
        sim: sim.clone(),
        endpoint: Ok(profile("02C6")),
    };
    for (record_fails, expected) in [
        (
            false,
            &[
                "heartbeat",
                "window true",
                "record 1",
                "hooks 1",
                "heartbeat",
                "window false",
            ][..],
        ),
        (
            true,
            &[
                "heartbeat",
                "window true",
                "record 1",
                "heartbeat",
                "window false",
            ][..],
        ),
    ] {
        let link = Recorder {
            record_fails,
            ..Recorder::default()
        };
        let mut setup = Setup {
            machine: &machine,
            link: &link,
            clock: &sim,
        };
        let hook = protocol::encode_hook(0x1E, Purpose::SnapTap).unwrap();
        assert_eq!(setup.record_ownership(&[hook]).is_err(), record_fails);
        assert_eq!(*link.seen.borrow(), expected);
    }
}

mod runs;

/// The supervisor's rearm reads (`desktop_released`): this desktop before
/// and after the key scan, every key up, and A/D under the focused window's
/// layout or else this thread's.
struct ScriptedDesktop {
    desktop: std::cell::RefCell<std::collections::VecDeque<bool>>,
    window_layout: usize,
    thread_layout: usize,
    down: Option<i32>,
}

impl Desktop for ScriptedDesktop {
    fn foreground(&self) -> usize {
        0x10
    }
    fn window_layout(&self, window: usize) -> usize {
        assert_eq!(window, 0x10);
        self.window_layout
    }
    fn thread_layout(&self) -> usize {
        self.thread_layout
    }
    fn map_scan(&self, scan: u32, layout: usize) -> u32 {
        assert_ne!(layout, 0);
        match scan {
            0x1E => 0x41,
            0x20 => 0x44,
            _ => 0,
        }
    }
    fn key_state(&self, key: i32) -> i16 {
        if self.down == Some(key) { i16::MIN } else { 0 }
    }
    fn receives_input(&self) -> bool {
        self.desktop.borrow_mut().pop_front().unwrap_or(false)
    }
}

#[test]
fn the_rearm_reads_the_desktop_around_the_key_scan() {
    let desktop = |reads: &[bool], window_layout, thread_layout, down| ScriptedDesktop {
        desktop: std::cell::RefCell::new(reads.iter().copied().collect()),
        window_layout,
        thread_layout,
        down,
    };
    assert!(desktop_released(&desktop(&[true, true], 0x409, 0, None)));
    assert!(desktop_released(&desktop(&[true, true], 0, 0x409, None)));
    // Another desktop reports every key up: read it again after the scan.
    assert!(!desktop_released(&desktop(&[true, false], 0x409, 0, None)));
    assert!(!desktop_released(&desktop(&[false, true], 0x409, 0, None)));
    assert!(!desktop_released(&desktop(&[true, true], 0, 0, None)));
    assert!(!desktop_released(&desktop(
        &[true, true],
        0x409,
        0,
        Some(0x44)
    )));
    assert!(!desktop_released(&desktop(
        &[true, true],
        0x409,
        0,
        Some(0x10)
    )));
}
