//! The exact models of the reviewed shared Razer keyboard-hook contract
//! (managed `RazerSnapTapDriverProfiles` at d6b003ca), and the identities
//! each derives. A profile admits no driver, keyboard collection or other
//! capability by itself: each entry needs its own signed filter and topology
//! review (docs/snap-tap-driver-review.md), and sharing RzCommon alone does
//! not establish a model's hook forwarding.

/// Managed `RazerSnapTapDriverProfile`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub product_name: &'static str,
    /// The keyboard's USB product id, upper-case hex.
    pub product_id: &'static str,
    pub automatic_installation_available: bool,
    pub physically_validated: bool,
}

/// Managed `RazerSnapTapDriverProfiles.All`, in its order.
pub const PROFILES: [Profile; 7] = [
    profile("Blade 16 - RZ09-0581", "02E0", true),
    profile("Blade 16 - RZ09-0528", "02C6", false),
    profile("Blade 16 - RZ09-0483", "029F", false),
    profile("Blade 14 - RZ09-0482", "029D", false),
    profile("Blade 14 - RZ09-0530", "02C5", false),
    profile(
        "Blade 15 Base Model (Early 2020) - RZ09-0328",
        "0255",
        false,
    ),
    profile("Blade 18 - RZ09-0484", "02A0", false),
];

const fn profile(
    product_name: &'static str,
    product_id: &'static str,
    physically_validated: bool,
) -> Profile {
    Profile {
        product_name,
        product_id,
        automatic_installation_available: true,
        physically_validated,
    }
}

/// Managed `RazerSnapTapDriverProfiles.Find`: both manufacturers exactly
/// `Razer`, both product names equal, and one profile of that exact name.
pub fn find(
    bios_manufacturer: Option<&str>,
    bios_product: Option<&str>,
    system_manufacturer: Option<&str>,
    system_product: Option<&str>,
) -> Option<&'static Profile> {
    if bios_manufacturer != Some("Razer")
        || system_manufacturer != Some("Razer")
        || bios_product != system_product
    {
        return None;
    }
    let product = bios_product?;
    PROFILES
        .iter()
        .find(|profile| profile.product_name == product)
}

impl Profile {
    /// The model's keyboard filter service, `RzDev_{id}` in lower case.
    pub fn device_service(&self) -> String {
        format!("RzDev_{}", self.product_id.to_ascii_lowercase())
    }

    pub fn device_file_name(&self) -> String {
        self.device_service() + ".sys"
    }

    pub fn control_instance_prefix(&self) -> String {
        format!(r"RZCONTROL\VID_1532&PID_{}&MI_00\", self.product_id)
    }

    pub fn control_ancestor_prefix(&self) -> String {
        format!(r"USB\VID_1532&PID_{}&MI_02\", self.product_id)
    }

    pub fn keyboard_hardware_id(&self) -> String {
        format!(r"HID\VID_1532&PID_{}&MI_01&COL01", self.product_id)
    }

    pub fn keyboard_instance_prefix(&self) -> String {
        self.keyboard_hardware_id() + r"\"
    }

    pub fn keyboard_ancestor_prefix(&self) -> String {
        format!(r"USB\VID_1532&PID_{}&MI_01\", self.product_id)
    }
}
