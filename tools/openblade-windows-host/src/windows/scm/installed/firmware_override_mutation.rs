//! Installed `setFirmwareCompatibilityOverride`: managed
//! `SetFirmwareCompatibilityOverrideAsync` (ServiceControlRuntime.cs
//! 4929-5025) under the operation gate.
//!
//! The request stores one preference, `allowUntestedFirmware`, in the user's
//! configuration aggregate and applies no hardware. On exact RZ09-0581 the
//! value changes no admission: managed identifies the model with
//! model-scoped firmware admission, so the override never gates it, and native
//! has no identity that the override could gate.
//!
//! | Managed | Native reply |
//! |---|---|
//! | access policy, not the active interactive session | Blocked, `INACTIVE` (the runtime's own check refuses before the store; the endpoint answers mutations only for the control session, so the connection closes without a reply; a SYSTEM caller receives the Blocked reply) |
//! | `SaveConfigurationAsync` throws `ConfigurationQuarantinedException` | Blocked, the quarantine text |
//! | saved | Stored, `ENABLED` or `DISABLED` |
//!
//! Deviations, each with its reason:
//!
//! 1. Native runs no observation afterwards (managed `ObserveAsync`, whose
//!    failure appends "Laptop status will refresh automatically"). The
//!    policy cannot change admission on this model, so a device read adds a
//!    HID round trip and a failure mode but no information; the reply never
//!    carries that suffix.
//! 2. Native does not invalidate the lighting renderer when the override is
//!    disabled. That is reachable only when the provider
//!    `RequiresUntestedFirmwareOverride`, which is never true here.
//! 3. A value equal to the saved one writes nothing, where managed rewrites
//!    identical bytes. The reply and the stored state are the same.
//! 4. A store failure replies Failed with the store's reason, where
//!    managed's exception ends the request without a result (as
//!    `thermal_policy_mutation` does).
//! 5. The request takes the device-free preferences capture
//!    (`Runtime::preferences_storage`): the session's exact identity, with no
//!    lifecycle, power or competing-controller admission, because managed
//!    admits it with the active session and an admitted configuration only.
//! 6. The status member reads `false` wherever the user's private projection
//!    is unavailable, as every private member does.
use super::*;
use crate::installed::readiness::thermal_storage::{PreferencesSave, QUARANTINE_BLOCKED};

/// Managed reply texts, by the saved value.
const ENABLED: &str = "OpenBlade will allow this exact laptop model to run on untested firmware.";
const DISABLED: &str = "OpenBlade will require the tested firmware baseline.";
/// Managed's refusal of an interactive caller that does not control the
/// console session (`ServiceRequestAccessPolicy.Evaluate`).
const INACTIVE: &str = "Another Windows session currently controls OpenBlade hardware.";

/// Managed `ControlOperationStatus.Stored` and `Failed`.
const STORED: u8 = 0;
const FAILED: u8 = 3;

impl Runtime {
    /// The reply, and whether the status carries a member to publish: the
    /// request reached the store, which holds the value now.
    pub(in super::super) async fn set_firmware_override(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        enabled: bool,
    ) -> io::Result<(Outcome, bool)> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // One mutation at a time, as managed's operation gate allows.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        let blocked = |message: String| Ok((Outcome::blocked(message), false));
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return blocked(INACTIVE.into());
        }
        let MailboxSource::Reader(reader) = &mailbox else {
            return blocked("Authenticated thermal custody is unavailable.".into());
        };
        reader.custody().verify_integrity()?;
        let storage = match self.preferences_storage(&sid, caller.session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                return blocked(format!(
                    "Saved configuration or the current session is unavailable: {error}"
                ));
            }
        };
        // The projection every request retains, so this user's saved value
        // shows in status even before any thermal request.
        reader.retain_policy(self.thermal_policy(sid, caller.session, reader.custody()));
        // Every error `save_firmware_override` returns comes from a read
        // before its transaction, so nothing was written; fatal evidence
        // still ends the Service, as a fatal capture does.
        let saved = match storage.save_firmware_override(enabled) {
            Ok(saved) => saved,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => PreferencesSave::Rejected(format!(
                "The requested intent was rejected: The saved configuration could not be read: {error}. The saved configuration is unchanged."
            )),
        };
        let stored = |message: &str| Outcome {
            status: STORED,
            message: message.into(),
        };
        let message = if enabled { ENABLED } else { DISABLED };
        Ok(match saved {
            PreferencesSave::Unchanged(_) | PreferencesSave::Stored(_) => (stored(message), true),
            PreferencesSave::Rejected(message) => (
                Outcome {
                    status: FAILED,
                    message,
                },
                false,
            ),
            PreferencesSave::Quarantined => (Outcome::blocked(QUARANTINE_BLOCKED), false),
        })
    }
}
