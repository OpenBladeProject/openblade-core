//! Managed's key-triggered effects (`Pid02E0ReactiveEffect` and
//! `Pid02E0RippleEffect`) and the session-frame effect
//! (`Pid02E0SessionFrameEffect`), ported exactly. Pulses and session frames
//! come from the current user's input, which a later slice delivers; until
//! then a Reactive or Ripple renderer shows its idle black frame and a
//! session-frame renderer shows uniform black.
use super::{ANIMATED_FRAME_INTERVAL, TICKS_PER_SECOND, scale};
use openblade_protocol::lighting::matrix::{COLUMNS, MatrixFrame, Rgb, SLOT_COUNT};

/// Managed `IdleKeepaliveInterval`.
pub(super) const IDLE_KEEPALIVE: i64 = 5 * TICKS_PER_SECOND;
/// Managed `Pid02E0RippleEffect.Duration`: 800 ms, the lifetime of a pulse.
pub(super) const RIPPLE_LIFETIME: i64 = 8_000_000;
/// Managed `CapturedBandInterval`: 50 ms.
const BAND_INTERVAL: i64 = 500_000;

/// The slots managed's `IsCanvasPulseSlot` refuses: the canvas holes that
/// are not one of the supplemental pulse identities (31, 48, 64, 70, 82
/// and 93).
pub(super) const PULSE_REFUSED: [usize; 10] = [0, 17, 34, 51, 65, 68, 81, 85, 89, 92];

/// Managed `CapturedBands`: each 50 ms step's inner and outer radius.
const BANDS: [(f64, f64); 16] = [
    (0.00, 0.00),
    (0.00, 1.00),
    (1.00, 2.24),
    (1.41, 3.61),
    (2.83, 4.24),
    (3.61, 5.39),
    (4.47, 6.32),
    (5.83, 7.28),
    (6.71, 8.25),
    (7.28, 9.22),
    (8.25, 10.44),
    (9.22, 11.40),
    (10.20, 13.15),
    (11.18, 13.34),
    (12.17, 14.32),
    (14.00, 14.32),
];

/// The last pulse of every slot, as managed's `lastPulseAt` keeps it, on a
/// canvas whose `refused` slots take none.
pub(super) struct Pulses {
    at: [Option<i64>; SLOT_COUNT],
    refused: &'static [usize],
}

impl Pulses {
    pub(super) fn new(refused: &'static [usize]) -> Self {
        Self {
            at: [None; SLOT_COUNT],
            refused,
        }
    }

    /// Managed `IsCanvasPulseSlot`.
    fn takes(&self, slot: usize) -> bool {
        slot < SLOT_COUNT && !self.refused.contains(&slot)
    }

    /// Managed `Pulse`: `false` for a slot that cannot take one, with
    /// nothing recorded.
    pub(super) fn record(&mut self, slot: usize, at: i64) -> bool {
        if at < 0 || !self.takes(slot) {
            return false;
        }
        self.at[slot] = Some(at);
        true
    }

    /// Managed `HasActivePulse`: a pulse at or before `elapsed` and younger
    /// than `lifetime`.
    pub(super) fn active(&self, elapsed: i64, lifetime: i64) -> bool {
        self.at
            .iter()
            .flatten()
            .any(|&at| at <= elapsed && elapsed - at < lifetime)
    }

    fn started(&self) -> impl Iterator<Item = (usize, i64)> + '_ {
        self.at
            .iter()
            .enumerate()
            .filter_map(|(slot, at)| at.map(|at| (slot, at)))
    }
}

/// Managed `GetNextFrameDelay` of a key-triggered effect.
pub(super) fn delay(pulses: &Pulses, elapsed: i64, lifetime: i64) -> i64 {
    if pulses.active(elapsed, lifetime) {
        ANIMATED_FRAME_INTERVAL
    } else {
        IDLE_KEEPALIVE
    }
}

/// Managed `Pid02E0ReactiveEffect.RenderFrame`: each pulsed key fades from
/// `color` to black over `fade`, with the model's own rounding.
pub(super) fn reactive(
    pulses: &Pulses,
    elapsed: i64,
    color: Rgb,
    fade: i64,
    to_byte: impl Fn(f64) -> u8,
) -> MatrixFrame {
    let mut slots = [Rgb::default(); SLOT_COUNT];
    for (slot, at) in pulses.started() {
        if at > elapsed {
            continue;
        }
        let age = elapsed - at;
        if age >= fade {
            continue;
        }
        let remaining =
            1.0 - (age as f64 / TICKS_PER_SECOND as f64) / (fade as f64 / TICKS_PER_SECOND as f64);
        slots[slot] = scale(color, to_byte(remaining * 255.0));
    }
    MatrixFrame::new(slots, true)
}

/// Managed `Pid02E0RippleEffect.RenderFrame`: each pulse lights the keys in
/// its current band of distance.
pub(super) fn ripple(pulses: &Pulses, elapsed: i64, color: Rgb) -> MatrixFrame {
    let mut slots = [Rgb::default(); SLOT_COUNT];
    for (origin, at) in pulses.started() {
        if at > elapsed {
            continue;
        }
        // The bands advance on their captured 50 ms timeline whatever the
        // render cadence.
        let step = (elapsed - at) / BAND_INTERVAL;
        let Some(&(inner, outer)) = usize::try_from(step).ok().and_then(|step| BANDS.get(step))
        else {
            continue;
        };
        let (origin_row, origin_column) = ((origin / COLUMNS) as i64, (origin % COLUMNS) as i64);
        for (slot, value) in slots.iter_mut().enumerate() {
            if !pulses.takes(slot) {
                continue;
            }
            let row = (slot / COLUMNS) as i64 - origin_row;
            let column = (slot % COLUMNS) as i64 - origin_column;
            let distance = ((row * row + column * column) as f64).sqrt();
            if distance + 1e-9 >= inner && distance <= outer + 1e-9 {
                *value = color;
            }
        }
    }
    MatrixFrame::new(slots, true)
}
