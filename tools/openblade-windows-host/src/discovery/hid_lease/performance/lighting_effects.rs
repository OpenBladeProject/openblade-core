//! Managed's RZ09-0581 animated lighting effects (`Pid02E0LightingEffects`,
//! `Pid02E0WaveWheelEffects`, `Pid02E0TidalEffect`, `Pid02E0FireEffect`,
//! `SoftwareFirePattern`, `Pid02E0StarlightEffect` and `StarlightPattern`),
//! and the stream cadence of `ProductionLightingPort` (`NextFrameDelay`,
//! `ApplyRefreshRateToDelay` and `AdvanceFrameDeadline`), ported exactly.
//!
//! Time is in managed `TimeSpan` ticks of 100 ns, and every floating-point
//! expression keeps managed's evaluation order, so each frame is the managed
//! frame byte for byte. `lighting_effect_vectors` replays frames, delays and
//! deadlines recorded from the managed implementation.
//!
//! Each effect renders the stable logical canvas; the write boundary projects
//! it onto the session layout (`render::frame`). Wave, Wheel and Tidal
//! interpolate between the frames of the reviewed sanitized oracle fixtures,
//! embedded byte for byte and checked as managed checks them. A fixture that
//! fails its pin or its metadata leaves those effects unsupported.
//!
//! `rz09_0528` draws the same effects for the RZ09-0528 from its own oracles,
//! periods, palette and rounding, through the shared math below.
use openblade_protocol::lighting::matrix::{COLUMNS, MatrixFrame, Rgb, SLOT_COUNT, is_canvas_hole};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[cfg(feature = "service-lighting-effects-v2")]
mod host;
mod inflate;
// No frame writer of that model exists yet, so only tests build its renderers.
#[cfg(all(test, feature = "service-lighting-effects-v2"))]
mod rz09_0528;
#[cfg(feature = "service-lighting-effects-v2")]
mod sequence;

#[cfg(feature = "service-lighting-effects-v2")]
pub(crate) use sequence::Timeline;

/// Managed `TimeSpan.TicksPerSecond`.
pub(crate) const TICKS_PER_SECOND: i64 = 10_000_000;
/// Managed `AnimatedFrameInterval`: thirty frames per second.
pub(crate) const ANIMATED_FRAME_INTERVAL: i64 = TICKS_PER_SECOND / 30;
/// Managed `RefreshInterval(SixtyHz)`.
const SIXTY_HZ_INTERVAL: i64 = TICKS_PER_SECOND / 60;
/// Managed `BreathingPlateauStreamDuration`.
const BREATHING_PLATEAU_STREAM: i64 = TICKS_PER_SECOND;
/// Managed `SpectrumCycle`, `TimeSpan.FromMilliseconds(37_708.802)`.
pub(crate) const SPECTRUM_CYCLE: i64 = 377_088_020;
/// Managed `BreathingCycle`.
const BREATHING_CYCLE: i64 = 7 * TICKS_PER_SECOND;
/// Managed `SoftwareFirePattern`'s cycle.
const FIRE_CYCLE: i64 = 12 * TICKS_PER_SECOND;
pub(crate) const TIDAL_CYCLE: i64 = 5 * TICKS_PER_SECOND;

/// Managed `LightingRefreshRate`: the selectable animated cadence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RefreshRate {
    #[default]
    ThirtyHz,
    SixtyHz,
}

impl RefreshRate {
    pub(crate) fn from_wire(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::ThirtyHz),
            1 => Some(Self::SixtyHz),
            _ => None,
        }
    }

    pub(crate) fn wire(self) -> i32 {
        match self {
            Self::ThirtyHz => 0,
            Self::SixtyHz => 1,
        }
    }

    /// Managed `RefreshRateLabel`.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ThirtyHz => "30 Hz",
            Self::SixtyHz => "60 Hz",
        }
    }

    pub(crate) fn interval(self) -> i64 {
        match self {
            Self::ThirtyHz => ANIMATED_FRAME_INTERVAL,
            Self::SixtyHz => SIXTY_HZ_INTERVAL,
        }
    }
}

/// Managed `BreathingColorMode` and `StarlightColorMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColorMode {
    Single,
    Dual,
    Random,
}

/// The effect a renderer draws, with every parameter managed's
/// `CanRetainRenderer` compares: two requests retain one renderer only when
/// their effects are equal and their settings colors are too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// The settings color on every canvas key, with the 5 s keepalive.
    Static,
    Spectrum,
    Breathing {
        mode: ColorMode,
        primary: Option<Rgb>,
        secondary: Option<Rgb>,
    },
    Wave {
        rightward: bool,
    },
    Wheel {
        counterclockwise: bool,
    },
    Tidal {
        primary: Rgb,
        secondary: Rgb,
        random: bool,
        rightward: bool,
    },
    Starlight {
        mode: ColorMode,
        primary: Option<Rgb>,
        secondary: Option<Rgb>,
        /// The twinkle duration in ticks: 500, 1500 or 2000 ms.
        duration: i64,
    },
    Fire,
    /// Managed `Pid02E0ReactiveEffect`: a pressed key fades from `color` to
    /// black over `fade` ticks (500, 1500 or 2000 ms).
    #[cfg(feature = "service-lighting-effects-v2")]
    Reactive {
        color: Rgb,
        fade: i64,
    },
    /// Managed `Pid02E0RippleEffect`.
    #[cfg(feature = "service-lighting-effects-v2")]
    Ripple {
        color: Rgb,
    },
    /// Managed `Pid02E0SessionFrameEffect` for Ambient Awareness: the
    /// session agent's frame, uniform black until one arrives.
    #[cfg(feature = "service-lighting-effects-v2")]
    AmbientAwareness,
    /// The same effect for Audio Meter, which owns the keyboard under its
    /// own state.
    #[cfg(feature = "service-lighting-effects-v2")]
    AudioMeter,
    /// Managed `Pid02E0ImportedSequenceEffect`. The frames travel with the
    /// request; the digest names them and the loop flag, so two requests
    /// retain one renderer only for the same timeline.
    #[cfg(feature = "service-lighting-effects-v2")]
    Sequence {
        digest: [u8; 32],
    },
}

