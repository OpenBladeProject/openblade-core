//! Deterministic special-key decisions of the Windows session host: managed
//! `SpecialKeyShortcutParser`, `SpecialKeyKeyboardSuppressionState`,
//! `SpecialKeyRawKeyboardState` and the Fn-layer HID decoders of
//! `SpecialKeyRawInput.cs`.
//!
//! Everything here is a pure function of its arguments and of the state the
//! caller keeps. The host owns the hook, the Raw Input registration, the
//! binding file and every Service request.

use crate::function_row::Device;

/// Managed `SpecialKeySlot`: the five keys left of the touchpad.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    M1,
    M2,
    M3,
    M4,
    M5,
}

/// The number of slots, and the length of every per-slot array.
pub const SLOT_COUNT: usize = 5;

impl Slot {
    pub const ALL: [Self; SLOT_COUNT] = [Self::M1, Self::M2, Self::M3, Self::M4, Self::M5];

    pub const fn index(self) -> usize {
        self as usize
    }

    /// The managed `SpecialKeySlotSet` flag of this slot.
    pub const fn flag(self) -> u8 {
        1 << self as u8
    }
}

/// Managed `SpecialKeyActionKind`, in its declaration order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionKind {
    Default,
    Disabled,
    KeyboardShortcut,
    MouseLeftClick,
    MouseRightClick,
    MouseMiddleClick,
    MouseBack,
    MouseForward,
    MouseDoubleClick,
    MouseScrollUp,
    MouseScrollDown,
    MediaPreviousTrack,
    MediaPlayPause,
    MediaNextTrack,
    VolumeMute,
    VolumeDown,
    VolumeUp,
    MicrophoneMute,
    LaunchApplication,
    OpenWebsite,
    TypeText,
    CyclePowerMode,
    ToggleGamingMode,
    CycleLightingEffect,
}

impl ActionKind {
    /// Every kind, in managed's declaration order, so a kind's wire value is
    /// its index.
    pub const ALL: [Self; 24] = [
        Self::Default,
        Self::Disabled,
        Self::KeyboardShortcut,
        Self::MouseLeftClick,
        Self::MouseRightClick,
        Self::MouseMiddleClick,
        Self::MouseBack,
        Self::MouseForward,
        Self::MouseDoubleClick,
        Self::MouseScrollUp,
        Self::MouseScrollDown,
        Self::MediaPreviousTrack,
        Self::MediaPlayPause,
        Self::MediaNextTrack,
        Self::VolumeMute,
        Self::VolumeDown,
        Self::VolumeUp,
        Self::MicrophoneMute,
        Self::LaunchApplication,
        Self::OpenWebsite,
        Self::TypeText,
        Self::CyclePowerMode,
        Self::ToggleGamingMode,
        Self::CycleLightingEffect,
    ];

    /// The managed enum member name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Disabled => "Disabled",
            Self::KeyboardShortcut => "KeyboardShortcut",
            Self::MouseLeftClick => "MouseLeftClick",
            Self::MouseRightClick => "MouseRightClick",
            Self::MouseMiddleClick => "MouseMiddleClick",
            Self::MouseBack => "MouseBack",
            Self::MouseForward => "MouseForward",
            Self::MouseDoubleClick => "MouseDoubleClick",
            Self::MouseScrollUp => "MouseScrollUp",
            Self::MouseScrollDown => "MouseScrollDown",
            Self::MediaPreviousTrack => "MediaPreviousTrack",
            Self::MediaPlayPause => "MediaPlayPause",
            Self::MediaNextTrack => "MediaNextTrack",
            Self::VolumeMute => "VolumeMute",
            Self::VolumeDown => "VolumeDown",
            Self::VolumeUp => "VolumeUp",
            Self::MicrophoneMute => "MicrophoneMute",
            Self::LaunchApplication => "LaunchApplication",
            Self::OpenWebsite => "OpenWebsite",
            Self::TypeText => "TypeText",
            Self::CyclePowerMode => "CyclePowerMode",
            Self::ToggleGamingMode => "ToggleGamingMode",
            Self::CycleLightingEffect => "CycleLightingEffect",
        }
    }

    /// Managed `SpecialKeyBindingDefaults.RequiresValue`.
    pub const fn requires_value(self) -> bool {
        matches!(
            self,
            Self::KeyboardShortcut | Self::LaunchApplication | Self::OpenWebsite | Self::TypeText
        )
    }
}

