//! Managed's RZ09-0528 host-rendered keyboard effects (`CreateEffect` of
//! `Rz090528BrightnessLightingPort`, `Rz090528SynapseEffects.cs`,
//! `Rz090528StaticEffect`, `Rz090528SpectrumEffect` and
//! `Rz090528ImportedSequenceEffect`), ported exactly as pure functions of the
//! settings, the seed, the pulses, the session frame and the elapsed time.
//!
//! Nothing here reaches a device. `settings` maps a request to an effect,
//! `Renderer` draws its canvas, and `matrix` projects the canvas onto the
//! session's physical layout and returns the six payload rows as bytes. The
//! row commands, their transaction IDs, the frame scheduler and the ownership
//! rules belong to the slice that adds a writer for this model.
//!
//! The model's oracles, periods, palette, hole and pulse masks and rounding
//! are its own. It shares with the RZ09-0581 only the math both managed models
//! define identically: the interpolation loop, color scaling, the twinkle
//! timing, the pulse ages, the ripple bands and the sequence timeline.
use super::{
    ANIMATED_FRAME_INTERVAL, ColorMode, Effect, Random, TICKS_PER_SECOND, Timeline, event_color,
    host::{self, Pulses},
    palette_pair, scale, tidal_color, twinkle,
};
use matrix::{PULSE_REFUSED, is_hole};
use openblade_protocol::lighting::matrix::{MatrixFrame, Rgb, SLOT_COUNT};
use std::sync::Arc;

mod matrix;
mod oracle;
mod settings;

/// Managed `Rz090528SpectrumEffect.CycleDuration`.
const SPECTRUM_CYCLE: i64 = 34_034 * TICKS_PER_MILLISECOND;
/// Managed `Rz090528BreathingEffect`: a fade in, full color, a fade out, and
/// black for the rest of the cycle.
const BREATHING_CYCLE: i64 = 7 * TICKS_PER_SECOND;
const BREATHING_FADE: i64 = 2 * TICKS_PER_SECOND;
const BREATHING_FULL: i64 = 1500 * TICKS_PER_MILLISECOND;
/// Managed `Rz090528FireOracle.StartupFadeDuration`.
const FIRE_STARTUP: i64 = 3500 * TICKS_PER_MILLISECOND;
const TICKS_PER_MILLISECOND: i64 = TICKS_PER_SECOND / 1000;

/// Managed `Rz090528CapturedPalette.Colors`.
const PALETTE: [Rgb; 24] = {
    const fn c(red: u8, green: u8, blue: u8) -> Rgb {
        Rgb { red, green, blue }
    }
    [
        c(0xFF, 0x00, 0x00),
        c(0xFF, 0x40, 0x00),
        c(0xFF, 0x80, 0x00),
        c(0xFF, 0xBF, 0x00),
        c(0xFF, 0xFF, 0x00),
        c(0xBF, 0xFF, 0x00),
        c(0x80, 0xFF, 0x00),
        c(0x40, 0xFF, 0x00),
        c(0x00, 0xFF, 0x00),
        c(0x00, 0xFF, 0x40),
        c(0x00, 0xFF, 0x80),
        c(0x00, 0xFF, 0xBF),
        c(0x00, 0xFF, 0xFF),
        c(0x00, 0xBF, 0xFF),
        c(0x00, 0x80, 0xFF),
        c(0x00, 0x40, 0xFF),
        c(0x00, 0x00, 0xFF),
        c(0x40, 0x00, 0xFF),
        c(0x80, 0x00, 0xFF),
        c(0xBF, 0x00, 0xFF),
        c(0xFF, 0x00, 0xFF),
        c(0xFF, 0x00, 0xBF),
        c(0xFF, 0x00, 0x80),
        c(0xFF, 0x00, 0x40),
    ]
};

/// What a lit request draws: the effect with its parameters, the settings
/// color Static shows, and the timeline of a Sequence.
struct Picture {
    effect: Effect,
    color: Rgb,
    timeline: Option<Arc<Timeline>>,
}

/// One running effect with the state managed's effect object keeps.
struct Renderer {
    picture: Picture,
    /// Managed `Rz090528RandomColorPairSource`'s seed, from which a random
    /// Breathing or Tidal derives the colors of each cycle.
    seed: [u8; 32],
    pulses: Pulses,
    /// The latest Ambient Awareness or Audio Meter frame.
    session: Option<MatrixFrame>,
}