impl Effect {
    /// Whether the dedicated stream draws it; Static keeps its keepalive.
    pub(crate) fn animated(self) -> bool {
        self != Self::Static
    }

    /// The name the semantic admission manifest writes for the effect in its
    /// `supportedEffects`.
    pub(crate) fn manifest_name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Spectrum => "spectrum",
            Self::Breathing { .. } => "breathing",
            Self::Wave { .. } => "wave",
            Self::Wheel { .. } => "wheel",
            Self::Tidal { .. } => "tidal",
            Self::Starlight { .. } => "starlight",
            Self::Fire => "fire",
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::Reactive { .. } => "reactive",
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::Ripple { .. } => "ripple",
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::AmbientAwareness => "ambientAwareness",
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::AudioMeter => "audioMeter",
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::Sequence { .. } => "sequence",
        }
    }

    /// Whether the selected refresh rate paces it (managed
    /// `UsesSelectableCadence`): every animated effect except the session
    /// frame and the imported sequence, which follow their own delays.
    pub(crate) fn selectable_cadence(self) -> bool {
        match self {
            Self::Static => false,
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::AmbientAwareness | Self::AudioMeter | Self::Sequence { .. } => false,
            _ => true,
        }
    }

    /// Managed `GetNextFrameDelay` before the refresh rate applies, for the
    /// effects whose delay is a function of the time alone. `None` for the
    /// key-triggered effects, the session frame and the sequence, whose
    /// delay is the state the animation keeps (`Animation::next_delay`).
    pub(crate) fn delay(self, elapsed: i64) -> Option<i64> {
        match self {
            Self::Static => Some(5 * TICKS_PER_SECOND),
            Self::Breathing { .. } => Some(breathing_delay(elapsed, BREATHING_CYCLE)),
            #[cfg(feature = "service-lighting-effects-v2")]
            Self::Reactive { .. }
            | Self::Ripple { .. }
            | Self::AmbientAwareness
            | Self::AudioMeter
            | Self::Sequence { .. } => None,
            _ => Some(ANIMATED_FRAME_INTERVAL),
        }
    }

    /// Managed `ApplyRefreshRateToDelay`: the selected interval replaces the
    /// animated one, and Breathing keeps its plateau with only the trailing
    /// interval replaced. Static, the session frame and the sequence keep
    /// their own delays (`selectable_cadence`).
    pub(crate) fn cadence(self, delay: i64, rate: RefreshRate) -> i64 {
        if !self.selectable_cadence() || rate == RefreshRate::ThirtyHz {
            return delay;
        }
        if delay == ANIMATED_FRAME_INTERVAL {
            return rate.interval();
        }
        if matches!(self, Self::Breathing { .. }) && delay > ANIMATED_FRAME_INTERVAL {
            return delay - ANIMATED_FRAME_INTERVAL + rate.interval();
        }
        delay
    }
}

/// Where a random effect's colors come from: managed's
/// `RandomNumberGenerator`, behind an injected source so tests and vectors
/// are deterministic. `None` is a source that failed.
pub(crate) trait Random: Send {
    /// A uniform index below `bound` (managed `GetInt32(bound)`).
    fn index(&mut self, bound: u32) -> Option<u32>;
    /// A 32-byte seed (managed `GetBytes(32)`).
    fn seed(&mut self) -> Option<[u8; 32]>;
}

/// The system-preferred RNG through `BCryptGenRandom`.
pub(crate) struct SystemRandom;

impl SystemRandom {
    #[allow(unsafe_code)]
    fn fill(buffer: &mut [u8]) -> Option<()> {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        // SAFETY: a writable buffer of the given length and no algorithm
        // handle, as BCRYPT_USE_SYSTEM_PREFERRED_RNG requires.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buffer.as_mut_ptr(),
                u32::try_from(buffer.len()).ok()?,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        (status == 0).then_some(())
    }
}

impl Random for SystemRandom {
    fn index(&mut self, bound: u32) -> Option<u32> {
        if bound == 0 {
            return None;
        }
        // Rejection sampling keeps the index uniform.
        let zone = u32::MAX - u32::MAX % bound;
        for _ in 0..64 {
            let mut bytes = [0u8; 4];
            Self::fill(&mut bytes)?;
            let value = u32::from_le_bytes(bytes);
            if value < zone {
                return Some(value % bound);
            }
        }
        None
    }

    fn seed(&mut self) -> Option<[u8; 32]> {
        let mut seed = [0u8; 32];
        Self::fill(&mut seed)?;
        Some(seed)
    }
}

