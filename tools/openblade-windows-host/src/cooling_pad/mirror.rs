//! `KeyboardLightingFrameStream`: the latest frame OpenBlade wrote to the
//! keyboard, reduced to the pad's strip. Publishing replaces the frame and
//! queues nothing. The keyboard's owner publishes on the Service's thread and
//! the pad's thread reads.
use super::runtime::MirrorFrame;
use crate::discovery::performance::MatrixReport;
use openblade_protocol::{
    cooling_pad::{Color, LED_COUNT, mirror_strip},
    lighting::matrix::{COLUMNS, SLOT_COUNT, decode_feature_report},
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Frame {
    sequence: u64,
    colors: Option<[Color; LED_COUNT]>,
}

/// One keyboard session's frames.
#[derive(Clone, Default)]
pub(crate) struct Tap(Arc<Mutex<Frame>>);

impl Tap {
    fn lock(&self) -> MutexGuard<'_, Frame> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A frame the keyboard took whole while OpenBlade owns its renderer.
    pub(crate) fn publish(&self, report: Option<&MatrixReport>) {
        let colors = report
            .and_then(|report| decode_feature_report(report))
            .and_then(|(_, frame)| {
                let slots = frame.slots();
                let colors: Vec<Color> = slots
                    .iter()
                    .map(|slot| [slot.red, slot.green, slot.blue])
                    .collect();
                mirror_strip(&colors, COLUMNS, SLOT_COUNT / COLUMNS)
            });
        if let Some(colors) = colors {
            let mut frame = self.lock();
            frame.sequence += 1;
            frame.colors = Some(colors);
        }
    }

    /// The keyboard's renderer ended: there is nothing to mirror.
    pub(crate) fn clear(&self) {
        self.lock().colors = None;
    }

    pub(crate) fn latest(&self) -> Option<MirrorFrame> {
        let frame = self.lock();
        frame.colors.map(|colors| MirrorFrame {
            sequence: frame.sequence,
            colors,
        })
    }
}
