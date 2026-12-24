//! Replays `lighting-effect-vectors.json`, recorded from the managed effects
//! by `NativeLightingEffectVectorTests`: every frame, delay, cadence and
//! deadline matches managed, with no deviation.
use super::*;
use openblade_protocol::lighting::matrix::{RegionalProjection, encode_feature_report};
use serde_json::json;
use std::collections::VecDeque;

/// The samples and deadlines the hosted rows record.
const HOSTED_SAMPLES: usize = 147;
const HOSTED_ADVANCES: usize = 10;

const VECTORS: &str = include_str!("../../../../../tests/data/lighting-effect-vectors.json");

/// A palette selector that returns the row's indices in order, and the
/// row's seed, counting each draw.
pub(crate) struct Scripted {
    pub(crate) indices: VecDeque<u32>,
    pub(crate) seed: [u8; 32],
    pub(crate) draws: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Random for Scripted {
    fn index(&mut self, bound: u32) -> Option<u32> {
        self.draws
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.indices.pop_front().filter(|&index| index < bound)
    }

    fn seed(&mut self) -> Option<[u8; 32]> {
        Some(self.seed)
    }
}

/// A source that always fails, as a failed `BCryptGenRandom` would.
pub(crate) struct Failing;

impl Random for Failing {
    fn index(&mut self, _: u32) -> Option<u32> {
        None
    }

