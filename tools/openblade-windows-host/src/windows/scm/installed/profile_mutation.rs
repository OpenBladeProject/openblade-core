//! Installed `updateProfiles`: managed `UpdateProfilesAsync`.
//!
//! Storing profiles needs no device admission. Without
//! `service-profile-triggers-v1` saving applies no hardware and always
//! answers for the stored intent alone, as managed does on its default path.
//! With it, a save that changes the active application's thermal intent
//! applies that intent as managed's full transition does
//! (`Runtime::save_profiles_locked`), with every per-write admission.
//! A save that leaves no lighting suppression held restores the keyboard
//! (`Runtime::after_profile_save`).
use super::*;
#[cfg(not(feature = "service-profile-triggers-v1"))]
use crate::installed::readiness::thermal_storage::ProfileSave;
use openblade_domain::profile_set::ProfileSet;
use openblade_domain::profile_set::update::STORED_MESSAGE;

/// The confirmed lighting members a save's lighting restore read, for the
/// status the save publishes (`LightingConfirmation`): brightness and the
/// logo wire value, each `None` to keep the published one.
pub(in super::super) type Reading = (Option<Option<u8>>, Option<Option<i32>>);

/// What a save answers: the reply, whether the saved set changed, the status
/// a reconciliation the save triggered returned, whether the reply is the
/// plain storage-only one (a reply that carries its own message is not), and
/// the lighting members its restore confirmed.
pub(in super::super) struct Updated {
    pub(in super::super) outcome: Outcome,
    pub(in super::super) stored: bool,
    pub(in super::super) snapshot: Option<Snapshot>,
    // Read by the lighting policy's restore only.
    #[cfg_attr(not(feature = "service-lighting-policy-v1"), allow(dead_code))]
    pub(in super::super) plain: bool,
    #[cfg_attr(not(feature = "service-lighting-policy-v1"), allow(dead_code))]
    pub(in super::super) reading: Reading,
}

impl Updated {
    /// A save that stored nothing.
    pub(in super::super) fn refused(outcome: Outcome) -> Self {
        Self {
            outcome,
            stored: false,
            snapshot: None,
            plain: false,
            reading: Reading::default(),
        }
    }

    /// A stored save with managed's storage-only reply.
    pub(in super::super) fn plain() -> Self {
        Self {
            outcome: Outcome {
                status: 0,
                message: STORED_MESSAGE.into(),
            },
            stored: true,
            snapshot: None,
            plain: true,
            reading: Reading::default(),
        }
    }

    /// A stored save whose reply carries its own message.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(in super::super) fn carrying(outcome: Outcome, snapshot: Option<Snapshot>) -> Self {
        Self {
            outcome,
            stored: true,
            snapshot,
            plain: false,
            reading: Reading::default(),
        }
    }
}

impl Runtime {
    // Every caller, including the shared mutation tests, passes the admitted request fields individually.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) async fn update_profiles(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        request: String,
        profiles: &ProfileSet,
        deadline: Instant,
        status: Snapshot,
    ) -> io::Result<Updated> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        // One mutation at a time, as managed's operation gate allows.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        let blocked = |message: String| Ok(Updated::refused(Outcome::blocked(message)));
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return blocked("The active interactive Windows user is required.".into());
        }
        let MailboxSource::Reader(reader) = &mailbox else {
            return blocked("Authenticated thermal custody is unavailable.".into());
        };
        reader.custody().verify_integrity()?;
        // The per-user store. Managed stores profiles without device, power
        // or controller admission. A native save takes the write capture, so
        // a locked session or an unknown AC status refuses it (a documented
        // deviation). With triggers, a save in low power takes the storage
        // capture and its deferral, and one beside a competing controller is
        // stored and applies nothing (`capture_save`).
        let saveable = match self.capture_save(&sid, caller.session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                return Ok(Updated::refused(self.refused_capture(
                    reader,
                    (&sid, caller.session),
                    "Saved configuration or the current session is unavailable",
                    &error,
                )));
            }
        };
        let Saveable { storage, fresh, .. } = saveable;
        if storage.pending() {
            return blocked(storage.pending_reason()?.into());
        }
        // The same projection a thermal mutation retains, so the saved set
        // shows in this user's status even before any thermal request.
        reader.retain_policy(self.thermal_policy(sid.clone(), caller.session, reader.custody()));
        #[cfg(feature = "service-profile-triggers-v1")]
        {
            #[cfg(feature = "service-lighting-policy-v1")]
            let who = (sid.clone(), caller.session);
            let updated = self
                .save_profiles_locked(super::triggers::Saving {
                    mailbox: &mailbox,
                    caller,
                    sid,
                    request,
                    storage: &storage,
                    fresh,
                    beside_controller: saveable.beside_controller,
                    profiles,
                    deadline,
                    status,
                })
                .await?;
            #[cfg(feature = "service-lighting-policy-v1")]
            let updated = if updated.stored {
                self.after_profile_save(
                    &mailbox,
                    (&who.0, who.1),
                    &storage,
                    deadline,
                    saveable.beside_controller,
                    updated,
                )
                .await?
            } else {
                updated
            };
            // Without triggers the block below is the tail instead.
            #[allow(clippy::needless_return)]
            return Ok(updated);
        }
        #[cfg(not(feature = "service-profile-triggers-v1"))]
        {
            // Only a reconciliation reads these, and none is composed; the
            // restore of the lighting policy reads `deadline`.
            let _ = (request, fresh);
            #[cfg(not(feature = "service-lighting-policy-v1"))]
            let _ = deadline;
            let status = status.project_private(Some(&sid));
            Ok(match storage.save_profiles(profiles, &status)? {
                ProfileSave::Stored => {
                    self.record_stored_profiles();
                    let updated = Updated::plain();
                    #[cfg(feature = "service-lighting-policy-v1")]
                    let updated = self
                        .after_profile_save(
                            &mailbox,
                            (&sid, caller.session),
                            &storage,
                            deadline,
                            false,
                            updated,
                        )
                        .await?;
                    updated
                }
                // Managed `Failed`.
                ProfileSave::Rejected(message) => Updated::refused(Outcome { status: 3, message }),
                ProfileSave::Blocked(message) => Updated::refused(Outcome::blocked(message)),
            })
        }
    }
}