/// Managed `RazerBladeSpecialKeyRawHidInput` and `SupportsDevice` serve these
/// exact models only; every other device passes its keys through.
pub const fn supports_device(device: Option<Device>) -> bool {
    matches!(device, Some(Device::Rz09_0581 | Device::Rz09_0528))
}

/// A parsed shortcut: managed's `(Key, Modifiers)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shortcut {
    pub key: u16,
    modifiers: [u16; MAX_MODIFIERS],
    count: u8,
}

impl Shortcut {
    /// The distinct modifiers, in the order the text names them.
    pub fn modifiers(&self) -> &[u16] {
        &self.modifiers[..usize::from(self.count)]
    }
}

/// Why a shortcut text is refused. Managed names each reason in a message the
/// tray shows; the Agent only needs to know that it is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShortcutError {
    /// No token, or more than five.
    Format,
    UnknownModifier,
    UnknownKey,
    /// The key token is itself a modifier.
    NoKey,
}

const MAX_TOKENS: usize = 5;
const MAX_MODIFIERS: usize = 4;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LWIN: u16 = 0x5B;
const VK_F1_MINUS_ONE: u16 = 0x6F;

/// .NET `char.IsWhiteSpace`: Unicode `White_Space`. U+001C..U+001F are not white
/// space to .NET (recorded: a shortcut wrapped in them is refused).
fn is_white_space(character: char) -> bool {
    character.is_whitespace()
}

