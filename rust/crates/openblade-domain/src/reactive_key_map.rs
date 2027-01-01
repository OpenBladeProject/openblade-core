//! Key-triggered lighting input: which keyboard matrix slot a Windows key make
//! code lights, and which Raw Input device is a laptop's own keyboard.
//!
//! This is managed `ReactiveKeyboardInput.cs` as pure functions: `slot` is
//! `ReactiveRawKeyboardInput.TryCreatePulses` for one exact model and the
//! tables are `Rz09_0581ReactiveKeyMap` and `Rz09_0528ReactiveKeyMap`;
//! `from_device_path` is `RazerBladeReactiveInputDevice.ClassifyPath` and
//! `from_model_number` is `ClassifyModel`. Only a scan code crosses this
//! boundary, never translated text, a virtual key or the application, and only
//! the key-make of an exact internal keyboard maps to a slot.
//!
//! The Agent selects the table by the model the Service verified, never by a
//! test on the model in the role (`served`). A table exists for every model
//! managed maps, but only the models whose lighting the native Service
//! serves are selectable; the others wait for that admission.
//! `tools/openblade-windows-host/tests/data/reactive-key-map-vectors.json`
//! records managed's result for every make code and the flag bits, and the
//! domain tests replay it.

/// `RAWKEYBOARD.Flags`: the key is released (`RI_KEY_BREAK`).
const BREAK: u16 = 0x0001;
/// `RAWKEYBOARD.Flags`: the scan code has the `E0` prefix (`RI_KEY_E0`).
const E0: u16 = 0x0002;
/// `RAWKEYBOARD.Flags`: the scan code has the `E1` prefix (`RI_KEY_E1`).
const E1: u16 = 0x0004;

/// The Windows standard scan codes both tables share, and the slot of each.
const STANDARD: &[(u16, u8)] = &[
    (0x01, 1), // Escape
    (0x3B, 2), // F1
    (0x3C, 3),
    (0x3D, 4),
    (0x3E, 5),
    (0x3F, 6),
    (0x40, 7),
    (0x41, 8),
    (0x42, 9),
    (0x43, 10),
    (0x44, 11), // F10
    (0x57, 12), // F11
    (0x58, 13), // F12
    (0x29, 18), // `
    (0x02, 19), // 1
    (0x03, 20),
    (0x04, 21),
    (0x05, 22),
    (0x06, 23),
    (0x07, 24),
    (0x08, 25),
    (0x09, 26),
    (0x0A, 27), // 9
    (0x0B, 28), // 0
    (0x0C, 29), // -
    (0x0D, 30), // =
    (0x0E, 32), // Backspace
    (0x0F, 35), // Tab
    (0x10, 36), // Q
    (0x11, 37),
    (0x12, 38),
    (0x13, 39),
    (0x14, 40),
    (0x15, 41),
    (0x16, 42),
    (0x17, 43),
    (0x18, 44),
    (0x19, 45), // P
    (0x1A, 46), // [
    (0x1B, 47), // ]
    (0x2B, 49), // \
    (0x3A, 52), // Caps Lock
    (0x1E, 53), // A
    (0x1F, 54),
    (0x20, 55),
    (0x21, 56),
    (0x22, 57),
    (0x23, 58),
    (0x24, 59), // J
    (0x25, 60),
    (0x26, 61), // L
    (0x27, 62), // ;
    (0x28, 63), // '
    (0x1C, 66), // Enter
    (0x2A, 69), // Left Shift
    (0x2C, 71), // Z
    (0x2D, 72),
    (0x2E, 73),
    (0x2F, 74),
    (0x30, 75),
    (0x31, 76),
    (0x32, 77), // M
    (0x33, 78), // ,
    (0x34, 79), // .
    (0x35, 80), // /
    (0x36, 83), // Right Shift
    (0x1D, 86), // Left Ctrl
    (0x38, 90), // Left Alt
];

/// The `E0` scan codes of the RZ09-0581.
const EXTENDED_0581: &[(u16, u8)] = &[
    (0x53, 15),  // Delete
    (0x5B, 88),  // Left Windows
    (0x38, 94),  // Right Alt
    (0x1D, 96),  // Right Ctrl
    (0x4B, 97),  // Left Arrow
    (0x48, 98),  // Up Arrow
    (0x4D, 99),  // Right Arrow
    (0x50, 100), // Down Arrow
];