    fn seed(&mut self) -> Option<[u8; 32]> {
        None
    }
}

fn rgb(value: &Value) -> Option<Rgb> {
    let text = value.as_str()?;
    let byte = |at: usize| u8::from_str_radix(text.get(at..at + 2)?, 16).ok();
    Some(Rgb {
        red: byte(0)?,
        green: byte(2)?,
        blue: byte(4)?,
    })
}

fn mode(value: &Value) -> ColorMode {
    match value.as_str() {
        Some("Single") => ColorMode::Single,
        Some("Dual") => ColorMode::Dual,
        Some("Random") => ColorMode::Random,
        other => panic!("mode {other:?}"),
    }
}

fn effect(spec: &Value) -> Effect {
    let direction = |name: &str| spec["direction"] == name;
    #[cfg(feature = "service-lighting-effects-v2")]
    if let Some(hosted) = hosted_effect(spec) {
        return hosted;
    }
    match spec["kind"].as_str().unwrap() {
        "Spectrum" => Effect::Spectrum,
        "Breathing" => Effect::Breathing {
            mode: mode(&spec["mode"]),
            primary: rgb(&spec["primary"]),
            secondary: rgb(&spec["secondary"]),
        },
        "Wave" => Effect::Wave {
            rightward: direction("Rightward"),
        },
        "Wheel" => Effect::Wheel {
            counterclockwise: direction("Counterclockwise"),
        },
        "Tidal" => Effect::Tidal {
            primary: rgb(&spec["primary"]).unwrap(),
            secondary: rgb(&spec["secondary"]).unwrap(),
            random: spec["random"].as_bool().unwrap(),
            rightward: direction("Rightward"),
        },
        "Starlight" => Effect::Starlight {
            mode: mode(&spec["mode"]),
            primary: rgb(&spec["primary"]),
            secondary: rgb(&spec["secondary"]),
            duration: match spec["duration"].as_str().unwrap() {
                "Short" => 500 * 10_000,
                "Medium" => 1500 * 10_000,
                "Long" => 2000 * 10_000,
                other => panic!("duration {other}"),
            },
        },
        "Fire" => Effect::Fire,
        other => panic!("effect {other}"),
    }
}

/// The host-rendered effect a hosted row names.
#[cfg(feature = "service-lighting-effects-v2")]
fn hosted_effect(spec: &Value) -> Option<Effect> {
    Some(match spec["kind"].as_str()? {
        "Reactive" => Effect::Reactive {
            color: rgb(&spec["color"]).unwrap(),
            fade: match spec["duration"].as_str().unwrap() {
                "Short" => 500 * 10_000,
                "Medium" => 1500 * 10_000,
                "Long" => 2000 * 10_000,
                other => panic!("duration {other}"),
            },
        },
        "Ripple" => Effect::Ripple {
            color: rgb(&spec["color"]).unwrap(),
        },
        "AmbientAwareness" => Effect::AmbientAwareness,
        "AudioMeter" => Effect::AudioMeter,
        "Sequence" => return Some(sequence(spec).0),
        _ => return None,
    })
}

/// The Sequence effect and timeline a hosted row names.
#[cfg(feature = "service-lighting-effects-v2")]
fn sequence(spec: &Value) -> (Effect, std::sync::Arc<Timeline>) {
    let timeline = std::sync::Arc::new(
        Timeline::decode(
            spec["timeline"].as_str().unwrap(),
            spec["loop"].as_bool().unwrap(),
        )
        .unwrap(),
    );
    let effect = Effect::Sequence {
        digest: timeline.digest(),
    };
    (effect, timeline)
}

/// An animation for a row's effect, with the row's pulses applied; the
/// refusals of the slots the row offers, as managed's `Pulse` refuses them.
fn animation(row: &Value, random: Box<dyn Random>) -> (Animation, Option<Vec<bool>>) {
    let spec = &row["effect"];
    #[cfg(feature = "service-lighting-effects-v2")]
    if spec["kind"] == "Sequence" {
        let (effect, timeline) = sequence(spec);
        let animation = Animation::sequence(effect, timeline, random).unwrap();
        return (animation, None);
    }
    let animation = Animation::new(effect(spec), Rgb::default(), random).unwrap();
    #[cfg(feature = "service-lighting-effects-v2")]
    {
        let mut animation = animation;
        let mut refused = None;
        if matches!(spec["kind"].as_str(), Some("Reactive" | "Ripple")) {
            for pulse in row["pulses"].as_array().into_iter().flatten() {
                assert!(animation.pulse(
                    pulse["slot"].as_u64().unwrap() as usize,
                    pulse["at"].as_i64().unwrap()
                ));
            }
            refused = row["refusedSlots"].as_array().map(|slots| {
                slots
                    .iter()
                    .map(|slot| !animation.pulse(slot.as_u64().unwrap() as usize, 0))
                    .collect()
            });
        }
        (animation, refused)
    }
    #[cfg(not(feature = "service-lighting-effects-v2"))]
    {
        (animation, None)
    }
}

/// Whether the build draws the row: hosted rows need their feature.
fn drawn(row: &Value) -> bool {
    cfg!(feature = "service-lighting-effects-v2") || row["hosted"] != true
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn rows() -> Vec<Value> {
    let root: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = root["rows"].as_array().unwrap().clone();
    assert!(!rows.is_empty());
    rows
}

fn rate(value: &Value) -> RefreshRate {
    match value.as_str() {
        Some("ThirtyHz") => RefreshRate::ThirtyHz,
        Some("SixtyHz") => RefreshRate::SixtyHz,
        other => panic!("rate {other:?}"),
    }
}

#[test]
fn lighting_effect_vectors_constants_match_managed() {
    let row = rows()
        .into_iter()
        .find(|row| row["kind"] == "constants")
        .unwrap();
    let expect = &row["expect"];
    assert_eq!(expect["animatedFrameInterval"], ANIMATED_FRAME_INTERVAL);
    assert_eq!(expect["sixtyHzInterval"], SIXTY_HZ_INTERVAL);
    assert_eq!(
        expect["idleKeepaliveInterval"],
        Effect::Static.delay(0).unwrap()
    );
    #[cfg(feature = "service-lighting-effects-v2")]
    assert_eq!(expect["rippleDuration"], host::RIPPLE_LIFETIME);
    assert_eq!(expect["spectrumCycle"], SPECTRUM_CYCLE);
    assert_eq!(expect["breathingCycle"], BREATHING_CYCLE);
    assert_eq!(expect["tidalCycle"], TIDAL_CYCLE);
    assert_eq!(
        expect["starlightDurations"],
        serde_json::json!([5_000_000, 15_000_000, 20_000_000])
    );
}

#[test]
fn lighting_effect_vectors_frames_match_managed() {
    let maps = super::super::lighting_layout::source_maps().unwrap();
    let mut checked = 0;
    for row in rows()
        .into_iter()
        .filter(|row| row["kind"] == "frames" && drawn(row))
    {
        let name = row["name"].as_str().unwrap();
        let mut seed = [0u8; 32];
        if let Some(text) = row["seed"].as_str() {
            for (index, byte) in seed.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap();
            }
        }
        let draws = std::sync::Arc::default();
        let random = Scripted {
            indices: row["random"]
                .as_array()
                .map(|values| values.iter().map(|v| v.as_u64().unwrap() as u32).collect())
                .unwrap_or_default(),
            seed,
            draws: std::sync::Arc::clone(&draws),
        };
        let (mut animation, refused) = animation(&row, Box::new(random));
        if let Some(refused) = refused {
            assert_eq!(row["expect"]["refused"], json!(refused), "{name}");
        }
        let samples = row["expect"]["samples"].as_array().unwrap();
        let elapsed = row["elapsed"].as_array().unwrap();
        assert_eq!(samples.len(), elapsed.len(), "{name}");
        for (tick, expect) in elapsed.iter().zip(samples) {
            let tick = tick.as_i64().unwrap();
            assert_eq!(
                expect["delay"],
                json!(animation.delay(tick)),
                "{name} at {tick}"
            );
            for (key, rate) in [
                ("thirtyHz", RefreshRate::ThirtyHz),
                ("sixtyHz", RefreshRate::SixtyHz),
            ] {
                assert_eq!(
                    expect[key],
                    json!(animation.next_delay(tick, rate)),
                    "{name} at {tick}"
                );
            }
            let frame = animation.render(tick).unwrap();
            let canvas: Vec<u8> = frame
                .slots()
                .iter()
                .flat_map(|color| [color.red, color.green, color.blue])
                .collect();
            assert_eq!(expect["canvas"], hex(&canvas), "{name} at {tick}");
            assert_eq!(
                expect["logicalKeyColors"],
                frame.logical_key_colors(),
                "{name} at {tick}"
            );
            for (index, layout) in [0u8, 255].into_iter().enumerate() {
                let projected = RegionalProjection::new(&maps.layout(), layout).project(&frame);
                let report = encode_feature_report(1, &projected);
                assert_eq!(
                    expect["reports"][index],
                    hex(&Sha256::digest(report)),
                    "{name} at {tick} on layout {layout}"
                );
            }
            checked += 1;
        }
        assert_eq!(
            row["expect"]["draws"],
            draws.load(std::sync::atomic::Ordering::Relaxed),
            "{name}"
        );
    }
    // Every sample the managed generator recorded.
    assert_eq!(
        checked,
        91 + if cfg!(feature = "service-lighting-effects-v2") {
            HOSTED_SAMPLES
        } else {
            0
        }
    );
}

#[test]
fn lighting_effect_vectors_deadlines_match_managed() {
    let mut checked = 0;
    for row in rows()
        .into_iter()
        .filter(|row| row["kind"] == "advance" && drawn(row))
    {
        let (animation, _) = animation(&row, Box::new(Failing));
        let next = animation.advance(
            row["deadline"].as_i64().unwrap(),
            row["observed"].as_i64().unwrap(),
            rate(&row["rate"]),
        );
        assert_eq!(row["expect"], json!(next), "{}", row["name"]);
        checked += 1;
    }
    assert_eq!(
        checked,
        8 + if cfg!(feature = "service-lighting-effects-v2") {
            HOSTED_ADVANCES
        } else {
            0
        }
    );
}

#[test]
fn oracle_fixtures_load_and_refuse_any_other_bytes() {
    assert!(wave_wheel().is_some());
    assert!(tidal().is_some());
    let mut altered = WAVE_WHEEL_FIXTURE.to_vec();
    let at = altered.len() / 2;
    altered[at] ^= 1;
    assert!(load_wave_wheel(&altered, &WAVE_WHEEL).is_none());
    let mut altered = TIDAL_FIXTURE.to_vec();
    let at = altered.len() / 2;
    altered[at] ^= 1;
    assert!(load_tidal(&altered, &TIDAL).is_none());
}

#[test]
fn a_failed_random_source_renders_nothing() {
    let random = Effect::Breathing {
        mode: ColorMode::Random,
        primary: None,
        secondary: None,
    };
    let mut animation = Animation::new(random, Rgb::default(), Box::new(Failing)).unwrap();
    assert!(animation.render(0).is_none());
    let tidal = Effect::Tidal {
        primary: Rgb::default(),
        secondary: Rgb::default(),
        random: true,
        rightward: true,
    };
    assert!(Animation::new(tidal, Rgb::default(), Box::new(Failing)).is_none());
}

#[test]
fn refresh_rates_name_managed_wire_values_and_labels() {
    assert_eq!(RefreshRate::from_wire(0), Some(RefreshRate::ThirtyHz));
    assert_eq!(RefreshRate::from_wire(1), Some(RefreshRate::SixtyHz));
    assert_eq!(RefreshRate::from_wire(2), None);
    assert_eq!(RefreshRate::SixtyHz.wire(), 1);
    assert_eq!(RefreshRate::ThirtyHz.label(), "30 Hz");
    assert_eq!(RefreshRate::SixtyHz.label(), "60 Hz");
    // Static keeps its 5 s keepalive at either rate.
    let animation = Animation::new(Effect::Static, Rgb::default(), Box::new(Failing)).unwrap();
    assert_eq!(
        animation.next_delay(0, RefreshRate::SixtyHz),
        Some(5 * TICKS_PER_SECOND)
    );
}

#[test]
fn the_system_random_source_draws_in_range() {
    let mut random = SystemRandom;
    for _ in 0..64 {
        assert!(random.index(24).unwrap() < 24);
    }
    assert!(random.seed().is_some());
    assert_eq!(random.index(0), None);
}

/// Every effect the renderer draws names itself as the manifest lists it:
/// with the effects feature the renderer's names and the manifest's are the
/// same set, Off aside, so an effect cannot be drawn without being listed,
/// or listed without being drawn.
#[test]
fn the_renderers_effect_names_are_the_manifests() {
    let rgb = Rgb::default();
    #[cfg_attr(
        not(feature = "service-lighting-effects-v2"),
        allow(unused_mut, clippy::useless_vec)
    )]
    let mut effects = vec![
        Effect::Static,
        Effect::Spectrum,
        Effect::Breathing {
            mode: ColorMode::Single,
            primary: None,
            secondary: None,
        },
        Effect::Wave { rightward: true },
        Effect::Wheel {
            counterclockwise: true,
        },
        Effect::Tidal {
            primary: rgb,
            secondary: rgb,
            random: false,
            rightward: true,
        },
        Effect::Starlight {
            mode: ColorMode::Single,
            primary: None,
            secondary: None,
            duration: 0,
        },
        Effect::Fire,
    ];
    #[cfg(feature = "service-lighting-effects-v2")]
    effects.extend([
        Effect::Reactive {
            color: rgb,
            fade: 1,
        },
        Effect::Ripple { color: rgb },
        Effect::AmbientAwareness,
        Effect::AudioMeter,
        Effect::Sequence { digest: [0; 32] },
    ]);
    // Each variant is drawn once: every ordinal 0..VARIANTS appears (a new variant needs an ordinal and a raised VARIANTS).
    let mut ordinals: Vec<_> = effects.iter().map(ordinal).collect();
    ordinals.sort_unstable();
    assert_eq!(ordinals, (0..VARIANTS).collect::<Vec<_>>());
    #[cfg_attr(not(feature = "service-lighting-effects-v2"), allow(unused_mut))]
    let mut drawn: Vec<&str> = effects
        .iter()
        .map(|effect| effect.manifest_name())
        .collect();
    for name in &drawn {
        assert!(super::super::lighting_admission::lists(name), "{name}");
    }
    #[cfg(feature = "service-lighting-effects-v2")]
    {
        let manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_LightingSemanticAdmission.json"
        ))
        .unwrap();
        let mut listed: Vec<&str> = manifest["supportedEffects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .filter(|&name| name != "off")
            .collect();
        listed.sort_unstable();
        drawn.sort_unstable();
        assert_eq!(drawn, listed);
    }
}