/// .NET `char.ToUpperInvariant`: the simple upper-case mapping, which is the
/// character itself when Unicode maps it to more than one (German sharp s).
/// It folds U+017F to ASCII `S`; the invariant culture leaves the dotless i
/// U+0131 alone (recorded), unlike the Turkish culture.
fn fold(character: char) -> char {
    if character == '\u{131}' {
        return character;
    }
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

/// Managed compares a token with `ToUpperInvariant()`; `word` is upper case.
fn is_word(token: &str, word: &str) -> bool {
    token.chars().map(fold).eq(word.chars())
}

/// Managed `SpecialKeyShortcutParser.Parse`.
pub fn parse_shortcut(text: &str) -> Result<Shortcut, ShortcutError> {
    // `Split('+', RemoveEmptyEntries | TrimEntries)`: trim first, then drop
    // what is empty.
    let mut tokens = [""; MAX_TOKENS];
    let mut count = 0;
    for token in text
        .split('+')
        .map(|token| token.trim_matches(is_white_space))
        .filter(|token| !token.is_empty())
    {
        if count == MAX_TOKENS {
            return Err(ShortcutError::Format);
        }
        tokens[count] = token;
        count += 1;
    }
    let Some((key_token, modifier_tokens)) = tokens[..count].split_last() else {
        return Err(ShortcutError::Format);
    };
    let mut shortcut = Shortcut {
        key: 0,
        modifiers: [0; MAX_MODIFIERS],
        count: 0,
    };
    for token in modifier_tokens {
        let modifier = if is_word(token, "CTRL") || is_word(token, "CONTROL") {
            VK_CONTROL
        } else if is_word(token, "SHIFT") {
            VK_SHIFT
        } else if is_word(token, "ALT") {
            VK_MENU
        } else if is_word(token, "WIN") || is_word(token, "WINDOWS") {
            VK_LWIN
        } else {
            return Err(ShortcutError::UnknownModifier);
        };
        if !shortcut.modifiers().contains(&modifier) {
            shortcut.modifiers[usize::from(shortcut.count)] = modifier;
            shortcut.count += 1;
        }
    }
    shortcut.key = parse_key(key_token)?;
    if shortcut.modifiers().contains(&shortcut.key) {
        return Err(ShortcutError::NoKey);
    }
    Ok(shortcut)
}

fn parse_key(token: &str) -> Result<u16, ShortcutError> {
    let units = token.encode_utf16().count();
    if units == 1
        && let Some(character) = token.chars().next().map(fold)
        && (character.is_ascii_uppercase() || character.is_ascii_digit())
    {
        return Ok(u16::from(character as u8));
    }
    if matches!(units, 2 | 3)
        && let Some(rest) = token.strip_prefix('F').or_else(|| token.strip_prefix('f'))
        && let Some(function) = parse_integer(rest)
        && (1..=24).contains(&function)
    {
        return Ok(VK_F1_MINUS_ONE + function as u16);
    }
    named_key(token).ok_or(ShortcutError::UnknownKey)
}

/// .NET `int.TryParse(text, out value)` on the invariant-like current culture
/// (`NumberStyles.Integer`): leading and trailing white space, one sign, ASCII
/// digits, and NULs after the number, which .NET ignores. The text is at most
/// two characters long, so no overflow is possible.
fn parse_integer(text: &str) -> Option<i32> {
    let text = text.trim_end_matches('\0');
    let is_space = |c: char| matches!(c, '\t'..='\r' | ' ');
    let text = text.trim_matches(is_space);
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: i32 = digits.parse().ok()?;
    Some(if negative { -value } else { value })
}

fn named_key(token: &str) -> Option<u16> {
    // `token.Replace(" ", "")`, looked up with OrdinalIgnoreCase, which folds
    // ASCII only (recorded: "017Fpace" is not Space).
    let mut name = [0_u8; 11];
    let mut length = 0;
    for character in token.chars().filter(|&c| c != ' ') {
        if !character.is_ascii() || length == name.len() {
            return None;
        }
        name[length] = character.to_ascii_lowercase() as u8;
        length += 1;
    }
    Some(match &name[..length] {
        b"backspace" => 0x08,
        b"tab" => 0x09,
        b"enter" => 0x0D,
        b"escape" | b"esc" => 0x1B,
        b"space" => 0x20,
        b"pageup" => 0x21,
        b"pagedown" => 0x22,
        b"end" => 0x23,
        b"home" => 0x24,
        b"left" => 0x25,
        b"up" => 0x26,
        b"right" => 0x27,
        b"down" => 0x28,
        b"insert" => 0x2D,
        b"delete" => 0x2E,
        b"printscreen" => 0x2C,
        _ => return None,
    })
}

/// Managed `WindowsReactiveKeyboardSource.ShouldOverrideSpecialKey`: a key the
/// bindings hand to the driver, and M4 of the RZ09-0528 whatever they say. The
/// Raw Input and the Raw HID paths both ask it.
pub fn should_override(device: Option<Device>, slot: Slot, configured: bool) -> bool {
    configured || (device == Some(Device::Rz09_0528) && slot == Slot::M4)
}

/// Page Up and Page Down, the keyboard edges M1 and M2 send to Windows.
pub const VK_PAGE_UP: u32 = 0x21;
pub const VK_PAGE_DOWN: u32 = 0x22;

fn slot_of_virtual_key(virtual_key: u32) -> Option<Slot> {
    match virtual_key {
        VK_PAGE_UP => Some(Slot::M1),
        VK_PAGE_DOWN => Some(Slot::M2),
        _ => None,
    }
}

/// What the low-level hook does with one Page Up or Page Down edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Edge {
    /// The hook swallows the edge.
    pub suppress: bool,
    /// The edge starts a press of this slot, which the host publishes.
    pub trigger: Option<Slot>,
}

/// Managed `SpecialKeyKeyboardSuppressionState`: the first key-down decision
/// of a Page Up or Page Down is kept until its key-up, so a binding, Fn or
/// status change in the middle of a press cannot leak an unmatched edge.
#[derive(Clone, Copy, Debug, Default)]
pub struct Suppression {
    latched: [Option<bool>; SLOT_COUNT],
}

