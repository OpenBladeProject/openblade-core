//! The Windows sources of the frame roles, over the platform crate's COM and
//! GDI adapters. Everything here runs on the transport thread that created
//! it, which holds the COM apartment the meter lives in.
use std::time::Duration;

use openblade_platform_windows::lighting_input::{
    meter::Meter,
    screen::{RGB_BYTES, Region, Sampler},
};
use tokio::time::Instant;

use super::{
    frames::Source,
    render::{self, Frame, Smoother},
};

/// The `HRESULT` of an invalid peak or decay, as the platform reports a
/// failed call: `E_INVALIDARG`.
const INVALID_ARGUMENT: u32 = 0x8007_0057;

/// Managed `WindowsAmbientScreenSampler`.
pub(super) struct Screen {
    sampler: Sampler,
    region: Region,
}

impl Screen {
    pub(super) fn open(region: Region) -> Result<Self, u32> {
        Ok(Self {
            sampler: Sampler::open()?,
            region,
        })
    }
}

impl Source for Screen {
    fn sample(&mut self) -> Result<Frame, u32> {
        let rgb: [u8; RGB_BYTES] = self.sampler.capture(self.region)?;
        Ok(render::black_holes(rgb))
    }
}

/// Managed `WindowsAudioMeterLightingSampler` with the loop's decay
/// smoothing.
pub(super) struct AudioMeter {
    meter: Meter,
    smoother: Smoother,
    last_sampled: Option<Instant>,
    color_boost: f64,
    decay_milliseconds: i32,
}

impl AudioMeter {
    pub(super) fn open(color_boost: f64, decay_milliseconds: i32) -> Result<Self, u32> {
        Ok(Self {
            meter: Meter::open()?,
            smoother: Smoother::default(),
            last_sampled: None,
            color_boost,
            decay_milliseconds,
        })
    }
}

impl Source for AudioMeter {
    fn sample(&mut self) -> Result<Frame, u32> {
        let peak = self.meter.peak()?;
        let frame = render::render_peak(peak, self.color_boost).map_err(|_| INVALID_ARGUMENT)?;
        // Managed times the capture after it was taken.
        let sampled = Instant::now();
        let elapsed = self.last_sampled.map_or(Duration::ZERO, |previous| {
            sampled.saturating_duration_since(previous)
        });
        let frame = self
            .smoother
            .apply(frame, elapsed, self.decay_milliseconds)
            .map_err(|_| INVALID_ARGUMENT)?;
        self.last_sampled = Some(sampled);
        Ok(frame)
    }
}
