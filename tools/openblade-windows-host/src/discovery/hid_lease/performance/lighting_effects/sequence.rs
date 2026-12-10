//! Managed's imported keyboard sequence (`ImportedSequenceTimeline` and
//! `Pid02E0ImportedSequenceEffect`): the timeline's frames, the frame at an
//! elapsed time, and the delay to the next one. Time is in managed
//! `TimeSpan` ticks; managed positions the timeline in whole milliseconds.
use super::TICKS_PER_SECOND;
use openblade_domain::profile_set::{
    RgbColor,
    lighting::{TimelineFrame, decode_timeline},
};
use openblade_protocol::lighting::matrix::{MatrixFrame, Rgb, SLOT_COUNT};
use sha2::{Digest, Sha256};

const TICKS_PER_MILLISECOND: i64 = TICKS_PER_SECOND / 1000;

/// A decoded, well-formed timeline with the loop flag it plays under.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Timeline {
    frames: Vec<TimelineFrame>,
    looped: bool,
    total_milliseconds: i64,
    digest: [u8; 32],
}

impl Timeline {
    /// Managed `KeyboardLightingSequenceCodec.Decode`; `None` for a timeline
    /// that is not well formed.
    pub(crate) fn decode(timeline_base64: &str, looped: bool) -> Option<Self> {
        let frames = decode_timeline(timeline_base64)?;
        let total_milliseconds = frames
            .iter()
            .map(|frame| i64::from(frame.duration_milliseconds))
            .sum();
        let mut hash = Sha256::new();
        hash.update([u8::from(looped)]);
        hash.update(timeline_base64.as_bytes());
        Some(Self {
            frames,
            looped,
            total_milliseconds,
            digest: hash.finalize().into(),
        })
    }

    /// What identifies the timeline and its loop flag: two requests retain
    /// one renderer only when their digests are equal.
    pub(crate) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn looped(&self) -> bool {
        self.looped
    }

    /// The ticks of one whole loop of a looped timeline of several frames,
    /// the period of its frame deadlines; `None` for any other.
    pub(crate) fn loop_span(&self) -> Option<i64> {
        (self.looped && self.frames.len() > 1)
            .then(|| self.total_milliseconds * TICKS_PER_MILLISECOND)
    }

    /// Managed `PositionMilliseconds`: whole milliseconds, wrapped when
    /// looping and capped at the total otherwise.
    fn position(&self, elapsed: i64) -> i64 {
        let milliseconds = elapsed.max(0) / TICKS_PER_MILLISECOND;
        if self.looped {
            milliseconds % self.total_milliseconds
        } else {
            milliseconds.min(self.total_milliseconds)
        }
    }

    /// The frame whose span holds `position`, and the end of that span;
    /// the last frame when the position is past every span.
    fn span(&self, position: i64) -> (&TimelineFrame, Option<i64>) {
        let mut cursor = 0;
        for frame in &self.frames {
            cursor += i64::from(frame.duration_milliseconds);
            if position < cursor {
                return (frame, Some(cursor));
            }
        }
        (&self.frames[self.frames.len() - 1], None)
    }

    /// Managed `Pid02E0ImportedSequenceEffect.RenderFrame`: per-key content.
    pub(crate) fn render(&self, elapsed: i64) -> MatrixFrame {
        let (frame, _) = self.span(self.position(elapsed));
        let mut slots = [Rgb::default(); SLOT_COUNT];
        for (slot, color) in slots.iter_mut().zip(&frame.slots) {
            let RgbColor { red, green, blue } = *color;
            *slot = Rgb { red, green, blue };
        }
        MatrixFrame::new(slots, true)
    }

    /// Managed `GetNextFrameDelay`: `None` for a single frame and for a
    /// timeline that does not loop once its total has passed.
    pub(crate) fn delay(&self, elapsed: i64) -> Option<i64> {
        let elapsed = elapsed.max(0);
        if self.frames.len() == 1
            || !self.looped && elapsed >= self.total_milliseconds * TICKS_PER_MILLISECOND
        {
            return None;
        }
        let position = self.position(elapsed);
        let remaining = self
            .span(position)
            .1
            .map_or(1, |end| (end - position).max(1));
        Some(remaining * TICKS_PER_MILLISECOND)
    }
}
