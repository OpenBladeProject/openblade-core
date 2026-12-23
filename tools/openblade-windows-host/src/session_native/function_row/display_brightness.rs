//! The display brightness keys: managed `FunctionRowActionExecutor`'s WMI
//! route (`AdjustDisplayBrightnessAsync` over
//! `WmiDisplayBrightnessController`) and the Tray brightness OSD
//! (`WindowsTrayBrightnessOsdNotifier`).
//!
//! Managed first holds the display-brightness HID usage through a Service
//! command and steps through WMI only when the Service refuses it
//! (`Blocked`). The role does the same (`effects`, `service`), and a press
//! the Service does not take, or that its status does not offer, takes this
//! route: one step per press and per repeat, through the Display endpoint's
//! brightness write and its checkpoint (`display_query::DisplayPort`). As in managed,
//! the step is not a manual display operation: it sets no manual hold and
//! leaves display automation as it was (`Recovery::begin_step`).
//! Only a confirmed change shows the OSD; managed shows none when WMI has no
//! level to move to or the step fails. A failed step ends that press's
//! repeats, as managed drops its route when the controller throws. A refused
//! one submitted nothing, so it reports `Unsupported` and the hook runs on,
//! as managed's pump does after the error.
use crate::session_native::display_query::{DisplayPort, StepOutcome};
use openblade_platform_windows::{
    agent_diagnostics::{Event, FunctionRowNotice},
    function_row_hook::executor::{Direction, EffectOutcome},
    tray_message::TrayMessage,
};
use openblade_windows_host::session_events::EventEndpoint;
use std::sync::{Arc, atomic::AtomicBool};

/// One blocking step of the panel's brightness.
pub(crate) trait Stepper: Send + Sync {
    fn step(&self, direction: Direction, canceled: &AtomicBool) -> StepOutcome;
}

impl Stepper for DisplayPort {
    fn step(&self, direction: Direction, canceled: &AtomicBool) -> StepOutcome {
        DisplayPort::step(self, direction, canceled)
    }
}

/// The route the Razer-driver worker's relay steps through: the same port,
/// with the relayed step's bounded wait for the display operation gate
/// (`DisplayPort::relayed_step`).
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) struct Relayed(pub(crate) Arc<DisplayPort>);

/// One relayed panel step on the relay's own effects, as its port runs it
/// off the runtime: the wire's direction and press flag, and the answer
/// the worker gets (`keyboard_driver::relay::endpoint::panel`).
#[cfg(feature = "agent-snap-tap-driver-v1")]
pub(crate) fn relay_step(
    effects: &std::sync::Mutex<KeyEffects>,
    direction: crate::session_native::keyboard_driver::relay::wire::Direction,
    press: bool,
) -> crate::session_native::keyboard_driver::relay::wire::Panel {
    use crate::session_native::keyboard_driver::relay::endpoint;
    let outcome = effects
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .relayed(endpoint::direction(direction), press);
    endpoint::panel(outcome)
}

#[cfg(feature = "agent-snap-tap-driver-v1")]
impl Stepper for Relayed {
    fn step(&self, direction: Direction, canceled: &AtomicBool) -> StepOutcome {
        self.0.relayed_step(direction, canceled)
    }
}

/// One registered Tray message.
pub(crate) trait Broadcast: Send + Sync {
    /// Post `value` as `wParam`; the error is the Win32 error code.
    fn post(&self, value: usize) -> Result<(), u32>;
}

impl Broadcast for TrayMessage {
    fn post(&self, value: usize) -> Result<(), u32> {
        TrayMessage::post(self, value)
    }
}

/// Managed `IDisplayBrightnessOsd` from `CreateBestEffort`: the registered
/// Tray message, or the null OSD when it could not be registered.
pub(crate) struct Osd {
    message: Option<Box<dyn Broadcast>>,
    record: fn(Event),
}

impl Osd {
    /// Managed `CreateBestEffort`: a failed registration is recorded and
    /// leaves the null OSD; the role runs on without it.
    pub(crate) fn best_effort(created: Result<Box<dyn Broadcast>, u32>, record: fn(Event)) -> Self {
        let message = created
            .inspect_err(|&error| {
                record(Event::FunctionRow(
                    FunctionRowNotice::BrightnessOsdUnavailable(error),
                ));
            })
            .ok();
        Self { message, record }
    }

