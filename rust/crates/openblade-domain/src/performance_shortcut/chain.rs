//! Managed `ServiceReactiveLightingLoop`'s performance-shortcut composition:
//! the Agent selects the next preset from the latest verified writable status
//! (`BeginPerformanceShortcut`), chains presses optimistically until the
//! chain completes, stages the selected preset as an `UntilPowerSourceChange`
//! override (`CreatePerformanceShortcutOverride`), confirms a refused or lost
//! reply from a fresh readback (`PerformanceShortcutReadbackMatches`) and
//! decides the one notification of an outcome. Pure state and rules; the host
//! decodes the status, sends every request and posts every notification.

use super::{Cycle, input::Source, next};

/// Managed `PowerSource.ExternalUnknown`.
pub const EXTERNAL_UNKNOWN: i32 = 3;
/// Managed `PowerSource.Battery`.
const BATTERY: i32 = 1;
/// Managed `PowerSource.PluggedIn` and `PowerSource.UsbC`.
const PLUGGED_IN: i32 = 0;
const USB_C: i32 = 2;
/// Managed `DeviceObservationReason.RetainedPowerSource`.
const RETAINED_POWER_SOURCE: i32 = 3;
/// Managed `SessionControlAccess.Active`.
const ACTIVE: i32 = 0;
/// Managed `FanMode.Automatic`.
const AUTOMATIC: i32 = 0;
/// Managed `PerformancePreset.Custom`.
const CUSTOM: i32 = 5;
/// Managed `ControlOperationStatus`.
pub const STORED: u8 = 0;
pub const APPLIED: u8 = 1;
pub const BLOCKED: u8 = 2;
pub const FAILED: u8 = 3;

/// Managed `CustomPerformanceSettings` without its legacy GPU offsets, which
/// the ordinary shortcut intent always clears.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Custom {
    pub cpu: u8,
    pub gpu: u8,
    pub maximum_fans: bool,
}

impl Custom {
    /// Managed `CustomPerformanceSettings.Default`: Medium CPU, High GPU.
    pub const DEFAULT: Self = Self {
        cpu: 1,
        gpu: 2,
        maximum_fans: false,
    };

    /// Managed `IsWellFormed(cpu, gpu)`: a defined CPU level (Low to Boost)
    /// and a GPU level of Low, Medium or High.
    #[must_use]
    pub const fn well_formed(self) -> bool {
        self.cpu <= 3 && self.gpu <= 2
    }
}

/// Managed `CustomPerformanceCapabilities`.
#[derive(Clone, Copy, Debug)]
pub struct CustomCapabilities<'a> {
    /// `allowedCombinations` as CPU and GPU levels.
    pub combinations: &'a [(u8, u8)],
    pub maximum_fans: bool,
}

impl CustomCapabilities<'_> {
    /// Managed `Supports`: a well-formed capability that names the levels
    /// and, for maximum fans, admits them.
    #[must_use]
    pub fn supports(&self, custom: Custom) -> bool {
        !self.combinations.is_empty()
            && self.combinations.iter().all(|&(cpu, gpu)| {
                Custom {
                    cpu,
                    gpu,
                    maximum_fans: false,
                }
                .well_formed()
            })
            && custom.well_formed()
            && (!custom.maximum_fans || self.maximum_fans)
            && self.combinations.contains(&(custom.cpu, custom.gpu))
    }
}

/// What the composition reads of one status. Managed's members, decoded by
/// the host; an absent capability record is `None`.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub device_verified: bool,
    pub writes_blocked: bool,
    pub active_power_source: i32,
    pub observation_reason: i32,
    pub external_power_present: bool,
    pub control_access: i32,
    pub hyper_boost_restore_pending: bool,
    /// `ExternalChanges` holds Performance.
    pub external_performance: bool,
    /// `UnconfirmedWrites` holds Performance or Fans.
    pub unconfirmed_performance: bool,
    pub unconfirmed_fans: bool,
    /// `DesiredState.Performance.Value`.
    pub desired_performance: i32,
    /// `ConfirmedState`, when the status carries one.
    pub confirmed: Option<Confirmed>,
    /// `Capabilities`, when the status carries them.
    pub capabilities: Option<Capabilities<'a>>,
    /// `PerformanceOverride.CustomPerformance`.
    pub override_custom: Option<Custom>,
}