/// Managed `Pid02E0RandomPaletteColorSource.CapturedPalette`.
const PALETTE: [Rgb; 24] = {
    const fn c(red: u8, green: u8, blue: u8) -> Rgb {
        Rgb { red, green, blue }
    }
    [
        c(0x00, 0x00, 0x80),
        c(0x00, 0x00, 0xFF),
        c(0x00, 0x80, 0x00),
        c(0x00, 0x80, 0x80),
        c(0x00, 0x80, 0xFF),
        c(0x00, 0xFF, 0x00),
        c(0x00, 0xFF, 0x80),
        c(0x00, 0xFF, 0xFF),
        c(0x80, 0x00, 0x00),
        c(0x80, 0x00, 0x80),
        c(0x80, 0x00, 0xFF),
        c(0x80, 0x80, 0x00),
        c(0x80, 0x80, 0xFF),
        c(0x80, 0xFF, 0x00),
        c(0x80, 0xFF, 0x80),
        c(0x80, 0xFF, 0xFF),
        c(0xFF, 0x00, 0x00),
        c(0xFF, 0x00, 0x80),
        c(0xFF, 0x00, 0xFF),
        c(0xFF, 0x80, 0x00),
        c(0xFF, 0x80, 0x80),
        c(0xFF, 0x80, 0xFF),
        c(0xFF, 0xFF, 0x00),
        c(0xFF, 0xFF, 0x80),
    ]
};

/// Managed `SpectrumAnchors`.
const SPECTRUM_ANCHORS: [Rgb; 51] = {
    const fn c(red: u8, green: u8, blue: u8) -> Rgb {
        Rgb { red, green, blue }
    }
    [
        c(0xFF, 0x10, 0x10),
        c(0xFF, 0x25, 0x0C),
        c(0xFF, 0x3B, 0x09),
        c(0xFF, 0x52, 0x06),
        c(0xFF, 0x68, 0x03),
        c(0xFF, 0x7E, 0x00),
        c(0xFA, 0xA1, 0x00),
        c(0xF6, 0xC7, 0x00),
        c(0xF1, 0xEC, 0x00),
        c(0xED, 0xFF, 0x00),
        c(0xE8, 0xFF, 0x00),
        c(0xE3, 0xFF, 0x00),
        c(0xDF, 0xFF, 0x00),
        c(0xA4, 0xFF, 0x00),
        c(0x63, 0xFF, 0x00),
        c(0x21, 0xFF, 0x00),
        c(0x00, 0xFF, 0x4E),
        c(0x00, 0xFF, 0xFF),
        c(0x03, 0xE4, 0xFF),
        c(0x07, 0xC8, 0xFF),
        c(0x0B, 0xAC, 0xFF),
        c(0x0F, 0x90, 0xFF),
        c(0x13, 0x74, 0xFF),
        c(0x18, 0x58, 0xFF),
        c(0x18, 0x58, 0xFF),
        c(0x18, 0x58, 0xFF),
        c(0x18, 0x58, 0xFF),
        c(0x18, 0x58, 0xFF),
        c(0x19, 0x57, 0xFF),
        c(0x19, 0x57, 0xFF),
        c(0x1F, 0x55, 0xFF),
        c(0x34, 0x50, 0xFF),
        c(0x49, 0x4A, 0xFF),
        c(0x5C, 0x45, 0xFF),
        c(0x70, 0x3F, 0xFF),
        c(0x85, 0x39, 0xFF),
        c(0x99, 0x34, 0xFF),
        c(0xAC, 0x2E, 0xFF),
        c(0xC1, 0x29, 0xFF),
        c(0xD6, 0x23, 0xFF),
        c(0xEA, 0x1D, 0xFF),
        c(0xFD, 0x18, 0xFF),
        c(0xFF, 0x17, 0xE7),
        c(0xFF, 0x16, 0xCB),
        c(0xFF, 0x15, 0xB1),
        c(0xFF, 0x14, 0x95),
        c(0xFF, 0x13, 0x7B),
        c(0xFF, 0x12, 0x60),
        c(0xFF, 0x11, 0x46),
        c(0xFF, 0x10, 0x2B),
        c(0xFF, 0x10, 0x10),
    ]
};

/// One running effect and the random state managed's effect object keeps:
/// Breathing Random's color for its last cycle and Tidal Random's seed. A
/// request's first frame and the stream's later frames render from the same
/// animation, so a random color never changes within a cycle.
pub(crate) struct Animation {
    effect: Effect,
    color: Rgb,
    cycle: Option<(i64, Rgb)>,
    seed: [u8; 32],
    random: Box<dyn Random>,
    /// What the host-rendered effects keep: the pulses of the key-triggered
    /// effects and the sequence's frames.
    #[cfg(feature = "service-lighting-effects-v2")]
    host: Host,
    /// The deadline steps `advance` has taken, which a test bounds.
    #[cfg(test)]
    steps: std::cell::Cell<usize>,
}

/// The state managed's key-triggered and sequence effect objects keep.
#[cfg(feature = "service-lighting-effects-v2")]
struct Host {
    pulses: host::Pulses,
    timeline: Option<std::sync::Arc<Timeline>>,
    /// The session agent's latest frame for Ambient Awareness and Audio
    /// Meter (managed `Pid02E0SessionFrameEffect.Update`): one slot, so the
    /// latest frame wins. `None` draws the effect's initial uniform black.
    session: Option<MatrixFrame>,
}

impl std::fmt::Debug for Animation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Animation")
            .field("effect", &self.effect)
            .finish_non_exhaustive()
    }
}

impl Animation {
    /// `None` when an oracle effect's fixture did not load, or a random
    /// Tidal could not draw its seed (managed's effect constructor throws).
    pub(crate) fn new(effect: Effect, color: Rgb, mut random: Box<dyn Random>) -> Option<Self> {
        match effect {
            Effect::Wave { .. } | Effect::Wheel { .. } => {
                wave_wheel()?;
            }
            Effect::Tidal { .. } => {
                tidal()?;
            }
            _ => {}
        }
        let seed = match effect {
            Effect::Tidal { random: true, .. } => random.seed()?,
            _ => [0; 32],
        };
        Some(Self {
            effect,
            color,
            cycle: None,
            seed,
            random,
            #[cfg(feature = "service-lighting-effects-v2")]
            host: Host {
                pulses: host::Pulses::new(&host::PULSE_REFUSED),
                timeline: None,
                session: None,
            },
            #[cfg(test)]
            steps: std::cell::Cell::default(),
        })
    }

