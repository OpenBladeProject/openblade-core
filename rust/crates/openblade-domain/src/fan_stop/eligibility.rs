//! Managed `AutomaticFanStopEligibility` (`ServiceControlRuntime.FanStopAutomation.cs`):
//! whether automatic Stop may enter, the reason it last paused, and the
//! generation that orders a captured arm against every later boundary.
//!
//! Managed swaps the whole record by compare-and-exchange, so an enable or
//! resume captured before a boundary can never overwrite that boundary's
//! pause. Every change advances the generation, which makes value equality
//! here the identity managed compares.

use super::{EndReason, FanStopSettings};

/// Managed `FanStopAutomationPauseReason`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum PauseReason {
    None = 0,
    ManualAuto = 1,
    ModeChanged = 2,
    SessionChanged = 3,
    PowerChanged = 4,
    SafetyCondition = 5,
    AttemptFailed = 6,
    Restarted = 7,
}

impl PauseReason {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// Managed `AutomaticFanStopEligibilityMode`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Disabled,
    Paused,
    Armed,
}

/// Managed `FanStopAutomationState`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum AutomationState {
    Disabled = 0,
    Waiting = 1,
    Paused = 2,
    Stopped = 3,
}

impl AutomationState {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// Managed `PowerSource` wire values, as `FanStopPowerStrength` ranks them.
pub mod power {
    pub const PLUGGED_IN: i32 = 0;
    pub const BATTERY: i32 = 1;
    pub const USB_C: i32 = 2;
    pub const EXTERNAL_UNKNOWN: i32 = 3;

    /// Managed `FanStopPowerStrength`: zero for an unknown supply.
    pub const fn strength(source: i32) -> u8 {
        match source {
            PLUGGED_IN => 3,
            USB_C => 2,
            BATTERY => 1,
            _ => 0,
        }
    }
}

/// A boundary managed pauses automatic Stop at, by the rule its sites use.
///
/// The unconditional pauses (`PauseAutomaticFanStop`) replace any mode with
/// Paused and their reason. The others (`PauseAutomaticFanStopIfArmed`)
/// pause only an armed eligibility and still advance the generation, so an
/// arm captured before them fails; a Disabled or Paused eligibility keeps
/// its mode and reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Boundary {
    /// `SetFanStopModeAsync` Automatic from the control session.
    ManualAuto,
    /// `ActivateUserAsync`: a user activation.
    Activation,
    /// `SetFanStopSettingsAsync` found the configuration quarantined.
    Quarantine,
    /// If armed, `SessionChanged`: `BeginSessionAdmission`,
    /// `PrepareForServiceStopAsync` (Stop), `PrepareForLowPowerCoreAsync`
    /// (low power), `BeginResumeValidationAsync` and
    /// `ReleaseFanStopForLifecycleAsync`.
    Session,
    /// If armed, `ModeChanged`: an active profile or application intent
    /// change (`UpdateProfilesAsync`, `ReportApplicationContextAsync`,
    /// `ExpireApplicationContextAsync`, `CyclePerformanceShortcutAsync`,
    /// `ReapplyChangedSettingsAsync`), a Performance or Fans mutation
    /// (`ExecuteScopedMutationAsync`) and an owned handback at a power
    /// boundary (`ReleaseFanStopCoreAsync`).
    Mode,
    /// If armed and the supply grew stronger, `PowerChanged`
    /// (`PauseAutomaticFanStopForPowerIncrease`, from `ChangePowerSourceCore`
    /// and `HandleGuardianPowerBoundaryAsync`). Both are managed
    /// `PowerSource` wire values; an unknown previous supply never pauses.
    Power { from: i32, to: i32 },
    /// If armed, `SafetyCondition`: Fan Stop recovery is required, or the
    /// guardian's evidence is unresolved or failed
    /// (`MaintainAutomaticFanStopAsync`, `ObserveAutomaticFanStopCompletion`).
    Safety,
    /// If armed, `AttemptFailed`: an automatic Stop attempt was refused,
    /// failed or threw (`MaintainAutomaticFanStopAsync`).
    AttemptFailed,
    /// A released guardian operation, observed once
    /// (`ObserveAutomaticFanStopCompletion`). A completed thermal exit keeps
    /// the eligibility; any other end pauses it, if armed, by its reason.
    Released {
        completed: bool,
        end_reason: EndReason,
    },
}

