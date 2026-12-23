//! What managed checks before it starts a temporary full charge
//! (`ServiceControlRuntime.SetFullChargeOverrideAsync`), before any port
//! reads the laptop. A cancel has no such condition.

/// Why a request to start a temporary full charge is rejected, or `None`.
/// Managed checks the power source first.
pub const fn enable_rejection(on_battery: bool, protection: bool) -> Option<&'static str> {
    if on_battery {
        Some("Temporary full charge can only be enabled while plugged in.")
    } else if !protection {
        Some("Temporary full charge requires battery protection to be enabled.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_power_source_is_checked_before_battery_protection() {
        let plugged_in = "Temporary full charge can only be enabled while plugged in.";
        for protection in [false, true] {
            assert_eq!(enable_rejection(true, protection), Some(plugged_in));
        }
        assert_eq!(
            enable_rejection(false, false),
            Some("Temporary full charge requires battery protection to be enabled.")
        );
        assert_eq!(enable_rejection(false, true), None);
    }
}