    /// The animation of a Sequence request: `None` unless `effect` is the
    /// Sequence `timeline` names.
    #[cfg(feature = "service-lighting-effects-v2")]
    pub(crate) fn sequence(
        effect: Effect,
        timeline: std::sync::Arc<Timeline>,
        random: Box<dyn Random>,
    ) -> Option<Self> {
        let Effect::Sequence { digest } = effect else {
            return None;
        };
        if digest != timeline.digest() {
            return None;
        }
        let mut animation = Self::new(effect, Rgb::default(), random)?;
        animation.host.timeline = Some(timeline);
        Some(animation)
    }

    /// Managed `Pulse`: records a key press at `at` ticks for the
    /// key-triggered effects. `false` when the effect takes no pulse or the
    /// slot is a layout hole, which managed refuses.
    #[cfg(feature = "service-lighting-effects-v2")]
    #[cfg_attr(
        not(any(test, feature = "service-lighting-input-v1")),
        allow(dead_code)
    )] // Delivered by the input slice.
    pub(crate) fn pulse(&mut self, slot: usize, at: i64) -> bool {
        matches!(self.effect, Effect::Reactive { .. } | Effect::Ripple { .. })
            && self.host.pulses.record(slot, at)
    }

    /// Managed `Pid02E0SessionFrameEffect.Update`: keeps `slots` as the frame
    /// the next render draws, replacing the one before it. `false` for an
    /// effect that draws no session frame. The slots are the logical canvas
    /// with its holes black, which the caller's codec admitted; the frame
    /// keeps no per-key flag, so the regional projection samples spatially.
    #[cfg(feature = "service-lighting-effects-v2")]
    #[cfg_attr(
        not(any(test, feature = "service-lighting-input-v1")),
        allow(dead_code)
    )] // Delivered by the input slice.
    pub(crate) fn session_frame(&mut self, slots: [Rgb; SLOT_COUNT]) -> bool {
        if !matches!(self.effect, Effect::AmbientAwareness | Effect::AudioMeter) {
            return false;
        }
        self.host.session = Some(MatrixFrame::new(slots, false));
        true
    }

    /// Managed `GetNextFrameDelay` at `elapsed`, before the refresh rate
    /// applies. `None` when the effect draws no further frame.
    pub(crate) fn delay(&self, elapsed: i64) -> Option<i64> {
        match self.effect.delay(elapsed) {
            Some(delay) => Some(delay),
            #[cfg(feature = "service-lighting-effects-v2")]
            None => self.host_delay(elapsed),
            #[cfg(not(feature = "service-lighting-effects-v2"))]
            None => None,
        }
    }

    /// Managed `NextFrameDelay` at `elapsed`: the delay under the selected
    /// refresh rate.
    pub(crate) fn next_delay(&self, elapsed: i64, rate: RefreshRate) -> Option<i64> {
        Some(self.effect.cadence(self.delay(elapsed)?, rate))
    }

    /// Managed `AdvanceFrameDeadline`: the first deadline on the effect's
    /// own cadence after `observed`, so a late frame skips the deadlines it
    /// missed. `None` once the effect has no further frame.
    pub(crate) fn advance(&self, deadline: i64, observed: i64, rate: RefreshRate) -> Option<i64> {
        let span = self.loop_span();
        let mut cursor = deadline;
        while cursor <= observed {
            cursor += self.next_delay(cursor, rate)?;
            #[cfg(test)]
            self.steps.set(self.steps.get() + 1);
            // A looped timeline's deadlines repeat every `span` once the
            // cursor sits on one (after the first step), so the loops the
            // pause skipped are added at once: the same deadline the
            // boundary-by-boundary walk reaches, in constant time.
            if let Some(span) = span
                && cursor <= observed
            {
                cursor += (observed - cursor) / span * span;
            }
        }
        Some(cursor)
    }

    /// The ticks after which a looped timeline's deadlines repeat.
    #[cfg(feature = "service-lighting-effects-v2")]
    fn loop_span(&self) -> Option<i64> {
        self.host
            .timeline
            .as_ref()
            .and_then(|timeline| timeline.loop_span())
    }

    #[cfg(not(feature = "service-lighting-effects-v2"))]
    fn loop_span(&self) -> Option<i64> {
        None
    }

    /// `GetNextFrameDelay` of the effects whose delay depends on state.
    #[cfg(feature = "service-lighting-effects-v2")]
    fn host_delay(&self, elapsed: i64) -> Option<i64> {
        match self.effect {
            Effect::Reactive { fade, .. } => Some(host::delay(&self.host.pulses, elapsed, fade)),
            Effect::Ripple { .. } => Some(host::delay(
                &self.host.pulses,
                elapsed,
                host::RIPPLE_LIFETIME,
            )),
            Effect::Sequence { .. } => self.host.timeline.as_ref()?.delay(elapsed),
            _ => None,
        }
    }

    pub(crate) fn effect(&self) -> Effect {
        self.effect
    }

    /// Managed `RenderFrame(elapsed)`. `None` when a random source failed.
    pub(crate) fn render(&mut self, elapsed: i64) -> Option<MatrixFrame> {
        let elapsed = elapsed.max(0);
        Some(match self.effect {
            Effect::Static => MatrixFrame::uniform(self.color),
            Effect::Spectrum => {
                MatrixFrame::uniform(spectrum_color(phase(elapsed, SPECTRUM_CYCLE)))
            }
            Effect::Breathing {
                mode,
                primary,
                secondary,
            } => {
                let cycle = elapsed / BREATHING_CYCLE;
                let intensity = breathing_intensity(phase(elapsed, BREATHING_CYCLE));
                let color = match mode {
                    ColorMode::Single => primary?,
                    ColorMode::Dual if cycle & 1 == 0 => primary?,
                    ColorMode::Dual => secondary?,
                    ColorMode::Random => self.cycle_color(cycle)?,
                };
                MatrixFrame::uniform(scale(color, intensity))
            }
            Effect::Wave { rightward } => {
                let oracle = wave_wheel()?;
                let template = if rightward {
                    &oracle.wave_rightward
                } else {
                    &oracle.wave_leftward
                };
                WAVE_WHEEL.loops.frame(elapsed, |at| template[at], to_byte)
            }
            Effect::Wheel { counterclockwise } => {
                let oracle = wave_wheel()?;
                let template = if counterclockwise {
                    &oracle.wheel_counterclockwise
                } else {
                    &oracle.wheel_clockwise
                };
                WAVE_WHEEL.loops.frame(elapsed, |at| template[at], to_byte)
            }
            Effect::Tidal {
                primary,
                secondary,
                random,
                rightward,
            } => {
                let (first, second) = if random {
                    palette_pair(&PALETTE, &self.seed, elapsed / TIDAL_CYCLE)
                } else {
                    (primary, secondary)
                };
                let oracle = tidal()?;
                let template = if rightward {
                    &oracle.rightward
                } else {
                    &oracle.leftward
                };
                TIDAL.loops.frame(
                    elapsed,
                    |at| tidal_color(template[at], first, second),
                    to_byte,
                )
            }
            Effect::Starlight {
                mode,
                primary,
                secondary,
                duration,
            } => {
                let mut slots = [Rgb::default(); SLOT_COUNT];
                for (slot, value) in slots.iter_mut().enumerate() {
                    if !is_canvas_hole(slot) {
                        *value = twinkle(slot, elapsed, duration)
                            .map(|(intensity, event)| {
                                let color = event_color(event, mode, primary, secondary, &PALETTE);
                                scale(color, to_byte(intensity * 255.0))
                            })
                            .unwrap_or_default();
                    }
                }
                MatrixFrame::new(slots, false)
            }
            Effect::Fire => {
                let mut slots = [Rgb::default(); SLOT_COUNT];
                for (slot, value) in slots.iter_mut().enumerate() {
                    if !is_canvas_hole(slot) {
                        *value = fire(slot / COLUMNS, slot % COLUMNS, elapsed);
                    }
                }
                MatrixFrame::new(slots, false)
            }
            #[cfg(feature = "service-lighting-effects-v2")]
            Effect::Reactive { color, fade } => {
                host::reactive(&self.host.pulses, elapsed, color, fade, to_byte)
            }
            #[cfg(feature = "service-lighting-effects-v2")]
            Effect::Ripple { color } => host::ripple(&self.host.pulses, elapsed, color),
            // The session frame, or managed's initial uniform black until one
            // arrives.
            #[cfg(feature = "service-lighting-effects-v2")]
            Effect::AmbientAwareness | Effect::AudioMeter => self
                .host
                .session
                .clone()
                .unwrap_or_else(|| MatrixFrame::uniform(Rgb::default())),
            #[cfg(feature = "service-lighting-effects-v2")]
            Effect::Sequence { .. } => self.host.timeline.as_ref()?.render(elapsed),
        })
    }

    /// Managed `ColorForCycle`: one draw per new cycle, kept for that cycle.
    fn cycle_color(&mut self, cycle: i64) -> Option<Rgb> {
        if let Some((selected, color)) = self.cycle
            && selected == cycle
        {
            return Some(color);
        }
        let index = self.random.index(PALETTE.len() as u32)?;
        let color = *PALETTE.get(index as usize)?;
        self.cycle = Some((cycle, color));
        Some(color)
    }
}

