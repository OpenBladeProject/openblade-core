//! The display brightness keys over a scripted step and Tray message, through
//! the role's `ActionEffects`. No WMI, window message or hook is used.
use super::*;
use crate::session_native::function_row::{
    effects::StageEffects,
    service::{Reply, Request, Service},
};
use openblade_platform_windows::{
    function_row_hook::executor::{ActionEffects, DisplayBrightnessUsage},
    key_input::{Inject, Sent, Sequence},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::{Mutex, atomic::Ordering},
};

use Direction::{Decrease, Increase};

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

fn record(event: Event) {
    EVENTS.with(|events| events.borrow_mut().push(event));
}

fn events() -> Vec<Event> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

fn notice(notice: FunctionRowNotice) -> Event {
    Event::FunctionRow(notice)
}

/// Answers each step from a script and records what it was asked.
#[derive(Default)]
struct Script {
    outcomes: Mutex<VecDeque<StepOutcome>>,
    steps: Mutex<Vec<(Direction, bool)>>,
}

impl Script {
    fn new(outcomes: impl IntoIterator<Item = StepOutcome>) -> Arc<Self> {
        Arc::new(Self {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            steps: Mutex::default(),
        })
    }

    fn steps(&self) -> Vec<(Direction, bool)> {
        std::mem::take(&mut self.steps.lock().unwrap())
    }
}

impl Stepper for Script {
    fn step(&self, direction: Direction, canceled: &AtomicBool) -> StepOutcome {
        self.steps
            .lock()
            .unwrap()
            .push((direction, canceled.load(Ordering::Acquire)));
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected step")
    }
}

/// The posts a Tray message would broadcast.
#[derive(Default)]
struct Tray {
    posts: Mutex<Vec<usize>>,
    fail: Option<u32>,
}

impl Broadcast for Arc<Tray> {
    fn post(&self, value: usize) -> Result<(), u32> {
        self.posts.lock().unwrap().push(value);
        self.fail.map_or(Ok(()), Err)
    }
}

impl Tray {
    fn posts(&self) -> Vec<usize> {
        std::mem::take(&mut self.posts.lock().unwrap())
    }
}

/// A Service and an injector these tests never reach: the status offers no
/// display usage, so a press takes the WMI route without a request.
struct Unreached;

impl Service for Unreached {
    fn send(&mut self, request: Request) -> Reply {
        panic!("unexpected request {request:?}")
    }
}

impl Inject for Unreached {
    fn send(&mut self, _: &Sequence) -> Sent {
        panic!("unexpected input")
    }
}

struct Rig {
    script: Arc<Script>,
    tray: Arc<Tray>,
    canceled: Arc<AtomicBool>,
    effects: StageEffects<Unreached>,
}

impl Rig {
    fn new(outcomes: impl IntoIterator<Item = StepOutcome>) -> Self {
        Self::with_tray(outcomes, Tray::default())
    }

    fn with_tray(outcomes: impl IntoIterator<Item = StepOutcome>, tray: Tray) -> Self {
        events();
        let script = Script::new(outcomes);
        let tray = Arc::new(tray);
        let osd = Osd::best_effort(Ok(Box::new(Arc::clone(&tray))), record);
        let display = DisplayBrightness::new(script.clone(), Arc::new(osd));
        let canceled = Arc::new(AtomicBool::new(false));
        let effects = StageEffects::new(
            record,
            Box::new(Unreached),
            Unreached,
            Arc::default(),
            display.effects(Arc::clone(&canceled), record),
        );
        Self {
            script,
            tray,
            canceled,
            effects,
        }
    }

    /// The executor's WMI route for one press of `direction`: the usage,
    /// then a step, and the OSD only after a confirmed level
    /// (`function_row_hook::executor`).
    fn press(&mut self, direction: Direction) -> EffectOutcome<u8> {
        assert_eq!(
            self.effects
                .display_brightness_usage(DisplayBrightnessUsage::Held(direction)),
            EffectOutcome::NotSubmitted
        );
        self.repeat(direction)
    }

    fn repeat(&mut self, direction: Direction) -> EffectOutcome<u8> {
        let outcome = self.effects.adjust_wmi_brightness(direction);
        if let EffectOutcome::Confirmed(level) = outcome {
            self.effects.show_brightness_osd(level);
        }
        outcome
    }
}

#[test]
fn a_press_the_service_does_not_take_takes_the_wmi_route() {
    let mut rig = Rig::new([]);
    // Managed falls back to WMI when the Service refuses the usage. A status
    // that does not offer it is that refusal, so nothing is sent
    // (`Unreached`) and the press is not submitted.
    for direction in [Decrease, Increase] {
        assert_eq!(
            rig.effects
                .display_brightness_usage(DisplayBrightnessUsage::Held(direction)),
            EffectOutcome::NotSubmitted
        );
    }
    assert!(events().is_empty());
    assert!(rig.script.steps().is_empty());
}