impl Suppression {
    /// A suppression state from latches kept elsewhere, one per slot: `None`
    /// for no press in progress, otherwise whether it is swallowed. The Agent
    /// keeps them in atomics so that a hook replaced mid-press, or a release the
    /// hook never saw, does not lose or strand a decision.
    #[must_use]
    pub const fn from_latches(latched: [Option<bool>; SLOT_COUNT]) -> Self {
        Self { latched }
    }

    /// The latches, as [`Self::from_latches`] takes them.
    #[must_use]
    pub const fn latches(&self) -> [Option<bool>; SLOT_COUNT] {
        self.latched
    }

    /// One hook edge. `admitted` and `overrides` are asked only for a new
    /// press that reaches them, as managed's short-circuit asks them, and the
    /// caller must answer from state that is already known: the hook may not
    /// wait. An edge that is not Page Up or Page Down is never suppressed.
    pub fn edge(
        &mut self,
        virtual_key: u32,
        key_down: bool,
        fn_pressed: bool,
        device: Option<Device>,
        admitted: impl FnOnce(Slot) -> bool,
        overrides: impl FnOnce(Slot) -> bool,
    ) -> Edge {
        let none = Edge {
            suppress: false,
            trigger: None,
        };
        let Some(slot) = slot_of_virtual_key(virtual_key) else {
            return none;
        };
        let latched = &mut self.latched[slot.index()];
        if !key_down {
            return Edge {
                suppress: latched.take() == Some(true),
                trigger: None,
            };
        }
        if let Some(suppress) = *latched {
            return Edge {
                suppress,
                trigger: None,
            };
        }
        let suppress = supports_device(device) && fn_pressed && admitted(slot) && overrides(slot);
        *latched = Some(suppress);
        Edge {
            suppress,
            trigger: suppress.then_some(slot),
        }
    }
}

/// Managed `SpecialKeyRawKeyboardState.TryCreateTrigger`: the Raw Input view
/// of the same two keys. It never suppresses, and the shared pressed array
/// keeps one press from triggering twice through two input paths.
pub fn raw_keyboard_trigger(
    device: Option<Device>,
    virtual_key: u32,
    key_down: bool,
    fn_pressed: bool,
    pressed: &mut [bool; SLOT_COUNT],
) -> Option<Slot> {
    let slot = slot_of_virtual_key(virtual_key)?;
    let pressed = &mut pressed[slot.index()];
    if !key_down || !fn_pressed || !supports_device(device) {
        *pressed = false;
        return None;
    }
    let trigger = !*pressed;
    *pressed = true;
    trigger.then_some(slot)
}

const FUNCTION_REPORT: u8 = 0x04;
const KEYBOARD_REPORT: u8 = 0x01;
const FUNCTION_KEY: u8 = 0x0A;
const ALTERNATE_FUNCTION_KEY: u8 = 0x0B;
/// Managed `SynapseRazerKeyReport.MaximumLength`: a full-speed USB HID input
/// report is at most 64 bytes, so a longer one is not this report.
pub const RAZER_KEY_REPORT_MAX: usize = 64;
const M1_USAGE: u8 = 0x4B;
const M2_USAGE: u8 = 0x4E;
const M3_USAGE: u8 = 0x03;
const M4_USAGE: u8 = 0xD3;
const M5_USAGE: u8 = 0xD4;

/// What one Raw HID report says about the Fn key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FnReport {
    /// Not a function report of a named model: Fn is as it was.
    Ignored,
    /// A function report: Fn is held (`true`) or released.
    Fn(bool),
    /// A function report too short to read. It may hide a transition, so Fn
    /// is unknown until the next readable one.
    Unreadable,
}

/// Managed `SynapseRazerKeyReport`: the held Razer key IDs after a function
/// report's id. Report 4 is an unordered snapshot, so a key may sit in any
/// slot. The decoder refuses a report longer than [`RAZER_KEY_REPORT_MAX`],
/// as managed `IsReport` does; the Raw Input sink, like managed
/// `ProcessHid`, hands it at most the first that many bytes of a report.
fn razer_keys(report: &[u8]) -> &[u8] {
    match report {
        [FUNCTION_REPORT, keys @ ..] if report.len() <= RAZER_KEY_REPORT_MAX => keys,
        _ => &[],
    }
}