/// Managed `CyclePhase`.
fn phase(elapsed: i64, cycle: i64) -> f64 {
    (elapsed % cycle) as f64 / cycle as f64
}

/// Managed `Pid02E0LightingMath.ToByte`: rounded half away from zero after
/// a 1e-9 nudge, then clamped.
fn to_byte(value: f64) -> u8 {
    (value + 1e-9).round().clamp(0.0, 255.0) as u8
}

/// Managed `MatrixRgb.Scale`.
fn scale(color: Rgb, intensity: u8) -> Rgb {
    let channel = |value: u8| ((u32::from(value) * u32::from(intensity) + 127) / 255) as u8;
    Rgb {
        red: channel(color.red),
        green: channel(color.green),
        blue: channel(color.blue),
    }
}

/// Managed `InterpolateColor`, with the model's own rounding.
fn interpolate(from: Rgb, to: Rgb, fraction: f64, to_byte: impl Fn(f64) -> u8) -> Rgb {
    let channel = |from: u8, to: u8| {
        to_byte(f64::from(from) + (f64::from(i32::from(to) - i32::from(from)) * fraction))
    };
    Rgb {
        red: channel(from.red, to.red),
        green: channel(from.green, to.green),
        blue: channel(from.blue, to.blue),
    }
}

/// Managed `SpectrumColor`.
fn spectrum_color(phase: f64) -> Rgb {
    let phase = phase - phase.floor();
    let position = phase * (SPECTRUM_ANCHORS.len() - 1) as f64;
    let lower = position.floor() as usize;
    let fraction = position - lower as f64;
    interpolate(
        SPECTRUM_ANCHORS[lower],
        SPECTRUM_ANCHORS[lower + 1],
        fraction,
        to_byte,
    )
}

