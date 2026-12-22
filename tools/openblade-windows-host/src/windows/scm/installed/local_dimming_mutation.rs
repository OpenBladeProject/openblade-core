//! Installed `clearLocalDimming`: managed `ClearLocalDimmingAsync`
//! (ServiceControlRuntime.cs) on exact RZ09-0581, the one model this Service
//! opens.
//!
//! Managed admits the Clear on RZ09-0510 and RZ09-0509 alone, and there only
//! on a panel that reads mini-LED (`local_dimming::admits_clear`). RZ09-0581
//! publishes `localDimming` as observed only with `supportsClear: false`, so
//! managed answers every request with one constant refusal: no device access,
//! no journal row, no saved change, no history entry. That is all this
//! module serves. Its closed gate is `CLEAR_NOT_ADMITTED`: a model that
//! admits the Clear does not compile until its device sequence is ported.
//!
//! Synapse sets bit 0x08 on this model to follow Windows HDR, so OpenBlade
//! leaves it as it finds it: every Power Mode Control write here goes
//! through the shared guard, which refuses while the bit is set
//! (`battery::temporary_write_admitted`).
//!
//! Deviations, each with its reason:
//!
//! 1. Managed first refreshes its competing-controller scan and yields
//!    keyboard lighting if one appeared. The reply does not depend on it, and
//!    native's periodic passes own both.
//! 2. A caller outside the control session gets no reply: the framed endpoint
//!    closes it, as it does for every native mutation.
use super::*;
use openblade_protocol::local_dimming;

const CLEAR_NOT_ADMITTED: () = assert!(
    !local_dimming::admits_clear(crate::service_status::OBSERVED_CAPABILITIES_MODEL.2),
    "the opened model admits a local dimming Clear, which this Service does not implement"
);

/// Managed's refusal on a model without `LocalDimming.SupportsClear`.
const UNAVAILABLE: &str = "Local dimming can't be turned off right now.";

impl Runtime {
    pub(in super::super) async fn clear_local_dimming(&self) -> io::Result<Outcome> {
        let () = CLEAR_NOT_ADMITTED;
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // One mutation at a time, as managed's operation gate allows.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        Ok(Outcome::blocked(UNAVAILABLE))
    }
}

#[cfg(test)]
impl Runtime {
    /// The operation gate and the retained failure, for a test that holds one
    /// or sets the other.
    pub(in super::super) fn local_dimming_fences_for_tests(
        &self,
    ) -> (Rc<tokio::sync::Mutex<()>>, Arc<Mutex<Option<&'static str>>>) {
        (self.gate.clone(), self.fatal.clone())
    }
}