/// The `E0` scan codes of the RZ09-0528: its geometry adds Insert, Page Up and
/// Page Down and puts Right Alt at slot 91.
const EXTENDED_0528: &[(u16, u8)] = &[
    (0x52, 14),  // Insert
    (0x53, 15),  // Delete
    (0x49, 33),  // Page Up
    (0x51, 50),  // Page Down
    (0x5B, 88),  // Left Windows
    (0x38, 91),  // Right Alt
    (0x1D, 96),  // Right Ctrl
    (0x4B, 97),  // Left Arrow
    (0x48, 98),  // Up Arrow
    (0x4D, 99),  // Right Arrow
    (0x50, 100), // Down Arrow
];

/// Managed `Blade16RegionalInputMap`: the regional keys of the Blade 16
/// descriptors, plain scan codes only.
const REGIONAL: &[(u16, u8)] = &[
    (0x56, 70), // HID 64: OEM102
    (0x73, 82), // HID 87: Ro
    (0x70, 64), // HID 88: Katakana/Hiragana
    (0x7D, 31), // HID 89: Yen
    (0x79, 93), // HID 8A: Convert
    (0x7B, 48), // HID 8B: Non-convert
];

/// The scan code of Fn+F12 (Print Screen) when Windows translates the second
/// report to `E0 37`. Only its F12 half is mapped, so Fn is not pulsed twice.
const PRINT_SCREEN: u16 = 0x37;
const F12_0581: u8 = 13;

/// The laptops whose own keyboard managed maps to slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyboardModel {
    Rz09_0581,
    Rz09_0528,
}

/// The models whose key-triggered lighting the native Service serves. The
/// RZ09-0528 table is ported and replayed against managed, but it is not
/// selectable until the Service admits that model's lighting.
const SERVED: &[KeyboardModel] = &[KeyboardModel::Rz09_0581];

impl KeyboardModel {
    /// Managed `RazerBladeReactiveInputDevice.ClassifyModel`, for the two
    /// models with a table.
    pub fn from_model_number(model_number: &str) -> Option<Self> {
        match model_number {
            "RZ09-0581" => Some(Self::Rz09_0581),
            "RZ09-0528" => Some(Self::Rz09_0528),
            _ => None,
        }
    }

    /// The model the native Service serves key-triggered lighting for, from
    /// the model number the Service verified.
    pub fn served(model_number: &str) -> Option<Self> {
        Self::from_model_number(model_number).filter(|model| SERVED.contains(model))
    }

    /// Managed `RazerBladeReactiveInputDevice.ClassifyPath`: the model whose
    /// internal keyboard collection a Raw Input device name is, or `None` for
    /// every other device, another laptop's keyboard included.
    pub fn from_device_path(path: &str) -> Option<Self> {
        if path.trim().is_empty() {
            return None;
        }
        // Managed tests these first and answers another model, or none, for them.
        if [
            "VID_1532&PID_02C7",
            "VID_1532&PID_02C5",
            "VID_1532&PID_02A0",
        ]
        .iter()
        .any(|identity| has_identity(path, identity))
        {
            return None;
        }
        // The vendor interface collections of the keyboard are not the keyboard.
        find_ignore_case(path, "&MI_01")?;
        if has_identity(path, "VID_1532&PID_02E0") {
            Some(Self::Rz09_0581)
        } else if has_identity(path, "VID_1532&PID_02C6") {
            Some(Self::Rz09_0528)
        } else {
            None
        }
    }

    /// Managed `ReactiveRawKeyboardInput.TryCreatePulses`: the matrix slot a
    /// key-make lights. A key-release, an `E1` sequence and a zero make code
    /// map to nothing. `flags` is `RAWKEYBOARD.Flags`; only its break, `E0` and
    /// `E1` bits are read.
    pub fn slot(self, make_code: u16, flags: u16) -> Option<u8> {
        if make_code == 0 || flags & (BREAK | E1) != 0 {
            return None;
        }
        let extended = flags & E0 != 0;
        if self == Self::Rz09_0581 && extended && make_code == PRINT_SCREEN {
            return Some(F12_0581);
        }
        if !extended && let Some(slot) = lookup(REGIONAL, make_code) {
            return Some(slot);
        }
        lookup(
            match (extended, self) {
                (false, _) => STANDARD,
                (true, Self::Rz09_0581) => EXTENDED_0581,
                (true, Self::Rz09_0528) => EXTENDED_0528,
            },
            make_code,
        )
    }
}

fn lookup(table: &[(u16, u8)], make_code: u16) -> Option<u8> {
    table
        .iter()
        .find_map(|&(code, slot)| (code == make_code).then_some(slot))
}

