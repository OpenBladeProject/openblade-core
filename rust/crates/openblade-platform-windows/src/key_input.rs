//! Injected keyboard input for the current user's Session Agent: managed
//! `WindowsSpecialKeyInputSender`'s keyboard sequences (`SendMediaAction` and
//! `SendKeyboardShortcut`) and its single `SendInput` call.
//!
//! The caller chooses the keys; nothing here decides when to send. Managed
//! marks nothing on the inputs it injects: the time, scan code and extra
//! information are zero, and Windows itself flags every injected event
//! (`LLKHF_INJECTED`) to low-level hooks. The Agent's hooks pass injected
//! events through on that flag (`function_row_hook`, `special_key_hook`), so an
//! injected key never comes back as an admitted press.
#![allow(unsafe_code)]

use windows_sys::Win32::{
    Foundation::GetLastError,
    UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        SendInput,
    },
};

/// The most keys one shortcut presses: managed `SpecialKeyShortcutParser`
/// accepts up to four modifiers and one key.
pub const MAX_SHORTCUT_KEYS: usize = 5;

/// One keyboard input, as managed `KeyDown` and `KeyUp` build it from a
/// virtual key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stroke {
    pub virtual_key: u16,
    pub up: bool,
}

impl Stroke {
    pub const fn down(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            up: false,
        }
    }

    pub const fn up(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            up: true,
        }
    }

    /// Managed `KeyDown`/`KeyUp` flags: `KEYEVENTF_KEYUP` for a release and
    /// `KEYEVENTF_EXTENDEDKEY` for the keys managed `IsExtendedKey` lists.
    pub const fn flags(self) -> u32 {
        let extended = if extended(self.virtual_key) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        if self.up {
            KEYEVENTF_KEYUP | extended
        } else {
            extended
        }
    }
}

/// Managed `IsExtendedKey`: Page Up through Down, Insert and Delete.
const fn extended(virtual_key: u16) -> bool {
    matches!(virtual_key, 0x21..=0x28 | 0x2D | 0x2E)
}

/// A bounded sequence of strokes, sent in one `SendInput` call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sequence {
    strokes: [Stroke; MAX_SHORTCUT_KEYS * 2],
    len: usize,
}

impl Sequence {
    /// Managed `SendMediaAction`: the key down, then up.
    pub const fn tap(virtual_key: u16) -> Self {
        Self::shortcut(virtual_key, &[])
    }

    /// Managed `SendKeyboardShortcut` for a parsed shortcut: each modifier
    /// down in order, the key down and up, then the modifiers up in reverse.
    /// The caller passes at most four distinct modifiers, none of them the
    /// key, as the managed parser guarantees.
    pub const fn shortcut(key: u16, modifiers: &[u16]) -> Self {
        assert!(modifiers.len() < MAX_SHORTCUT_KEYS);
        let mut strokes = [Stroke::down(0); MAX_SHORTCUT_KEYS * 2];
        let mut len = 0;
        let mut index = 0;
        while index < modifiers.len() {
            strokes[len] = Stroke::down(modifiers[index]);
            len += 1;
            index += 1;
        }
        strokes[len] = Stroke::down(key);
        strokes[len + 1] = Stroke::up(key);
        len += 2;
        while index > 0 {
            index -= 1;
            strokes[len] = Stroke::up(modifiers[index]);
            len += 1;
        }
        Self { strokes, len }
    }

    pub fn strokes(&self) -> &[Stroke] {
        &self.strokes[..self.len]
    }
}

/// What Windows accepted of one sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sent {
    /// Every input was inserted into the input stream.
    All,
    /// Nothing was inserted, with the Win32 error.
    Nothing(u32),
    /// Only this many leading inputs were inserted, with the Win32 error. A
    /// key or modifier may now be down with no release after it.
    Partly { inserted: u32, error: u32 },
}

/// Where a sequence goes: `SendInput` in production.
pub trait Inject: Send {
    fn send(&mut self, sequence: &Sequence) -> Sent;
}

/// The current desktop's input stream, through `SendInput`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SendInputInjector;

impl Inject for SendInputInjector {
    fn send(&mut self, sequence: &Sequence) -> Sent {
        send_with(sequence, |inputs| {
            // SAFETY: `inputs` is a live array of keyboard INPUTs whose
            // length and element size are passed with it; Windows copies it.
            let inserted = unsafe {
                SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    size_of::<INPUT>() as i32,
                )
            };
            // SAFETY: reads this thread's last error right after the call.
            let error = unsafe { GetLastError() };
            (inserted, error)
        })
    }
}