impl Renderer {
    /// `None` when the layout fixture or the effect's oracle did not load, or
    /// a random effect could not draw its seed.
    fn new(picture: Picture, random: &mut dyn Random) -> Option<Self> {
        matrix::source_maps()?;
        let seed = match picture.effect {
            Effect::Breathing {
                mode: ColorMode::Random,
                ..
            }
            | Effect::Tidal { random: true, .. } => random.seed()?,
            _ => [0; 32],
        };
        let renderer = Self {
            picture,
            seed,
            pulses: Pulses::new(&PULSE_REFUSED),
            session: None,
        };
        // An effect that cannot draw its first frame is refused here.
        renderer.render(0)?;
        Some(renderer)
    }

    /// Managed `Pulse`: records a key press at `at` ticks. `false`, with
    /// nothing recorded, for an effect that takes no pulse, a layout hole, and
    /// slot 94, which no canvas key owns.
    fn pulse(&mut self, slot: usize, at: i64) -> bool {
        matches!(
            self.picture.effect,
            Effect::Reactive { .. } | Effect::Ripple { .. }
        ) && self.pulses.record(slot, at)
    }

    /// Managed `Update` of the two session-frame effects: `slots` is what the
    /// next render draws. `false`, with the earlier frame kept, for any other
    /// effect and for a frame that lights a canvas hole.
    fn session_frame(&mut self, slots: [Rgb; SLOT_COUNT]) -> bool {
        let black_holes =
            (0..SLOT_COUNT).all(|slot| !is_hole(slot) || slots[slot] == Rgb::default());
        let takes = matches!(
            self.picture.effect,
            Effect::AmbientAwareness | Effect::AudioMeter
        ) && black_holes;
        if takes {
            self.session = Some(MatrixFrame::new(slots, false));
        }
        takes
    }

    /// Managed `GetNextFrameDelay` of an effect that keeps rendering. `None`
    /// for one that holds its frame: Static, the session-frame effects, a
    /// single-frame Sequence and a Sequence that played to its end. `None` too
    /// for a negative time, which managed refuses.
    fn next_delay(&self, elapsed: i64) -> Option<i64> {
        if elapsed < 0 {
            return None;
        }
        match self.picture.effect {
            Effect::Static | Effect::AmbientAwareness | Effect::AudioMeter => None,
            Effect::Reactive { fade, .. } => Some(host::delay(&self.pulses, elapsed, fade)),
            Effect::Ripple { .. } => {
                Some(host::delay(&self.pulses, elapsed, host::RIPPLE_LIFETIME))
            }
            Effect::Sequence { .. } => self.picture.timeline.as_ref()?.delay(elapsed),
            _ => Some(ANIMATED_FRAME_INTERVAL),
        }
    }

