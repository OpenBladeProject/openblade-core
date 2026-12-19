//! The default playback endpoint's peak level: managed
//! `WindowsAudioMeterLightingSampler`.
//!
//! A [`Meter`] belongs to the thread that opened it, which holds the COM
//! apartment its interfaces live in. It registers for default-device changes
//! before it binds, so a change that happens during the bind is seen, and it
//! binds again at the next read after the notification, never from the
//! callback and never by enumerating on every read. The callback only
//! advances a generation counter.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use super::com::{
    Apartment, Code, DeviceNotifier, Enumerator, MULTIMEDIA, MeterInformation, RENDER,
};

/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: there is no default endpoint.
const NO_DEFAULT_ENDPOINT: Code = 0x8007_0490;

pub struct Meter {
    // Declared in release order: the meter before the enumerator, the
    // enumerator before the apartment. The notification client is
    // unregistered in `Drop`.
    meter: Option<MeterInformation>,
    notifier: DeviceNotifier,
    enumerator: Enumerator,
    generation: Arc<AtomicU64>,
    bound: u64,
    _apartment: Apartment,
}

impl Meter {
    /// Bind the default multimedia render endpoint, failing with the
    /// `HRESULT` of the step that failed.
    pub fn open() -> Result<Self, u32> {
        let apartment = Apartment::enter()?;
        let enumerator = Enumerator::create()?;
        let generation = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&generation);
        let notifier = DeviceNotifier::new(move |flow, role| {
            if flow == RENDER && role == MULTIMEDIA {
                counter.fetch_add(1, Ordering::AcqRel);
            }
        });
        enumerator.register(&notifier)?;
        let mut meter = Self {
            meter: None,
            notifier,
            enumerator,
            generation,
            bound: 0,
            _apartment: apartment,
        };
        meter.bind()?;
        Ok(meter)
    }

    /// The current peak, 0 through 1 for a healthy endpoint; the caller
    /// validates the range. Binds the new default endpoint first when the
    /// default output changed since the last read.
    pub fn peak(&mut self) -> Result<f32, u32> {
        if self.bound != self.generation.load(Ordering::Acquire) {
            self.bind()?;
        }
        self.meter.as_ref().ok_or(NO_DEFAULT_ENDPOINT)?.peak()
    }

    fn bind(&mut self) -> Result<(), u32> {
        // Acknowledge only the generation read before binding: a change during
        // the bind stays pending for the next read.
        let generation = self.generation.load(Ordering::Acquire);
        let device = self
            .enumerator
            .default_endpoint(RENDER, MULTIMEDIA)?
            .ok_or(NO_DEFAULT_ENDPOINT)?;
        let meter = device.meter()?;
        self.meter = Some(meter);
        self.bound = generation;
        Ok(())
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.enumerator.unregister(&self.notifier);
    }
}
