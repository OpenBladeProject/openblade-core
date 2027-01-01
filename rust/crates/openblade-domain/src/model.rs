//! Exact-model device contracts for every admitted laptop, one closed row per
//! model with a typed sub-table per area.
//!
//! The rows are data. They say what managed establishes for a model, never what
//! the native Service may write: `served::NATIVE_SERVED` is a separate mask, and
//! every writer keeps its own exact-device admission. A model without a row has
//! no contract, and no row is a default for another.
//!
//! `WindowsNativeModelContractVectorTests` records the same facts from the real
//! managed classes, and `tests/model_contracts.rs` compares every one of them.
//! The default Fn layer and the Fan Stop contracts stay in their own tables; a
//! row looks them up.

pub mod fans;
pub mod features;
pub mod lighting;
pub mod maximum_fans;
pub mod observation;
pub mod power;
#[cfg(feature = "profile-set")]
pub mod rz09_0528;
pub mod served;
pub mod thermal;
pub mod wire;

use crate::default_fn_layer::catalog;

/// Managed `BladeSupportBasis` for an admitted model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Basis {
    PhysicallyValidated,
    SourceReviewed,
}

/// How managed finds the laptop control collection of the exact USB product.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlCollection {
    /// One reviewed usage page and usage.
    Usage { page: u16, usage: u16 },
    /// No reviewed usage pair. Managed asks each candidate collection a
    /// read-only question and requires a coherent answer.
    FunctionalProbe,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ModelContract {
    /// The model number. Two laptops can share one, as RZ09-0238 does.
    pub model: &'static str,
    /// The Razer USB product ID, which no two rows share.
    pub product_id: u16,
    /// The exact Windows registry product name that host admission requires.
    /// Laptops can share one, and then the USB product tells them apart.
    pub product_name: &'static str,
    pub basis: Basis,
    pub control: ControlCollection,
    pub wire: wire::Wire,
    pub thermal: thermal::Thermal,
    pub fans: fans::Fans,
    pub power: power::Power,
    pub lighting: lighting::Lighting,
    pub features: features::Features,
}

impl ModelContract {
    /// The model's default Fn layer, from the shared catalog, by USB product: a
    /// model number can stand for two laptops.
    #[must_use]
    pub fn default_fn_layer(&self) -> Option<&'static catalog::Profile> {
        catalog::find_by_usb_product(self.product_id)
    }

    /// The model's reviewed Fan Stop contracts, one per firmware identity.
    #[cfg(feature = "fan-stop")]
    pub fn fan_stop(&self) -> impl Iterator<Item = &'static crate::fan_stop::contract::Contract> {
        crate::fan_stop::contract::Contract::for_profile(
            self.model,
            self.product_id,
            self.product_name,
        )
    }
}

/// The contract of one exact model, or none. Both identities must match.
#[must_use]
pub fn find(model: &str, product_id: u16) -> Option<&'static ModelContract> {
    ALL.iter()
        .find(|row| row.model == model && row.product_id == product_id)
}

const VALIDATED: (Basis, ControlCollection) = (
    Basis::PhysicallyValidated,
    ControlCollection::Usage { page: 1, usage: 2 },
);
const REVIEWED: (Basis, ControlCollection) =
    (Basis::SourceReviewed, ControlCollection::FunctionalProbe);

/// One name selects the model's entry in every area, so a row cannot mix models.
macro_rules! row {
    ($entry:ident, $model:literal, $product_id:literal, $product_name:literal, $support:ident) => {
        ModelContract {
            model: $model,
            product_id: $product_id,
            product_name: $product_name,
            basis: $support.0,
            control: $support.1,
            wire: wire::$entry,
            thermal: thermal::$entry,
            fans: fans::$entry,
            power: power::$entry,
            lighting: lighting::$entry,
            features: features::$entry,
        }
    };
}

