//! Managed `SynapseDefaultFnLayerCatalog` and `SynapseRazerKeyReport`: the
//! exact-model default Fn layers, each backed by that model's own pinned
//! Synapse product sources in
//! evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json.
//! An uncatalogued model has no layer; no model borrows another's
//! assignments, product ID or report geometry.

/// Managed `SynapseDefaultFnShortcuts`: the groups of a product's default
/// assignments that OpenBlade implements, with managed's flag values.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Shortcuts(u8);

impl Shortcuts {
    pub const NONE: Self = Self(0);
    /// Fn+F1 through Fn+F12.
    pub const FUNCTION_ROW: Self = Self(1);
    /// Fn+Up, Left, Down, Right: Page Up, Home, Page Down, End.
    pub const NAVIGATION: Self = Self(1 << 1);
    /// Fn+Delete: Insert.
    pub const INSERT: Self = Self(1 << 2);
    /// Fn+P: next performance mode.
    pub const PERFORMANCE: Self = Self(1 << 3);
    /// Fn+R: next fixed display refresh rate.
    pub const REFRESH_RATE: Self = Self(1 << 4);
    /// Fn+T: touchpad toggle.
    pub const TOUCHPAD: Self = Self(1 << 5);

    pub const LEGACY: Self = Self(Self::FUNCTION_ROW.0 | Self::NAVIGATION.0);
    pub const LEGACY_WITH_INSERT: Self = Self(Self::LEGACY.0 | Self::INSERT.0);
    pub const MODERN: Self = Self(
        Self::LEGACY_WITH_INSERT.0 | Self::PERFORMANCE.0 | Self::REFRESH_RATE.0 | Self::TOUCHPAD.0,
    );
    /// Products 710 and 736: keyboard Driver mode owns their function row,
    /// and they assign no Fn+Delete.
    pub const DRIVER_MODE: Self =
        Self(Self::NAVIGATION.0 | Self::PERFORMANCE.0 | Self::REFRESH_RATE.0 | Self::TOUCHPAD.0);

    /// The flags as managed's enum value.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Managed `SynapseDefaultFnLayerProfile.Allows`: every flag of `group`.
    #[must_use]
    pub const fn contains(self, group: Self) -> bool {
        self.0 & group.0 == group.0
    }
}

/// Managed `SynapseDefaultFnLayerProfile`.
#[derive(Debug, Eq, PartialEq)]
pub struct Profile {
    /// The exact admitted model number.
    pub model_number: &'static str,
    /// The exact Razer USB product ID of the laptop keyboard, upper case.
    pub usb_product_id: &'static str,
    /// The Synapse product whose pinned sources define the layer.
    pub synapse_product_id: u16,
    /// That product's default assignments OpenBlade implements.
    pub shortcuts: Shortcuts,
    /// An exact report length established for this model, or none when only
    /// Synapse's length-independent parser is pinned.
    pub report_length: Option<u8>,
    /// Keyboard Driver mode owns this model's function row: the layer leaves
    /// Fn+F1-F12 to the function-row backend, requires confirmed Driver mode,
    /// and shares report 4 with the model's own decoders.
    pub driver_mode_owns_function_row: bool,
}

impl Profile {
    const fn new(
        model_number: &'static str,
        usb_product_id: &'static str,
        synapse_product_id: u16,
        shortcuts: Shortcuts,
    ) -> Self {
        Self {
            model_number,
            usb_product_id,
            synapse_product_id,
            shortcuts,
            report_length: None,
            driver_mode_owns_function_row: false,
        }
    }

    const fn driver_mode(self) -> Self {
        Self {
            driver_mode_owns_function_row: true,
            ..self
        }
    }

    const fn report_length(self, length: u8) -> Self {
        Self {
            report_length: Some(length),
            ..self
        }
    }

    #[must_use]
    pub const fn allows(&self, group: Shortcuts) -> bool {
        self.shortcuts.contains(group)
    }