#[test]
fn a_confirmed_step_shows_its_readback_level_once() {
    let mut rig = Rig::new([StepOutcome::Changed(75), StepOutcome::Changed(25)]);
    assert_eq!(rig.press(Increase), EffectOutcome::Confirmed(75));
    assert_eq!(rig.press(Decrease), EffectOutcome::Confirmed(25));
    assert_eq!(rig.script.steps(), [(Increase, false), (Decrease, false)]);
    assert_eq!(rig.tray.posts(), [75, 25]);
    assert!(events().is_empty());
}

#[test]
fn a_held_key_steps_once_per_repeat() {
    let mut rig = Rig::new([
        StepOutcome::Changed(60),
        StepOutcome::Changed(70),
        StepOutcome::Changed(80),
    ]);
    assert_eq!(rig.press(Increase), EffectOutcome::Confirmed(60));
    assert_eq!(rig.repeat(Increase), EffectOutcome::Confirmed(70));
    assert_eq!(rig.repeat(Increase), EffectOutcome::Confirmed(80));
    assert_eq!(rig.tray.posts(), [60, 70, 80]);
}

#[test]
fn the_end_of_the_range_changes_nothing_and_shows_nothing() {
    // Managed SelectAdjacentLevel returns null at a boundary: no OSD, no error.
    let mut rig = Rig::new([StepOutcome::Unchanged, StepOutcome::Unchanged]);
    assert_eq!(rig.press(Increase), EffectOutcome::NoOp);
    assert_eq!(rig.repeat(Increase), EffectOutcome::NoOp);
    assert!(rig.tray.posts().is_empty());
    assert!(events().is_empty());
}

#[test]
fn an_unserved_display_endpoint_is_unsupported_and_recorded_once() {
    let mut rig = Rig::new([
        StepOutcome::Unavailable,
        StepOutcome::Unavailable,
        StepOutcome::Changed(50),
        StepOutcome::Unavailable,
    ]);
    // Managed finds no WMI row: nothing changes and the action does not fail.
    assert_eq!(rig.press(Decrease), EffectOutcome::Unsupported);
    assert_eq!(rig.repeat(Decrease), EffectOutcome::Unsupported);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::DisplayBrightnessUnavailable)]
    );
    assert_eq!(rig.repeat(Decrease), EffectOutcome::Confirmed(50));
    // A success ends the repeated failure, so the next one is recorded again.
    assert_eq!(rig.repeat(Decrease), EffectOutcome::Unsupported);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::DisplayBrightnessUnavailable)]
    );
    assert_eq!(rig.tray.posts(), [50]);
}

#[test]
fn a_refused_step_is_unsupported_and_ends_that_press() {
    let mut rig = Rig::new([
        StepOutcome::Refused,
        StepOutcome::Changed(40),
        StepOutcome::Changed(50),
    ]);
    // Nothing was submitted. Unsupported keeps the hook run going, as
    // managed's pump goes on after the controller's error.
    assert_eq!(rig.press(Increase), EffectOutcome::Unsupported);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::DisplayBrightnessNotApplied {
            possibly_submitted: false
        })]
    );
    // Managed drops the route when the controller throws: the press's
    // repeats change nothing.
    assert_eq!(rig.repeat(Increase), EffectOutcome::Unsupported);
    assert_eq!(rig.repeat(Increase), EffectOutcome::Unsupported);
    assert_eq!(rig.script.steps(), [(Increase, false)]);
    // The other key and the next press step again.
    assert_eq!(rig.press(Decrease), EffectOutcome::Confirmed(40));
    assert_eq!(rig.press(Increase), EffectOutcome::Confirmed(50));
    assert_eq!(rig.tray.posts(), [40, 50]);
}

#[test]
fn an_uncertain_step_shows_nothing_and_leaves_its_doubt_to_the_display_endpoint() {
    // The Display endpoint pauses every brightness write until an explicit
    // read resolves the step, so the run goes on (Unsupported) and only this
    // press's repeats stop.
    let mut rig = Rig::new([StepOutcome::Uncertain]);
    assert_eq!(rig.press(Decrease), EffectOutcome::Unsupported);
    assert_eq!(rig.repeat(Decrease), EffectOutcome::Unsupported);
    assert!(rig.tray.posts().is_empty());
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::DisplayBrightnessNotApplied {
            possibly_submitted: true
        })]
    );
}

#[test]
fn a_stopped_run_steps_with_its_cancellation() {
    let mut rig = Rig::new([StepOutcome::Refused]);
    rig.canceled.store(true, Ordering::Release);
    assert_eq!(rig.press(Increase), EffectOutcome::Unsupported);
    assert_eq!(rig.script.steps(), [(Increase, true)]);
}

#[test]
fn the_osd_posts_only_levels_within_0_to_100() {
    let mut rig = Rig::new([]);
    for level in [0, 1, 99, 100, 101, 255] {
        rig.effects.show_brightness_osd(level);
    }
    assert_eq!(rig.tray.posts(), [0, 1, 99, 100]);
    assert!(events().is_empty());
}

#[test]
fn a_failed_post_is_recorded_without_failing_the_step() {
    let mut rig = Rig::with_tray(
        [StepOutcome::Changed(30)],
        Tray {
            fail: Some(1400),
            ..Tray::default()
        },
    );
    assert_eq!(rig.press(Decrease), EffectOutcome::Confirmed(30));
    assert_eq!(rig.tray.posts(), [30]);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::BrightnessOsdNotDelivered(1400))]
    );
}