    /// The current user's `DisplayBrightnessChangedMessageName`, from this
    /// process's token user and session as managed `Program` derives it.
    pub(crate) fn current_user(record: fn(Event)) -> Self {
        use crate::windows_token::{Identity, process_token};
        let created = process_token()
            .and_then(|token| Identity::read(&token))
            .map_err(|error| error.raw_os_error().map_or(0, |code| code as u32))
            .and_then(|identity| {
                let name =
                    EventEndpoint::new(&identity.sid, identity.session).display_brightness_changed;
                TrayMessage::register(&name).map(|message| Box::new(message) as Box<dyn Broadcast>)
            });
        Self::best_effort(created, record)
    }

    /// Managed `Show`: a level above 100 is never posted, and a failed post
    /// is recorded without failing the action.
    fn show(&self, level: u8) {
        let Some(message) = &self.message else {
            return;
        };
        if level > 100 {
            return;
        }
        if let Err(error) = message.post(usize::from(level)) {
            (self.record)(Event::FunctionRow(
                FunctionRowNotice::BrightnessOsdNotDelivered(error),
            ));
        }
    }
}

/// The role's route and OSD, shared by every hook run.
#[derive(Clone)]
pub(crate) struct DisplayBrightness {
    stepper: Arc<dyn Stepper>,
    osd: Arc<Osd>,
}

impl DisplayBrightness {
    pub(crate) fn new(stepper: Arc<dyn Stepper>, osd: Arc<Osd>) -> Self {
        Self { stepper, osd }
    }

    /// One hook run's effects, which `canceled` ends before submission.
    pub(crate) fn effects(&self, canceled: Arc<AtomicBool>, record: fn(Event)) -> KeyEffects {
        KeyEffects {
            shared: self.clone(),
            canceled,
            record,
            halted: [false; 2],
            last: None,
        }
    }
}

/// One hook run's display brightness effects, on its action worker.
pub(crate) struct KeyEffects {
    shared: DisplayBrightness,
    canceled: Arc<AtomicBool>,
    record: fn(Event),
    /// Per direction: a step of the current press failed, so its repeats
    /// change nothing until the next press.
    halted: [bool; 2],
    /// The last notice recorded, so a held key records a repeated failure once.
    last: Option<FunctionRowNotice>,
}

impl KeyEffects {
    /// A press of `direction` takes this route: it starts afresh.
    pub(crate) fn press(&mut self, direction: Direction) {
        self.halted[direction as usize] = false;
    }

    pub(crate) fn adjust(&mut self, direction: Direction) -> EffectOutcome<u8> {
        if self.halted[direction as usize] {
            return EffectOutcome::Unsupported;
        }
        let outcome = self.shared.stepper.step(direction, &self.canceled);
        let (effect, notice) = match outcome {
            StepOutcome::Changed(level) => (EffectOutcome::Confirmed(level), None),
            StepOutcome::Unchanged => (EffectOutcome::NoOp, None),
            StepOutcome::Unavailable => (
                EffectOutcome::Unsupported,
                Some(FunctionRowNotice::DisplayBrightnessUnavailable),
            ),
            StepOutcome::Refused => (
                EffectOutcome::Unsupported,
                Some(FunctionRowNotice::DisplayBrightnessNotApplied {
                    possibly_submitted: false,
                }),
            ),
            // The Display endpoint's recovery record pauses every brightness
            // write until the next step's own read or an explicit one
            // resolves this step (a poisoned lock fails every later write
            // too), so the doubt is latched there: the run goes on, and this
            // press's repeats stop.
            StepOutcome::Uncertain => (
                EffectOutcome::Unsupported,
                Some(FunctionRowNotice::DisplayBrightnessNotApplied {
                    possibly_submitted: true,
                }),
            ),
        };
        if matches!(outcome, StepOutcome::Refused | StepOutcome::Uncertain) {
            self.halted[direction as usize] = true;
        }
        if let Some(notice) = notice.filter(|notice| self.last != Some(*notice)) {
            (self.record)(Event::FunctionRow(notice));
        }
        self.last = notice;
        effect
    }

    /// Only the executor's confirmed level reaches here.
    pub(crate) fn show(&self, level: u8) {
        self.shared.osd.show(level);
    }

    /// One step the Razer-driver worker relays (`keyboard_driver::relay`):
    /// the executor's WMI step for that press or repeat, with the OSD after
    /// a confirmed change, as this route runs it for the Windows hook.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    pub(crate) fn relayed(&mut self, direction: Direction, press: bool) -> EffectOutcome<u8> {
        if press {
            self.press(direction);
        }
        let outcome = self.adjust(direction);
        if let EffectOutcome::Confirmed(level) = outcome {
            self.show(level);
        }
        outcome
    }
}

#[cfg(test)]
#[path = "display_brightness_tests.rs"]
mod tests;
