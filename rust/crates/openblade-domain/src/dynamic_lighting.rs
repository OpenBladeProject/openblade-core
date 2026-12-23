//! Managed's Windows Dynamic Lighting advisory: the exact models whose
//! keyboard is a HID LampArray, and what one current-user observation says
//! (`WindowsDynamicLightingLampArrays` and
//! `WindowsDynamicLightingAdvisoryClassifier`).
//!
//! The advisory is not an ownership signal. It says whether Windows can
//! override OpenBlade's keyboard lighting, and nothing reads it to gate,
//! retire or restore lighting.
use crate::default_fn_layer::catalog;

/// Razer's USB vendor ID, the only vendor of a listed LampArray.
pub const VENDOR_ID: u16 = 0x1532;

/// One exact model whose keyboard MCU image declares a HID LampArray
/// (usage page 0x59, usage 0x01). Listing admits only the advisory
/// observation (docs/source-reviewed-blade-models.md).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LampArray {
    pub model_number: &'static str,
    /// The exact USB product ID of the keyboard's LampArray.
    pub product_id: u16,
}

/// Managed `WindowsDynamicLightingLampArrays.All`, in its order.
pub const LAMP_ARRAYS: [LampArray; 5] = [
    LampArray::new("RZ09-0528", 0x02C6),
    LampArray::new("RZ09-0529", 0x02C7),
    LampArray::new("RZ09-0509", 0x02B8),
    LampArray::new("RZ09-0510", 0x02B7),
    LampArray::new("RZ09-0530", 0x02C5),
];

impl LampArray {
    const fn new(model_number: &'static str, product_id: u16) -> Self {
        Self {
            model_number,
            product_id,
        }
    }
}

/// Managed `Find`: the catalogued model a status names, when it is listed.
/// The catalogue is the default Fn layer's, which holds every admitted model
/// and normalizes a full SKU as managed does.
#[must_use]
pub fn find(model_number: Option<&str>) -> Option<&'static LampArray> {
    let exact = catalog::find(model_number)?.model_number;
    LAMP_ARRAYS.iter().find(|array| array.model_number == exact)
}

/// Managed `WindowsDynamicLightingAdvisory`. Unknown is the absence of an
/// advisory, which no report carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Advisory {
    /// The global Windows switch is off, or the exact array is absent.
    Off = 1,
    /// The switch is on and the exact array is present, so Windows can
    /// override OpenBlade's keyboard lighting.
    MayControl = 2,
}

/// The wire value of managed `WindowsDynamicLightingAdvisory.Unknown`.
pub const UNKNOWN: u8 = 0;

impl Advisory {
    #[must_use]
    pub const fn wire(self) -> u8 {
        self as u8
    }

    /// The advisory a report or a status carries; `None` is Unknown or an
    /// undefined value.
    #[must_use]
    pub const fn from_wire(value: i64) -> Option<Self> {
        match value {
            1 => Some(Self::Off),
            2 => Some(Self::MayControl),
            _ => None,
        }
    }
}

/// The user's Windows setting "Use Dynamic Lighting on my devices" (managed
/// `DynamicLightingUserSetting`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserSetting {
    /// No saved value: the Windows default, which leaves Dynamic Lighting on.
    NotConfigured,
    Enabled,
    Disabled,
}

impl UserSetting {
    /// The setting a saved DWORD holds. Managed reads it as a signed value and
    /// takes only 0 as off.
    #[must_use]
    pub const fn from_saved(value: u32) -> Self {
        if value == 0 {
            Self::Disabled
        } else {
            Self::Enabled
        }
    }
}

/// The USB identity Windows publishes for one present LampArray interface.
/// `None` is an identity property Windows did not give.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
}

/// How many present arrays are exactly `product_id`'s, or `None` when none is
/// and one could not be identified. Managed counts arrays it can open the same
/// way: an unidentified one fails the observation only when no exact array was
/// found, since the missing one may be it.
#[must_use]
pub fn exact_arrays(endpoints: &[Endpoint], product_id: u16) -> Option<usize> {
    let exact = endpoints
        .iter()
        .filter(|endpoint| {
            endpoint.vendor_id == Some(VENDOR_ID) && endpoint.product_id == Some(product_id)
        })
        .count();
    let unidentified = endpoints
        .iter()
        .any(|endpoint| endpoint.vendor_id.is_none() || endpoint.product_id.is_none());
    (exact > 0 || !unidentified).then_some(exact)
}

/// Managed `Classify`: what `exact` present arrays and the user's setting say.
/// `None` supports neither advisory, so nothing is reported.
#[must_use]
pub const fn classify(exact: usize, setting: UserSetting) -> Option<Advisory> {
    match (setting, exact) {
        // Nothing Windows can drive: the switch is off, or a completed
        // enumeration found no exact array.
        (UserSetting::Disabled, _) | (_, 0) => Some(Advisory::Off),
        (_, 1) => Some(Advisory::MayControl),
        // Duplicate arrays cannot be told apart.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_normalizes_a_sku_and_lists_only_the_reviewed_models() {
        for array in &LAMP_ARRAYS {
            assert_eq!(find(Some(array.model_number)), Some(array));
        }
        // Managed's catalogue trims, ignores case and matches a full SKU.
        assert_eq!(find(Some(" rz09-0528nek4 ")), Some(&LAMP_ARRAYS[0]));
        for model in [Some("RZ09-0581"), Some("RZ09-0483"), Some("RZ09"), None] {
            assert_eq!(find(model), None, "{model:?}");
        }
    }

    #[test]
    fn every_listed_array_is_its_catalogued_keyboard() {
        for array in &LAMP_ARRAYS {
            let profile = catalog::find(Some(array.model_number)).unwrap();
            assert_eq!(
                u16::from_str_radix(profile.usb_product_id, 16),
                Ok(array.product_id)
            );
        }
    }

    #[test]
    fn an_unidentified_array_fails_only_an_observation_without_the_exact_one() {
        let endpoint = |vendor_id, product_id| Endpoint {
            vendor_id,
            product_id,
        };
        let exact = endpoint(Some(VENDOR_ID), Some(0x02C6));
        let other_product = endpoint(Some(VENDOR_ID), Some(0x02C7));
        let other_vendor = endpoint(Some(0x046D), Some(0x02C6));
        assert_eq!(exact_arrays(&[], 0x02C6), Some(0));
        assert_eq!(
            exact_arrays(&[other_product, other_vendor], 0x02C6),
            Some(0)
        );
        assert_eq!(exact_arrays(&[other_vendor, exact], 0x02C6), Some(1));
        assert_eq!(exact_arrays(&[exact, exact], 0x02C6), Some(2));
        for unidentified in [
            endpoint(None, Some(0x02C6)),
            endpoint(Some(VENDOR_ID), None),
        ] {
            assert_eq!(exact_arrays(&[unidentified], 0x02C6), None);
            assert_eq!(exact_arrays(&[exact, unidentified], 0x02C6), Some(1));
        }
    }

    #[test]
    fn an_advisory_is_off_or_may_control_on_the_wire() {
        for (wire, advisory) in [
            (0, None),
            (1, Some(Advisory::Off)),
            (2, Some(Advisory::MayControl)),
            (3, None),
            (-1, None),
        ] {
            assert_eq!(Advisory::from_wire(wire), advisory);
            if let Some(advisory) = advisory {
                assert_eq!(i64::from(advisory.wire()), wire);
            }
        }
    }
}
