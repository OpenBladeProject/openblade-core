//! The physical performance shortcuts of the two models that have them:
//! managed `Rz09_0581PerformanceShortcutRawHidInput` and
//! `Rz090528FunctionPInputState`. Pure edge decoders; the host routes each
//! packet by the classified device, keeps the RZ09-0581's Fn (managed
//! `performanceFunctionKeyPressed`), owns admission and every reset, and
//! publishes a trigger.

use crate::{
    function_row::Device,
    special_keys::{FnReport, fn_report, holds_key},
};

/// Managed `PerformanceShortcutSource`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    DedicatedButton = 0,
    FunctionP = 1,
}

impl Source {
    #[must_use]
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

const FUNCTION_REPORT: u8 = 0x04;
const KEYBOARD_REPORT: u8 = 0x01;
/// The Razer key ID of the RZ09-0581 performance button in report 4.
const DEDICATED_BUTTON: u8 = 0xD3;
/// The HID usage of P in the keyboard report.
const P_USAGE: u8 = 0x13;
/// The scan code of P.
const P_SCAN_CODE: u16 = 0x19;
/// `VK_P`.
const VK_P: u16 = 0x50;
/// `RI_KEY_BREAK`.
const KEY_BREAK: u16 = 0x01;
/// `RI_KEY_E1`.
const KEY_E1: u16 = 0x04;

/// Managed `Rz09_0581PerformanceShortcutRawHidInput`'s latches for the
/// RZ09-0581 (`02E0`): the performance button and Fn+P. Fn+P arrives twice,
/// as a keyboard report on the Fn-layer collection and as a Raw Input key,
/// and the one `function_p` latch keeps a press from triggering on both.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rz09_0581 {
    pub dedicated: bool,
    pub function_p: bool,
}

impl Rz09_0581 {
    /// Managed `TryCreateTrigger` for one Fn-layer report. A function report
    /// (0x04) sets `function_key` from its own Fn and holds the performance
    /// button anywhere in its snapshot; a keyboard report (0x01) names P at
    /// its third byte, with no modifier, while `function_key` is held. A report
    /// shorter than three bytes, and any other report, changes nothing.
    ///
    /// `function_key` is managed's `performanceFunctionKeyPressed`: the host's
    /// own Fn for this decoder, which the special-key decoder also sets from
    /// every function report and nothing resets.
    pub fn report(&mut self, report: &[u8], function_key: &mut bool) -> Option<Source> {
        if report.len() < 3 {
            return None;
        }
        match report[0] {
            FUNCTION_REPORT => {
                let function_now = fn_report(Some(Device::Rz09_0581), report) == FnReport::Fn(true);
                *function_key = function_now;
                let dedicated_now = holds_key(report, DEDICATED_BUTTON);
                let trigger = dedicated_now && !self.dedicated;
                self.dedicated = dedicated_now;
                if !function_now {
                    self.function_p = false;
                }
                trigger.then_some(Source::DedicatedButton)
            }
            KEYBOARD_REPORT => {
                let now = *function_key && report[1] == 0 && report[2] == P_USAGE;
                self.function_p_edge(now)
            }
            _ => None,
        }
    }

    /// Managed `TryCreateFunctionPTrigger` for one Raw Input key of the
    /// internal keyboard: P's scan code, not an E1 sequence, down while
    /// `function_key` (see [`Self::report`]) is held.
    pub fn key(&mut self, make_code: u16, flags: u16, function_key: bool) -> Option<Source> {
        if make_code != P_SCAN_CODE || flags & KEY_E1 != 0 {
            return None;
        }
        self.function_p_edge(function_key && flags & KEY_BREAK == 0)
    }

    fn function_p_edge(&mut self, now: bool) -> Option<Source> {
        let trigger = now && !self.function_p;
        self.function_p = now;
        trigger.then_some(Source::FunctionP)
    }
}

/// Managed `Rz090528FunctionPInputState` for the RZ09-0528 (`02C6`): its own
/// Fn from report 4 and P from Raw Input, correlated only while the host
/// admits them. Every call that is not admitted forgets both, so Fn must be
/// reported again after admission returns.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rz09_0528 {
    pub function: bool,
    pub p: bool,
}

impl Rz09_0528 {
    /// Managed `Reset`.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Managed `ObserveHid`: Fn from a readable function report of this model.
    pub fn report(&mut self, device: Option<Device>, report: &[u8], admitted: bool) {
        if !admitted {
            self.reset();
            return;
        }
        if device != Some(Device::Rz09_0528) || report.len() < 3 || report[0] != FUNCTION_REPORT {
            return;
        }
        self.function = fn_report(device, report) == FnReport::Fn(true);
    }

