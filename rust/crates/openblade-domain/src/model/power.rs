//! Charge limits, temporary full charge and local dimming.

use super::thermal::PowerSource;

/// The 07/92 and 07/12 battery byte: bit 7 enables the limit in bits 0 to 6.
const ENABLED: u8 = 0x80;
/// The fixed byte for no limit.
const OFF: u8 = 0x50;
/// The 07/8F and 07/0F temporary full-charge bit.
const TEMPORARY_FULL_CHARGE: u8 = 0x04;

/// How a model reports and writes "no charge limit".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unlimited {
    /// `0x50` only, read and written.
    Fixed,
    /// Writes `0x50`. Any byte without the enable bit reads as no limit, and so
    /// does an enabled 100 percent.
    FixedWrite,
    /// Clears the enable bit of the current byte and keeps its limit. Any byte
    /// without the enable bit reads as no limit.
    ClearsEnableBit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChargeLimit {
    /// Admitted percentages. 100 is the request for no limit.
    pub limits: &'static [u8],
    pub unlimited: Unlimited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Charging {
    /// The confirmed limit in percent.
    Limited(u8),
    Unlimited,
}

impl ChargeLimit {
    /// The byte a limit writes over the confirmed current byte.
    #[must_use]
    pub fn encode(&self, percent: u8, current: u8) -> Option<u8> {
        if !self.limits.contains(&percent) {
            return None;
        }
        Some(if percent == 100 {
            self.disabled(current)
        } else {
            ENABLED | percent
        })
    }

    /// The byte that removes the limit from the confirmed current byte.
    #[must_use]
    pub const fn disabled(&self, current: u8) -> u8 {
        match self.unlimited {
            Unlimited::Fixed | Unlimited::FixedWrite => OFF,
            Unlimited::ClearsEnableBit => current & !ENABLED,
        }
    }

    /// A 07/92 byte, or none when the model does not define it.
    #[must_use]
    pub fn decode(&self, raw: u8) -> Option<Charging> {
        if raw & ENABLED == 0 {
            return (raw == OFF || self.unlimited != Unlimited::Fixed)
                .then_some(Charging::Unlimited);
        }
        match raw & !ENABLED {
            100 => (self.unlimited == Unlimited::FixedWrite).then_some(Charging::Unlimited),
            percent => self
                .limits
                .contains(&percent)
                .then_some(Charging::Limited(percent)),
        }
    }
}

/// One-time charge to 100 percent through 07/0F.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemporaryFullCharge {
    NotEstablished,
    /// Starts on any source.
    AnySource,
    /// Starts on external power only. Canceling needs no external power.
    ExternalPower,
}

impl TemporaryFullCharge {
    /// The byte that starts or cancels the charge, or none when it is refused.
    /// 07/0F replaces the whole shared byte, so any other set bit refuses it.
    #[must_use]
    pub const fn encode(self, enable: bool, current: u8, source: PowerSource) -> Option<u8> {
        let source_refused = match self {
            Self::NotEstablished => return None,
            Self::AnySource => false,
            Self::ExternalPower => enable && matches!(source, PowerSource::Battery),
        };
        if source_refused || current & !TEMPORARY_FULL_CHARGE != 0 {
            return None;
        }
        Some(if enable { TEMPORARY_FULL_CHARGE } else { 0 })
    }
}

/// The local dimming bit of the shared 07/8F byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalDimming {
    NotEstablished,
    /// The model has the feature. Managed has no command for it.
    ObservedOnly,
    /// Managed can clear the bit once, when the panel identifies as mini-LED.
    ClearOnMiniLed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Power {
    pub charge_limit: Option<ChargeLimit>,
    pub temporary_full_charge: TemporaryFullCharge,
    pub local_dimming: LocalDimming,
}

const EVERY_PERCENT: &[u8] = &{
    let mut limits = [0; 51];
    let mut index = 0;
    while index < limits.len() {
        limits[index] = 50 + index as u8;
        index += 1;
    }
    limits
};
const NONE: Power = Power {
    charge_limit: None,
    temporary_full_charge: TemporaryFullCharge::NotEstablished,
    local_dimming: LocalDimming::NotEstablished,
};
const VALIDATED: Power = Power {
    charge_limit: Some(ChargeLimit {
        limits: &[50, 55, 60, 65, 70, 75, 80],
        unlimited: Unlimited::Fixed,
    }),
    temporary_full_charge: TemporaryFullCharge::AnySource,
    local_dimming: LocalDimming::ObservedOnly,
};
const EVERY_PERCENT_LIMIT: Power = Power {
    charge_limit: Some(ChargeLimit {
        limits: EVERY_PERCENT,
        unlimited: Unlimited::FixedWrite,
    }),
    ..NONE
};
const FIVE_PERCENT_LIMIT: Power = Power {
    charge_limit: Some(ChargeLimit {
        limits: &[50, 55, 60, 65, 70, 75, 80, 100],
        unlimited: Unlimited::ClearsEnableBit,
    }),
    ..NONE
};

pub(super) const RZ09_0581: Power = VALIDATED;
pub(super) const RZ09_0528: Power = VALIDATED;
pub(super) const RZ09_0483: Power = EVERY_PERCENT_LIMIT;
pub(super) const RZ09_0482: Power = EVERY_PERCENT_LIMIT;
pub(super) const RZ09_0530: Power = Power {
    temporary_full_charge: TemporaryFullCharge::ExternalPower,
    local_dimming: LocalDimming::ObservedOnly,
    ..EVERY_PERCENT_LIMIT
};
pub(super) const RZ09_0328: Power = NONE;
pub(super) const RZ09_0484: Power = Power {
    temporary_full_charge: TemporaryFullCharge::ExternalPower,
    ..EVERY_PERCENT_LIMIT
};
pub(super) const RZ09_0508: Power = FIVE_PERCENT_LIMIT;
pub(super) const RZ09_0510: Power = Power {
    local_dimming: LocalDimming::ClearOnMiniLed,
    ..FIVE_PERCENT_LIMIT
};
pub(super) const RZ09_0509: Power = Power {
    local_dimming: LocalDimming::ClearOnMiniLed,
    ..FIVE_PERCENT_LIMIT
};
pub(super) const RZ09_0529: Power = Power {
    temporary_full_charge: TemporaryFullCharge::ExternalPower,
    ..FIVE_PERCENT_LIMIT
};
pub(super) const RZ09_0370: Power = NONE;
pub(super) const RZ09_0427: Power = FIVE_PERCENT_LIMIT;
pub(super) const RZ09_0421: Power = FIVE_PERCENT_LIMIT;
pub(super) const RZ09_0423: Power = FIVE_PERCENT_LIMIT;
pub(super) const RZ09_0287: Power = NONE;
pub(super) const RZ09_0313: Power = NONE;
pub(super) const RZ09_0314: Power = NONE;
pub(super) const RZ09_0409: Power = NONE;
pub(super) const RZ09_0406: Power = NONE;
pub(super) const RZ09_0330: Power = NONE;
pub(super) const RZ09_0351: Power = NONE;
pub(super) const RZ09_0369: Power = NONE;
pub(super) const RZ09_0301: Power = NONE;
pub(super) const RZ09_0300: Power = NONE;
