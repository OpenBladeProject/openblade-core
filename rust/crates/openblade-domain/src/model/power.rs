//! Charge limits, temporary full charge and local dimming.

use super::thermal::PowerSource;

/// The 07/92 and 07/12 battery byte: bit 7 enables the limit in bits 0 to 6.
const ENABLED: u8 = 0x80;
/// The fixed byte for no limit.
const OFF: u8 = 0x50;

/// Bits of the shared Power Mode Control byte, under the names that
/// `openblade_protocol::battery` gives them. `battery::power_flags` alone
/// decides which bits are defined, and `flags` below is always a byte it
/// decoded. This crate cannot depend on that one, so a test compares the two on
/// every byte.
pub const MAXIMUM_FANS: u8 = 0x02;
pub const TEMPORARY_FULL_CHARGE: u8 = 0x04;

/// What a write may do to one confirmed firmware byte that it replaces whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BytePlan {
    /// The byte already holds the request, so nothing is sent.
    InEffect,
    /// The complete byte to write.
    Write(u8),
    /// The request is not admitted over this byte, so nothing is sent.
    Refused,
}

/// The rule for every 07/0F write that a row plans. The write replaces the whole
/// byte, so any other set bit refuses it, whatever that bit means.
pub(super) const fn plan_power_mode(flags: u8, bit: u8, on: bool) -> BytePlan {
    if (flags & bit != 0) == on {
        BytePlan::InEffect
    } else if flags & !bit != 0 {
        BytePlan::Refused
    } else {
        BytePlan::Write(if on { bit } else { 0 })
    }
}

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

/// The charge policy that 07/92 reports, or that a request asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Charging {
    /// The limit in percent.
    Limited(u8),
    Unlimited,
}

impl ChargeLimit {
    /// The request that a saved percentage stands for, or none when the model
    /// does not offer it.
    #[must_use]
    pub fn request(&self, percent: u8) -> Option<Charging> {
        self.limits.contains(&percent).then_some(match percent {
            100 => Charging::Unlimited,
            percent => Charging::Limited(percent),
        })
    }

