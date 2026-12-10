//! Managed `ProductionLightingPort.CreateEffect` for the host-rendered
//! effects of slice L4c: Reactive, Ripple, Ambient Awareness, Audio Meter
//! and an imported Sequence. Behind `service-lighting-effects-v2`; without
//! it no request names one and the capability table refuses them all.
use super::Timeline;
use crate::discovery::performance::Effect;
#[cfg(feature = "service-lighting-effects-v2")]
use crate::discovery::performance::Rgb;
use openblade_domain::profile_set::LightingSettings;
#[cfg(feature = "service-lighting-effects-v2")]
use openblade_domain::profile_set::{
    LightingDuration, LightingEffect, LightingParameters, RgbColor, lighting::RZ09_0581_LAYOUT,
};
use std::sync::Arc;

/// An effect and, for a Sequence, the timeline it plays.
pub(super) type Hosted = (Effect, Option<Arc<Timeline>>);

/// The host-rendered effect `settings` name, `None` for any other.
#[cfg(not(feature = "service-lighting-effects-v2"))]
pub(super) fn effect(_: &LightingSettings) -> Option<Hosted> {
    None
}

/// The host-rendered effect `settings` name, `None` for any other, and for
/// one managed's `CreateEffect` refuses.
#[cfg(feature = "service-lighting-effects-v2")]
pub(super) fn effect(settings: &LightingSettings) -> Option<Hosted> {
    use LightingParameters as P;
    let rgb = |color: &RgbColor| Rgb {
        red: color.red,
        green: color.green,
        blue: color.blue,
    };
    let plain = |effect| Some((effect, None));
    match (&settings.parameters, settings.effect) {
        (Some(P::Reactive { color, duration }), _) => plain(Effect::Reactive {
            color: rgb(color),
            fade: fade(*duration)?,
        }),
        // Managed's legacy Reactive and Ripple without parameters.
        (None, LightingEffect::REACTIVE) => plain(Effect::Reactive {
            color: rgb(&settings.color),
            fade: fade(LightingDuration::MEDIUM)?,
        }),
        (Some(P::Ripple { color }), _) => plain(Effect::Ripple { color: rgb(color) }),
        (None, LightingEffect::RIPPLE) => plain(Effect::Ripple {
            color: rgb(&settings.color),
        }),
        (Some(P::AmbientAwareness { .. }), LightingEffect::AMBIENT_AWARENESS) => {
            plain(Effect::AmbientAwareness)
        }
        (Some(P::AudioMeter { .. }), LightingEffect::AUDIO_METER) => plain(Effect::AudioMeter),
        (
            Some(P::Sequence {
                layout_id,
                timeline_base64,
                looped,
            }),
            LightingEffect::SEQUENCE,
        ) => {
            // The imported animation must target this model's layout.
            if layout_id.as_deref() != Some(RZ09_0581_LAYOUT) {
                return None;
            }
            let timeline = Arc::new(Timeline::decode(timeline_base64.as_deref()?, *looped)?);
            Some((
                Effect::Sequence {
                    digest: timeline.digest(),
                },
                Some(timeline),
            ))
        }
        _ => None,
    }
}

/// Managed `ReactiveFadeDuration`, in ticks.
#[cfg(feature = "service-lighting-effects-v2")]
fn fade(duration: LightingDuration) -> Option<i64> {
    Some(match duration {
        LightingDuration::SHORT => 5_000_000,
        LightingDuration::MEDIUM => 15_000_000,
        LightingDuration::LONG => 20_000_000,
        _ => return None,
    })
}

#[cfg(all(test, feature = "service-lighting-effects-v2"))]
mod tests {
    use super::*;

    /// \`ReactiveFadeDuration\` is managed's: the recorded fade of each
    /// duration, and no other duration.
    #[test]
    fn the_reactive_fades_are_managed_s() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/data/lighting-effect-vectors.json"
        ))
        .unwrap();
        let constants = vectors["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "constants")
            .unwrap();
        let recorded: Vec<i64> = constants["expect"]["reactiveFadeDurations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|fade| fade.as_i64().unwrap())
            .collect();
        let native: Vec<i64> = [
            LightingDuration::SHORT,
            LightingDuration::MEDIUM,
            LightingDuration::LONG,
        ]
        .into_iter()
        .map(|duration| fade(duration).unwrap())
        .collect();
        assert_eq!(native, recorded);
        assert_eq!(fade(LightingDuration(3)), None);
    }
}
