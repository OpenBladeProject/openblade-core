//! What the performance shortcuts read from a verified status: the members of
//! managed `ServiceStatusSnapshot` that `BeginPerformanceShortcut`,
//! `CreatePerformanceShortcutOverride` and `PerformanceShortcutReadbackMatches`
//! use, the RZ09-0528 Fn+P admission, and the members whose change resets
//! the Fn+P input.
//!
//! A member that is missing or malformed decodes to what admits nothing: a
//! Custom level that is not a number becomes an undefined level, which no
//! capability supports, so a status managed would refuse never selects
//! Custom.
use openblade_domain::{
    function_row::Device,
    performance_shortcut::chain::{Capabilities, Confirmed, Custom, CustomCapabilities, View},
};
use serde_json::{Map, Value, json};

use crate::service_status::PerformanceShortcutFields;

/// Managed `DeviceSubsystem.Performance` and `DeviceSubsystem.Fans`.
const PERFORMANCE: i64 = 0;
const FANS: i64 = 1;
/// A level no capability admits: what a malformed level decodes to.
const UNDEFINED_LEVEL: u8 = u8::MAX;

fn member<'a>(record: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    record.get(name).filter(|value| !value.is_null())
}

fn flag(record: &Map<String, Value>, name: &str) -> bool {
    record.get(name).and_then(Value::as_bool) == Some(true)
}

fn int(value: Option<&Value>) -> Option<i32> {
    value
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
}

fn level(value: Option<&Value>) -> u8 {
    value
        .and_then(Value::as_u64)
        .and_then(|value| u8::try_from(value).ok())
        .unwrap_or(UNDEFINED_LEVEL)
}

fn holds(record: &Map<String, Value>, name: &str, subsystem: i64) -> bool {
    record
        .get(name)
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_i64() == Some(subsystem)))
}

