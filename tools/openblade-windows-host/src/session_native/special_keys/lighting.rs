//! The next keyboard lighting effect: managed
//! `SpecialKeyActionExecutor.CycleLightingEffectAsync`. The Service owns the
//! keyboard; this only composes the settings the role asks it to apply.
use openblade_domain::profile_set::{
    AmbientAwarenessRegion, ColorMode, Direction, LightingDuration, LightingEffect,
    LightingParameters, LightingSettings, RgbColor,
};

/// Managed `LightingSettingsFactory.DefaultVisibleColor`.
const DEFAULT_VISIBLE_COLOR: RgbColor = RgbColor {
    red: 0x47,
    green: 0xE1,
    blue: 0x0C,
};
/// The second color managed gives Tidal.
const TIDAL_SECOND: RgbColor = RgbColor {
    red: 255,
    green: 0,
    blue: 170,
};
/// The brightness managed gives an effect that follows a dark keyboard.
const WAKE_BRIGHTNESS: u8 = 50;

/// What a fresh status says the cycle needs.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lighting {
    /// `capabilities.lightingEffects`.
    pub(super) effects: Vec<LightingEffect>,
    /// `desiredState.lighting.value`.
    pub(super) current: LightingSettings,
}

/// The settings after the current ones, in the order of managed's enum and
/// without Sequence, which needs a timeline no key carries. `None` while the
/// laptop reports no effect to change to.
pub(super) fn next(lighting: &Lighting) -> Option<LightingSettings> {
    let cycle: Vec<LightingEffect> = LightingEffect::ALL
        .iter()
        .copied()
        .filter(|effect| *effect != LightingEffect::SEQUENCE && lighting.effects.contains(effect))
        .collect();
    let current = &lighting.current;
    // An effect that is not in the cycle is followed by the first one.
    let index = cycle
        .iter()
        .position(|effect| *effect == current.effect)
        .map_or(0, |index| index + 1);
    let effect = *cycle.get(index).or(cycle.first())?;
    let independent = current.independent_controls.as_ref();
    Some(LightingSettings {
        logo_mode: independent
            .and_then(|controls| controls.logo_mode)
            .or(current.logo_mode),
        controls_keyboard_effect: true,
        ..settings(effect, current)?
    })
}

/// Managed `CreateLightingSettings`: `effect` with its default parameters and
/// the current color and brightness.
fn settings(effect: LightingEffect, current: &LightingSettings) -> Option<LightingSettings> {
    let dark = RgbColor::default();
    let brightness = match current
        .independent_controls
        .as_ref()
        .and_then(|controls| controls.brightness)
        .unwrap_or(current.brightness)
    {
        0 => WAKE_BRIGHTNESS,
        brightness => brightness,
    };
    let color = if current.color == dark {
        DEFAULT_VISIBLE_COLOR
    } else {
        current.color
    };
    let (shown, parameters) = match effect {
        LightingEffect::OFF => return Some(LightingSettings::off()),
        LightingEffect::STATIC => (color, LightingParameters::Static { color }),
        LightingEffect::SPECTRUM => (dark, LightingParameters::SpectrumCycling),
        LightingEffect::BREATHING => (
            color,
            LightingParameters::Breathing {
                color_mode: ColorMode::SINGLE,
                primary_color: Some(color),
                secondary_color: None,
            },
        ),
        LightingEffect::REACTIVE => (
            color,
            LightingParameters::Reactive {
                color,
                duration: LightingDuration::MEDIUM,
            },
        ),
        LightingEffect::TIDAL => (
            color,
            LightingParameters::Tidal {
                primary_color: color,
                secondary_color: TIDAL_SECOND,
                random_colors: false,
                direction: Direction::FIRST,
            },
        ),
        LightingEffect::STARLIGHT => (
            color,
            LightingParameters::Starlight {
                color_mode: ColorMode::SINGLE,
                primary_color: Some(color),
                secondary_color: None,
                duration: LightingDuration::MEDIUM,
            },
        ),
        LightingEffect::WAVE => (
            dark,
            LightingParameters::Wave {
                direction: Direction::FIRST,
            },
        ),
        LightingEffect::WHEEL => (
            dark,
            LightingParameters::Wheel {
                direction: Direction::FIRST,
            },
        ),
        LightingEffect::RIPPLE => (color, LightingParameters::Ripple { color }),
        LightingEffect::AMBIENT_AWARENESS => (
            dark,
            LightingParameters::AmbientAwareness {
                region: AmbientAwarenessRegion::FULL,
            },
        ),
        LightingEffect::AUDIO_METER => (
            dark,
            LightingParameters::AudioMeter {
                color_boost: 1.0,
                decay_milliseconds: 0,
            },
        ),
        LightingEffect::FIRE => (dark, LightingParameters::Fire),
        _ => return None,
    };
    Some(LightingSettings::of(effect, shown, brightness, parameters))
}

#[cfg(test)]
mod tests;
