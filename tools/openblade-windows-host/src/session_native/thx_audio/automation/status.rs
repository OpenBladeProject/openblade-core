//! Managed `ThxAudioAutomationCoordinator.Observe` over the raw status members
//! (`Snapshot::thx_audio_automation`): the active power source's THX settings
//! when the status lets the Agent apply them, else `None`.
//!
//! The settings apply only with a verified device, writes not blocked, Active
//! control, no potential controller or controller-detection warning, the
//! `thxAudio` capability ReadWrite for the exact model's product (RZ09-0581
//! with `rznb12`, RZ09-0528 and RZ09-0530 with `rznb11`), a power source that
//! is PluggedIn, Battery or UsbC and was not merely retained, and settings in
//! that profile.
//!
//! The managed status codec refuses a status with a malformed THX member, and
//! its watcher then marks the automation unavailable. Each member read here
//! that managed would refuse makes the status unconfirmed (`None`) the same
//! way: a capability without a defined access or a known product, a
//! malformed observation reason or model number, and settings in any of the
//! three power profiles that the profile-set codec refuses or that are not
//! well formed. Like every native status reader, this one reads only the
//! camelCase names the Service writes.
use crate::service_status::ThxAudioAutomationFields;
use openblade_domain::profile_set::{
    decode, json,
    model::{ThxAudio, ThxAudioProfile},
    text, validate,
};
use serde_json::Value;
use std::sync::Arc;

/// Managed `SessionControlAccess.Active`.
const ACTIVE: i32 = 0;
/// Managed `DeviceObservationReason.RetainedPowerSource`.
const RETAINED_POWER_SOURCE: i64 = 3;
/// The defined `DeviceObservationReason` values.
const REASONS: std::ops::RangeInclusive<i64> = 0..=3;
/// Managed `DeviceFeatureAccess.ReadWrite`.
const READ_WRITE: i64 = 2;
/// The defined `DeviceFeatureAccess` values.
const ACCESS: std::ops::RangeInclusive<i64> = 0..=2;
/// Managed `IsAdmittedThxAudio`: the exact model and THX product pairs.
const ADMITTED: [(&str, &str); 3] = [
    ("RZ09-0581", "rznb12"),
    ("RZ09-0528", "rznb11"),
    ("RZ09-0530", "rznb11"),
];
/// Managed `ThxAudioCapabilities.IsWellFormed`'s products.
const PRODUCTS: [&str; 2] = ["rznb11", "rznb12"];

/// Decodes statuses, reusing the last decoded settings while the raw members
/// are unchanged, so repeated statuses keep one settings value.
#[derive(Default)]
pub(in crate::session_native::thx_audio) struct Projection {
    raw: [Option<Value>; 3],
    decoded: Option<[Option<Arc<ThxAudioProfile>>; 3]>,
}

impl Projection {
    /// The settings managed `Observe` selects, or `None`.
    pub(in crate::session_native::thx_audio) fn settings(
        &mut self,
        fields: ThxAudioAutomationFields<'_>,
    ) -> Option<Arc<ThxAudioProfile>> {
        // Members managed would refuse make the whole status unreadable,
        // whatever the confirmation members say, so they are checked first.
        let profiles = self.decode(fields.profiles)?;
        let capability = capability(fields.capability)?;
        let model = match fields.model_number {
            None | Some(Value::Null) => None,
            Some(Value::String(model)) => Some(model.as_str()),
            Some(_) => return None,
        };
        let reason = match fields.observation_reason {
            None => 0,
            Some(value) => value.as_i64().filter(|reason| REASONS.contains(reason))?,
        };
        let admitted = matches!(
            (capability, model),
            (Some((READ_WRITE, product)), Some(model)) if ADMITTED.contains(&(model, product))
        );
        let source = usize::try_from(fields.active_power_source).ok()?;
        if !fields.device_verified
            || fields.writes_blocked
            || fields.control_access != ACTIVE
            || fields.potential_controllers
            || fields
                .controller_detection_warning
                .is_some_and(|warning| !warning.is_empty())
            || !admitted
            || reason == RETAINED_POWER_SOURCE
        {
            return None;
        }
        profiles.get(source)?.clone()
    }

    /// Each profile's well-formed settings, or `None` when one is malformed.
    fn decode(
        &mut self,
        profiles: [Option<&Value>; 3],
    ) -> Option<[Option<Arc<ThxAudioProfile>>; 3]> {
        if self.decoded.is_none()
            || self
                .raw
                .iter()
                .zip(profiles)
                .any(|(raw, value)| raw.as_ref() != value)
        {
            self.raw = profiles.map(|value| value.cloned());
            let decoded = profiles.map(settings);
            self.decoded = decoded
                .iter()
                .all(Option::is_some)
                .then(|| decoded.map(Option::flatten));
        }
        self.decoded.clone()
    }
}

/// A profile's `thxAudio`: `Some(None)` when absent or null, and `None` when
/// the codec refuses it or it is not well formed, which managed's status
/// validation (`ValidThxAudioProfiles`) refuses for any of the three profiles.
pub(super) fn settings(value: Option<&Value>) -> Option<Option<Arc<ThxAudioProfile>>> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Some(None);
    };
    let bytes = serde_json::to_vec(value).ok()?;
    let audio = decode::thx_audio(&json::parse(&bytes).ok()?).ok()?;
    if !validate::thx_is_well_formed(&audio, text::same_ordinal_ignoring_case) {
        return None;
    }
    match audio {
        ThxAudio::Typed(profile) => Some(Some(Arc::new(*profile))),
        ThxAudio::NullMember => None,
    }
}

/// `capabilities.thxAudio`: `Some(None)` when absent or null, the access and
/// product when well formed, and `None` when managed would refuse it.
fn capability(value: Option<&Value>) -> Option<Option<(i64, &str)>> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Some(None);
    };
    let access = value
        .get("access")?
        .as_i64()
        .filter(|access| ACCESS.contains(access))?;
    let product = value
        .get("productId")?
        .as_str()
        .filter(|product| PRODUCTS.contains(product))?;
    Some(Some((access, product)))
}