/// The confirmed members the composition reads.
#[derive(Clone, Copy, Debug)]
pub struct Confirmed {
    pub performance: Option<i32>,
    pub fans: Option<i32>,
    pub hyper_boost_active: Option<bool>,
    pub custom: Option<Custom>,
}

/// The capability members the composition reads.
#[derive(Clone, Copy, Debug)]
pub struct Capabilities<'a> {
    pub performance_presets: &'a [i32],
    pub custom: Option<CustomCapabilities<'a>>,
    pub ordinary_on_unclassified_external_power: bool,
}

impl View<'_> {
    /// Managed `IsPowerClassificationUnavailable`.
    #[must_use]
    pub const fn unclassified(&self) -> bool {
        self.active_power_source == EXTERNAL_UNKNOWN
            || self.observation_reason == RETAINED_POWER_SOURCE
    }

    /// Managed `ControlPowerSource`.
    #[must_use]
    pub const fn control_source(&self) -> i32 {
        if self.unclassified() {
            EXTERNAL_UNKNOWN
        } else {
            self.active_power_source
        }
    }

    /// Managed `UnclassifiedOrdinaryShortcutIsAdmitted`.
    #[must_use]
    pub fn ordinary_admitted(&self) -> bool {
        self.device_verified
            && !self.writes_blocked
            && self.external_power_present
            && self.control_access == ACTIVE
            && self
                .capabilities
                .is_some_and(|capabilities| capabilities.ordinary_on_unclassified_external_power)
            && !self.hyper_boost_restore_pending
            && self.confirmed.is_some_and(|confirmed| {
                confirmed.performance.is_some()
                    && confirmed.fans.is_some()
                    && confirmed.hyper_boost_active == Some(false)
            })
            && !self.unconfirmed_performance
            && !self.unconfirmed_fans
    }

    fn custom_capabilities(&self) -> Option<CustomCapabilities<'_>> {
        self.capabilities
            .and_then(|capabilities| capabilities.custom)
    }

    /// Managed `OrdinaryShortcutCustomIntent`: the saved override's levels,
    /// else the confirmed levels the model admits, else the default.
    #[must_use]
    pub fn ordinary_custom(&self) -> Custom {
        let supported = |custom: Custom| {
            self.custom_capabilities()
                .is_some_and(|capabilities| capabilities.supports(custom))
        };
        self.override_custom
            .or_else(|| {
                self.confirmed
                    .and_then(|confirmed| confirmed.custom)
                    .filter(|custom| supported(*custom))
            })
            .unwrap_or(Custom::DEFAULT)
    }

    /// Managed's admission of an ordinary Custom intent on unclassified
    /// power: the model supports it, and maximum fans only with Automatic
    /// confirmed fans.
    fn ordinary_custom_admitted(&self, custom: Custom) -> bool {
        self.custom_capabilities()
            .is_some_and(|capabilities| capabilities.supports(custom))
            && !(custom.maximum_fans
                && self.confirmed.and_then(|confirmed| confirmed.fans) != Some(AUTOMATIC))
    }
}

/// Managed `PerformanceShortcutIntent`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Intent {
    pub source: Source,
    /// The control power source the target was selected for.
    pub power_source: Option<i32>,
    /// The selected preset; none sends `cyclePerformanceShortcut` instead.
    pub target: Option<i32>,
    pub generation: i64,
}

/// The chain of presses: managed's generation counter, in-flight flag and
/// optimistic preset, which the host keeps under one lock with the latest
/// status.
#[derive(Clone, Copy, Debug, Default)]
pub struct Chain {
    generation: i64,
    in_flight: bool,
    optimistic: Option<i32>,
}

impl Chain {
    /// A new status replaced the latest one: managed forgets the optimistic
    /// preset unless a chain is in flight.
    pub fn status_replaced(&mut self) {
        if !self.in_flight {
            self.optimistic = None;
        }
    }

