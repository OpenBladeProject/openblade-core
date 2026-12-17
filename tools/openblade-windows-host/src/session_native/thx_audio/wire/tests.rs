//! Request parsing and response limits beyond the managed-recorded vectors.
use super::*;
use serde_json::json;

fn parse(body: &str) -> io::Result<Request> {
    Request::parse(body.as_bytes())
}

const UPPER: &str = "0F8FAD5B-D9CB-469F-A165-70867728950E";

#[test]
fn requests_parse_to_typed_operations() {
    let read = parse(&format!(
        r#"{{"operation":"read","version":2,"requestId":"{UPPER}","endpoint":1}}"#
    ))
    .unwrap();
    // Managed writes the parsed GUID back in lower case.
    assert_eq!(read.request_id, UPPER.to_ascii_lowercase());
    assert_eq!(read.operation, Operation::Read(Endpoint::Headphones));
    let select = parse(&format!(
        r#"{{"operation":"selectPreset","version":2,"requestId":"{UPPER}","endpoint":0,"presetId":"game","gainsDb":[0,1,2,3,4,5,-6.5]}}"#
    ))
    .unwrap();
    assert_eq!(
        select.operation,
        Operation::Mutation(Mutation::SelectPreset {
            endpoint: Endpoint::Speakers,
            preset_id: "game".into(),
            gains_db: vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, -6.5],
        })
    );
    let enhancement = parse(&format!(
        r#"{{"operation":"setEnhancement","version":2,"requestId":"{UPPER}","endpoint":0,"kind":0,"enabled":true,"levelPercent":null}}"#
    ))
    .unwrap();
    assert_eq!(
        enhancement.operation,
        Operation::Mutation(Mutation::SetEnhancement {
            endpoint: Endpoint::Speakers,
            kind: EnhancementKind::SoundNormalization,
            enabled: true,
            level_percent: None,
        })
    );
}