/// Managed `BreathingIntensity`: black, rise, full color and fall, a
/// quarter each.
fn breathing_intensity(phase: f64) -> u8 {
    let phase = phase - phase.floor();
    if phase < 0.25 {
        0
    } else if phase < 0.50 {
        to_byte(((phase - 0.25) * 4.0) * 255.0)
    } else if phase < 0.75 {
        255
    } else {
        to_byte(((1.0 - phase) * 4.0) * 255.0)
    }
}

/// Managed `BreathingFrameDelay`: the animated interval on the ramps and
/// the first second of each plateau, then one jump to one interval into the
/// next ramp.
fn breathing_delay(elapsed: i64, cycle: i64) -> i64 {
    let quarter = cycle / 4;
    if quarter <= 0 {
        return ANIMATED_FRAME_INTERVAL;
    }
    let ticks = elapsed % cycle;
    let index = (ticks / quarter).min(3);
    if matches!(index, 1 | 3) {
        return ANIMATED_FRAME_INTERVAL;
    }
    let offset = ticks - index * quarter;
    if offset < BREATHING_PLATEAU_STREAM.min(quarter) {
        return ANIMATED_FRAME_INTERVAL;
    }
    quarter - offset + ANIMATED_FRAME_INTERVAL
}

/// A captured animation that repeats: how many frames it has, and the ticks of
/// one cycle and between two frames.
struct Loop {
    frames: usize,
    cycle: i64,
    interval: i64,
}

impl Loop {
    /// The frame at `elapsed`, between the two captured frames around it
    /// (managed's oracle `Render`). `color` gives the color at a template
    /// index, which counts slots through the frames.
    fn frame(
        &self,
        elapsed: i64,
        color: impl Fn(usize) -> Rgb,
        to_byte: impl Fn(f64) -> u8,
    ) -> MatrixFrame {
        let position = (elapsed % self.cycle) as f64 / self.interval as f64;
        let lower = position.floor() as usize;
        let upper = (lower + 1) % self.frames;
        let fraction = position - lower as f64;
        let mut slots = [Rgb::default(); SLOT_COUNT];
        for (slot, value) in slots.iter_mut().enumerate() {
            *value = interpolate(
                color(lower * SLOT_COUNT + slot),
                color(upper * SLOT_COUNT + slot),
                fraction,
                &to_byte,
            );
        }
        MatrixFrame::new(slots, false)
    }
}

/// The color of a Tidal template value: the primary scaled by a positive one,
/// the secondary by a negative one.
fn tidal_color(value: i16, primary: Rgb, secondary: Rgb) -> Rgb {
    match value {
        1.. => scale(primary, value as u8),
        ..0 => scale(secondary, (-value) as u8),
        0 => Rgb::default(),
    }
}

/// Managed `Pid02E0RandomPaletteColorPairSource.ColorsForCycle`: two
/// distinct palette colors from SHA-256 of the seed and the cycle index.
fn palette_pair(palette: &[Rgb; 24], seed: &[u8; 32], cycle: i64) -> (Rgb, Rgb) {
    let mut hasher = Sha256::new();
    hasher.update(seed);
    hasher.update(cycle.to_le_bytes());
    let digest = hasher.finalize();
    let word = |offset: usize| {
        u32::from_le_bytes([
            digest[offset],
            digest[offset + 1],
            digest[offset + 2],
            digest[offset + 3],
        ])
    };
    let count = palette.len() as u32;
    let first = word(0) % count;
    let mut second = word(4) % (count - 1);
    if second >= first {
        second += 1;
    }
    (palette[first as usize], palette[second as usize])
}

/// Managed `SoftwareFirePattern.Render`, whose own `ToByte` rounds half to
/// even and adds no nudge.
fn fire(row: usize, column: usize, elapsed: i64) -> Rgb {
    let to_byte = |value: f64| value.round_ties_even().clamp(0.0, 255.0) as u8;
    let (row, column) = (row as f64, column as f64);
    let time = (elapsed % FIRE_CYCLE) as f64 / FIRE_CYCLE as f64 * 2.0 * std::f64::consts::PI;
    let flicker = 0.5
        + 0.25 * (column * 1.7 + row * 0.9 - time * 3.0).sin()
        + 0.25 * (column * 0.6 - row * 1.3 + time * 5.0).sin();
    let heat = (0.2 + row * 0.1 + flicker * 0.3).clamp(0.0, 1.0);
    Rgb {
        red: to_byte(heat * 255.0),
        green: to_byte(heat * heat * 140.0),
        blue: 0,
    }
}

/// Managed `StarlightPattern.Mix`.
fn mix(value: u32) -> u32 {
    let mut value = value;
    value ^= value >> 16;
    value = value.wrapping_mul(0x7FEB_352D);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846C_A68B);
    value ^ (value >> 16)
}

