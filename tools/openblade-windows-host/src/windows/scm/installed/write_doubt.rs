//! The writes that may have been submitted, are not confirmed, and that no
//! journal row records. The status names each (managed `UnconfirmedWrites`),
//! and here alone it is decided whether it blocks writes as well: a new kind
//! does not compile without that decision.
use crate::service_status::observation::subsystem;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Unrecorded {
    /// A GPU clock submission the driver has not confirmed
    /// (`thermal_gpu::Lane::in_doubt`). Every observation tries to settle it
    /// with a read of the driver (`ReadSource::settle_gpu_doubt`), so blocking
    /// it leaves a way out.
    #[cfg_attr(not(feature = "service-gpu-clock-tuning-v1"), allow(dead_code))]
    GpuClock,
    /// A lighting write nothing confirmed.
    #[cfg_attr(not(feature = "service-lighting-v1"), allow(dead_code))]
    Lighting,
}

impl Unrecorded {
    /// The subsystem managed names for it.
    const fn subsystem(self) -> u8 {
        match self {
            Self::GpuClock => subsystem::PERFORMANCE,
            Self::Lighting => subsystem::LIGHTING,
        }
    }

    /// Whether it blocks writes, as every unconfirmed write does in managed.
    /// Lighting is the one exception: only the next lighting request reads the
    /// keyboard back, and a blocked Tray could not send it.
    const fn blocks(self) -> bool {
        match self {
            Self::GpuClock => true,
            Self::Lighting => false,
        }
    }
}

/// What the doubts there are now add to the status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Doubts {
    named: u8,
    blocks: bool,
}

impl Doubts {
    pub(in super::super) const NONE: Self = Self {
        named: 0,
        blocks: false,
    };

    #[must_use]
    pub(in super::super) const fn with(self, doubt: Unrecorded) -> Self {
        Self {
            named: self.named | doubt.subsystem(),
            blocks: self.blocks || doubt.blocks(),
        }
    }

    /// The subsystems named (`observation::subsystem`).
    pub(in super::super) const fn named(self) -> u8 {
        self.named
    }

    pub(in super::super) const fn blocks(self) -> bool {
        self.blocks
    }
}