    /// Managed `BeginPerformanceShortcut`: a new generation, and the next
    /// preset from the optimistic one, the confirmed one changed outside
    /// OpenBlade, or the desired one.
    pub fn begin(&mut self, source: Source, status: Option<&View<'_>>) -> Intent {
        self.generation += 1;
        self.in_flight = true;
        let mut intent = Intent {
            source,
            power_source: None,
            target: None,
            generation: self.generation,
        };
        let Some(status) = status.filter(|status| status.device_verified && !status.writes_blocked)
        else {
            return intent;
        };
        let confirmed = status.confirmed.and_then(|confirmed| confirmed.performance);
        let current = self.optimistic.unwrap_or(match confirmed {
            Some(observed) if status.external_performance => observed,
            _ => status.desired_performance,
        });
        let control_source = status.control_source();
        intent.power_source = Some(control_source);
        let presets = status
            .capabilities
            .map_or(&[][..], |capabilities| capabilities.performance_presets);
        let selected = if status.unclassified() {
            let without_custom = !status.ordinary_custom_admitted(status.ordinary_custom());
            let mut admitted = [0; 16];
            let mut count = 0;
            for &preset in presets {
                // Managed builds a set: a repeated preset counts once.
                if (without_custom && preset == CUSTOM) || admitted[..count].contains(&preset) {
                    continue;
                }
                if count == admitted.len() {
                    break;
                }
                admitted[count] = preset;
                count += 1;
            }
            if status.ordinary_admitted() {
                next(Cycle::Ordinary, &admitted[..count], current)
            } else {
                None
            }
        } else {
            match control_source {
                PLUGGED_IN | USB_C => next(Cycle::External, presets, current),
                BATTERY => next(Cycle::Battery, presets, current),
                _ => None,
            }
        };
        if let Some(target) = selected {
            self.optimistic = Some(target);
            intent.target = Some(target);
        }
        intent
    }

    /// Managed `CompletePerformanceShortcut`: whether `generation` is still
    /// the latest press. Only the latest ends the chain, and a chain that was
    /// not applied forgets its optimistic preset.
    pub fn complete(&mut self, generation: i64, applied: bool) -> bool {
        if generation != self.generation {
            return false;
        }
        self.in_flight = false;
        if !applied {
            self.optimistic = None;
        }
        true
    }

    #[must_use]
    pub const fn optimistic(&self) -> Option<i32> {
        self.optimistic
    }
}

/// The Custom settings an override carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Settings {
    /// A preset destination carries none.
    None,
    /// The ordinary intent on unclassified power.
    Ordinary(Custom),
    /// The active power profile's Custom settings as saved, or the default
    /// when it has none: the host copies them from the status.
    Profile,
}

/// Managed `CreatePerformanceShortcutOverride`'s refusals, as its exception
/// messages, which the failure notification shows.
pub const STATE_UNAVAILABLE: &str = "The current laptop state is unavailable.";
pub const POWER_SOURCE_CHANGED: &str =
    "The power source changed before the selected mode could be applied.";
pub const ORDINARY_UNAVAILABLE: &str = "Ordinary thermal control is no longer available.";
pub const CUSTOM_NOT_ADMITTED: &str = "The requested Custom levels are not admitted.";

/// Managed `CreatePerformanceShortcutOverride`, against the status that is
/// latest when the send starts.
pub fn settings(
    status: Option<&View<'_>>,
    intent: &Intent,
    selected: i32,
) -> Result<Settings, &'static str> {
    let status = status.ok_or(STATE_UNAVAILABLE)?;
    if intent
        .power_source
        .is_some_and(|expected| status.control_source() != expected)
    {
        return Err(POWER_SOURCE_CHANGED);
    }
    let unclassified = status.unclassified();
    if unclassified && !status.ordinary_admitted() {
        return Err(ORDINARY_UNAVAILABLE);
    }
    if selected != CUSTOM {
        return Ok(Settings::None);
    }
    if !unclassified {
        return Ok(Settings::Profile);
    }
    let custom = status.ordinary_custom();
    if !status.ordinary_custom_admitted(custom) {
        return Err(CUSTOM_NOT_ADMITTED);
    }
    Ok(Settings::Ordinary(custom))
}

