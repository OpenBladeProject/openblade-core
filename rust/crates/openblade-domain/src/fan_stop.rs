//! The pure Fan Stop domain shared by the native Service and its future
//! guardian: managed `FanStopSettings`, the automatic-Stop eligibility and,
//! with the `fan-stop` feature, `FanStopThermalPolicy` and the guardian
//! reservation store (`FanStopGuardianStore`). Nothing here
//! performs I/O; the host injects every clock.

pub mod eligibility;
#[cfg(feature = "fan-stop")]
pub mod reservation;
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
}

/// `TimeSpan.TicksPerSecond`: the domain clock counts 100 ns ticks.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
