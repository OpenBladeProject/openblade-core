//! The action effects: managed `FunctionRowActionExecutor`.
//!
//! - The media keys, Project and Print Screen inject managed's key sequences
//!   (`media`).
//! - The keyboard brightness keys send `stepKeyboardBrightness`, and the
//!   display brightness keys hold `setDisplayBrightnessHidUsage`, through the
//!   Service (`service`).
//! - A display brightness press the Service does not take steps the panel
//!   through WMI with the Tray OSD (`display_brightness`), in a build that
//!   also selects the brightness write. Without it that route is a no-op
//!   recorded once per action.
//!
//! - The shared default Fn layer's navigation keys send the named key and
//!   Fn+T sends managed's touchpad toggle, `Ctrl+Win+F24` (`media`); Fn+P
//!   goes to the performance shortcut role when it is built beside this one,
//!   and Fn+R to the refresh-rate worker (`refresh`) in a build that also
//!   selects the refresh-rate write.
//!
//! A no-op behind a suppressed key would swallow it, leaving neither the
//! action nor the key. This module is therefore the one place that says which
//! actions can be performed now: `performable` for what the Agent performs
//! itself and `served` for what the Service's verified status says it takes.
//! The admission puts both in every observation and the policy suppresses no
//! other key. The no-ops below are reached only by a press admitted before
//! its action stopped being performable.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Acquire},
};

use openblade_domain::default_fn_layer::Shortcut;
use openblade_domain::function_row::{Action, Actions};
use openblade_platform_windows::{
    agent_diagnostics::{Event, FunctionRowNotice, NotApplied},
    function_row_hook::{
        Navigation,
        executor::{ActionEffects, Direction, DisplayBrightnessUsage, EffectOutcome, MediaEffect},
    },
    key_input::Inject,
};

#[cfg(openblade_function_row_brightness)]
use super::display_brightness::KeyEffects;
use super::{
    PerformancePort, RefreshPort, media,
    service::{self, Request, Service},
};

const MEDIA: Actions = Actions::NONE
    .with(Action::VolumeMute)
    .with(Action::VolumeDown)
    .with(Action::VolumeUp)
    .with(Action::Project)
    .with(Action::PreviousTrack)
    .with(Action::PlayPause)
    .with(Action::NextTrack)
    .with(Action::PrintScreen);
/// The display brightness keys.
pub(crate) const DISPLAY: Actions = Actions::NONE
    .with(Action::DisplayBrightnessDown)
    .with(Action::DisplayBrightnessUp);
const KEYBOARD: Actions = Actions::NONE
    .with(Action::KeyboardBrightnessDown)
    .with(Action::KeyboardBrightnessUp);

/// What the Agent performs itself now: the injected keys always, and the
/// display brightness keys only with the brightness write built and while the
/// Display endpoint publishes its route (`display_routed`).
pub(crate) fn performable(display_routed: bool) -> Actions {
    if cfg!(openblade_function_row_brightness) && display_routed {
        Actions::from_bits(MEDIA.bits() | DISPLAY.bits())
    } else {
        MEDIA
    }
}

/// The default Fn layer's shortcuts the Agent performs now.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct LayerShortcuts {
    pub(crate) performance: bool,
    pub(crate) refresh_rate: bool,
    pub(crate) touchpad: bool,
}

impl LayerShortcuts {
    /// What this build performs: the touchpad toggle always, Fn+P only with
    /// the performance shortcut role's queue, and Fn+R only with the
    /// refresh-rate write built and while the Display endpoint publishes its
    /// route (`display_routed`).
    pub(crate) const fn of(performance: bool, display_routed: bool) -> Self {
        Self {
            performance,
            refresh_rate: cfg!(openblade_function_row_refresh) && display_routed,
            touchpad: true,
        }
    }
}

/// What one verified status says the Service takes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Served {
    /// `capabilities.supportsKeyboardBrightness`.
    pub(crate) keyboard_brightness: bool,
    /// `displayBrightnessHidAvailability` is Available.
    pub(crate) display_usage: bool,
}