    /// Private, so that no writer can skip `Power::plan_charge_limit`.
    fn byte(&self, request: Charging, current: u8) -> Option<u8> {
        match (request, self.unlimited) {
            (Charging::Limited(percent), _) => {
                (self.request(percent) == Some(request)).then_some(ENABLED | percent)
            }
            (Charging::Unlimited, Unlimited::Fixed | Unlimited::FixedWrite) => Some(OFF),
            (Charging::Unlimited, Unlimited::ClearsEnableBit) => Some(current & !ENABLED),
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

/// One-time charge to 100 percent through 07/0F, and what a charge-limit write
/// must know about it: Synapse never writes a limit while the charge runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemporaryFullCharge {
    /// No such command. A charge-limit write does not ask about it.
    NotEstablished,
    /// A charge-limit write needs a reading that shows it off.
    Required,
    /// As `Required`, but firmware that does not answer 07/8F still takes a
    /// charge limit, unless the charge was active when last seen.
    Independent,
}

/// What a writer knows of temporary full charge before a charge-limit write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FullChargeReading {
    Active,
    Inactive,
    /// 07/8F failed or did not decode. `last_seen_active` is the last state that
    /// was read or confirmed after a write, and false when there was none.
    Unreadable {
        last_seen_active: bool,
    },
    /// The model has no temporary full charge to read.
    NotEstablished,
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

impl Power {
    /// Plans a charge-limit write over the 07/92 byte just read.
    #[must_use]
    pub fn plan_charge_limit(
        &self,
        request: Charging,
        current: u8,
        full_charge: FullChargeReading,
    ) -> BytePlan {
        let Some((limit, baseline)) = self
            .charge_limit
            .and_then(|limit| Some((limit, limit.decode(current)?)))
        else {
            return BytePlan::Refused;
        };
        if baseline == request {
            return BytePlan::InEffect;
        }
        let admitted = match (self.temporary_full_charge, full_charge) {
            (TemporaryFullCharge::NotEstablished, _) => true,
            (_, FullChargeReading::Inactive) => true,
            (
                TemporaryFullCharge::Independent,
                FullChargeReading::Unreadable { last_seen_active },
            ) => !last_seen_active,
            _ => false,
        };
        match limit.byte(request, current) {
            Some(raw) if admitted => BytePlan::Write(raw),
            _ => BytePlan::Refused,
        }
    }

    /// Plans starting or canceling temporary full charge over a confirmed charge
    /// policy and the confirmed 07/8F byte `flags`. Both need an enabled limit,
    /// as in the managed Service: with none, a set bit has no confirmed meaning.
    /// Only starting needs external power.
    #[must_use]
    pub fn plan_temporary_full_charge(
        &self,
        on: bool,
        charging: Charging,
        flags: u8,
        source: PowerSource,
    ) -> BytePlan {
        if self.temporary_full_charge == TemporaryFullCharge::NotEstablished
            || on && source == PowerSource::Battery
        {
            return BytePlan::Refused;
        }
        match plan_power_mode(flags, TEMPORARY_FULL_CHARGE, on) {
            BytePlan::Write(_) if charging == Charging::Unlimited => BytePlan::Refused,
            plan => plan,
        }
    }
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
    temporary_full_charge: TemporaryFullCharge::Required,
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
const FIVE_PERCENT_LIMIT_AND_FULL_CHARGE: Power = Power {
    temporary_full_charge: TemporaryFullCharge::Independent,
    ..FIVE_PERCENT_LIMIT
};

pub(super) const RZ09_0581: Power = VALIDATED;
pub(super) const RZ09_0528: Power = VALIDATED;
pub(super) const RZ09_0483: Power = EVERY_PERCENT_LIMIT;
pub(super) const RZ09_0482: Power = EVERY_PERCENT_LIMIT;
pub(super) const RZ09_0530: Power = Power {
    temporary_full_charge: TemporaryFullCharge::Independent,
    local_dimming: LocalDimming::ObservedOnly,
    ..EVERY_PERCENT_LIMIT
};
pub(super) const RZ09_0328: Power = NONE;
pub(super) const RZ09_0484: Power = Power {
    temporary_full_charge: TemporaryFullCharge::Independent,
    ..EVERY_PERCENT_LIMIT
};
pub(super) const RZ09_0508: Power = FIVE_PERCENT_LIMIT_AND_FULL_CHARGE;
pub(super) const RZ09_0510: Power = Power {
    local_dimming: LocalDimming::ClearOnMiniLed,
    ..FIVE_PERCENT_LIMIT_AND_FULL_CHARGE
};
pub(super) const RZ09_0509: Power = Power {
    local_dimming: LocalDimming::ClearOnMiniLed,
    ..FIVE_PERCENT_LIMIT_AND_FULL_CHARGE
};
pub(super) const RZ09_0529: Power = FIVE_PERCENT_LIMIT_AND_FULL_CHARGE;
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
pub(super) const RZ09_03135: Power = NONE;
pub(super) const RZ09_0329: Power = NONE;
pub(super) const RZ09_0368: Power = NONE;
pub(super) const RZ09_0367: Power = NONE;
pub(super) const RZ09_0410: Power = NONE;
pub(super) const RZ09_0485: Power = FIVE_PERCENT_LIMIT;
pub(super) const RZ09_0288: Power = NONE;
pub(super) const RZ09_0270: Power = NONE;
pub(super) const RZ09_0238_0233: Power = NONE;
pub(super) const RZ09_0238_0240: Power = NONE;
pub(super) const RZ09_0281: Power = NONE;
pub(super) const RZ09_0310: Power = NONE;
pub(super) const RZ09_03102: Power = NONE;
pub(super) const RZ09_0327: Power = NONE;
pub(super) const RZ09_0582: Power = Power {
    local_dimming: LocalDimming::ObservedOnly,
    ..FIVE_PERCENT_LIMIT_AND_FULL_CHARGE
};