    /// Managed `TryCreateTrigger`: P down, with no flag but the break, while
    /// Fn is held. The P latch follows the key whatever Fn does, so a P held
    /// across an Fn press does not trigger.
    pub fn key(
        &mut self,
        device: Option<Device>,
        make_code: u16,
        flags: u16,
        virtual_key: u16,
        admitted: bool,
    ) -> Option<Source> {
        if !admitted {
            self.reset();
            return None;
        }
        if device != Some(Device::Rz09_0528)
            || make_code != P_SCAN_CODE
            || virtual_key != VK_P
            || flags & !KEY_BREAK != 0
        {
            return None;
        }
        let down = flags & KEY_BREAK == 0;
        let trigger = down && !self.p && self.function;
        self.p = down;
        trigger.then_some(Source::FunctionP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rz09_0581_button_triggers_once_per_press_in_any_slot() {
        let mut state = Rz09_0581::default();
        let mut function_key = false;
        assert_eq!(
            state.report(&[0x04, 0x00, 0xD3], &mut function_key),
            Some(Source::DedicatedButton)
        );
        assert_eq!(state.report(&[0x04, 0xD3, 0x00], &mut function_key), None);
        assert_eq!(state.report(&[0x04, 0x00, 0x00], &mut function_key), None);
        assert_eq!(
            state.report(&[0x04, 0xD3, 0x00], &mut function_key),
            Some(Source::DedicatedButton)
        );
        // Too short to read: nothing changes.
        assert_eq!(state.report(&[0x04, 0x00], &mut function_key), None);
        assert!(state.dedicated);
    }

    #[test]
    fn rz09_0581_fn_p_triggers_once_across_both_input_paths() {
        let mut state = Rz09_0581::default();
        let mut function_key = true;
        assert_eq!(
            state.report(&[0x01, 0x00, 0x13], &mut function_key),
            Some(Source::FunctionP)
        );
        assert_eq!(state.key(0x19, 0, true), None);
        assert_eq!(state.key(0x19, KEY_BREAK, true), None);
        assert_eq!(state.key(0x19, 0, true), Some(Source::FunctionP));
        // A modifier, an E1 sequence or no Fn is not Fn+P.
        let mut state = Rz09_0581::default();
        assert_eq!(state.report(&[0x01, 0x02, 0x13], &mut function_key), None);
        assert_eq!(state.key(0x19, KEY_E1, true), None);
        assert_eq!(state.key(0x19, 0, false), None);
        // A released Fn in report 4 ends the latch and releases Fn.
        assert_eq!(state.key(0x19, 0x02, true), Some(Source::FunctionP));
        assert_eq!(state.report(&[0x04, 0x00, 0x00], &mut function_key), None);
        assert!(!function_key);
        assert_eq!(state.key(0x19, 0, true), Some(Source::FunctionP));
        // A held Fn in report 4 holds it for the keyboard report.
        let mut state = Rz09_0581::default();
        assert_eq!(state.report(&[0x04, 0x0A, 0x00], &mut function_key), None);
        assert!(function_key);
        assert_eq!(
            state.report(&[0x01, 0x00, 0x13], &mut function_key),
            Some(Source::FunctionP)
        );
    }

    #[test]
    fn rz09_0528_fn_p_needs_admission_and_its_own_fn() {
        let device = Some(Device::Rz09_0528);
        let mut state = Rz09_0528::default();
        state.report(device, &[0x04, 0x0A, 0x00], true);
        assert_eq!(
            state.key(device, 0x19, 0, 0x50, true),
            Some(Source::FunctionP)
        );
        assert_eq!(state.key(device, 0x19, 0, 0x50, true), None);
        assert_eq!(state.key(device, 0x19, 1, 0x50, true), None);
        // Withdrawn admission forgets Fn.
        assert_eq!(state.key(device, 0x19, 0, 0x50, false), None);
        assert_eq!(state.key(device, 0x19, 0, 0x50, true), None);
        // Another device, key or flag changes nothing.
        let mut state = Rz09_0528 {
            function: true,
            p: false,
        };
        state.report(Some(Device::Rz09_0581), &[0x04, 0x00, 0x00], true);
        assert!(state.function);
        assert_eq!(state.key(device, 0x19, 0x02, 0x50, true), None);
        assert_eq!(state.key(device, 0x19, 0, 0x51, true), None);
        assert_eq!(
            state.key(Some(Device::Rz09_0581), 0x19, 0, 0x50, true),
            None
        );
        assert_eq!(
            state.key(device, 0x19, 0, 0x50, true),
            Some(Source::FunctionP)
        );
    }
}
