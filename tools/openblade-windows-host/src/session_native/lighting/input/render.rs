//! The frames the Agent renders itself: managed `AmbientLightingFrame`'s
//! layout, `WindowsAudioMeterLightingSampler`'s peak rendering and
//! `AudioMeterDecaySmoother`, as pure functions over the 306 RGB bytes a
//! `pushAmbientLightingFrame` carries.
use std::{io, time::Duration};

use crate::service_status::AMBIENT_HOLES;

/// Managed `AmbientLightingFrame.Columns`, `Rows` and `SlotCount`.
pub(super) const COLUMNS: usize = 17;
const ROWS: usize = 6;
const SLOTS: usize = ROWS * COLUMNS;
/// Managed `AmbientLightingFrame.RgbByteCount`.
pub(super) const BYTES: usize = SLOTS * 3;

/// One frame: 6 rows of 17 RGB slots, layout holes black.
pub(super) type Frame = [u8; BYTES];

fn is_hole(slot: usize) -> bool {
    AMBIENT_HOLES.contains(&slot)
}

/// Managed `AmbientFrameMapper`: the layout holes stay black whatever the
/// screen showed there.
pub(super) fn black_holes(mut frame: Frame) -> Frame {
    for slot in AMBIENT_HOLES {
        frame[slot * 3..slot * 3 + 3].fill(0);
    }
    frame
}

/// A peak or a decay setting outside what managed accepts. Managed throws
/// `ArgumentOutOfRangeException`, which its loop reports like any other
/// capture failure.
pub(super) fn out_of_range() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "value out of range")
}

/// Managed `RenderFrame`: the peak, boosted and clamped to 0 through 1,
/// lights that share of the 17 columns, rounding up.
pub(super) fn render_peak(peak: f32, color_boost: f64) -> io::Result<Frame> {
    // Managed `ValidateColorBoost`: 1 through 4 in steps of a quarter.
    if peak.is_nan()
        || !(0.0..=1.0).contains(&peak)
        || !color_boost.is_finite()
        || !(1.0..=4.0).contains(&color_boost)
        || color_boost * 4.0 != (color_boost * 4.0).trunc()
    {
        return Err(out_of_range());
    }
    let level = (f64::from(peak) * color_boost).clamp(0.0, 1.0);
    // At most 17: the level is at most 1.
    Ok(render_columns((level * COLUMNS as f64).ceil() as usize))
}

/// Managed `RenderColumns`: the first `lit` columns, green rising to yellow
/// across the left half and yellow falling to red across the right half,
/// holes black. Managed rounds channel values half to even.
pub(super) fn render_columns(lit: usize) -> Frame {
    let mut frame = [0; BYTES];
    for row in 0..ROWS {
        for column in 0..COLUMNS.min(lit) {
            let slot = row * COLUMNS + column;
            if is_hole(slot) {
                continue;
            }
            let position = column as f64 / (COLUMNS - 1) as f64;
            let channel = |value: f64| value.round_ties_even() as u8;
            let color = if position < 0.5 {
                [channel(position * 2.0 * 255.0), 255, 0]
            } else {
                [255, channel((1.0 - position) * 2.0 * 255.0), 0]
            };
            frame[slot * 3..slot * 3 + 3].copy_from_slice(&color);
        }
    }
    frame
}

/// Managed `CountLitColumns`: one past the last column with a lit slot that
/// is not a hole.
pub(super) fn lit_columns(frame: &Frame) -> usize {
    (0..COLUMNS)
        .rev()
        .find(|&column| {
            (0..ROWS).any(|row| {
                let slot = row * COLUMNS + column;
                !is_hole(slot) && frame[slot * 3..slot * 3 + 3] != [0; 3]
            })
        })
        .map_or(0, |column| column + 1)
}

/// Managed `AudioMeterDecaySmoother`: a falling level decays by the whole
/// meter width over the configured time, and a rising level shows at once.
#[derive(Debug, Default)]
pub(super) struct Smoother {
    displayed: Option<f64>,
}

impl Smoother {
    /// Managed `Apply`. `decay_milliseconds` is managed's 0 through 2000 in
    /// steps of 250; anything else is refused.
    pub(super) fn apply(
        &mut self,
        frame: Frame,
        elapsed: Duration,
        decay_milliseconds: i32,
    ) -> io::Result<Frame> {
        if !(0..=2000).contains(&decay_milliseconds) || decay_milliseconds % 250 != 0 {
            return Err(out_of_range());
        }
        let target = lit_columns(&frame);
        let lit_or_none = |columns: usize| (columns != 0).then_some(columns as f64);
        if decay_milliseconds == 0 || self.displayed.is_none() {
            self.displayed = lit_or_none(target);
            return Ok(frame);
        }
        let displayed = self.displayed.unwrap_or_default();
        if target as f64 >= displayed {
            self.displayed = Some(target as f64);
            return Ok(frame);
        }
        let milliseconds = elapsed.as_secs_f64() * 1000.0;
        let decayed = displayed - COLUMNS as f64 * milliseconds / f64::from(decay_milliseconds);
        let displayed = (target as f64).max(decayed);
        if displayed <= 0.0 {
            self.reset();
            return Ok(frame);
        }
        self.displayed = Some(displayed);
        let lit = displayed.ceil() as usize;
        Ok(if lit == target {
            frame
        } else {
            render_columns(lit)
        })
    }

    pub(super) fn reset(&mut self) {
        self.displayed = None;
    }
}