/// The timing of managed `StarlightPattern.RenderSlot`: the intensity from 0
/// to 1 of the twinkle `slot` shows and the hash that selects its color.
/// `None` between twinkles.
fn twinkle(slot: usize, elapsed: i64, duration: i64) -> Option<(f64, u32)> {
    let seconds = |ticks: i64| ticks as f64 / TICKS_PER_SECOND as f64;
    let normalized = seconds(elapsed) / seconds(duration);
    let slot_hash = mix(slot as u32 + 1);
    let period = 8 + i64::from(slot_hash % 5);
    let fraction = f64::from(mix(slot_hash ^ 0x9E37_79B9)) / (f64::from(u32::MAX) + 1.0);
    let first_start = fraction * period as f64;
    let since_first = normalized - first_start;
    if since_first < 0.0 {
        return None;
    }
    let event = (since_first / period as f64).floor() as i64;
    let age = since_first - (event * period) as f64;
    if age >= 1.0 {
        return None;
    }
    let intensity = if age <= 0.5 {
        age * 2.0
    } else {
        (1.0 - age) * 2.0
    };
    let event_hash = mix(slot_hash ^ (event as u32).wrapping_mul(0x85EB_CA6B));
    Some((intensity, event_hash))
}

/// The color of the twinkle whose hash is `event`.
fn event_color(
    event: u32,
    mode: ColorMode,
    primary: Option<Rgb>,
    secondary: Option<Rgb>,
    palette: &[Rgb; 24],
) -> Rgb {
    match mode {
        ColorMode::Single => primary.unwrap_or_default(),
        ColorMode::Dual if event & 1 == 0 => primary.unwrap_or_default(),
        ColorMode::Dual => secondary.unwrap_or_default(),
        ColorMode::Random => palette[(event % palette.len() as u32) as usize],
    }
}

/// The four decoded Wave and Wheel templates.
struct WaveWheel {
    wave_rightward: Vec<Rgb>,
    wave_leftward: Vec<Rgb>,
    wheel_clockwise: Vec<Rgb>,
    wheel_counterclockwise: Vec<Rgb>,
}

/// The two decoded Tidal templates.
struct Tidal {
    leftward: Vec<i16>,
    rightward: Vec<i16>,
}

/// What managed's reader of one oracle fixture requires of it.
struct Oracle {
    /// The fixture's approved uppercase SHA-256.
    sha256: &'static str,
    role: &'static str,
    /// The member that names the reviewed source, and its value.
    source: (&'static str, &'static str),
    /// The model number, vendor ID, product ID and BIOS version.
    target: [&'static str; 4],
    /// Members each template has beside the common ones.
    template_members: &'static [&'static str],
    loops: Loop,
    is_hole: fn(usize) -> bool,
}

const TARGET: [&str; 4] = ["RZ09-0581", "1532", "02E0", "3.01"];

const WAVE_WHEEL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_WaveWheelOracle.json"
);
/// Managed `Pid02E0WaveWheelOracle`.
const WAVE_WHEEL: Oracle = Oracle {
    sha256: "CFC9B9365CF7C55069AD2782AE510F0838865EAB0681E7A45BAD1D9B932B432E",
    role: "SanitizedWaveWheelMatrixOracle",
    source: (
        "sourceCaptureSha256",
        "F9E458CE3B37BCC882F6D85B97F56D22D55292F71313FFA23AF0E0A46287FBE0",
    ),
    target: TARGET,
    template_members: &[],
    loops: Loop {
        frames: 25,
        cycle: TICKS_PER_SECOND,
        interval: 40 * 10_000,
    },
    is_hole: is_canvas_hole,
};
const TIDAL_FIXTURE: &[u8] = include_bytes!(
    "../../../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_TidalOracle.json"
);
/// Managed `Pid02E0TidalOracle`.
const TIDAL: Oracle = Oracle {
    sha256: "35D69EB780ED6727951E630565D2873FAECE7B47450CB4B30AFAE38AC3271C4F",
    role: "SanitizedTidalMatrixOracle",
    source: (
        "sourceCaptureSha256",
        "6BDB15583C203BA8543A3A87D578144E84C502249E0C14B3CC9F50430C51B3C2",
    ),
    target: TARGET,
    template_members: &[],
    loops: Loop {
        frames: 100,
        cycle: TIDAL_CYCLE,
        interval: 50 * 10_000,
    },
    is_hole: is_canvas_hole,
};

fn wave_wheel() -> Option<&'static WaveWheel> {
    static ORACLE: OnceLock<Option<WaveWheel>> = OnceLock::new();
    ORACLE
        .get_or_init(|| load_wave_wheel(WAVE_WHEEL_FIXTURE, &WAVE_WHEEL))
        .as_ref()
}

fn tidal() -> Option<&'static Tidal> {
    static ORACLE: OnceLock<Option<Tidal>> = OnceLock::new();
    ORACLE
        .get_or_init(|| load_tidal(TIDAL_FIXTURE, &TIDAL))
        .as_ref()
}

fn pinned(bytes: &[u8], sha256: &str) -> Option<Value> {
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    (digest == sha256)
        .then(|| serde_json::from_slice(bytes).ok())
        .flatten()
}

/// Managed's record deserialization with unmapped members disallowed: the
/// object has exactly `keys` and `more`.
fn exact(value: &Value, keys: &[&str], more: &[&str]) -> Option<()> {
    let object = value.as_object()?;
    (object.len() == keys.len() + more.len()
        && keys.iter().chain(more).all(|key| object.contains_key(*key)))
    .then_some(())
}

