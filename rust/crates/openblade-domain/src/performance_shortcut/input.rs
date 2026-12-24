//! The physical performance shortcut of the RZ09-0581 (`02E0`): managed
//! `Rz09_0581PerformanceShortcutRawHidInput`'s dedicated performance button.
//! A pure edge decoder; the host routes each packet by the classified device,
//! keeps the decoder's Fn (managed `performanceFunctionKeyPressed`) and
//! publishes a trigger. Fn+P is the shared default Fn layer's on every model
//! (managed `Blade18DefaultFnInputState`), which the native Agent does not
//! port, so no Raw Input key and no keyboard report reaches this decoder.

use crate::{
    function_row::Device,
    special_keys::{FnReport, fn_report, holds_key},
};

/// Managed `PerformanceShortcutSource`, with its wire value. The native Agent
/// produces only `DedicatedButton`; `FunctionP` keeps the wire contract.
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
/// The Razer key ID of the RZ09-0581 performance button in report 4.
const DEDICATED_BUTTON: u8 = 0xD3;

/// Managed `Rz09_0581PerformanceShortcutRawHidInput`'s latch for the
/// RZ09-0581 (`02E0`) performance button.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rz09_0581 {
    pub dedicated: bool,
}

impl Rz09_0581 {
    /// Managed `TryCreateTrigger` for one Fn-layer report. A function report
    /// (0x04) sets `function_key` from its own Fn and holds the performance
    /// button anywhere in its snapshot. A report shorter than three bytes, and
    /// any other report, changes nothing.
    ///
    /// `function_key` is managed's `performanceFunctionKeyPressed`: the host's
    /// own Fn for this decoder, which the special-key decoder also sets from
    /// every function report and nothing resets.
    pub fn report(&mut self, report: &[u8], function_key: &mut bool) -> Option<Source> {
        if report.len() < 3 || report[0] != FUNCTION_REPORT {
            return None;
        }
        // Report 4 is an unordered snapshot of held Razer key IDs.
        *function_key = fn_report(Some(Device::Rz09_0581), report) == FnReport::Fn(true);
        let dedicated_now = holds_key(report, DEDICATED_BUTTON);
        let trigger = dedicated_now && !self.dedicated;
        self.dedicated = dedicated_now;
        trigger.then_some(Source::DedicatedButton)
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
    fn a_function_report_sets_fn_and_no_other_report_triggers() {
        let mut state = Rz09_0581::default();
        let mut function_key = false;
        assert_eq!(state.report(&[0x04, 0x0A, 0x00], &mut function_key), None);
        assert!(function_key);
        // Fn+P as a keyboard report is the default Fn layer's, not this decoder's.
        assert_eq!(state.report(&[0x01, 0x00, 0x13], &mut function_key), None);
        assert!(function_key);
        assert_eq!(state.report(&[0x04, 0x00, 0x00], &mut function_key), None);
        assert!(!function_key);
    }
}
