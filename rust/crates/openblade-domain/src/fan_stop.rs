//! The pure Fan Stop domain shared by the native Service and its future
//! guardian: managed `FanStopSettings`, the automatic-Stop eligibility and,
//! with the `fan-stop` feature, its cool timer, `FanStopThermalPolicy`, the guardian
//! reservation store (`FanStopGuardianStore`), the direct-duty journal
//! (`So6120DirectDutyJournal`), the guardian process frames and owner
//! status (`FanStopGuardianTransport`), the direct-duty operation and its session
//! rules (`So6120DirectDutyCoordinator`, `So6120DirectDutySession`), the
//! safety sampler with its admission conditions
//! (`So6120ServiceSafetySampler`, `So6120ServiceAdmissionPolicies`), the
//! reviewed model contracts (`FanStopModelContract`) and the typed EC host
//! mailbox (`So6120HostMailboxTransaction`).
//! Nothing here performs I/O: storage sits behind traits, controller
//! effects are typed `duty::Boundary` calls, the mailbox drives an injected
//! one-byte port, and the host injects every clock.

#[cfg(feature = "fan-stop")]
pub mod admission;
#[cfg(feature = "fan-stop")]
pub mod automatic;
#[cfg(feature = "fan-stop")]
pub mod contract;
#[cfg(feature = "fan-stop")]
pub mod duty;
pub mod eligibility;
#[cfg(feature = "fan-stop")]
pub mod guardian;
#[cfg(feature = "fan-stop")]
pub mod journal;
#[cfg(feature = "fan-stop")]
pub mod mailbox;
#[cfg(feature = "fan-stop")]
pub mod reservation;
#[cfg(feature = "fan-stop")]
pub mod sampler;
mod settings;
#[cfg(feature = "fan-stop")]
pub mod thermal;

pub use settings::{FanStopSettings, end_mode};

/// Managed `FanStopEndReason`, with its wire value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(i32)]
pub enum EndReason {
    #[default]
    None = 0,
    ThermalThreshold = 1,
    SafetyCondition = 2,
    PowerChanged = 3,
    SessionChanged = 4,
    CallerRequest = 5,
}

impl EndReason {
    pub const fn wire(self) -> i32 {
        self as i32
    }

    /// The reason a wire value names, or `None` for one managed's
    /// `Enum.IsDefined` refuses.
    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::None,
            1 => Self::ThermalThreshold,
            2 => Self::SafetyCondition,
            3 => Self::PowerChanged,
            4 => Self::SessionChanged,
            5 => Self::CallerRequest,
            _ => return None,
        })
    }
}

/// `TimeSpan.TicksPerSecond`: the domain clock counts 100 ns ticks.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
