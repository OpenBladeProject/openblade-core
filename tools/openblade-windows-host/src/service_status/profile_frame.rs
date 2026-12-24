//! Managed `EnsureProfilesFitStatusFrameAsync`: every status carries every
//! saved profile, and a frame over the limit reaches no client, so a profile
//! save that grows the frame past the limit less a reserve is refused.
//!
//! The frame is measured with this service's own status encoder, never from
//! another document's size.
use super::{Event, FeatureRecord, Resolved, Snapshot, capability_record};
use openblade_domain::profile_set::{ProfileSet, encode, json};
use serde_json::{Value, json};
use std::io;

/// Managed `StatusFrameReserveBytes`: room for the members a later status
/// carries that the measured one does not hold.
pub(crate) const RESERVE_BYTES: usize = 2560;
/// The largest frame the check admits, length prefix included.
pub(crate) const LIMIT_BYTES: usize =
    crate::service_frame::MAX_FRAME_BYTES as usize - RESERVE_BYTES;

impl Snapshot {
    /// Whether `requested` may replace `saved`: its largest status fits, or is
    /// no larger than the saved set's, so that a set already over the limit
    /// can still be edited or made smaller. At most two measurements.
    pub(crate) fn admits_profiles(
        &self,
        requested: &ProfileSet,
        saved: &ProfileSet,
    ) -> io::Result<bool> {
        let requested = self.largest_frame_bytes(requested)?;
        Ok(requested <= LIMIT_BYTES || requested <= self.largest_frame_bytes(saved)?)
    }

    /// The bytes, length prefix included, of this status carrying `profiles`
    /// with what can take the most room later: the largest lighting and fan
    /// control, saved or current, active and set by hand, the capability
    /// record of an identified laptop, and the largest cooling pad status
    /// where one is published.
    pub(crate) fn largest_frame_bytes(&self, profiles: &ProfileSet) -> io::Result<usize> {
        let saved: Value =
            serde_json::from_slice(&json::write(&encode::profile_set(profiles), false))?;
        let desired = Value::from(self.desired_state.lighting.value.clone());
        let current = [
            Some(&desired),
            self.confirmed_state
                .as_ref()
                .and_then(|state| state.get("lighting")),
            self.lighting_override
                .as_ref()
                .and_then(|value| value.get("value")),
        ];
        let lighting = largest(members(&saved, "lighting").chain(current.into_iter().flatten()));
        let fan_control = largest(
            members(&saved, "fanControl").chain(
                [
                    self.desired_state.feature_fields.get("fanControl"),
                    self.feature_fields.get("fanControlOverride"),
                ]
                .into_iter()
                .flatten(),
            ),
        );

        let mut status = self.clone();
        if let Some(Value::Object(lighting)) = lighting {
            let record = FeatureRecord::from(lighting);
            let value = Value::from(record.clone());
            status
                .confirmed_state
                .get_or_insert_with(unknown_state)
                .insert("lighting".into(), value.clone());
            status.lighting_override = Some(FeatureRecord::from_iter([
                ("value".into(), value),
                ("lifetime".into(), json!(1)),
            ]));
            status.desired_state.lighting = Resolved {
                value: record,
                source: 1,
            };
        }
        if let Some(fan_control) = fan_control {
            status
                .desired_state
                .feature_fields
                .insert("fanControl".into(), fan_control.clone());
            status
                .feature_fields
                .insert("fanControlOverride".into(), fan_control);
        }
        #[cfg(feature = "service-cooling-pad-v1")]
        {
            status = status.with_cooling_pad(crate::cooling_pad::documents::largest_status_value());
        }
        if !status.device_verified {
            status.capabilities = Some(capability_record::compiled(true));
        }
        status.profiles = serde_json::from_value(saved)?;
        let mut length = Length(size_of::<i32>());
        serde_json::to_writer(&mut length, &Event::of(&status))?;
        Ok(length.0)
    }
}

/// The confirmed state of a laptop nothing has been read from.
fn unknown_state() -> FeatureRecord {
    FeatureRecord::from_iter(
        ["performance", "fans", "battery", "hyperBoostActive"]
            .map(|member| (member.to_owned(), Value::Null)),
    )
}

/// Every object member `name` of the saved power profiles and of the
/// application overrides.
fn members<'a>(profiles: &'a Value, name: &'a str) -> impl Iterator<Item = &'a Value> {
    const SOURCES: [&str; 3] = ["pluggedIn", "battery", "usbC"];
    let applications = profiles["applicationProfiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|application| &application["overrides"]);
    std::iter::once(profiles)
        .chain(applications)
        .flat_map(move |set| SOURCES.map(|source| &set[source][name]))
        .filter(|member| member.is_object())
}

/// The object among `values` that takes the most room.
fn largest<'a>(values: impl Iterator<Item = &'a Value>) -> Option<Value> {
    values
        .filter(|value| value.is_object())
        .max_by_key(|value| {
            let mut length = Length(0);
            // Counting cannot fail, and a `Value` always serializes.
            let _ = serde_json::to_writer(&mut length, value);
            length.0
        })
        .cloned()
}

/// Counts what is written to it.
struct Length(usize);

impl io::Write for Length {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "profile_frame_tests.rs"]
mod tests;