/// Managed `CustomPerformanceSettings` without its GPU offsets.
fn custom(value: Option<&Value>) -> Option<Custom> {
    let record = value?.as_object()?;
    Some(Custom {
        cpu: level(record.get("cpu")),
        gpu: level(record.get("gpu")),
        maximum_fans: flag(record, "maximumFans"),
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
struct OwnedCustomCapabilities {
    combinations: Vec<(u8, u8)>,
    maximum_fans: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct OwnedCapabilities {
    presets: Vec<i32>,
    custom: Option<OwnedCustomCapabilities>,
    ordinary_on_unclassified_external_power: bool,
}

/// One status, owned: the role keeps the latest until the next replaces it.
#[derive(Clone, Debug)]
pub(crate) struct Status {
    device_verified: bool,
    writes_blocked: bool,
    active_power_source: i32,
    observation_reason: i32,
    external_power_present: bool,
    control_access: i32,
    hyper_boost_restore_pending: bool,
    external_performance: bool,
    unconfirmed_performance: bool,
    unconfirmed_fans: bool,
    desired_performance: i32,
    confirmed: Option<Confirmed>,
    capabilities: Option<OwnedCapabilities>,
    override_custom: Option<Custom>,
    /// Each power profile's saved `customPerformance`, as published, in
    /// managed `PowerSource` order.
    profile_custom: [Option<Value>; 3],
    /// The verified model, when it is one with a performance shortcut.
    pub(super) model: Option<Device>,
    /// Managed `KeyboardDriverModeActive`, unknown for an unverified status.
    pub(super) driver_mode_active: Option<bool>,
}

impl Status {
    pub(crate) fn decode(fields: &PerformanceShortcutFields<'_>) -> Self {
        let members = fields.members;
        let confirmed = fields.confirmed_state.map(|record| Confirmed {
            performance: int(member(record, "performance")),
            fans: int(member(record, "fans")),
            hyper_boost_active: member(record, "hyperBoostActive").and_then(Value::as_bool),
            custom: custom(member(record, "customPerformance")),
        });
        let capabilities = fields.capabilities.map(|record| OwnedCapabilities {
            presets: record
                .get("performancePresets")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(|item| int(Some(item))).collect())
                .unwrap_or_default(),
            custom: member(record, "customPerformance")
                .and_then(Value::as_object)
                .map(|custom| OwnedCustomCapabilities {
                    combinations: custom
                        .get("allowedCombinations")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .map(|item| (level(item.get("cpu")), level(item.get("gpu"))))
                                .collect()
                        })
                        .unwrap_or_default(),
                    maximum_fans: flag(custom, "supportsMaximumFans"),
                }),
            ordinary_on_unclassified_external_power: flag(
                record,
                "supportsOrdinaryThermalControlOnUnclassifiedExternalPower",
            ),
        });
        Self {
            device_verified: fields.device_verified,
            writes_blocked: fields.writes_blocked,
            active_power_source: fields.active_power_source,
            observation_reason: int(member(members, "observationReason")).unwrap_or(0),
            external_power_present: flag(members, "externalPowerPresent"),
            control_access: fields.control_access,
            hyper_boost_restore_pending: flag(members, "hyperBoostRestorePending"),
            external_performance: fields
                .external_changes
                .iter()
                .any(|subsystem| i64::from(*subsystem) == PERFORMANCE),
            unconfirmed_performance: holds(members, "unconfirmedWrites", PERFORMANCE),
            unconfirmed_fans: holds(members, "unconfirmedWrites", FANS),
            desired_performance: fields.desired_performance,
            confirmed,
            capabilities,
            override_custom: fields
                .performance_override
                .and_then(|record| custom(member(record, "customPerformance"))),
            profile_custom: fields.profile_custom.map(|value| value.cloned()),
            model: match fields.model_number {
                Some("RZ09-0581") => Some(Device::Rz09_0581),
                Some("RZ09-0528") => Some(Device::Rz09_0528),
                _ => None,
            },
            driver_mode_active: fields.keyboard_driver_mode_active,
        }
    }

    pub(crate) fn view(&self) -> View<'_> {
        View {
            device_verified: self.device_verified,
            writes_blocked: self.writes_blocked,
            active_power_source: self.active_power_source,
            observation_reason: self.observation_reason,
            external_power_present: self.external_power_present,
            control_access: self.control_access,
            hyper_boost_restore_pending: self.hyper_boost_restore_pending,
            external_performance: self.external_performance,
            unconfirmed_performance: self.unconfirmed_performance,
            unconfirmed_fans: self.unconfirmed_fans,
            desired_performance: self.desired_performance,
            confirmed: self.confirmed,
            capabilities: self.capabilities.as_ref().map(|capabilities| Capabilities {
                performance_presets: &capabilities.presets,
                custom: capabilities
                    .custom
                    .as_ref()
                    .map(|custom| CustomCapabilities {
                        combinations: &custom.combinations,
                        maximum_fans: custom.maximum_fans,
                    }),
                ordinary_on_unclassified_external_power: capabilities
                    .ordinary_on_unclassified_external_power,
            }),
            override_custom: self.override_custom,
        }
    }

    /// Managed `status.Profiles.ForPowerSource(ActivePowerSource).CustomPerformance
    /// ?? CustomPerformanceSettings.Default`, as managed sends it: the
    /// Service's levels and GPU offsets, with the members the Service omits
    /// at managed's defaults. A profile without `cpu` or `gpu` sends them as
    /// `null`, which the Service refuses: the press fails closed rather than
    /// guessing a level.
    pub(super) fn profile_custom(&self) -> Value {
        let Some(profile) = usize::try_from(self.active_power_source)
            .ok()
            .and_then(|index| self.profile_custom.get(index))
            .and_then(Option::as_ref)
            .filter(|value| !value.is_null())
        else {
            return ordinary_custom(Custom::DEFAULT);
        };
        let member = |name: &str, default: Value| profile.get(name).cloned().unwrap_or(default);
        json!({
            "cpu": member("cpu", Value::Null),
            "gpu": member("gpu", Value::Null),
            "maximumFans": member("maximumFans", Value::Bool(false)),
            "gpuClockOffsets": member("gpuClockOffsets", Value::Null),
        })
    }

    /// Managed `IsRz090528FunctionPAdmitted`: the verified RZ09-0528 with
    /// Driver mode confirmed active.
    pub(super) fn admits_rz09_0528(&self) -> bool {
        self.model == Some(Device::Rz09_0528) && self.driver_mode_active == Some(true)
    }

    /// What managed compares between two statuses to reset the Fn+P input.
    pub(super) const fn reset_key(&self) -> (i32, i32) {
        (self.control_access, self.active_power_source)
    }
}

/// An ordinary Custom intent as managed serializes it: no GPU offsets.
pub(super) fn ordinary_custom(custom: Custom) -> Value {
    json!({
        "cpu": custom.cpu,
        "gpu": custom.gpu,
        "maximumFans": custom.maximum_fans,
        "gpuClockOffsets": null,
    })
}