/// The document of a pinned oracle fixture with the reviewed identity and
/// timing and exactly the common members and `members`.
fn oracle(bytes: &[u8], oracle: &Oracle, members: &[&str]) -> Option<Value> {
    const TARGET_MEMBERS: [&str; 4] = ["modelNumber", "vendorIdHex", "productIdHex", "bios"];
    let document = pinned(bytes, oracle.sha256)?;
    let (source, reviewed) = oracle.source;
    exact(
        &document,
        &[
            "schemaVersion",
            "evidenceRole",
            source,
            "target",
            "cycleMilliseconds",
            "frameIntervalMilliseconds",
            "frameCount",
            "slotCount",
        ],
        members,
    )?;
    let target = &document["target"];
    exact(target, &TARGET_MEMBERS, &[])?;
    let Loop {
        frames,
        cycle,
        interval,
    } = oracle.loops;
    (document["schemaVersion"] == 1
        && document["evidenceRole"] == oracle.role
        && document[source] == reviewed
        && TARGET_MEMBERS
            .iter()
            .zip(oracle.target)
            .all(|(member, value)| target[*member] == value)
        && document["cycleMilliseconds"] == cycle / 10_000
        && document["frameIntervalMilliseconds"] == interval / 10_000
        && document["frameCount"] == frames as u64
        && document["slotCount"] == SLOT_COUNT as u64)
        .then_some(document)
}

/// The templates of an oracle document: `count` of them, each with exactly
/// the common members, `members` and the oracle's own.
fn templates<'a>(
    document: &'a Value,
    oracle: &Oracle,
    count: usize,
    members: &[&str],
) -> Option<&'a [Value]> {
    let templates = document["templates"].as_array()?;
    let more = [members, oracle.template_members].concat();
    let reviewed = templates.len() == count
        && templates.iter().all(|template| {
            template["startSeconds"].is_number()
                && exact(
                    template,
                    &[
                        "direction",
                        "startSeconds",
                        "firstSourceFrame",
                        "lastSourceFrame",
                        "encoding",
                        "uncompressedBytes",
                        "data",
                    ],
                    &more,
                )
                .is_some()
        });
    reviewed.then_some(templates)
}

/// The decoded payload of one template with this encoding and length.
fn payload(template: &Value, encoding: &str, length: usize) -> Option<Vec<u8>> {
    if template["encoding"] != encoding || template["uncompressedBytes"].as_u64()? != length as u64
    {
        return None;
    }
    template["firstSourceFrame"].as_i64()?;
    template["lastSourceFrame"].as_i64()?;
    let compressed = inflate::base64(template["data"].as_str()?)?;
    inflate::inflate(&compressed, length)
}

/// The colors of every frame of a pinned RGB template: black exactly on the
/// canvas holes.
fn rgb_frames(template: &Value, oracle: &Oracle) -> Option<Vec<Rgb>> {
    let raw = payload(
        template,
        "deflate-base64-rgb24",
        oracle.loops.frames * SLOT_COUNT * 3,
    )?;
    let values: Vec<Rgb> = raw
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[red, green, blue]| Rgb { red, green, blue })
        .collect();
    values
        .iter()
        .enumerate()
        .all(|(index, value)| (oracle.is_hole)(index % SLOT_COUNT) == (*value == Rgb::default()))
        .then_some(values)
}

/// Managed `Pid02E0WaveWheelOracle.ReadTemplates`.
fn load_wave_wheel(bytes: &[u8], reviewed: &Oracle) -> Option<WaveWheel> {
    let document = oracle(bytes, reviewed, &["templates"])?;
    let mut decoded: [Option<Vec<Rgb>>; 4] = Default::default();
    for template in templates(&document, reviewed, 4, &["effect"])? {
        let index = match (
            template["effect"].as_str()?,
            template["direction"].as_str()?,
        ) {
            ("Wave", "Rightward") => 0,
            ("Wave", "Leftward") => 1,
            ("Wheel", "Clockwise") => 2,
            ("Wheel", "Counterclockwise") => 3,
            _ => return None,
        };
        let values = rgb_frames(template, reviewed)?;
        if decoded[index].replace(values).is_some() {
            return None;
        }
    }
    let [
        wave_rightward,
        wave_leftward,
        wheel_clockwise,
        wheel_counterclockwise,
    ] = decoded;
    Some(WaveWheel {
        wave_rightward: wave_rightward?,
        wave_leftward: wave_leftward?,
        wheel_clockwise: wheel_clockwise?,
        wheel_counterclockwise: wheel_counterclockwise?,
    })
}

/// Managed `Pid02E0TidalOracle.ReadTemplates`.
fn load_tidal(bytes: &[u8], reviewed: &Oracle) -> Option<Tidal> {
    let document = oracle(
        bytes,
        reviewed,
        &["capturedColor1RgbHex", "capturedColor2RgbHex", "templates"],
    )?;
    if document["capturedColor1RgbHex"] != "00FF00" || document["capturedColor2RgbHex"] != "0000FF"
    {
        return None;
    }
    // Managed `Single` for each direction: exactly one of each.
    let mut decoded: [Option<Vec<i16>>; 2] = Default::default();
    for template in templates(&document, reviewed, 2, &[])? {
        let index = match template["direction"].as_str()? {
            "Leftward" => 0,
            "Rightward" => 1,
            _ => return None,
        };
        let raw = payload(
            template,
            "deflate-base64-signed-int16-color1-positive-color2-negative",
            reviewed.loops.frames * SLOT_COUNT * 2,
        )?;
        let values: Vec<i16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| i16::from_le_bytes(pair))
            .collect();
        let valid = values.iter().enumerate().all(|(index, &value)| {
            (-255..=255).contains(&value) && (!(reviewed.is_hole)(index % SLOT_COUNT) || value == 0)
        });
        if !valid || decoded[index].replace(values).is_some() {
            return None;
        }
    }
    let [leftward, rightward] = decoded;
    Some(Tidal {
        leftward: leftward?,
        rightward: rightward?,
    })
}

#[cfg(test)]
pub(crate) mod tests;