/// A place for each effect variant: adding one fails to compile here until
/// it has an ordinal, and the test above then fails until `VARIANTS` is
/// raised and the variant is drawn and listed.
fn ordinal(effect: &Effect) -> usize {
    match effect {
        Effect::Static => 0,
        Effect::Spectrum => 1,
        Effect::Breathing { .. } => 2,
        Effect::Wave { .. } => 3,
        Effect::Wheel { .. } => 4,
        Effect::Tidal { .. } => 5,
        Effect::Starlight { .. } => 6,
        Effect::Fire => 7,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Reactive { .. } => 8,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Ripple { .. } => 9,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::AmbientAwareness => 10,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::AudioMeter => 11,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Sequence { .. } => 12,
    }
}

#[cfg(feature = "service-lighting-effects-v2")]
const VARIANTS: usize = 13;
#[cfg(not(feature = "service-lighting-effects-v2"))]
const VARIANTS: usize = 8;

#[cfg(feature = "service-lighting-effects-v2")]
pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let group = chunk.iter().enumerate().fold(0u32, |group, (at, byte)| {
            group | u32::from(*byte) << (16 - 8 * at)
        });
        for at in 0..=chunk.len() {
            text.push(char::from(ALPHABET[(group >> (18 - 6 * at)) as usize & 63]));
        }
    }
    while !text.len().is_multiple_of(4) {
        text.push('=');
    }
    text
}