    /// Managed `AcceptsReportLength`.
    #[must_use]
    pub const fn accepts_report_length(&self, length: usize) -> bool {
        match self.report_length {
            Some(exact) => length == exact as usize,
            None => length >= 2 && length <= MAXIMUM_REPORT_LENGTH,
        }
    }
}

/// Managed `SynapseRazerKeyReport.ReportId`: `razerKeyReportID`.
pub const REPORT_ID: u8 = 0x04;
/// Managed `SynapseRazerKeyReport.MaximumLength`.
pub const MAXIMUM_REPORT_LENGTH: usize = 64;
const FUNCTION_KEY_ID: u8 = 0x0A;
const ALTERNATE_FUNCTION_KEY_ID: u8 = 0x0B;

/// Managed `SynapseRazerKeyReport.IsFunctionHeld`: a report-4 snapshot of 2 to
/// 64 bytes whose key IDs, in any slot, hold 0x0A or 0x0B.
#[must_use]
pub fn is_function_held(report: &[u8]) -> bool {
    match report {
        [REPORT_ID, keys @ ..] if report.len() >= 2 && report.len() <= MAXIMUM_REPORT_LENGTH => {
            keys.contains(&FUNCTION_KEY_ID) || keys.contains(&ALTERNATE_FUNCTION_KEY_ID)
        }
        _ => false,
    }
}

/// Every catalogued profile, in managed order.
pub const PROFILES: [Profile; 25] = [
    Profile::new("RZ09-0287", "0234", 564, Shortcuts::LEGACY),
    Profile::new("RZ09-0301", "0245", 581, Shortcuts::LEGACY),
    Profile::new("RZ09-0300", "0246", 582, Shortcuts::LEGACY),
    Profile::new("RZ09-0313", "024B", 587, Shortcuts::LEGACY),
    Profile::new("RZ09-0314", "024C", 588, Shortcuts::LEGACY),
    Profile::new("RZ09-0330", "0253", 595, Shortcuts::LEGACY),
    Profile::new("RZ09-0328", "0255", 597, Shortcuts::LEGACY),
    Profile::new("RZ09-0351", "0268", 616, Shortcuts::LEGACY),
    Profile::new("RZ09-0369", "026F", 623, Shortcuts::LEGACY),
    Profile::new("RZ09-0370", "0270", 624, Shortcuts::LEGACY_WITH_INSERT),
    Profile::new("RZ09-0409", "0276", 630, Shortcuts::LEGACY_WITH_INSERT),
    Profile::new("RZ09-0406", "0279", 633, Shortcuts::LEGACY),
    Profile::new("RZ09-0421", "028A", 650, Shortcuts::MODERN),
    Profile::new("RZ09-0423", "028B", 651, Shortcuts::MODERN),
    Profile::new("RZ09-0427", "028C", 652, Shortcuts::MODERN),
    Profile::new("RZ09-0482", "029D", 669, Shortcuts::MODERN),
    Profile::new("RZ09-0483", "029F", 671, Shortcuts::MODERN),
    // The pinned native-decoder review established fifteen key slots.
    Profile::new("RZ09-0484", "02A0", 672, Shortcuts::MODERN).report_length(16),
    Profile::new("RZ09-0508", "02B6", 694, Shortcuts::MODERN),
    Profile::new("RZ09-0510", "02B7", 695, Shortcuts::MODERN),
    Profile::new("RZ09-0509", "02B8", 696, Shortcuts::MODERN),
    Profile::new("RZ09-0530", "02C5", 709, Shortcuts::MODERN),
    Profile::new("RZ09-0528", "02C6", 710, Shortcuts::DRIVER_MODE).driver_mode(),
    Profile::new(
        "RZ09-0529",
        "02C7",
        711,
        Shortcuts::MODERN.without(Shortcuts::INSERT),
    ),
    Profile::new("RZ09-0581", "02E0", 736, Shortcuts::DRIVER_MODE).driver_mode(),
];

