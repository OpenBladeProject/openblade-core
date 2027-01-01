//! What the microphone mute role reads from a connected status.
//!
//! Managed's loop sends while the device is verified, writes are not blocked
//! and the model lists the microphone mute indicator among its one-shot laptop
//! controls.
use crate::service_status::MicrophoneMuteFields;

/// Managed `canSend` of the microphone mute loop.
pub(super) fn delivery(fields: &MicrophoneMuteFields) -> bool {
    fields.device_verified && !fields.writes_blocked && fields.supports_microphone_mute_indicator
}
