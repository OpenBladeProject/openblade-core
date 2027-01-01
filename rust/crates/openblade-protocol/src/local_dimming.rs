//! Local dimming, bit 0x08 of the shared Power Mode Control byte (07/8F and
//! 07/0F): C# `LocalDimmingProtocol` and the exact models
//! `ExperimentalBladePort.SupportsLocalDimmingClear` admits.
//!
//! These are the reviewed rules only. `plan_clear` takes the byte
//! `battery::power_flags` decoded, the one Power Mode Control decoder every
//! native reader and the full-charge pre-write guard share. This module builds
//! no report and no native host opens either Clear model: the stage that does
//! must also port the 0D/8F query, the write, its journal and its readback
//! (docs/windows-rust-development-service.md, "Retired managed operations").
use crate::battery::{
    CPU_BOOST, LOCAL_DIMMING, MAXIMUM_FANS, TEMPORARY_FULL_CHARGE, power_flags_defined,
};

/// `Mini_LED_Resolution` in the one-byte SKU hardware configuration (0D/8F).
const MINI_LED_PANEL: u8 = 0x02;
/// DDS 0x01, `Mini_LED_Resolution` 0x02 and `Illegal_Battery_Support` 0x04.
const PANEL_BITS: u8 = 0x07;

/// Managed's refusals, which name the setting to turn off in Synapse.
const UNKNOWN_BITS: &str =
    "OpenBlade won't change local dimming because the laptop reported unknown display settings.";
const FANS_ON: &str = "OpenBlade can\u{2019}t turn off local dimming while Maximum Fans is on. Turn off Maximum Fans in Synapse, then try again.";
const BOOST_ON: &str = "OpenBlade can\u{2019}t turn off local dimming while Synapse\u{2019}s CPU boost is on. Turn it off in Synapse, then try again.";
const FANS_AND_BOOST_ON: &str = "OpenBlade can\u{2019}t turn off local dimming while Maximum Fans and Synapse\u{2019}s CPU boost are on. Turn them off in Synapse, then try again.";

/// Whether the exact Razer product has a reviewed Clear: RZ09-0510 (`02B7`)
/// and RZ09-0509 (`02B8`), and there only on a panel its fresh 0D/8F reply
/// reports as mini-LED (`mini_led_panel`). RZ09-0530, RZ09-0528 and RZ09-0581
/// only report the bit, which Synapse sets to follow Windows HDR.
pub const fn admits_clear(product_id: u16) -> bool {
    matches!(product_id, 0x02B7 | 0x02B8)
}

/// Whether a 0D/8F payload reports a mini-LED panel. `None` for another
/// length or any bit outside the reviewed mask, never a guessed panel.
pub fn mini_led_panel(payload: &[u8]) -> Option<bool> {
    match payload {
        [value] if value & !PANEL_BITS == 0 => Some(value & MINI_LED_PANEL != 0),
        _ => None,
    }
}

/// What a Clear may do to one freshly read Power Mode Control byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearPlan {
    /// Local dimming is already off: nothing to send.
    AlreadyClear,
    /// The whole byte to write: the current one without 0x08.
    Write(u8),
    /// Refused before any write, with managed's reason.
    Refused(&'static str),
}

/// Plans a Clear. The write replaces the whole byte, so it keeps a temporary
/// full charge and refuses while the firmware CPU boost flag or Maximum Fans
/// is on; undefined bits are never planned.
pub fn plan_clear(flags: u8) -> ClearPlan {
    if !power_flags_defined(flags) {
        return ClearPlan::Refused(UNKNOWN_BITS);
    }
    if flags & LOCAL_DIMMING == 0 {
        return ClearPlan::AlreadyClear;
    }
    match (flags & MAXIMUM_FANS != 0, flags & CPU_BOOST != 0) {
        (false, false) => ClearPlan::Write(flags & TEMPORARY_FULL_CHARGE),
        (true, false) => ClearPlan::Refused(FANS_ON),
        (false, true) => ClearPlan::Refused(BOOST_ON),
        (true, true) => ClearPlan::Refused(FANS_AND_BOOST_ON),
    }
}

#[cfg(test)]
mod tests;
