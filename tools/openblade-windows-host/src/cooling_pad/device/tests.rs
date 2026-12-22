//! The effects managed's `EffectFor` builds, and each fan and lighting
//! destination's own shortest sequence over the model pad.
use super::*;
use crate::{cooling_pad::pad_model::Handle, service_status::cooling_pad::SettingsDocument};
use serde::Deserialize;
use serde_json::Value;

const OPEN: Admission<'static> = &|| true;

#[test]
fn every_lighting_choice_is_managed_effect() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../tests/data/cooling-pad-vectors.json")).unwrap();
    let rows = vectors["effects"].as_array().unwrap();
    assert_eq!(rows.len(), 24);
    for row in rows {
        let settings = SettingsDocument::deserialize(&row["settings"])
            .unwrap()
            .settings()
            .unwrap();
        let effect = effect_for(&settings).unwrap();
        let colors = effect
            .colors()
            .iter()
            .map(|[r, g, b]| format!("{r:02X}{g:02X}{b:02X}"))
            .collect::<Vec<_>>();
        let actual = serde_json::json!({
            "profile": effect.profile() as u8,
            "effect": effect.effect(),
            "flags": effect.flags(),
            "rate": effect.rate(),
            "colors": colors,
        });
        assert_eq!(actual, row["effect"], "{settings:?}");
    }
    assert_eq!(effect_for(&Settings::default()), None);
}

fn fans(pad: &Handle, mode: FanMode, rpm: Option<i32>, smart: Option<FanPreset>) -> [u8; 4] {
    pad.device()
        .set_fan(mode, rpm, smart, OPEN, &Cancel::default())
        .unwrap();
    let [firmware, synapse] = pad.pad().fans;
    [firmware[0], firmware[1], synapse[0], synapse[1]]
}

#[test]
fn each_fan_destination_is_written_directly() {
    // The pad starts in the firmware's Performance, a Smart preset.
    let written = |mode, rpm, smart| {
        let pad = Handle::default();
        let fans = fans(&pad, mode, rpm, smart);
        let writes = pad.pad().writes.clone();
        (fans, writes)
    };
    let kept = [5, 0, 1, 30];
    assert_eq!(written(FanMode::Keep, None, None), (kept, vec![]));
    assert_eq!(
        written(FanMode::Fixed, Some(2000), None),
        ([5, 0, 1, 40], vec![(0x0D, 0x10)])
    );
    assert_eq!(
        written(FanMode::Off, None, None),
        ([6, 0, 1, 30], vec![(0x0D, 0x10)])
    );
    // A host curve keeps the vendor's Smart preset; Auto selects its own.
    assert_eq!(
        written(FanMode::HostCurve, Some(2000), None),
        (kept, vec![(0x0D, 0x01)])
    );
    assert_eq!(
        written(FanMode::Auto, Some(2000), Some(FanPreset::Quiet)),
        ([3, 0, 1, 30], vec![(0x0D, 0x10), (0x0D, 0x01)])
    );
}

#[test]
fn a_host_curve_enters_quiet_from_a_preset_that_holds_a_speed() {
    let pad = Handle::default();
    pad.pad().fans[0] = [0, 0];
    assert_eq!(
        fans(&pad, FanMode::HostCurve, Some(1500), None),
        [3, 0, 1, 30]
    );
    assert_eq!(pad.pad().writes, [(0x0D, 0x10), (0x0D, 0x01)]);
}

#[test]
fn a_request_outside_the_contract_writes_nothing() {
    for (mode, rpm, smart) in [
        (FanMode::Fixed, None, None),
        (FanMode::Fixed, Some(3250), None),
        (FanMode::HostCurve, Some(1525), None),
        (FanMode::Auto, Some(1500), None),
        (FanMode::Auto, Some(1500), Some(FanPreset::Medium)),
    ] {
        let pad = Handle::default();
        let refused = pad
            .device()
            .set_fan(mode, rpm, smart, OPEN, &Cancel::default());
        assert!(matches!(refused, Err(Fault::Other(_))), "{mode:?} {rpm:?}");
        assert_eq!(pad.pad().commands, 0);
    }
}

#[test]
fn another_renderers_custom_frame_is_not_replaced() {
    let pad = Handle::default();
    pad.pad().effects[0][0] = CUSTOM_EFFECT;
    let mirror = Settings {
        lighting_mode: LightingMode::KeyboardMirror,
        ..Settings::default()
    };
    let refused = pad
        .device()
        .set_lighting(&mirror, OPEN, &Cancel::default())
        .unwrap_err();
    assert_eq!(
        refused,
        Fault::refused("Stop the existing custom lighting renderer before starting keyboard sync.")
    );
    assert!(pad.pad().writes.is_empty());
}

#[test]
fn an_uncertain_device_sends_no_further_command() {
    use crate::cooling_pad::pad_model::Trouble;
    // A session that ended itself, and one that only read another setting.
    for trouble in [Trouble::SetLost, Trouble::Ignored] {
        uncertain_after(trouble);
    }
}

fn uncertain_after(trouble: crate::cooling_pad::pad_model::Trouble) {
    let pad = Handle::default();
    pad.pad().fail((0x0D, 0x10), 0, trouble);
    let mut device = pad.device();
    let cancel = Cancel::default();
    let lost = device.set_fan(FanMode::Off, None, None, OPEN, &cancel);
    assert!(matches!(lost, Err(Fault::Operation { unknown: true, .. })));
    let sent = pad.pad().commands;
    assert!(device.read_snapshot(&cancel).is_err());
    assert!(
        device
            .set_fan(FanMode::Off, None, None, OPEN, &cancel)
            .is_err()
    );
    // Not even a request that sends nothing succeeds.
    assert!(
        device
            .set_fan(FanMode::Keep, None, None, OPEN, &cancel)
            .is_err()
    );
    assert_eq!(pad.pad().commands, sent);
}

#[test]
fn another_pads_baseline_is_never_written() {
    let pad = Handle::default();
    let mut device = pad.device();
    let cancel = Cancel::default();
    let mut baseline = device.read_snapshot(&cancel).unwrap();
    baseline.identity = "FF".repeat(32);
    let sent = pad.pad().commands;
    let refused = device.restore(&baseline, true, true, OPEN, &cancel);
    assert!(matches!(
        refused,
        Err(Fault::Operation { unknown: false, .. })
    ));
    assert_eq!(pad.pad().commands, sent);
}

#[test]
fn a_frame_needs_the_active_mirror() {
    let pad = Handle::default();
    let refused = pad
        .device()
        .push_mirror_frame(&[[1, 2, 3]; LED_COUNT], OPEN, &Cancel::default());
    assert_eq!(
        refused,
        Err(Fault::refused("Keyboard lighting sync is inactive."))
    );
    assert_eq!(pad.pad().commands, 0);
}
