//! The closed selector-set codecs of the source-reviewed RzCommon keyboard
//! hook API (managed `RazerSnapTapDriverProtocol`). Every record names one
//! scan code of a fixed purpose set; no other scan code can be encoded.

/// The request codes of the RzCommon keyboard endpoint.
pub const NOTIFICATION: u32 = 0x8888_3018;
pub const SEND_INPUT: u32 = 0x8888_3020;
pub const SET_INPUT_HOOK: u32 = 0x8888_3024;
pub const CLEAR_INPUT_HOOK: u32 = 0x8888_302C;
pub const ENUM_INPUT_HOOK: u32 = 0x8888_3030;
pub const ENABLE_INPUT_HOOK: u32 = 0x8888_3034;

pub const HOOK_INDEX_LENGTH: usize = 0x04;
pub const OUTPUT_LENGTH: usize = 0x20;
pub const CLEAR_HOOK_LENGTH: usize = 0x20;
pub const HOOK_RECORD_LENGTH: usize = 0x124;
pub const NOTIFICATION_LENGTH: usize = 0x130;

/// `ERROR_GEN_FAILURE`: Windows' translation of the `STATUS_UNSUCCESSFUL`
/// RzCommon returns when hook enumeration passes the last record.
pub const ENUM_TERMINAL_ERROR: u32 = 31;
/// A client-side corruption bound: the vendor list has no encoded count or
/// static maximum.
pub const MAXIMUM_HOOKS: usize = 256;

const KEYBOARD_HOOK: u32 = 1;
const HOOK_NOTIFICATION: u32 = 2;

pub type HookRecord = [u8; HOOK_RECORD_LENGTH];

/// Managed `RazerKeyboardHookPurpose`: the reviewed scan-code sets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    SnapTap,
    FunctionRow,
    Combined,
}

const SNAP_TAP: [u16; 2] = [0x1E, 0x20];
const FUNCTION_ROW: [u16; 12] = [
    0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
];
const COMBINED: [u16; 14] = [
    0x1E, 0x20, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
];

impl Purpose {
    /// Managed `ScanCodes`, in hook order.
    pub fn scan_codes(self) -> &'static [u16] {
        match self {
            Self::SnapTap => &SNAP_TAP,
            Self::FunctionRow => &FUNCTION_ROW,
            Self::Combined => &COMBINED,
        }
    }

    pub fn contains(self, scan: u16) -> bool {
        self.scan_codes().contains(&scan)
    }
}

/// One key transition (managed `SnapTapKeyStroke`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stroke {
    pub scan: u16,
    pub down: bool,
}

/// Managed `EncodeHook`: none for a scan code outside `purpose`.
pub fn encode_hook(scan: u16, purpose: Purpose) -> Option<HookRecord> {
    keyboard_record(scan, true, purpose)
}

/// Managed `EncodeClearHook`.
pub fn encode_clear_hook(scan: u16, purpose: Purpose) -> Option<[u8; CLEAR_HOOK_LENGTH]> {
    keyboard_record(scan, true, purpose)
}

/// Managed `EncodeOutput`.
pub fn encode_output(stroke: Stroke, purpose: Purpose) -> Option<[u8; OUTPUT_LENGTH]> {
    keyboard_record(stroke.scan, stroke.down, purpose)
}

pub fn encode_hook_index(index: u32) -> [u8; HOOK_INDEX_LENGTH] {
    index.to_le_bytes()
}

/// Managed `EncodeHookEnabled(true)`. Disabling is not encoded: it runs the
/// driver's broad pressed-key reset, so a subscription is closed instead.
pub fn encode_hook_enabled() -> [u8; 4] {
    1u32.to_le_bytes()
}

fn keyboard_record<const LENGTH: usize>(
    scan: u16,
    down: bool,
    purpose: Purpose,
) -> Option<[u8; LENGTH]> {
    if !purpose.contains(scan) {
        return None;
    }
    let mut record = [0; LENGTH];
    record[4..8].copy_from_slice(&KEYBOARD_HOOK.to_le_bytes());
    record[10..12].copy_from_slice(&scan.to_le_bytes());
    record[12..14].copy_from_slice(&u16::from(!down).to_le_bytes());
    Some(record)
}

/// A decoded hook record (managed `RazerSnapTapHookSnapshot`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hook<'a> {
    pub hook_type: u32,
    pub scan: u16,
    record: &'a HookRecord,
}

/// Managed `TryDecodeHook`: exactly one record.
pub fn decode_hook(record: &[u8]) -> Option<Hook<'_>> {
    let record: &HookRecord = record.try_into().ok()?;
    Some(Hook {
        hook_type: u32::from_le_bytes([record[4], record[5], record[6], record[7]]),
        scan: u16::from_le_bytes([record[10], record[11]]),
        record,
    })
}

impl Hook<'_> {
    /// Managed `IsPurposeHook`: a keyboard hook of a scan code in `purpose`.
    pub fn is_purpose(&self, purpose: Purpose) -> bool {
        self.hook_type == KEYBOARD_HOOK && purpose.contains(self.scan)
    }

    /// Managed `IsOwnedHook`: byte for byte the record this purpose sets.
    pub fn is_owned(&self, purpose: Purpose) -> bool {
        self.is_purpose(purpose) && encode_hook(self.scan, purpose).as_ref() == Some(self.record)
    }
}

/// Managed `RazerSnapTapInputDecodeResult` with its stroke.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Decoded(Stroke),
    /// Another notification kind.
    Ignored,
    /// A hook notification this subscription cannot have asked for.
    Malformed,
}

/// Managed `DecodeInput`. A scan code outside `purpose` is malformed: one
/// worker owns the selected union, so another selector is an unexpected
/// global hook whose input must not be discarded silently.
pub fn decode_input(notification: &[u8], purpose: Purpose) -> Input {
    let Ok(notification) = <&[u8; NOTIFICATION_LENGTH]>::try_from(notification) else {
        return Input::Malformed;
    };
    let word = |offset: usize| {
        u32::from_le_bytes([
            notification[offset],
            notification[offset + 1],
            notification[offset + 2],
            notification[offset + 3],
        ])
    };
    let half = |offset: usize| u16::from_le_bytes([notification[offset], notification[offset + 1]]);
    if word(8) != HOOK_NOTIFICATION {
        return Input::Ignored;
    }
    let (hook_type, scan, flags) = (word(16), half(22), half(24));
    if hook_type != KEYBOARD_HOOK || flags > 1 || !purpose.contains(scan) {
        return Input::Malformed;
    }
    Input::Decoded(Stroke {
        scan,
        down: flags == 0,
    })
}