/// `string.IndexOf(value, StringComparison.OrdinalIgnoreCase)` for an ASCII
/// `value`, as a byte offset: every other character of the path is non-ASCII
/// and cannot match.
fn find_ignore_case(path: &str, value: &str) -> Option<usize> {
    path.as_bytes()
        .windows(value.len())
        .position(|window| window.eq_ignore_ascii_case(value.as_bytes()))
}

/// Managed `HasIdentity`: the first occurrence of `identity` ends the path or
/// is followed by a field, hub or path separator, so a longer product ID is
/// not the product.
fn has_identity(path: &str, identity: &str) -> bool {
    let Some(index) = find_ignore_case(path, identity) else {
        return false;
    };
    path.as_bytes()
        .get(index + identity.len())
        .is_none_or(|next| matches!(next, b'&' | b'#' | b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS: [KeyboardModel; 2] = [KeyboardModel::Rz09_0581, KeyboardModel::Rz09_0528];

    #[test]
    fn every_table_is_unique_and_inside_the_matrix() {
        for table in [STANDARD, EXTENDED_0581, EXTENDED_0528, REGIONAL] {
            for (index, &(code, slot)) in table.iter().enumerate() {
                assert!((1..=0xFF).contains(&code));
                // `ReactiveKeyPulse.MaximumMatrixSlot`.
                assert!((1..=113).contains(&slot));
                assert!(table[..index].iter().all(|&(earlier, _)| earlier != code));
            }
        }
        // A scan code is one slot for plain keys, whichever table names it.
        for &(code, _) in REGIONAL {
            assert!(lookup(STANDARD, code).is_none());
        }
    }

    #[test]
    fn the_models_differ_exactly_where_managed_tables_differ() {
        let differs = |flags| {
            (0..=0xFF_u16)
                .filter(|&code| {
                    KeyboardModel::Rz09_0581.slot(code, flags)
                        != KeyboardModel::Rz09_0528.slot(code, flags)
                })
                .count()
        };
        assert_eq!(differs(0), 0);
        // Insert, Page Up, Page Down, Right Alt and Fn+F12.
        assert_eq!(differs(E0), 5);
    }

    #[test]
    fn a_release_an_e1_sequence_and_a_zero_make_code_map_to_nothing() {
        for model in MODELS {
            assert_eq!(model.slot(0x1E, 0), Some(53));
            assert_eq!(model.slot(0x1E, BREAK), None);
            assert_eq!(model.slot(0x1E, E1), None);
            assert_eq!(model.slot(0x1E, E0 | BREAK), None);
            assert_eq!(model.slot(0, 0), None);
            assert_eq!(model.slot(0, E0), None);
        }
    }

    #[test]
    fn only_the_break_e0_and_e1_bits_are_read() {
        for model in MODELS {
            for flags in [0x08, 0x10, 0x18, 0xFFF8] {
                assert_eq!(model.slot(0x1E, flags), model.slot(0x1E, 0));
                assert_eq!(model.slot(0x4B, flags | E0), model.slot(0x4B, E0));
            }
        }
    }

    #[test]
    fn fn_f12_maps_its_f12_half_on_the_rz09_0581_only() {
        assert_eq!(KeyboardModel::Rz09_0581.slot(0x37, E0), Some(13));
        assert_eq!(KeyboardModel::Rz09_0528.slot(0x37, E0), None);
        // The plain 0x37 is the keypad multiply key, which no table names.
        assert_eq!(KeyboardModel::Rz09_0581.slot(0x37, 0), None);
    }

    #[test]
    fn the_regional_keys_are_plain_scan_codes() {
        for model in MODELS {
            assert_eq!(model.slot(0x56, 0), Some(70));
            assert_eq!(model.slot(0x56, E0), None);
        }
    }

    #[test]
    fn only_the_rz09_0581_is_served_until_the_service_admits_the_other() {
        assert_eq!(
            KeyboardModel::served("RZ09-0581"),
            Some(KeyboardModel::Rz09_0581)
        );
        assert_eq!(KeyboardModel::served("RZ09-0528"), None);
        assert_eq!(
            KeyboardModel::from_model_number("RZ09-0528"),
            Some(KeyboardModel::Rz09_0528)
        );
        for model in ["rz09-0581", "RZ09-0581 ", "RZ09-0529", "RZ09-0484", ""] {
            assert_eq!(KeyboardModel::served(model), None);
        }
    }
}