    /// Managed `RenderFrame`: the logical canvas at `elapsed` ticks. `None`
    /// for a negative time, which managed refuses.
    fn render(&self, elapsed: i64) -> Option<MatrixFrame> {
        if elapsed < 0 {
            return None;
        }
        Some(match self.picture.effect {
            Effect::Static => uniform(self.picture.color),
            Effect::Spectrum => uniform(hue(
                (elapsed % SPECTRUM_CYCLE) as f64 / SPECTRUM_CYCLE as f64
            )),
            Effect::Breathing {
                mode,
                primary,
                secondary,
            } => {
                let cycle = elapsed / BREATHING_CYCLE;
                let color = match mode {
                    ColorMode::Single => primary?,
                    ColorMode::Dual if cycle & 1 == 0 => primary?,
                    ColorMode::Dual => secondary?,
                    ColorMode::Random => palette_pair(&PALETTE, &self.seed, cycle).0,
                };
                uniform(scale(color, breathing(elapsed % BREATHING_CYCLE)))
            }
            Effect::Reactive { color, fade } => {
                host::reactive(&self.pulses, elapsed, color, fade, to_byte)
            }
            Effect::Ripple { color } => host::ripple(&self.pulses, elapsed, color),
            Effect::Tidal {
                primary,
                secondary,
                random,
                rightward,
            } => {
                let (first, second) = if random {
                    palette_pair(&PALETTE, &self.seed, elapsed / oracle::TIDAL.loops.cycle)
                } else {
                    (primary, secondary)
                };
                let oracle = oracle::tidal()?;
                let template = if rightward {
                    &oracle.rightward
                } else {
                    &oracle.leftward
                };
                let color = |at: usize| tidal_color(template[at], first, second);
                oracle::TIDAL.loops.frame(elapsed, color, to_byte)
            }
            Effect::Wave { rightward } => {
                let oracle = oracle::wave_wheel()?;
                let template = if rightward {
                    &oracle.wave_rightward
                } else {
                    &oracle.wave_leftward
                };
                let color = |at: usize| template[at];
                oracle::WAVE_WHEEL.loops.frame(elapsed, color, to_byte)
            }
            Effect::Wheel { counterclockwise } => {
                let oracle = oracle::wave_wheel()?;
                let template = if counterclockwise {
                    &oracle.wheel_counterclockwise
                } else {
                    &oracle.wheel_clockwise
                };
                let color = |at: usize| template[at];
                oracle::WAVE_WHEEL.loops.frame(elapsed, color, to_byte)
            }
            Effect::Starlight {
                mode,
                primary,
                secondary,
                duration,
            } => {
                let mut slots = [Rgb::default(); SLOT_COUNT];
                for (slot, value) in slots.iter_mut().enumerate() {
                    if !is_hole(slot)
                        && let Some((intensity, event)) = twinkle(slot, elapsed, duration)
                    {
                        let color = event_color(event, mode, primary, secondary, &PALETTE);
                        *value = scale(color, to_byte(intensity * 255.0));
                    }
                }
                MatrixFrame::new(slots, false)
            }
            Effect::Fire => {
                let template = oracle::fire()?;
                let frame = oracle::FIRE
                    .loops
                    .frame(elapsed, |at| template[at], to_byte);
                let startup = (milliseconds(elapsed) / milliseconds(FIRE_STARTUP)).min(1.0);
                let intensity = to_byte(startup * 255.0);
                MatrixFrame::new(frame.slots().map(|color| scale(color, intensity)), false)
            }
            // The initial uniform black until a session frame arrives.
            Effect::AmbientAwareness | Effect::AudioMeter => self
                .session
                .clone()
                .unwrap_or_else(|| uniform(Rgb::default())),
            Effect::Sequence { .. } => self.picture.timeline.as_ref()?.render(elapsed),
        })
    }
}

/// Managed `Rz090528LightingMath.ToByte`: rounded half to even, then clamped.
/// The RZ09-0581 rounds half away from zero instead.
fn to_byte(value: f64) -> u8 {
    value.round_ties_even().clamp(0.0, 255.0) as u8
}

/// Managed `TimeSpan.TotalMilliseconds`.
fn milliseconds(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_MILLISECOND as f64
}

/// Managed `Rz090528MatrixFrame.Uniform`: `color` on every canvas key and
/// black on every hole.
fn uniform(color: Rgb) -> MatrixFrame {
    let slots = std::array::from_fn(|slot| if is_hole(slot) { Rgb::default() } else { color });
    MatrixFrame::new(slots, false)
}

/// Managed `Rz090528SpectrumEffect.FromHue`: the saturated color a sixth of
/// the wheel at a time.
fn hue(phase: f64) -> Rgb {
    let scaled = phase * 6.0;
    let sector = scaled.floor();
    let fraction = scaled - sector;
    let rising = to_byte(fraction * 255.0);
    let falling = to_byte((1.0 - fraction) * 255.0);
    let (red, green, blue) = match sector as u8 {
        0 => (0xFF, rising, 0x00),
        1 => (falling, 0xFF, 0x00),
        2 => (0x00, 0xFF, rising),
        3 => (0x00, falling, 0xFF),
        4 => (rising, 0x00, 0xFF),
        _ => (0xFF, 0x00, falling),
    };
    Rgb { red, green, blue }
}

/// The Breathing intensity `phase` ticks into a cycle.
fn breathing(phase: i64) -> u8 {
    const FALL: i64 = BREATHING_FADE + BREATHING_FULL;
    let part = |ticks: i64| milliseconds(ticks) / milliseconds(BREATHING_FADE);
    if phase < BREATHING_FADE {
        to_byte(part(phase) * 255.0)
    } else if phase < FALL {
        255
    } else if phase < FALL + BREATHING_FADE {
        to_byte((1.0 - part(phase - FALL)) * 255.0)
    } else {
        0
    }
}

#[cfg(test)]
mod tests;