/// Managed `Send`: one call for the whole sequence, and anything short of all
/// of it is a failure.
fn send_with(sequence: &Sequence, call: impl FnOnce(&[INPUT]) -> (u32, u32)) -> Sent {
    let inputs: Vec<INPUT> = sequence
        .strokes()
        .iter()
        .map(|&stroke| input(stroke))
        .collect();
    let (inserted, error) = call(&inputs);
    match inserted {
        n if n as usize >= inputs.len() => Sent::All,
        0 => Sent::Nothing(error),
        inserted => Sent::Partly { inserted, error },
    }
}

/// Managed `KeyDown`/`KeyUp`: a virtual key with no scan code, time or extra
/// information.
fn input(stroke: Stroke) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: stroke.virtual_key,
                wScan: 0,
                dwFlags: stroke.flags(),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u16 = 0x5B;
    const CTRL: u16 = 0x11;
    const SHIFT: u16 = 0x10;
    const ALT: u16 = 0x12;

    #[test]
    fn a_tap_is_the_key_down_then_up() {
        assert_eq!(
            Sequence::tap(0xAD).strokes(),
            [Stroke::down(0xAD), Stroke::up(0xAD)]
        );
    }

    #[test]
    fn a_shortcut_releases_its_modifiers_in_reverse() {
        assert_eq!(
            Sequence::shortcut(b'P'.into(), &[WIN]).strokes(),
            [
                Stroke::down(WIN),
                Stroke::down(0x50),
                Stroke::up(0x50),
                Stroke::up(WIN),
            ]
        );
        let full = Sequence::shortcut(0x4D, &[CTRL, SHIFT, ALT, WIN]);
        assert_eq!(
            full.strokes()
                .iter()
                .map(|stroke| (stroke.virtual_key, stroke.up))
                .collect::<Vec<_>>(),
            [
                (CTRL, false),
                (SHIFT, false),
                (ALT, false),
                (WIN, false),
                (0x4D, false),
                (0x4D, true),
                (WIN, true),
                (ALT, true),
                (SHIFT, true),
                (CTRL, true),
            ]
        );
    }

    #[test]
    fn only_managed_extended_keys_carry_the_extended_flag() {
        for key in 0..=u16::MAX {
            let extended = matches!(key, 0x21..=0x28 | 0x2D | 0x2E);
            let expected = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
            assert_eq!(Stroke::down(key).flags(), expected, "{key:#x}");
            assert_eq!(
                Stroke::up(key).flags(),
                expected | KEYEVENTF_KEYUP,
                "{key:#x}"
            );
        }
    }

    #[test]
    fn inputs_carry_no_scan_code_time_or_extra_information() {
        for stroke in Sequence::shortcut(0x21, &[WIN]).strokes() {
            let input = input(*stroke);
            assert_eq!(input.r#type, INPUT_KEYBOARD);
            // SAFETY: the union was built as a keyboard input.
            let key = unsafe { input.Anonymous.ki };
            assert_eq!(key.wVk, stroke.virtual_key);
            assert_eq!(key.wScan, 0);
            assert_eq!(key.dwFlags, stroke.flags());
            assert_eq!(key.time, 0);
            assert_eq!(key.dwExtraInfo, 0);
        }
    }

    #[test]
    fn one_call_sends_the_whole_sequence_and_a_shortfall_is_reported() {
        let sequence = Sequence::shortcut(0x50, &[WIN]);
        let mut seen = Vec::new();
        assert_eq!(
            send_with(&sequence, |inputs| {
                seen.extend(inputs.iter().map(|input| {
                    // SAFETY: every input is a keyboard input.
                    let key = unsafe { input.Anonymous.ki };
                    (key.wVk, key.dwFlags)
                }));
                (4, 0)
            }),
            Sent::All
        );
        assert_eq!(
            seen,
            [
                (WIN, 0),
                (0x50, 0),
                (0x50, KEYEVENTF_KEYUP),
                (WIN, KEYEVENTF_KEYUP)
            ]
        );
        assert_eq!(send_with(&sequence, |_| (0, 5)), Sent::Nothing(5));
        assert_eq!(
            send_with(&sequence, |_| (1, 5)),
            Sent::Partly {
                inserted: 1,
                error: 5
            }
        );
        assert_eq!(
            send_with(&sequence, |_| (3, 0)),
            Sent::Partly {
                inserted: 3,
                error: 0
            }
        );
    }
}