/// Managed `SynapseRazerKeyReport.ContainsKey`.
pub(crate) fn holds_key(report: &[u8], key: u8) -> bool {
    razer_keys(report).contains(&key)
}

/// Managed `FunctionKeyObservation.Observe`: the Fn bit of a function report
/// (0x04) of a named model, held when the snapshot holds 0x0A or 0x0B
/// (`SynapseRazerKeyReport.IsFunctionHeld`). Every other report, and any report
/// of another device, says nothing about Fn. Managed gates it on
/// `RazerBladeFunctionRowMediaInput.SupportsDevice`, which names the same two
/// models as [`supports_device`]. The special-key decoders read Fn through it
/// too, so the bit has one decoder.
pub fn fn_report(device: Option<Device>, report: &[u8]) -> FnReport {
    if !supports_device(device) || report.first() != Some(&FUNCTION_REPORT) {
        FnReport::Ignored
    } else if report.len() < 3 {
        FnReport::Unreadable
    } else {
        let keys = razer_keys(report);
        FnReport::Fn(keys.contains(&FUNCTION_KEY) || keys.contains(&ALTERNATE_FUNCTION_KEY))
    }
}

/// Managed `RazerBladeSpecialKeyRawHidInput`: one report of the keyboard's
/// Fn-layer collection. A function report (0x04) sets Fn and, while Fn is
/// held, names M3, M4 or M5 in that order of precedence wherever the snapshot
/// holds them; a keyboard report (0x01) names M1 or M2 at its third byte while Fn
/// is held. A slot triggers when it newly becomes the one pressed. A device
/// that is not named decodes nothing and keeps the caller's state.
pub fn fn_layer_trigger(
    device: Option<Device>,
    report: &[u8],
    fn_pressed: &mut bool,
    pressed: &mut [bool; SLOT_COUNT],
) -> Option<Slot> {
    if !supports_device(device) || report.len() < 3 {
        return None;
    }
    let current = match report[0] {
        FUNCTION_REPORT => {
            *fn_pressed = fn_report(device, report) == FnReport::Fn(true);
            if !*fn_pressed {
                None
            } else if holds_key(report, M3_USAGE) {
                Some(Slot::M3)
            } else if holds_key(report, M4_USAGE) {
                Some(Slot::M4)
            } else if holds_key(report, M5_USAGE) {
                Some(Slot::M5)
            } else {
                None
            }
        }
        KEYBOARD_REPORT => {
            if *fn_pressed {
                match report[2] {
                    M1_USAGE => Some(Slot::M1),
                    M2_USAGE => Some(Slot::M2),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => return None,
    };
    let mut trigger = None;
    for slot in Slot::ALL {
        let now = current == Some(slot);
        if now && !pressed[slot.index()] {
            trigger = Some(slot);
        }
        pressed[slot.index()] = now;
    }
    trigger
}

/// Managed `Rz09_0581DefaultLaptopKeyRawHidInput`: the Game mode and
/// microphone-mute reports that carry no Fn. They name M3 and M5 as the
/// laptop's own defaults, not as customizable keys.
pub fn default_laptop_trigger(
    report: &[u8],
    gaming_pressed: &mut bool,
    microphone_pressed: &mut bool,
) -> Option<Slot> {
    if report.len() < 3 || report[0] != FUNCTION_REPORT {
        return None;
    }
    let gaming = report[1] == M3_USAGE;
    let microphone = report[1] == M5_USAGE;
    let gaming_trigger = gaming && !*gaming_pressed;
    let microphone_trigger = microphone && !*microphone_pressed;
    *gaming_pressed = gaming;
    *microphone_pressed = microphone;
    if gaming_trigger {
        Some(Slot::M3)
    } else if microphone_trigger {
        Some(Slot::M5)
    } else {
        None
    }
}
