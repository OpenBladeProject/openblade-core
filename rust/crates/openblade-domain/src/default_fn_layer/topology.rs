//! Managed `HasExclusiveBlade18Keyboard` and `PlatformKeyboardDevice`: which
//! keyboards Windows lists, and whether the hook may tie a key edge to the
//! laptop.
//!
//! The low-level hook's edges carry no device identity, so the layer
//! swallows an edge only while every keyboard Windows lists is the verified
//! model's own keyboard or one of the laptop's ACPI platform button
//! collections. An unreadable identity counts as unknown, which refuses.

/// Managed `MaximumRawInputDevices`.
pub const MAXIMUM_RAW_INPUT_DEVICES: u32 = 128;

/// Managed `KeyboardTopologyRole`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// The verified model's exact laptop keyboard.
    LaptopKeyboard,
    /// A built-in ACPI platform button collection, such as the Intel HID
    /// event filter. Nobody types on it.
    PlatformDevice,
    /// Any other keyboard, including USB, Bluetooth and software keyboards.
    Other,
}

/// Why the hook cannot tie an edge to the laptop (managed's reasons).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unavailable {
    /// The input session is remote or could not be verified as local.
    RemoteSession,
    /// The Raw Input device count failed or was outside the supported bounds.
    Count,
    /// The Raw Input device list failed or changed during enumeration.
    List,
    /// A keyboard identity could not be verified.
    UnverifiedKeyboard,
    /// Another keyboard is present.
    AnotherKeyboard,
    /// No laptop keyboard was found in the Raw Input device list.
    NoLaptopKeyboard,
}

/// `GetRawInputDeviceList`, as the hook reads it.
pub trait DeviceList {
    /// The device count, or `None` when the count call failed (a nonzero
    /// return).
    fn count(&mut self) -> Option<u32>;
    /// Read up to `capacity` entries: the call's return value, the number
    /// written on success and `u32::MAX` on failure.
    fn list(&mut self, capacity: u32) -> u32;
    /// Entry `index` of the last list: `None` for a device that is not a
    /// keyboard, otherwise its role, `None` when its handle is null or its
    /// identity or ancestry could not be read.
    fn keyboard(&mut self, index: u32) -> Option<Option<Role>>;
}

/// Managed `HasExclusiveBlade18Keyboard`. Remote Desktop keyboards are
/// omitted from the device list, so a confirmed local session is necessary
/// even when the list holds only the laptop.
pub fn exclusive(local_session: bool, devices: &mut impl DeviceList) -> Result<(), Unavailable> {
    if !local_session {
        return Err(Unavailable::RemoteSession);
    }
    let count = devices
        .count()
        .filter(|count| (1..=MAXIMUM_RAW_INPUT_DEVICES).contains(count))
        .ok_or(Unavailable::Count)?;
    // Success returns the number written; it can fall below the capacity when
    // a device disappears between the two calls.
    let returned = devices.list(count);
    if returned == 0 || returned > count {
        return Err(Unavailable::List);
    }
    let mut found = false;
    for index in 0..returned {
        match devices.keyboard(index) {
            None | Some(Some(Role::PlatformDevice)) => {}
            Some(Some(Role::LaptopKeyboard)) => found = true,
            Some(None) => return Err(Unavailable::UnverifiedKeyboard),
            Some(Some(Role::Other)) => return Err(Unavailable::AnotherKeyboard),
        }
    }
    if found {
        Ok(())
    } else {
        Err(Unavailable::NoLaptopKeyboard)
    }
}

/// A device instance ID taken from a Raw Input interface path, still in the
/// path's spelling: `#` separates what Configuration Manager separates with
/// `\` (managed `TryGetInstanceId`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InstanceId<'a>(&'a str);

impl InstanceId<'_> {
    /// The instance ID's characters, with `#` as `\`.
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.0.chars().map(|c| if c == '#' { '\\' } else { c })
    }
}

impl core::fmt::Display for InstanceId<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write;
        self.chars().try_for_each(|c| formatter.write_char(c))
    }
}

/// Managed `TryGetInstanceId`: `\\?\HID#INTC816&Col01#3&0&0000#{guid}` is
/// instance `HID\INTC816&Col01\3&0&0000`. Any other shape is none.
#[must_use]
pub fn instance_id(interface_path: &str) -> Option<InstanceId<'_>> {
    let path = interface_path
        .strip_prefix(r"\\?\")
        .or_else(|| interface_path.strip_prefix(r"\??\"))?;
    let class_guid = path.rfind("#{").filter(|&index| index > 0)?;
    if !path.ends_with('}') {
        return None;
    }
    let instance = &path[..class_guid];
    (instance.split(['#', '\\']).count() == 3).then_some(InstanceId(instance))
}

/// Managed `HasEnumerator`: `instance_id` starts with `enumerator\`, the
/// enumerator compared ignoring case.
fn has_enumerator(instance_id: &str, enumerator: &str) -> bool {
    instance_id.len() > enumerator.len()
        && instance_id.as_bytes()[enumerator.len()] == b'\\'
        && instance_id.as_bytes()[..enumerator.len()].eq_ignore_ascii_case(enumerator.as_bytes())
}

/// Managed `IsPlatformAncestry`: `ancestors`, starting with the keyboard's own
/// device instance, is a HID collection whose first transport ancestor,
/// skipping HID and `ButtonConverter` nodes, is an ACPI device. USB,
/// Bluetooth, PS/2, root-enumerated and software keyboards never match.
#[must_use]
pub fn is_platform_ancestry<S: AsRef<str>>(ancestors: &[S]) -> bool {
    let [own, parents @ ..] = ancestors else {
        return false;
    };
    if parents.is_empty() || !has_enumerator(own.as_ref(), "HID") {
        return false;
    }
    parents
        .iter()
        .map(AsRef::as_ref)
        .find(|ancestor| {
            !has_enumerator(ancestor, "HID") && !has_enumerator(ancestor, "ButtonConverter")
        })
        .is_some_and(|transport| has_enumerator(transport, "ACPI"))
}
