//! The Windows Dynamic Lighting advisory (managed
//! `ServiceControlRuntime.WindowsDynamicLighting.cs`). The Session Agent
//! reads the user's Windows switch and whether the exact laptop's LampArray is
//! present, which LocalSystem cannot, and reports whether Windows can
//! override OpenBlade's keyboard lighting.
//!
//! The observation is advice for the user alone. No lighting request, frame,
//! renderer, suppression, ownership or restore reads it: the lighting ownership
//! policy (`lighting_restore.rs`) stays the only thing that restores lighting.
//!
//! It is bound to the user and session that reported it and to the listed
//! model that was verified then. Status publishes it only while all three
//! still hold (`Runtime::retain_advisory`), so a lost, stale or unreadable one
//! is Unknown, and it is never saved. A verification or session that comes
//! back publishes it again, as in managed; another user's activation drops it
//! (`Runtime::forget_advisory`), and that user's own Agent reports again.
use super::*;
use openblade_domain::dynamic_lighting::Advisory;

/// What one accepted report said, and whom and what it holds for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Observation {
    sid: String,
    session: u32,
    model: String,
    advisory: Advisory,
}

impl Runtime {
    /// Whether Windows names `sid` as the user of console `session` now. An
    /// unreadable console names nobody.
    fn is_console_user(&self, sid: &str, session: u32) -> bool {
        self.console
            .get()
            .and_then(|read| read())
            .is_some_and(|(console_sid, console_session)| {
                console_sid == sid && console_session == session
            })
    }

    /// Managed's session check of a report: the caller controls the console
    /// session and is the user signed in to it.
    pub(in super::super::super) fn reports_for_console(&self, caller: Caller, sid: &str) -> bool {
        caller.logon == Logon::Interactive
            && caller.control_session == Some(caller.session)
            && self.is_console_user(sid, caller.session)
    }

    /// Keeps the advisory of an accepted report, replacing the last one.
    pub(super) fn record_advisory(
        &self,
        sid: &str,
        session: u32,
        model: String,
        advisory: Advisory,
    ) {
        *self.lighting.advisory.borrow_mut() = Some(Observation {
            sid: sid.into(),
            session,
            model,
            advisory,
        });
    }

    /// Installs the advisory on `reader`, once, as the runtime is composed:
    /// what the observation says about the laptop a status verifies.
    pub(super) fn retain_advisory(&self, reader: &super::super::super::mailbox_read::ReadSource) {
        let runtime = self.clone();
        reader.retain_advisory(Rc::new(move |verified| runtime.advisory(verified)));
    }

    /// Managed `PublishedWindowsDynamicLightingAdvisory`; the console is read
    /// only for an observation of the verified laptop.
    fn advisory(&self, verified: Option<&str>) -> Option<Advisory> {
        let observation = self.lighting.advisory.borrow().clone()?;
        let array = openblade_domain::dynamic_lighting::find(verified)?;
        (array.model_number == observation.model
            && self.is_console_user(&observation.sid, observation.session))
        .then_some(observation.advisory)
    }

    /// Managed `ForgetWindowsDynamicLightingObservationForOtherUser`, at the
    /// console user's activation.
    pub(in super::super::super) fn forget_advisory(&self, activated: &str) {
        self.lighting
            .advisory
            .borrow_mut()
            .take_if(|observation| observation.sid != activated);
    }
}
