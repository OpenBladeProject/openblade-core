//! `profile_set::decode::lighting_power_policy`, the member the native
//! Session Agent reads from each power profile of Service status. Managed
//! `LightingPowerPolicy` takes an idle timeout of 1 to 60 minutes or none and
//! a display-off flag that must be present.
#![cfg(feature = "profile-set")]

use openblade_domain::profile_set::{
    decode::lighting_power_policy,
    json::{self, Malformed},
    model::LightingPowerPolicy,
};

fn decode(text: &str) -> Result<LightingPowerPolicy, Malformed> {
    lighting_power_policy(&json::parse(text.as_bytes()).unwrap())
}

#[test]
fn managed_policy_shapes_decode() {
    for (text, display, minutes) in [
        (
            r#"{"turnOffWhenDisplayTurnsOff":false,"idleTimeoutMinutes":null}"#,
            false,
            None,
        ),
        (
            r#"{"turnOffWhenDisplayTurnsOff":true,"idleTimeoutMinutes":1}"#,
            true,
            Some(1),
        ),
        (
            r#"{"turnOffWhenDisplayTurnsOff":false,"idleTimeoutMinutes":60}"#,
            false,
            Some(60),
        ),
    ] {
        assert_eq!(
            decode(text),
            Ok(LightingPowerPolicy {
                turn_off_when_display_turns_off: display,
                idle_timeout_minutes: minutes,
            }),
            "{text}"
        );
    }
}

#[test]
fn what_managed_refuses_is_malformed() {
    for text in [
        r#"{"turnOffWhenDisplayTurnsOff":false,"idleTimeoutMinutes":0}"#,
        r#"{"turnOffWhenDisplayTurnsOff":false,"idleTimeoutMinutes":61}"#,
        r#"{"turnOffWhenDisplayTurnsOff":false}"#,
        r#"{"idleTimeoutMinutes":5}"#,
        r#"{"turnOffWhenDisplayTurnsOff":1,"idleTimeoutMinutes":5}"#,
        r#"{"turnOffWhenDisplayTurnsOff":false,"idleTimeoutMinutes":5,"extra":1}"#,
        r#"null"#,
    ] {
        assert_eq!(decode(text), Err(Malformed), "{text}");
    }
}