/// Managed `RazerBladeModelCatalog.DistinctProductSkuPrefixes`: full SKUs that
/// begin with a catalogued model number but name a different product. The
/// Blade 15 Studio Edition (RZ09-03135) shares RZ09-0313's number and BIOS.
/// The host pins this copy against the frozen model inventory that its
/// `catalog_model` reads, and the managed recorder pins `find` over it.
pub const DISTINCT_PRODUCT_SKU_PREFIXES: [&str; 1] = ["RZ09-03135"];

/// Managed `SynapseDefaultFnLayerCatalog.Find`: the model number trimmed and
/// matched by prefix, ignoring ASCII case, as `RazerBladeModelCatalog.Find`
/// normalizes it, unless it starts with a distinct product SKU prefix, then
/// bound to that exact profile. Every admitted model has a profile and every
/// profile is an admitted model, which the managed recorder pins.
#[must_use]
pub fn find(model_number: Option<&str>) -> Option<&'static Profile> {
    let candidate = model_number?.trim().as_bytes();
    let starts_with = |prefix: &str| {
        candidate
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
    };
    if DISTINCT_PRODUCT_SKU_PREFIXES
        .iter()
        .any(|prefix| starts_with(prefix))
    {
        return None;
    }
    PROFILES
        .iter()
        .find(|profile| starts_with(profile.model_number))
}

/// Managed `FindByUsbProductId`: the profile whose laptop keyboard is this USB
/// product. Its report 4 belongs to the layer even before status verifies the
/// model, so it must never reach another model's decoder.
#[must_use]
pub fn find_by_usb_product_id(product_id: &str) -> Option<&'static Profile> {
    PROFILES
        .iter()
        .find(|profile| profile.usb_product_id.eq_ignore_ascii_case(product_id))
}

/// The upper-case four hex digits of a Razer USB product ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductId([u8; 4]);

impl ProductId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only ASCII hex digits are ever stored.
        core::str::from_utf8(&self.0).unwrap_or_default()
    }
}

const RAZER_VENDOR_IDENTITY: &[u8] = b"VID_1532&PID_";

/// Managed `TryReadRazerProductId`: a device path names exactly one Razer
/// product (`VID_1532&PID_` once, ignoring ASCII case), followed by four hex
/// digits and then the end, `&`, `#` or `\`.
#[must_use]
pub fn read_razer_product_id(path: &str) -> Option<ProductId> {
    let bytes = path.as_bytes();
    let mut matches = bytes
        .windows(RAZER_VENDOR_IDENTITY.len())
        .enumerate()
        .filter(|(_, window)| window.eq_ignore_ascii_case(RAZER_VENDOR_IDENTITY))
        .map(|(index, _)| index);
    let start = matches.next()? + RAZER_VENDOR_IDENTITY.len();
    if matches.next().is_some() {
        return None;
    }
    let digits = bytes.get(start..start + 4)?;
    if !digits.iter().all(u8::is_ascii_hexdigit)
        || bytes
            .get(start + 4)
            .is_some_and(|next| !matches!(next, b'&' | b'#' | b'\\'))
    {
        return None;
    }
    let mut id = [0; 4];
    for (slot, digit) in id.iter_mut().zip(digits) {
        *slot = digit.to_ascii_uppercase();
    }
    Some(ProductId(id))
}

/// Managed `IsProfileDevicePath`: the path names exactly this profile's Razer
/// USB product. Every collection and interface of that product is the laptop
/// keyboard; Synapse's report-ID map is device-wide.
#[must_use]
pub fn is_profile_device_path(path: &str, profile: Option<&Profile>) -> bool {
    profile.is_some_and(|profile| {
        read_razer_product_id(path).is_some_and(|id| id.as_str() == profile.usb_product_id)
    })
}
