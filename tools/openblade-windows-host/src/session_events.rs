//! The current user's Session Agent to Tray window-message contract: managed
//! `SessionAgentEventEndpoint` (the registered message names) and
//! `PerformanceShortcutNotificationSignal.Encode` (the performance
//! notification's `wParam`). Pure: the platform crate's `tray_message`
//! registers and posts, and the Agent decides when.
//!
//! `tests/data/session-event-vectors.json`, recorded from the managed types by
//! `SessionAgentEventNativeVectorTests`, pins both.
use sha2::{Digest, Sha256};

const DISPLAY_BRIGHTNESS_CHANGED: &str = "OpenBlade.SessionAgent.DisplayBrightnessChanged";
const PERFORMANCE_SHORTCUT_NOTIFICATION: &str =
    "OpenBlade.SessionAgent.PerformanceShortcutNotification";

/// The upper-case hex of the first 16 bytes of SHA-256 over
/// `"{sid}|{session}"`, which managed `SessionAgentPipeEndpoint` and
/// `SessionAgentEventEndpoint` both append to their fixed prefixes.
pub fn session_suffix(sid: &str, session: u32) -> String {
    let hash = Sha256::digest(format!("{sid}|{session}").as_bytes());
    hash[..16]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// Managed `SessionAgentEventEndpoint.Create(userSid, sessionId)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventEndpoint {
    /// `DisplayBrightnessChangedMessageName`: `wParam` is the confirmed
    /// display brightness, 0 to 100.
    pub display_brightness_changed: String,
    /// `PerformanceShortcutNotificationMessageName`: `wParam` is an encoded
    /// `PerformanceSignal`.
    pub performance_shortcut_notification: String,
}

impl EventEndpoint {
    pub fn new(sid: &str, session: u32) -> Self {
        let suffix = session_suffix(sid, session);
        Self {
            display_brightness_changed: format!("{DISPLAY_BRIGHTNESS_CHANGED}.{suffix}"),
            performance_shortcut_notification: format!(
                "{PERFORMANCE_SHORTCUT_NOTIFICATION}.{suffix}"
            ),
        }
    }
}

/// Managed `PerformanceShortcutNotificationKind`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PerformanceNotificationKind {
    CurrentMode = 1,
    Failed = 2,
}

/// The number of managed `PerformancePreset` values, Silent (0) through
/// Creator (9). A preset is its managed ordinal.
pub const PERFORMANCE_PRESETS: u8 = 10;

/// Managed `PerformanceShortcutNotificationSignal`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PerformanceSignal {
    pub kind: PerformanceNotificationKind,
    pub preset: Option<u8>,
}

impl PerformanceSignal {
    /// Managed `Encode`: the kind in the low byte and the preset plus one (0
    /// for none) in the next. `None` where managed throws: a preset that is
    /// not a defined `PerformancePreset`. Like managed, a Failed signal with
    /// a preset encodes; the managed sink never sends one and the Tray's
    /// `TryDecode` refuses it.
    pub fn encode(self) -> Option<usize> {
        let preset = match self.preset {
            None => 0,
            Some(preset) if preset < PERFORMANCE_PRESETS => u32::from(preset) + 1,
            Some(_) => return None,
        };
        Some((self.kind as u32 | preset << 8) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/data/session-event-vectors.json")).unwrap()
    }

    #[test]
    fn message_names_match_the_managed_endpoint() {
        let vectors = vectors();
        let rows = vectors["endpoints"].as_array().unwrap();
        assert!(rows.len() >= 3);
        for row in rows {
            let session = u32::try_from(row["session"].as_u64().unwrap()).unwrap();
            let endpoint = EventEndpoint::new(row["sid"].as_str().unwrap(), session);
            assert_eq!(
                endpoint.display_brightness_changed, row["displayBrightnessChanged"],
                "{row}"
            );
            assert_eq!(
                endpoint.performance_shortcut_notification, row["performanceShortcutNotification"],
                "{row}"
            );
        }
    }

    #[test]
    fn performance_signals_encode_as_managed() {
        let vectors = vectors();
        let rows = vectors["performance"].as_array().unwrap();
        assert!(rows.len() >= 20);
        for row in rows {
            let kind = match row["kind"].as_u64().unwrap() {
                1 => PerformanceNotificationKind::CurrentMode,
                2 => PerformanceNotificationKind::Failed,
                other => panic!("kind {other}"),
            };
            let preset = row["preset"]
                .as_u64()
                .map(|preset| u8::try_from(preset).unwrap());
            let encoded = PerformanceSignal { kind, preset }.encode();
            match &row["expect"] {
                Value::String(refused) if refused == "refused" => {
                    assert_eq!(encoded, None, "{row}")
                }
                expect => assert_eq!(encoded, expect.as_u64().map(|v| v as usize), "{row}"),
            }
        }
    }
}