/// The actions the Service performs for the Agent, by its status.
pub(crate) fn served(served: Served) -> Actions {
    let mut bits = 0;
    if served.keyboard_brightness {
        bits |= KEYBOARD.bits();
    }
    if served.display_usage {
        bits |= DISPLAY.bits();
    }
    Actions::from_bits(bits)
}

/// Tell the admission what the Agent performs itself: `performance` is
/// whether Fn+P has a destination.
pub(crate) fn admit(admission: &super::Admission, performance: bool, display_routed: bool) {
    admission.set_performable(performable(display_routed));
    admission.set_layer_shortcuts(LayerShortcuts::of(performance, display_routed));
}

/// Keep what the admission holds in step with the Display endpoint's route,
/// from its current state on.
#[cfg(openblade_function_row_display)]
pub(crate) fn watch<R>(
    admission: &Arc<super::Admission>,
    performance: bool,
    port: &crate::session_native::display_query::DisplayPort<R>,
) {
    let admission = Arc::downgrade(admission);
    port.watch(Box::new(move |routed| {
        if let Some(admission) = admission.upgrade() {
            admit(&admission, performance, routed);
        }
    }));
}

/// One hook run's effects, on its action worker.
pub(crate) struct StageEffects<S> {
    record: fn(Event),
    /// The actions whose missing route was recorded.
    #[cfg(not(openblade_function_row_brightness))]
    noted: u16,
    /// The last failure recorded, so a held key records a repeated one once.
    last: Option<FunctionRowNotice>,
    input: Box<dyn Inject>,
    service: S,
    /// The latest verified status says the Service takes the display usage.
    usage: Arc<AtomicBool>,
    /// The display usage this run sent and has not released. Its repeats and
    /// its release go to the Service whatever the status says now.
    holding: Option<Direction>,
    #[cfg(openblade_function_row_brightness)]
    display: KeyEffects,
    performance: Option<PerformancePort>,
    refresh: Option<RefreshPort>,
}

impl<S: Service> StageEffects<S> {
    pub(crate) fn new(
        record: fn(Event),
        input: Box<dyn Inject>,
        service: S,
        usage: Arc<AtomicBool>,
        #[cfg(openblade_function_row_brightness)] display: KeyEffects,
    ) -> Self {
        Self {
            record,
            #[cfg(not(openblade_function_row_brightness))]
            noted: 0,
            last: None,
            input,
            service,
            usage,
            holding: None,
            #[cfg(openblade_function_row_brightness)]
            display,
            performance: None,
            refresh: None,
        }
    }

    /// Fn+P goes to `performance` and Fn+R to `refresh`.
    pub(crate) fn with_shortcuts(
        mut self,
        performance: Option<PerformancePort>,
        refresh: Option<RefreshPort>,
    ) -> Self {
        self.performance = performance;
        self.refresh = refresh;
        self
    }

    #[cfg(test)]
    pub(crate) fn service_mut(&mut self) -> &mut S {
        &mut self.service
    }

    /// Record a failure once per run of the same one; a success ends the run.
    fn note(&mut self, action: Action, reason: Option<NotApplied>) {
        let notice = reason.map(|reason| FunctionRowNotice::ActionNotApplied { action, reason });
        if let Some(notice) = notice.filter(|notice| self.last != Some(*notice)) {
            (self.record)(Event::FunctionRow(notice));
        }
        self.last = notice;
    }

    /// Without the brightness write a display brightness press the Service
    /// does not take has no route: recorded once per action.
    #[cfg(not(openblade_function_row_brightness))]
    fn not_admitted<T>(&mut self, action: Action) -> EffectOutcome<T> {
        let bit = 1 << action as u16;
        if self.noted & bit == 0 {
            self.noted |= bit;
            (self.record)(Event::FunctionRow(FunctionRowNotice::EffectNotAdmitted(
                action,
            )));
        }
        EffectOutcome::Unsupported
    }

    /// A press the Service does not take steps the panel instead.
    #[cfg(openblade_function_row_brightness)]
    fn without_usage(&mut self, direction: Direction) -> EffectOutcome<()> {
        self.display.press(direction);
        EffectOutcome::NotSubmitted
    }

