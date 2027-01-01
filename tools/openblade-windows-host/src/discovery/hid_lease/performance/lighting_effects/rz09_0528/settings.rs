//! Which RZ09-0528 effect a lighting request names: managed
//! `LightingSettingsValidation.IsWellFormed`, the model's effect set, and
//! `Rz090528BrightnessLightingPort.CreateEffect`.
use super::{super::Timeline, ColorMode, Effect, Picture};
use openblade_domain::{
    model,
    profile_set::{
        ColorMode as WireColorMode, Direction, LightingDuration, LightingEffect,
        LightingParameters as P, LightingSettings, RgbColor, lighting::is_well_formed,
    },
};
use openblade_protocol::lighting::matrix::Rgb;
use std::sync::Arc;

/// What a request shows on the keyboard.
pub(super) enum Request {
    /// No frame. Managed drops its renderer and lowers the brightness to zero.
    Off,
    Lit(Picture),
}

/// The request `settings` make, or `None` when managed refuses them. The logo
/// mode and the independent controls are checked for their shape only: they
/// draw nothing, and their admission is the Service's.
pub(super) fn request(settings: &LightingSettings) -> Option<Request> {
    let lighting = &model::find("RZ09-0528", 0x02C6)?.lighting;
    let offered = lighting
        .effects
        .iter()
        .any(|&effect| effect as i32 == settings.effect.0);
    if !offered || !is_well_formed(settings) {
        return None;
    }
    let plain = |effect| Some((effect, None));
    // A well-formed request's parameters belong to its effect. Requests older
    // than the parameters carry only a color; managed draws two of them and
    // refuses Breathing and Reactive.
    let (effect, timeline) = match &settings.parameters {
        None if settings.effect == LightingEffect::STATIC => plain(Effect::Static),
        None if settings.effect == LightingEffect::SPECTRUM => plain(Effect::Spectrum),
        None if settings.effect == LightingEffect::OFF => return Some(Request::Off),
        None => None,
        Some(P::Off) => return Some(Request::Off),
        Some(P::Static { .. }) => plain(Effect::Static),
        Some(P::SpectrumCycling) => plain(Effect::Spectrum),
        Some(P::Breathing {
            color_mode,
            primary_color,
            secondary_color,
        }) => plain(Effect::Breathing {
            mode: mode(*color_mode)?,
            primary: primary_color.as_ref().map(rgb),
            secondary: secondary_color.as_ref().map(rgb),
        }),
        Some(P::Reactive { color, duration }) => plain(Effect::Reactive {
            color: rgb(color),
            fade: ticks(*duration)?,
        }),
        Some(P::Tidal {
            primary_color,
            secondary_color,
            random_colors,
            direction,
        }) => plain(Effect::Tidal {
            primary: rgb(primary_color),
            secondary: rgb(secondary_color),
            random: *random_colors,
            rightward: *direction == Direction::SECOND,
        }),
        Some(P::Starlight {
            color_mode,
            primary_color,
            secondary_color,
            duration,
        }) => plain(Effect::Starlight {
            mode: mode(*color_mode)?,
            primary: primary_color.as_ref().map(rgb),
            secondary: secondary_color.as_ref().map(rgb),
            duration: ticks(*duration)?,
        }),
        Some(P::Wave { direction }) => plain(Effect::Wave {
            rightward: *direction == Direction::SECOND,
        }),
        Some(P::Wheel { direction }) => plain(Effect::Wheel {
            counterclockwise: *direction == Direction::SECOND,
        }),
        Some(P::Ripple { color }) => plain(Effect::Ripple { color: rgb(color) }),
        Some(P::AmbientAwareness { .. }) => plain(Effect::AmbientAwareness),
        Some(P::AudioMeter { .. }) => plain(Effect::AudioMeter),
        Some(P::Fire) => plain(Effect::Fire),
        Some(P::Sequence {
            layout_id,
            timeline_base64,
            looped,
        }) => {
            // An animation imported for another keyboard is refused.
            if layout_id.as_deref() != lighting.layout {
                return None;
            }
            let timeline = Arc::new(Timeline::decode(timeline_base64.as_deref()?, *looped)?);
            let digest = timeline.digest();
            Some((Effect::Sequence { digest }, Some(timeline)))
        }
    }?;
    Some(Request::Lit(Picture {
        effect,
        color: rgb(&settings.color),
        timeline,
    }))
}

fn rgb(color: &RgbColor) -> Rgb {
    Rgb {
        red: color.red,
        green: color.green,
        blue: color.blue,
    }
}

fn mode(mode: WireColorMode) -> Option<ColorMode> {
    match mode {
        WireColorMode::SINGLE => Some(ColorMode::Single),
        WireColorMode::DUAL => Some(ColorMode::Dual),
        WireColorMode::RANDOM => Some(ColorMode::Random),
        _ => None,
    }
}

/// Managed `StarlightDuration` and `ReactiveDuration`, which are equal.
fn ticks(duration: LightingDuration) -> Option<i64> {
    match duration {
        LightingDuration::SHORT => Some(5_000_000),
        LightingDuration::MEDIUM => Some(15_000_000),
        LightingDuration::LONG => Some(20_000_000),
        _ => None,
    }
}
