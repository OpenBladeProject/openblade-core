//! The models and areas the native Service has writers for.
//!
//! The mask is separate from the contract rows on purpose: a new or corrected
//! row can never enable a write. An entry here is necessary for a native write
//! and never sufficient. The feature that compiles a writer, both package
//! readers and the writer's own per-write admission still apply.
//!
//! No writer reads the mask yet; each one is still built for exact RZ09-0581.
//! A slice that serves another model adds that model and area here, beside the
//! reviewed writer that uses it.

use super::ModelContract;

/// One group of Service writers. An area here may have no native writer yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Area {
    /// Presets and Custom levels.
    Performance,
    /// Automatic, Fixed, curve and Maximum fans.
    Fans,
    HyperBoost,
    ChargeLimit,
    TemporaryFullCharge,
    /// Keyboard and logo lighting.
    Lighting,
    /// One-shot laptop controls.
    LaptopControls,
    GpuClocks,
    /// Clearing the 07/0F local dimming bit. No native writer exists.
    LocalDimming,
    FanStop,
}

/// The areas served on one exact model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Served {
    pub model: &'static str,
    pub product_id: u16,
    pub areas: &'static [Area],
}

pub static NATIVE_SERVED: [Served; 1] = [Served {
    model: "RZ09-0581",
    product_id: 0x02E0,
    areas: &[
        Area::Performance,
        Area::Fans,
        Area::HyperBoost,
        Area::ChargeLimit,
        Area::TemporaryFullCharge,
        Area::Lighting,
        Area::LaptopControls,
        Area::GpuClocks,
        Area::FanStop,
    ],
}];

/// Whether the native Service has a writer for an area on this exact model.
#[must_use]
pub fn serves(contract: &ModelContract, area: Area) -> bool {
    areas(contract).contains(&area)
}

/// Whether the native Service has any writer for this exact model.
#[must_use]
pub fn serves_any(contract: &ModelContract) -> bool {
    !areas(contract).is_empty()
}

fn areas(contract: &ModelContract) -> &'static [Area] {
    NATIVE_SERVED
        .iter()
        .find(|served| served.model == contract.model && served.product_id == contract.product_id)
        .map_or(&[], |served| served.areas)
}
