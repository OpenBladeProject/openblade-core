//! How each model numbers requests, which profile byte its getters send, and
//! what its setters must answer.

/// The reply a setter needs before its independent readback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Acknowledgement {
    /// A matching successful reply. It may carry no data.
    Status,
    /// A matching successful reply that repeats the request.
    Echo,
}
use Acknowledgement::{Echo, Status};

/// Byte 0 of each thermal getter. `None` means managed sends no such getter to
/// the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueryProfiles {
    /// 0D/82.
    pub selector: u8,
    /// The 0D/82 reply must repeat the profile byte.
    pub selector_echo: bool,
    /// 0D/87.
    pub custom_level: Option<u8>,
    /// 0D/81.
    pub fan_target: Option<u8>,
    /// 0D/83.
    pub fan_metadata: Option<u8>,
}

/// The rule of each setter. `None` means the model has no such setter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Acknowledgements {
    /// 0D/02.
    pub selector: Acknowledgement,
    /// 0D/07.
    pub custom_level: Option<Acknowledgement>,
    /// 07/0F with the Custom maximum-fans bit.
    pub maximum_fans: Option<Acknowledgement>,
    /// 0D/01.
    pub fan_target: Acknowledgement,
    /// 07/12.
    pub charge_limit: Option<Acknowledgement>,
    /// 07/0F with the temporary full-charge bit.
    pub temporary_full_charge: Option<Acknowledgement>,
    /// 0F/18.
    pub startup_animation: Option<Acknowledgement>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wire {
    /// Transaction identifiers run from 1 through this value.
    pub last_transaction: u8,
    pub query_profiles: QueryProfiles,
    pub acknowledgements: Acknowledgements,
}

const VALIDATED: Wire = Wire {
    last_transaction: 0xFF,
    query_profiles: QueryProfiles {
        selector: 1,
        selector_echo: true,
        custom_level: Some(1),
        fan_target: None,
        fan_metadata: None,
    },
    acknowledgements: Acknowledgements {
        selector: Echo,
        custom_level: Some(Echo),
        maximum_fans: None,
        fan_target: Echo,
        charge_limit: Some(Echo),
        temporary_full_charge: Some(Echo),
        startup_animation: Some(Echo),
    },
};
/// Profile 0 getters, whose reply may carry another profile.
const PROFILE_ZERO: QueryProfiles = QueryProfiles {
    selector: 0,
    selector_echo: false,
    custom_level: Some(0),
    fan_target: Some(0),
    fan_metadata: None,
};
/// Profile 1 getters. The fan metadata getter has no profile and sends zeros.
const PROFILE_ONE: QueryProfiles = QueryProfiles {
    selector: 1,
    selector_echo: true,
    custom_level: Some(1),
    fan_target: Some(1),
    fan_metadata: Some(0),
};
/// Managed's 0D setters on a model without the optional power setters.
const STATUS_THERMAL: Acknowledgements = Acknowledgements {
    selector: Status,
    custom_level: Some(Status),
    maximum_fans: None,
    fan_target: Status,
    charge_limit: None,
    temporary_full_charge: None,
    startup_animation: None,
};
/// Balanced and Custom models with no battery or maximum-fans setter.
const THERMAL_ONLY: Wire = Wire {
    last_transaction: 0x1F,
    query_profiles: PROFILE_ONE,
    acknowledgements: STATUS_THERMAL,
};
const WITH_CHARGE_LIMIT: Wire = Wire {
    acknowledgements: Acknowledgements {
        charge_limit: Some(Status),
        ..STATUS_THERMAL
    },
    ..THERMAL_ONLY
};
const WITH_CHARGE_LIMIT_AND_FULL_CHARGE: Wire = Wire {
    acknowledgements: Acknowledgements {
        temporary_full_charge: Some(Status),
        ..WITH_CHARGE_LIMIT.acknowledgements
    },
    ..THERMAL_ONLY
};
/// Charge limit, temporary full charge and the Custom maximum-fans bit.
const WITH_EVERY_POWER_SETTER: Wire = Wire {
    acknowledgements: Acknowledgements {
        maximum_fans: Some(Status),
        ..WITH_CHARGE_LIMIT_AND_FULL_CHARGE.acknowledgements
    },
    ..THERMAL_ONLY
};
/// Balanced, Gaming and Creator models have no Custom levels.
const WITHOUT_CUSTOM: Wire = Wire {
    query_profiles: QueryProfiles {
        custom_level: None,
        ..PROFILE_ONE
    },
    acknowledgements: Acknowledgements {
        custom_level: None,
        ..STATUS_THERMAL
    },
    ..THERMAL_ONLY
};