impl Boundary {
    /// What the boundary does: `Some((reason, unconditional))`, or `None`
    /// for a boundary that leaves the eligibility untouched.
    fn pause(self) -> Option<(PauseReason, bool)> {
        Some(match self {
            Self::ManualAuto => (PauseReason::ManualAuto, true),
            Self::Activation => (PauseReason::SessionChanged, true),
            Self::Quarantine => (PauseReason::SafetyCondition, true),
            Self::Session => (PauseReason::SessionChanged, false),
            Self::Mode => (PauseReason::ModeChanged, false),
            Self::Power { from, to } => {
                let previous = power::strength(from);
                if previous == 0 || power::strength(to) <= previous {
                    return None;
                }
                (PauseReason::PowerChanged, false)
            }
            Self::Safety => (PauseReason::SafetyCondition, false),
            Self::AttemptFailed => (PauseReason::AttemptFailed, false),
            Self::Released {
                completed,
                end_reason,
            } => {
                if completed && end_reason == EndReason::ThermalThreshold {
                    return None;
                }
                (
                    match end_reason {
                        EndReason::PowerChanged => PauseReason::PowerChanged,
                        EndReason::SessionChanged => PauseReason::SessionChanged,
                        EndReason::CallerRequest => PauseReason::ManualAuto,
                        _ => PauseReason::SafetyCondition,
                    },
                    false,
                )
            }
        })
    }
}

/// Managed `AutomaticFanStopEligibility`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Eligibility {
    generation: u64,
    mode: Mode,
    reason: PauseReason,
}

impl Default for Eligibility {
    /// A new process: paused because it restarted, as managed initialises it.
    fn default() -> Self {
        Self {
            generation: 0,
            mode: Mode::Paused,
            reason: PauseReason::Restarted,
        }
    }
}

impl Eligibility {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn reason(&self) -> PauseReason {
        self.reason
    }
    pub fn armed(&self) -> bool {
        self.mode == Mode::Armed
    }

    fn advance(&mut self, mode: Mode, reason: PauseReason) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            mode,
            reason,
        };
    }

    /// Managed `PauseAutomaticFanStop`.
    pub fn pause(&mut self, reason: PauseReason) {
        self.advance(Mode::Paused, reason);
    }

    /// Managed `PauseAutomaticFanStopIfArmed`.
    pub fn pause_if_armed(&mut self, reason: PauseReason) {
        if self.armed() {
            self.advance(Mode::Paused, reason);
        } else {
            self.advance(self.mode, self.reason);
        }
    }

    /// Managed `DisableAutomaticFanStop`.
    pub fn disable(&mut self) {
        self.advance(Mode::Disabled, PauseReason::None);
    }

    /// Managed `ArmAutomaticFanStop`: arms only while the eligibility is
    /// still `expected`, the value captured before the request waited.
    pub fn arm(&mut self, expected: Eligibility) -> bool {
        if *self != expected {
            return false;
        }
        self.advance(Mode::Armed, PauseReason::None);
        true
    }

    /// Applies one managed pause site.
    pub fn at(&mut self, boundary: Boundary) {
        match boundary.pause() {
            Some((reason, true)) => self.pause(reason),
            Some((reason, false)) => self.pause_if_armed(reason),
            None => {}
        }
    }

    /// Managed `ProjectAutomaticFanStop`: the published automation state and
    /// pause reason for `settings`, where `stop_held` is a Fan Stop state of
    /// Stopped or Starting.
    pub fn project(
        &self,
        settings: &FanStopSettings,
        stop_held: bool,
    ) -> (AutomationState, PauseReason) {
        if !settings.automatic_enabled {
            return (AutomationState::Disabled, PauseReason::None);
        }
        let state = if stop_held {
            AutomationState::Stopped
        } else if self.armed() {
            AutomationState::Waiting
        } else {
            AutomationState::Paused
        };
        (state, self.reason)
    }
}