/// The hosted effects' deadline catch-up.
#[cfg(feature = "service-lighting-effects-v2")]
mod catch_up {
    use super::*;
    use std::sync::Arc;

    /// A timeline of the given frame durations, none changing a key (the
    /// decoded size is bounded: 1363 frames of 3 bytes fill it).
    fn timeline(durations: &[u16], looped: bool) -> Animation {
        let mut bytes = b"OBSQ".to_vec();
        bytes.push(1);
        bytes.extend((durations.len() as u16).to_le_bytes());
        for duration in durations {
            bytes.extend(duration.to_le_bytes());
            bytes.push(0);
        }
        let timeline = Arc::new(Timeline::decode(&base64(&bytes), looped).unwrap());
        let effect = Effect::Sequence {
            digest: timeline.digest(),
        };
        Animation::sequence(effect, timeline, Box::new(Failing)).unwrap()
    }

    /// Managed's boundary-by-boundary `AdvanceFrameDeadline`.
    fn walked(
        animation: &Animation,
        deadline: i64,
        observed: i64,
        rate: RefreshRate,
    ) -> Option<i64> {
        let mut cursor = deadline;
        while cursor <= observed {
            cursor += animation.next_delay(cursor, rate)?;
        }
        Some(cursor)
    }

    /// Skipping whole loops reaches the deadline the walk reaches, from any
    /// alignment of the cursor, gap, frame lengths and refresh rate.
    #[test]
    fn skipping_loops_equals_the_boundary_walk() {
        let timelines = [
            vec![1, 1],
            vec![1; 17],
            vec![100, 200],
            vec![3, 1, 7, 250, 2],
            vec![33, 33, 34],
        ];
        for durations in timelines {
            let animation = timeline(&durations, true);
            let span = durations.iter().map(|d| i64::from(*d)).sum::<i64>() * 10_000;
            for deadline in [0, 1, 4_999, 10_000, 12_345, span - 1, span, span + 3_333] {
                for gap in [
                    0,
                    1,
                    9_999,
                    span - 1,
                    span,
                    span + 1,
                    span * 3,
                    span * 3 + 4_321,
                    span * 40 + 9_999,
                ] {
                    for rate in [RefreshRate::ThirtyHz, RefreshRate::SixtyHz] {
                        let observed = deadline + gap;
                        assert_eq!(
                            animation.advance(deadline, observed, rate),
                            walked(&animation, deadline, observed, rate),
                            "{durations:?} from {deadline} observing {observed}"
                        );
                    }
                }
            }
        }
    }

    /// A pause of twelve hours is caught up without walking its loops: the
    /// deadline of a 1363-frame, 1 ms looped timeline is found in at most the
    /// frames of one loop plus one steps, and is the walk's.
    #[test]
    fn a_long_pause_is_caught_up_in_bounded_steps() {
        let animation = timeline(&[1; 1363], true);
        let observed = 12 * 3_600 * 10_000_000i64;
        let next = animation
            .advance(0, observed, RefreshRate::ThirtyHz)
            .unwrap();
        // One step to the cursor's first boundary, then the remainder of a
        // loop: the walk takes 43 million.
        assert!(
            animation.steps.get() <= 1363 + 1,
            "{}",
            animation.steps.get()
        );
        assert!(next > observed && next - observed <= 10_000);
        // The walk's deadline, started on the loop boundary before the instant.
        let span = 1363 * 10_000;
        let aligned = observed / span * span;
        assert_eq!(
            Some(next),
            walked(&animation, aligned, observed, RefreshRate::ThirtyHz)
        );
    }
}