#[test]
fn a_failed_registration_leaves_the_null_osd() {
    events();
    let osd = Osd::best_effort(Err(8), record);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::BrightnessOsdUnavailable(8))]
    );
    let script = Script::new([StepOutcome::Changed(70)]);
    let display = DisplayBrightness::new(script.clone(), Arc::new(osd));
    let mut effects = StageEffects::new(
        record,
        Box::new(Unreached),
        Unreached,
        Arc::default(),
        display.effects(Arc::new(AtomicBool::new(false)), record),
    );
    // The step still succeeds; nothing is posted or recorded.
    assert_eq!(
        effects.adjust_wmi_brightness(Increase),
        EffectOutcome::Confirmed(70)
    );
    effects.show_brightness_osd(70);
    assert!(events().is_empty());
}

/// The Razer-driver worker's panel step runs this route as the hook's
/// executor runs it: a press starts afresh, a confirmed change shows the
/// OSD, and a refused or doubtful step ends that press's repeats.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn a_relayed_step_runs_the_route_as_the_hooks_executor() {
    events();
    let script = Script::new([
        StepOutcome::Changed(60),
        StepOutcome::Changed(70),
        StepOutcome::Unchanged,
        StepOutcome::Uncertain,
        StepOutcome::Refused,
        StepOutcome::Changed(30),
    ]);
    let tray = Arc::new(Tray::default());
    let osd = Osd::best_effort(Ok(Box::new(Arc::clone(&tray))), record);
    let display = DisplayBrightness::new(script.clone(), Arc::new(osd));
    let canceled = Arc::new(AtomicBool::new(false));
    let mut effects = display.effects(Arc::clone(&canceled), record);
    assert_eq!(
        effects.relayed(Increase, true),
        EffectOutcome::Confirmed(60)
    );
    assert_eq!(
        effects.relayed(Increase, false),
        EffectOutcome::Confirmed(70)
    );
    assert_eq!(effects.relayed(Increase, false), EffectOutcome::NoOp);
    assert_eq!(tray.posts(), [60, 70]);
    // A step in doubt: no OSD, and this press's repeats stop unsent.
    assert_eq!(effects.relayed(Increase, false), EffectOutcome::Unsupported);
    assert_eq!(effects.relayed(Increase, false), EffectOutcome::Unsupported);
    assert_eq!(
        events(),
        [notice(FunctionRowNotice::DisplayBrightnessNotApplied {
            possibly_submitted: true
        })]
    );
    // The next press steps again; a refusal halts it too.
    assert_eq!(effects.relayed(Increase, true), EffectOutcome::Unsupported);
    assert_eq!(effects.relayed(Increase, false), EffectOutcome::Unsupported);
    // A stop reaches the route as its cancellation.
    canceled.store(true, Ordering::Release);
    assert_eq!(
        effects.relayed(Decrease, true),
        EffectOutcome::Confirmed(30)
    );
    assert_eq!(
        script.steps(),
        [
            (Increase, false),
            (Increase, false),
            (Increase, false),
            (Increase, false),
            (Increase, false),
            (Decrease, true)
        ]
    );
    assert_eq!(tray.posts(), [30]);
}

/// The relay's port runs `relay_step`: the wire's direction reaches the
/// route unchanged, and only a flagged step starts a press afresh.
#[cfg(feature = "agent-snap-tap-driver-v1")]
#[test]
fn a_relay_step_keeps_its_direction_and_press_flag() {
    use crate::session_native::keyboard_driver::relay::wire::{Direction as Wire, Panel};
    events();
    let script = Script::new([
        StepOutcome::Changed(40),
        StepOutcome::Changed(60),
        StepOutcome::Refused,
        StepOutcome::Changed(70),
    ]);
    let tray = Arc::new(Tray::default());
    let osd = Osd::best_effort(Ok(Box::new(Arc::clone(&tray))), record);
    let display = DisplayBrightness::new(script.clone(), Arc::new(osd));
    let effects = Mutex::new(display.effects(Arc::new(AtomicBool::new(false)), record));
    assert_eq!(
        relay_step(&effects, Wire::Decrease, true),
        Panel::Changed(40)
    );
    assert_eq!(
        relay_step(&effects, Wire::Increase, true),
        Panel::Changed(60)
    );
    // A refusal halts this press: its repeat is not run, its next press is.
    assert_eq!(
        relay_step(&effects, Wire::Increase, false),
        Panel::NotApplied
    );
    assert_eq!(
        relay_step(&effects, Wire::Increase, false),
        Panel::NotApplied
    );
    assert_eq!(
        relay_step(&effects, Wire::Increase, true),
        Panel::Changed(70)
    );
    assert_eq!(
        script.steps(),
        [
            (Decrease, false),
            (Increase, false),
            (Increase, false),
            (Increase, false)
        ]
    );
    assert_eq!(tray.posts(), [40, 60, 70]);
}