pub(super) const RZ09_0581: Wire = VALIDATED;
pub(super) const RZ09_0528: Wire = VALIDATED;
pub(super) const RZ09_0483: Wire = Wire {
    last_transaction: 0xFF,
    query_profiles: PROFILE_ZERO,
    acknowledgements: Acknowledgements {
        maximum_fans: Some(Status),
        charge_limit: Some(Echo),
        ..STATUS_THERMAL
    },
};
/// Every setter but 07/0F needs its echo.
pub(super) const RZ09_0482: Wire = Wire {
    last_transaction: 0xFF,
    query_profiles: PROFILE_ZERO,
    acknowledgements: Acknowledgements {
        selector: Echo,
        custom_level: Some(Echo),
        maximum_fans: Some(Status),
        fan_target: Echo,
        charge_limit: Some(Echo),
        temporary_full_charge: None,
        startup_animation: None,
    },
};
pub(super) const RZ09_0530: Wire = Wire {
    last_transaction: 0xFF,
    query_profiles: PROFILE_ONE,
    acknowledgements: Acknowledgements {
        charge_limit: Some(Echo),
        temporary_full_charge: Some(Status),
        ..STATUS_THERMAL
    },
};
pub(super) const RZ09_0328: Wire = Wire {
    last_transaction: 0xFF,
    ..THERMAL_ONLY
};
/// The selector getter sends profile 0; the level and target getters send 1.
pub(super) const RZ09_0484: Wire = Wire {
    last_transaction: 0x1F,
    query_profiles: QueryProfiles {
        custom_level: Some(1),
        fan_target: Some(1),
        ..PROFILE_ZERO
    },
    acknowledgements: Acknowledgements {
        maximum_fans: Some(Status),
        charge_limit: Some(Echo),
        temporary_full_charge: Some(Status),
        startup_animation: Some(Status),
        ..STATUS_THERMAL
    },
};
pub(super) const RZ09_0508: Wire = WITH_EVERY_POWER_SETTER;
pub(super) const RZ09_0510: Wire = WITH_EVERY_POWER_SETTER;
pub(super) const RZ09_0509: Wire = WITH_EVERY_POWER_SETTER;
pub(super) const RZ09_0529: Wire = WITH_CHARGE_LIMIT_AND_FULL_CHARGE;
pub(super) const RZ09_0370: Wire = THERMAL_ONLY;
pub(super) const RZ09_0427: Wire = WITH_CHARGE_LIMIT;
pub(super) const RZ09_0421: Wire = WITH_CHARGE_LIMIT;
pub(super) const RZ09_0423: Wire = WITH_CHARGE_LIMIT;
pub(super) const RZ09_0287: Wire = THERMAL_ONLY;
pub(super) const RZ09_0313: Wire = THERMAL_ONLY;
pub(super) const RZ09_0314: Wire = THERMAL_ONLY;
pub(super) const RZ09_0409: Wire = THERMAL_ONLY;
pub(super) const RZ09_0406: Wire = THERMAL_ONLY;
pub(super) const RZ09_0330: Wire = THERMAL_ONLY;
pub(super) const RZ09_0351: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0369: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0301: Wire = THERMAL_ONLY;
pub(super) const RZ09_0300: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_03135: Wire = THERMAL_ONLY;
pub(super) const RZ09_0329: Wire = THERMAL_ONLY;
pub(super) const RZ09_0368: Wire = THERMAL_ONLY;
pub(super) const RZ09_0367: Wire = THERMAL_ONLY;
pub(super) const RZ09_0410: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0485: Wire = WITH_CHARGE_LIMIT;
pub(super) const RZ09_0288: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0270: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0238_0233: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0238_0240: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0281: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0310: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_03102: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0327: Wire = WITHOUT_CUSTOM;
pub(super) const RZ09_0582: Wire = WITH_CHARGE_LIMIT_AND_FULL_CHARGE;
