//! Managed `Matches` (the helper request's readback check) and
//! `SupportsApplicationProfile` edges the recorded
//! dispatcher vectors do not reach.
use super::*;
use crate::session_native::thx_audio::wire::{ApplicationProfile, EnhancementKind, EqualizerBand};
use serde_json::json;

/// The dispatcher's `Matches`, which the helper request carries.
fn matches(mutation: &Mutation, state: &State) -> bool {
    HelperRequest::from(mutation).matches(state)
}

fn state() -> State {
    serde_json::from_value(json!({
        "endpoint": 0, "spatialEnabled": true, "equalizerEnabled": false,
        "selectedPresetId": "game", "presets": [{"id": "game", "name": "Game"}], "equalizer": 0,
        "selectedNativeProfileId": "ApexLegends_imm",
        "equalizerBands": [], "factoryPresetCurves": [],
        "soundNormalization": {"enabled": true, "levelPercent": 40},
        "voiceClarity": {"enabled": false, "levelPercent": 0}, "applicationProfiles": 0,
        "applicationProfileCatalog": [
            {"executableName": "r5apex.exe", "supportsImmersive": true, "supportsCompetitive": false}
        ],
        "applicationAutomationPaused": false, "systemEffectsDisabled": null
    }))
    .unwrap()
}

#[test]
fn preset_gains_match_within_a_ten_thousandth() {
    let mut state = state();
    state.equalizer_bands = [0.0, 1.0]
        .iter()
        .zip([250, 500])
        .map(|(gain_db, frequency_hz)| EqualizerBand {
            frequency_hz,
            gain_db: *gain_db,
        })
        .collect();
    let select = |gains_db: Vec<f64>| Mutation::SelectPreset {
        endpoint: Endpoint::Speakers,
        preset_id: "game".into(),
        gains_db,
    };
    assert!(matches(&select(vec![0.0, 1.00005]), &state));
    assert!(!matches(&select(vec![0.0, 1.0002]), &state));
    assert!(!matches(&select(vec![0.0]), &state));
}

#[test]
fn an_enhancement_level_is_checked_only_while_enabled() {
    let state = state();
    let enhancement = |kind, enabled, level_percent| Mutation::SetEnhancement {
        endpoint: Endpoint::Speakers,
        kind,
        enabled,
        level_percent,
    };
    assert!(matches(
        &enhancement(EnhancementKind::SoundNormalization, true, Some(40)),
        &state
    ));
    assert!(matches(
        &enhancement(EnhancementKind::SoundNormalization, true, None),
        &state
    ));
    assert!(!matches(
        &enhancement(EnhancementKind::SoundNormalization, true, Some(41)),
        &state
    ));
    assert!(matches(
        &enhancement(EnhancementKind::VoiceClarity, false, Some(90)),
        &state
    ));
    let mut headphones = state.clone();
    headphones.sound_normalization = None;
    assert!(!matches(
        &enhancement(EnhancementKind::SoundNormalization, false, None),
        &headphones
    ));
}

#[test]
fn an_application_profile_needs_spatial_and_its_resolved_preset() {
    let mut state = state();
    let apply = |mode| Mutation::ApplyApplicationProfile {
        endpoint: Endpoint::Speakers,
        executable_name: "r5apex.exe".into(),
        mode,
    };
    assert!(matches(&apply(ApplicationMode::Immersive), &state));
    assert!(!matches(&apply(ApplicationMode::Competitive), &state));
    state.spatial_enabled = false;
    assert!(!matches(&apply(ApplicationMode::Immersive), &state));

    let state = super::super::wire::State {
        application_profile_catalog: vec![ApplicationProfile {
            executable_name: "r5apex.exe".into(),
            supports_immersive: false,
            supports_competitive: true,
        }],
        ..self::state()
    };
    assert!(supports_application_profile(
        &state,
        "r5apex.exe",
        ApplicationMode::Competitive
    ));
    assert!(!supports_application_profile(
        &state,
        "r5apex.exe",
        ApplicationMode::Immersive
    ));
    assert!(!supports_application_profile(
        &state,
        "apex.exe",
        ApplicationMode::Competitive
    ));
    let observed = State {
        application_profiles: FeatureAccess::ObservedOnly,
        ..state
    };
    assert!(!supports_application_profile(
        &observed,
        "r5apex.exe",
        ApplicationMode::Competitive
    ));
}