/// Managed `PerformanceShortcutReadbackMatches`: the refreshed status
/// confirms the target under the control power source it was selected for.
#[must_use]
pub fn readback_matches(intent: &Intent, refreshed: Option<&View<'_>>) -> bool {
    let (Some(target), Some(status)) = (intent.target, refreshed) else {
        return false;
    };
    status.device_verified
        && !status.writes_blocked
        && status
            .confirmed
            .and_then(|confirmed| confirmed.performance)
            .is_some_and(|confirmed| confirmed == target)
        && intent
            .power_source
            .is_none_or(|expected| status.control_source() == expected)
}

/// The Service's answer to the override or cycle request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply<'m> {
    /// A `ControlOperationResult`: its status and message.
    Result(u8, &'m str),
    /// The request failed or its reply is uncertain: managed's exception,
    /// with its message.
    Failed(&'m str),
}

impl Reply<'_> {
    /// Managed refreshes the confirmed state after anything but Applied.
    #[must_use]
    pub const fn needs_refresh(&self) -> bool {
        !matches!(self, Self::Result(APPLIED, _))
    }

    /// Whether the chain completes as applied, with the refresh's verdict.
    #[must_use]
    pub const fn applied(&self, confirmed: bool) -> bool {
        confirmed || matches!(self, Self::Result(APPLIED, _))
    }
}

/// The notification of an outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice<'m> {
    /// Managed `ShowApplied`: the Service's message.
    Applied(&'m str),
    /// Managed `ShowFailed`: the message of the failure.
    Failed(&'m str),
}

/// What the end of one send shows and reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outcome<'m> {
    pub notice: Option<Notice<'m>>,
    /// Managed throws or reports the failure to its error handler.
    pub failed: bool,
}

/// Managed `SendPerformanceShortcutAsync` after its reply and refresh. A
/// confirmed readback shows nothing (a failure it covered is still
/// reported); only the latest press notifies a failure; an Applied cycle
/// shows the Service's message, an Applied override showed its selection
/// already.
#[must_use]
pub fn outcome<'m>(
    intent: &Intent,
    reply: Reply<'m>,
    confirmed: bool,
    latest: bool,
) -> Outcome<'m> {
    let failed = |message| Outcome {
        notice: latest.then_some(Notice::Failed(message)),
        failed: true,
    };
    match reply {
        Reply::Failed(_) if confirmed => Outcome {
            notice: None,
            failed: true,
        },
        _ if confirmed => Outcome {
            notice: None,
            failed: false,
        },
        Reply::Failed(message) | Reply::Result(FAILED, message) => failed(message),
        Reply::Result(APPLIED, message) => Outcome {
            notice: intent.target.is_none().then_some(Notice::Applied(message)),
            failed: false,
        },
        Reply::Result(_, message) => Outcome {
            notice: (latest && intent.target.is_some()).then_some(Notice::Failed(message)),
            failed: false,
        },
    }
}

/// Managed `PerformanceShortcutNotificationText.TryGetSelectedPreset`: the
/// preset after the last " selected " of a Service message, without its
/// trailing periods. Managed parses it as an enum name or number; the native
/// Service writes only names, so a comma list of names is not parsed.
#[must_use]
pub fn selected_preset(message: &str) -> Option<i32> {
    const NAMES: [&str; 10] = [
        "Silent",
        "Balanced",
        "Performance",
        "BatterySaver",
        "BatteryBalanced",
        "Custom",
        "Turbo",
        "MaximumPower",
        "Gaming",
        "Creator",
    ];
    if message.trim().is_empty() {
        return None;
    }
    let start = message.rfind(" selected ")? + " selected ".len();
    let value = message[start..].trim_end_matches('.');
    if value == "Maximum Power" {
        return Some(7);
    }
    let trimmed = value.trim();
    if let Some(index) = NAMES.iter().position(|name| *name == trimmed) {
        return Some(index as i32);
    }
    trimmed
        .parse::<i32>()
        .ok()
        .filter(|preset| (0..NAMES.len() as i32).contains(preset))
}

#[cfg(test)]
mod tests;
