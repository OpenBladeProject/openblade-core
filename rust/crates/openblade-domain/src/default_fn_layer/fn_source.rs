//! Managed `SynapseFnLayerInputState`: the default Fn layer's Fn key.
//!
//! Every admitted product maps report 4 to `razerKeyReportID`, a snapshot of
//! held Razer key IDs, not an edge packet. Report IDs are unique within one
//! interface only, so the first collection of the verified model's keyboard
//! that reports a snapshot is bound for the input lifecycle, and a second one
//! makes Fn ambiguous until [`FnSource::reset`].

use super::catalog::{self, Profile};

/// A Raw Input collection, by any identity the host keeps stable for the
/// collection's life. Zero is no collection.
pub type Collection = u64;

/// Managed `SynapseFnLayerDevice`: whether a Raw Input packet comes from the
/// verified model's exact default Fn-layer keyboard.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Device {
    /// The verified model's profile, when the packet's keyboard is exactly it.
    pub profile: Option<&'static Profile>,
    /// Any profiled model's keyboard, verified or not: its report 4 is never
    /// another model's input.
    pub profiled_keyboard: bool,
    /// The keyboard's own profile leaves report 4 to its M-key, Gaming Mode,
    /// microphone and performance-button decoders too (Driver-mode models).
    pub shares_report_with_model_decoders: bool,
}

impl Device {
    /// Managed `ProcessRawInput`'s classification: `verified` is the verified
    /// model's profile and `product_id` the packet's exact Razer product.
    #[must_use]
    pub fn classify(verified: Option<&'static Profile>, product_id: Option<&str>) -> Self {
        let keyboard = product_id.and_then(catalog::find_by_usb_product_id);
        Self {
            profile: verified.filter(|profile| {
                product_id.is_some_and(|id| id.eq_ignore_ascii_case(profile.usb_product_id))
            }),
            profiled_keyboard: keyboard.is_some(),
            shares_report_with_model_decoders: keyboard
                .is_some_and(|profile| profile.driver_mode_owns_function_row),
        }
    }

    /// Managed `Matches`.
    #[must_use]
    pub const fn matches(&self) -> bool {
        self.profile.is_some()
    }

    /// Managed `OwnsRazerKeyReport`.
    #[must_use]
    pub const fn owns_razer_key_report(&self) -> bool {
        self.matches() || self.profiled_keyboard
    }
}

/// Managed `Blade18FnReportObservation`: what one report changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    None,
    FirstReleased,
    Pressed,
    Released,
}

/// Managed `SynapseFnLayerInputState`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FnSource {
    collection: Collection,
    ambiguous: bool,
    report_observed: bool,
    function_held: bool,
    /// Managed `observation`: what other readers may use. It is forgotten on
    /// its own by [`Self::invalidate_knowledge`].
    knowledge: Option<bool>,
}

impl FnSource {
    /// Managed `FunctionHeld`: what the hook reads.
    #[must_use]
    pub const fn function_held(&self) -> bool {
        self.function_held
    }

    /// Managed `IsAmbiguous`.
    #[must_use]
    pub const fn is_ambiguous(&self) -> bool {
        self.ambiguous
    }

    /// Managed `Read()`: the last admitted snapshot's Fn, unless forgotten.
    #[must_use]
    pub const fn read(&self) -> Option<bool> {
        self.knowledge
    }

    /// Managed `InvalidateKnowledge`: other readers see Fn unknown until the
    /// next admitted snapshot. The hook's own Fn is kept.
    pub fn invalidate_knowledge(&mut self) {
        self.knowledge = None;
    }

    /// Managed `Reset`: a new input lifecycle, with no bound collection.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Managed `Invalidate`: a snapshot may have been missed, so Fn is
    /// released and unknown until the next one. The bound collection stays.
    pub fn invalidate(&mut self) {
        self.report_observed = false;
        self.function_held = false;
        self.knowledge = None;
    }

    /// Managed `IsBoundCollection`.
    #[must_use]
    pub const fn is_bound_collection(&self, collection: Collection) -> bool {
        self.collection != 0 && self.collection == collection
    }

    /// Managed `ObserveHid`: one report of a profiled keyboard's collection.
    pub fn observe(
        &mut self,
        device: Device,
        collection: Collection,
        report: &[u8],
        admitted: bool,
    ) -> Observed {
        let Some(profile) = device.profile.filter(|_| admitted) else {
            // An unverified profiled keyboard leaves Fn unknown.
            self.invalidate();
            return Observed::None;
        };
        if report.is_empty() || !profile.accepts_report_length(report.len()) || collection == 0 {
            self.invalidate();
            return Observed::None;
        }
        if report[0] != catalog::REPORT_ID {
            return Observed::None;
        }
        if self.collection != 0 && self.collection != collection {
            self.ambiguous = true;
        }
        if self.ambiguous {
            self.invalidate();
            return Observed::None;
        }
        self.collection = collection;
        let was_observed = self.report_observed;
        let was_held = self.function_held;
        self.function_held = catalog::is_function_held(report);
        self.report_observed = true;
        self.knowledge = Some(self.function_held);
        match (
            was_observed,
            was_held == self.function_held,
            self.function_held,
        ) {
            (false, _, true) | (true, false, true) => Observed::Pressed,
            (false, _, false) => Observed::FirstReleased,
            (true, false, false) => Observed::Released,
            (true, true, _) => Observed::None,
        }
    }
}