#[rustfmt::skip]
pub static ALL: [ModelContract; 40] = [
    row!(RZ09_0581, "RZ09-0581", 0x02E0, "Blade 16 - RZ09-0581", VALIDATED),
    row!(RZ09_0528, "RZ09-0528", 0x02C6, "Blade 16 - RZ09-0528", VALIDATED),
    row!(RZ09_0483, "RZ09-0483", 0x029F, "Blade 16 - RZ09-0483", REVIEWED),
    row!(RZ09_0482, "RZ09-0482", 0x029D, "Blade 14 - RZ09-0482", REVIEWED),
    row!(RZ09_0530, "RZ09-0530", 0x02C5, "Blade 14 - RZ09-0530", REVIEWED),
    row!(RZ09_0328, "RZ09-0328", 0x0255, "Blade 15 Base Model (Early 2020) - RZ09-0328", REVIEWED),
    row!(RZ09_0484, "RZ09-0484", 0x02A0, "Blade 18 - RZ09-0484", REVIEWED),
    row!(RZ09_0508, "RZ09-0508", 0x02B6, "Blade 14 - RZ09-0508", REVIEWED),
    row!(RZ09_0510, "RZ09-0510", 0x02B7, "Blade 16 - RZ09-0510", REVIEWED),
    row!(RZ09_0509, "RZ09-0509", 0x02B8, "Blade 18 - RZ09-0509", REVIEWED),
    row!(RZ09_0529, "RZ09-0529", 0x02C7, "Blade 18 - RZ09-0529", REVIEWED),
    row!(RZ09_0370, "RZ09-0370", 0x0270, "Blade 14 - RZ09-0370", REVIEWED),
    row!(RZ09_0427, "RZ09-0427", 0x028C, "Blade 14 (2022) - RZ09-0427", REVIEWED),
    row!(RZ09_0421, "RZ09-0421", 0x028A, "Blade 15 (2022) - RZ09-0421", REVIEWED),
    row!(RZ09_0423, "RZ09-0423", 0x028B, "Blade 17 (2022) - RZ09-0423", REVIEWED),
    row!(RZ09_0287, "RZ09-0287", 0x0234, "Blade Pro 17 (2019)", REVIEWED),
    row!(RZ09_0313, "RZ09-0313", 0x024B, "Blade 15 Advanced Model - Late 2019", REVIEWED),
    row!(RZ09_0314, "RZ09-0314", 0x024C, "Blade Pro 17 (Fall 2019)", REVIEWED),
    row!(RZ09_0409, "RZ09-0409", 0x0276, "Blade 15 Advanced Model (Mid 2021) - RZ09-0409", REVIEWED),
    row!(RZ09_0406, "RZ09-0406", 0x0279, "Blade 17 (Mid 2021) - RZ09-0406", REVIEWED),
    row!(RZ09_0330, "RZ09-0330", 0x0253, "Blade 15 Advanced Model (Early 2020) - RZ09-033", REVIEWED),
    row!(RZ09_0351, "RZ09-0351", 0x0268, "Blade 15 Base Model (Late 2020)", REVIEWED),
    row!(RZ09_0369, "RZ09-0369", 0x026F, "Blade 15 Base Model (Early 2021) - RZ09-0369", REVIEWED),
    row!(RZ09_0301, "RZ09-0301", 0x0245, "Blade", REVIEWED),
    row!(RZ09_0300, "RZ09-0300", 0x0246, "Blade 15 Mid 2019-Base", REVIEWED),
    row!(RZ09_03135, "RZ09-03135", 0x024D, "Blade 15 Studio Edition - Late 2019", REVIEWED),
    row!(RZ09_0329, "RZ09-0329", 0x0256, "Blade Pro 17 (Early 2020) - RZ09-0329", REVIEWED),
    row!(RZ09_0368, "RZ09-0368", 0x026E, "Blade Pro 17 (Early 2021) - RZ09-0368", REVIEWED),
    row!(RZ09_0367, "RZ09-0367", 0x026D, "Blade 15 Advanced Model (Early 2021) - RZ09-036", REVIEWED),
    row!(RZ09_0410, "RZ09-0410", 0x027A, "Blade 15 Base Model (Mid 2021) - RZ09-0410", REVIEWED),
    row!(RZ09_0485, "RZ09-0485", 0x029E, "Blade 15 - RZ09-0485", REVIEWED),
    row!(RZ09_0288, "RZ09-0288", 0x023A, "Blade", REVIEWED),
    row!(RZ09_0270, "RZ09-0270", 0x023B, "Blade", REVIEWED),
    row!(RZ09_0238_0233, "RZ09-0238", 0x0233, "Blade", REVIEWED),
    row!(RZ09_0238_0240, "RZ09-0238", 0x0240, "Blade", REVIEWED),
    row!(RZ09_0281, "RZ09-0281", 0x0239, "Blade Stealth", REVIEWED),
    row!(RZ09_0310, "RZ09-0310", 0x024A, "Razer Blade Stealth 13 Late 2019", REVIEWED),
    row!(RZ09_03102, "RZ09-03102", 0x0252, "Blade Stealth 13 (Early 2020) - RZ09-0310", REVIEWED),
    row!(RZ09_0327, "RZ09-0327", 0x0259, "Blade Stealth 13 (Late 2020) - RZ09-0327", REVIEWED),
    row!(RZ09_0582, "RZ09-0582", 0x02E1, "Blade 18 - RZ09-0582", REVIEWED),
];