#[test]
fn malformed_envelopes_are_refused() {
    let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
    for body in [
        String::new(),
        "{}".into(),
        format!(r#"{{"operation":"discover","version":2,"requestId":"{{{id}}}"}}"#),
        format!(
            r#"{{"operation":"discover","version":2,"requestId":"{}"}}"#,
            id.replace('-', "")
        ),
        format!(r#"{{"operation":"discover","version":2.0,"requestId":"{id}"}}"#),
        format!(r#"{{"operation":"read","version":2,"requestId":"{id}","endpoint":"0"}}"#),
        format!(r#"{{"operation":"read","version":2,"requestId":"{id}","endpoint":null}}"#),
        format!(r#"{{"operation":"Discover","version":2,"requestId":"{id}"}}"#),
        format!(r#"{{"operation":"discover","version":2,"requestId":"{id}"}} x"#),
    ] {
        assert!(parse(&body).is_err(), "{body}");
    }
    // Whitespace before the discriminator is accepted.
    assert!(
        parse(&format!(
            r#" {{ "operation":"discover","version":2,"requestId":"{id}"}}"#
        ))
        .is_ok()
    );
}

#[test]
fn enums_are_integers_and_undefined_values_are_refused() {
    assert_eq!(
        serde_json::to_value(Availability::AvailableReadOnly).unwrap(),
        json!(5)
    );
    assert_eq!(
        serde_json::to_value(Status::Indeterminate).unwrap(),
        json!(3)
    );
    assert!(serde_json::from_value::<Availability>(json!(7)).is_err());
    assert!(serde_json::from_value::<FeatureAccess>(json!(-1)).is_err());
    assert!(serde_json::from_value::<Endpoint>(json!("speakers")).is_err());
    assert_eq!(Endpoint::Speakers.vendor_id(), "speakers");
    assert_eq!(Endpoint::Headphones.vendor_id(), "headphones");
    assert!(Availability::Available.is_available());
    assert!(Availability::AvailableReadOnly.is_available());
    assert!(!Availability::LegacyComponentsUnavailable.is_available());
}

fn empty_state() -> State {
    serde_json::from_value(json!({
        "endpoint": 0, "spatialEnabled": false, "equalizerEnabled": false,
        "selectedPresetId": null, "presets": [], "equalizer": 0, "selectedNativeProfileId": null,
        "equalizerBands": [], "factoryPresetCurves": [], "soundNormalization": null,
        "voiceClarity": null, "applicationProfiles": 0, "applicationProfileCatalog": [],
        "applicationAutomationPaused": false, "systemEffectsDisabled": null
    }))
    .unwrap()
}

fn profile(name: String) -> ApplicationProfile {
    ApplicationProfile {
        executable_name: name,
        supports_immersive: true,
        supports_competitive: false,
    }
}

#[test]
fn catalogs_are_capped_and_frames_are_bounded() {
    let mut state = empty_state();
    state.application_profile_catalog = (0..MAXIMUM_APPLICATION_PROFILES)
        .map(|index| profile(format!("game{index}.exe")))
        .collect();
    assert!(valid_state(&state));
    state
        .application_profile_catalog
        .push(profile("extra.exe".into()));
    assert!(!valid_state(&state));

    // A valid state that exceeds 64 KiB fails the write.
    let mut state = empty_state();
    let long = "a".repeat(250);
    state.application_profile_catalog = (0..MAXIMUM_APPLICATION_PROFILES)
        .map(|index| profile(format!("{long}{index:03}.exe")))
        .collect();
    assert!(valid_state(&state));
    let response = Response::new(
        "0f8fad5b-d9cb-469f-a165-70867728950e",
        Status::Succeeded,
        Availability::Available,
        None,
        Some(state),
    );
    assert!(response.validate().is_ok());
    assert!(response.frame().is_err());

    // Duplicate executables and a catalog entry without a mode are refused.
    let mut state = empty_state();
    state.application_profile_catalog = vec![profile("a.exe".into()), profile("a.exe".into())];
    assert!(!valid_state(&state));
    state.application_profile_catalog = vec![ApplicationProfile {
        executable_name: "a.exe".into(),
        supports_immersive: false,
        supports_competitive: false,
    }];
    assert!(!valid_state(&state));
}

#[test]
fn bands_follow_the_endpoint_s_layout() {
    let bands = |frequencies: &[i32]| {
        frequencies
            .iter()
            .map(|frequency_hz| EqualizerBand {
                frequency_hz: *frequency_hz,
                gain_db: 0.0,
            })
            .collect::<Vec<_>>()
    };
    let mut state = empty_state();
    state.equalizer_bands = bands(&SPEAKER_BANDS);
    assert!(valid_state(&state));
    state.equalizer_bands = bands(&NATIVE_BANDS);
    assert!(valid_state(&state));
    state.endpoint = Endpoint::Headphones;
    assert!(valid_state(&state));
    state.equalizer_bands = bands(&SPEAKER_BANDS);
    assert!(!valid_state(&state));
    state.equalizer_bands = bands(&NATIVE_BANDS);
    state.equalizer_bands[9].gain_db = 12.5;
    assert!(!valid_state(&state));
    assert!(valid_gains(Endpoint::Speakers, &[0.0; 7]));
    assert!(valid_gains(Endpoint::Headphones, &[0.0; 10]));
    assert!(!valid_gains(Endpoint::Headphones, &[0.0; 7]));
    assert!(!valid_gains(Endpoint::Speakers, &[f64::NAN; 10]));
}

#[test]
fn text_limits_count_utf16_units() {
    assert!(valid_text("x"));
    assert!(!valid_text(" x"));
    assert!(!valid_text(""));
    assert!(valid_text(&"\u{1F600}".repeat(MAXIMUM_TEXT / 2)));
    assert!(!valid_text(&"\u{1F600}".repeat(MAXIMUM_TEXT / 2 + 1)));
    assert!(valid_executable_name("r5apex.exe"));
    assert!(!valid_executable_name("R5apex.exe"));
    assert!(!valid_executable_name("games/r5apex.exe"));
    assert!(!valid_executable_name("r5apex"));
}