    /// Without the brightness write there is no other route: Unsupported,
    /// never NotSubmitted, so the executor selects no WMI route.
    #[cfg(not(openblade_function_row_brightness))]
    fn without_usage(&mut self, direction: Direction) -> EffectOutcome<()> {
        self.not_admitted(display_action(direction))
    }
}

const fn display_action(direction: Direction) -> Action {
    match direction {
        Direction::Decrease => Action::DisplayBrightnessDown,
        Direction::Increase => Action::DisplayBrightnessUp,
    }
}

impl<S: Service> ActionEffects for StageEffects<S> {
    fn media(&mut self, effect: MediaEffect) -> EffectOutcome<()> {
        let (outcome, reason) = media::outcome(self.input.send(&media::sequence(effect)));
        self.note(media::action(effect), reason);
        outcome
    }

    fn step_keyboard_brightness_until_power_source_change(
        &mut self,
        direction: Direction,
    ) -> EffectOutcome<()> {
        let reply = self.service.send(Request::KeyboardBrightness(direction));
        let (outcome, reason) = service::keyboard_brightness(reply);
        self.note(
            match direction {
                Direction::Decrease => Action::KeyboardBrightnessDown,
                Direction::Increase => Action::KeyboardBrightnessUp,
            },
            reason,
        );
        outcome
    }

    fn display_brightness_usage(&mut self, usage: DisplayBrightnessUsage) -> EffectOutcome<()> {
        let idle = self.holding.is_none();
        let direction = match usage {
            DisplayBrightnessUsage::Held(direction) => {
                // Managed asks the Service first and steps through WMI when
                // it refuses. A status that does not offer the usage is that
                // refusal already, possibly from a Service that does not
                // serve the request at all, so nothing is sent.
                if idle && !self.usage.load(Acquire) {
                    return self.without_usage(direction);
                }
                direction
            }
            // The executor releases only a usage it may hold.
            DisplayBrightnessUsage::Released => self.holding.unwrap_or(Direction::Increase),
        };
        let reply = self.service.send(Request::DisplayUsage(usage));
        let (outcome, reason) = service::display_usage(usage, reply);
        self.note(display_action(direction), reason);
        match (usage, outcome) {
            (
                DisplayBrightnessUsage::Held(_),
                EffectOutcome::Confirmed(()) | EffectOutcome::PossiblySubmitted,
            ) => self.holding = Some(direction),
            (DisplayBrightnessUsage::Released, EffectOutcome::Confirmed(())) => {
                self.holding = None;
            }
            // The Service blocked a new press: managed's WMI fallback.
            (DisplayBrightnessUsage::Held(_), EffectOutcome::NotSubmitted) if idle => {
                return self.without_usage(direction);
            }
            _ => {}
        }
        outcome
    }

    #[cfg(openblade_function_row_brightness)]
    fn adjust_wmi_brightness(&mut self, direction: Direction) -> EffectOutcome<u8> {
        self.display.adjust(direction)
    }

    #[cfg(openblade_function_row_brightness)]
    fn show_brightness_osd(&mut self, confirmed_level: u8) {
        self.display.show(confirmed_level);
    }

    #[cfg(not(openblade_function_row_brightness))]
    fn adjust_wmi_brightness(&mut self, direction: Direction) -> EffectOutcome<u8> {
        self.not_admitted(display_action(direction))
    }

    #[cfg(not(openblade_function_row_brightness))]
    fn show_brightness_osd(&mut self, _confirmed_level: u8) {}

    fn navigation(&mut self, key: Navigation) -> EffectOutcome<()> {
        media::outcome(self.input.send(&media::navigation(key))).0
    }

    fn layer_shortcut(&mut self, shortcut: Shortcut) -> EffectOutcome<()> {
        let queue = match shortcut {
            Shortcut::Touchpad => return media::outcome(self.input.send(&media::TOUCHPAD)).0,
            Shortcut::Performance => &self.performance,
            Shortcut::RefreshRate => &self.refresh,
        };
        match queue {
            Some(queue) => {
                queue();
                EffectOutcome::Confirmed(())
            }
            None => EffectOutcome::Unsupported,
        }
    }
}
