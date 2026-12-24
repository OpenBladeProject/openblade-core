//! Managed `GuardianFanStopBackend` (`OpenBlade.Service/GuardianFanStopBackend.cs`):
//! the Service's evidence rules over its guardian client.
//!
//! The client owns the reservation, the launch, the pipe and the owner's
//! receipt (`openblade_windows_host::fan_stop_client`). This adapter owns the
//! operation identity, the hardware lease and what the Service accepts as
//! evidence:
//!
//! - a Stop allocates a fresh operation, and takes the exclusive hardware
//!   lease before it dispatches ([`Backend::begin_stop`], then
//!   [`Backend::dispatch`], which cannot be called without the lease);
//! - a start that was not submitted, or a lease that could not be taken,
//!   restores the previous operation and its evidence;
//! - accepted evidence only advances: a foreign operation, a lower revision,
//!   a changed status at the same revision, a withdrawn Stop confirmation or
//!   a withdrawn release fences the backend for the process;
//! - the lease is dropped only when the accepted status is released;
//! - Auto is forwarded to the client once per operation and never replayed;
//!   one asked for while the dispatch is pending is held until the client
//!   has the operation.
//!
//! Managed awaits the lease inside `SubmitAsync`. Here the caller awaits it
//! between the two halves, so no borrow of this state is held across a wait
//! and a canceled wait is undone by [`Backend::abort_stop`].
use openblade_windows_host::fan_stop_client::{
    Availability, FanStopSettings, GuardianClient, OperationId, Phase, Snapshot,
    StartupDisposition, Submission,
};
use std::sync::Arc;

/// Managed's fence texts (`GuardianFanStopBackend.Snapshot`).
const INCONSISTENT: &str = "Guardian evidence previously became inconsistent.";
const UNOWNED: &str = "An unowned guardian operation cannot be adopted.";
const CHANGED: &str = "Guardian operation identity or monotonic evidence changed.";
const DISPATCH_PENDING: &str = "Guardian dispatch is pending.";

/// The exclusive hardware lease of one operation: managed's `IDisposable`
/// from `AcquireFanStopHardwareLeaseAsync`. Dropping it is the release.
pub(super) struct Lease(#[allow(dead_code)] Box<dyn std::any::Any>);

impl Lease {
    pub(super) fn new(held: impl std::any::Any) -> Self {
        Self(Box::new(held))
    }
}

/// A Stop that allocated its operation and has not dispatched: what
/// [`Backend::abort_stop`] restores.
pub(super) struct Dispatch {
    previous_operation: OperationId,
    previous_evidence: Option<Snapshot>,
}

pub(super) struct Backend {
    client: Arc<dyn GuardianClient>,
    new_operation: Box<dyn Fn() -> OperationId>,
    operation: OperationId,
    accepted: Option<Snapshot>,
    auto_requested: bool,
    /// An Auto asked for while the Stop's dispatch was pending: the client
    /// does not know the operation yet, so it is forwarded once it does.
    auto_held: bool,
    /// The client's reply to a held Auto that `dispatch` forwarded, until
    /// the controller reads it.
    held_auto_reply: Option<Submission>,
    fenced: bool,
    dispatch_pending: bool,
    lease: Option<Lease>,
    settings: FanStopSettings,
}

impl Backend {
    pub(super) fn new(
        client: Arc<dyn GuardianClient>,
        new_operation: impl Fn() -> OperationId + 'static,
    ) -> Self {
        Self {
            client,
            new_operation: Box::new(new_operation),
            operation: OperationId::EMPTY,
            accepted: None,
            auto_requested: false,
            auto_held: false,
            held_auto_reply: None,
            fenced: false,
            dispatch_pending: false,
            lease: None,
            settings: FanStopSettings::default(),
        }
    }

    /// Managed `ConfigureSettings`: the thermal policy of the next owner.
    /// False, changing nothing, for malformed settings or while an
    /// unreleased owner holds another policy.
    pub(super) fn configure_settings(&mut self, value: FanStopSettings) -> bool {
        if !value.is_well_formed()
            || self.has_operation() && !self.snapshot().released() && self.settings != value
        {
            return false;
        }
        self.settings = value;
        true
    }

    pub(super) fn has_operation(&self) -> bool {
        self.operation != OperationId::EMPTY
    }

    /// Managed `HasUnreleasedOperation`, over accepted evidence only.
    fn has_unreleased_operation(&self) -> bool {
        self.has_operation()
            && (self.fenced || !self.accepted.as_ref().is_some_and(Snapshot::released))
    }

    /// Managed `UnavailableReason` and `UnavailableMessage`: availability
    /// gates new owners only, so an unreleased one keeps its status and its
    /// Auto whatever the client reports now.
    pub(super) fn availability(&self) -> Availability {
        if self.has_unreleased_operation() {
            Availability::AVAILABLE
        } else {
            self.client.availability()
        }
    }

    pub(super) fn startup(&self) -> StartupDisposition {
        self.client.startup_disposition()
    }

    /// Managed `BlocksOrdinaryHardware`.
    pub(super) fn blocks_ordinary_hardware(&self) -> bool {
        self.fenced
            || self.startup() != StartupDisposition::Clear
            || self.lease.is_some()
            || self.has_operation() && !self.accepted.as_ref().is_some_and(Snapshot::released)
    }

    /// Whether the hardware lease is held.
    #[cfg(test)]
    pub(super) fn holds_lease(&self) -> bool {
        self.lease.is_some()
    }

    /// Managed `Snapshot`: reads the client's status, accepts it under the
    /// evidence rules and releases the lease on a released one.
    pub(super) fn snapshot(&mut self) -> Snapshot {
        let next = self.client.snapshot();
        if self.fenced {
            return self.failed(INCONSISTENT);
        }
        if !self.has_operation() {
            if next.operation != OperationId::EMPTY || next.phase != Phase::Idle {
                self.fenced = true;
                return self.failed(UNOWNED);
            }
            return next;
        }
        if self.dispatch_pending && next.operation != self.operation {
            return Snapshot {
                reason: Some(DISPATCH_PENDING.into()),
                ..Snapshot::new(self.operation, 0, Phase::Starting)
            };
        }
        let regressed = self.accepted.as_ref().is_some_and(|accepted| {
            next.revision < accepted.revision
                || next.revision == accepted.revision && next != *accepted
                || accepted.stop_confirmed && !next.stop_confirmed
                || accepted.released() && !next.released()
        });
        if next.operation != self.operation || next.revision < 0 || regressed {
            self.fenced = true;
            return self.failed(CHANGED);
        }
        if next.released() {
            // The only release of a dispatched operation's lease.
            self.lease = None;
        }
        self.accepted = Some(next.clone());
        next
    }

    /// Managed `SubmitAsync(Automatic)`: one latched request per operation.
    /// A lost reply must never cause a second one; the owner latches Auto
    /// too, and handles a lost client by itself.
    pub(super) fn submit_auto(&mut self) -> Submission {
        if !self.has_operation() || self.snapshot().released() {
            return Submission::NotSubmitted;
        }
        if self.fenced || self.snapshot().unresolved {
            return Submission::Uncertain;
        }
        if self.auto_requested || self.auto_held {
            return Submission::Submitted;
        }
        if self.dispatch_pending {
            // Managed serializes Stop and Auto under its operation gate. An
            // Auto that still arrives before the client has the operation
            // would be refused there and then swallowed by this latch, so
            // it is held for `dispatch`.
            self.auto_held = true;
            return Submission::Submitted;
        }
        self.auto_requested = true;
        self.client.request_auto(self.operation)
    }

    /// The first half of managed `SubmitAsync(Stop)`: refuses while fenced,
    /// while startup is not Clear or while an operation is unreleased, then
    /// allocates the next operation. The caller takes the hardware lease and
    /// calls [`dispatch`](Self::dispatch), or [`abort_stop`](Self::abort_stop).
    pub(super) fn begin_stop(&mut self) -> Result<Dispatch, Submission> {
        if self.fenced
            || self.startup() != StartupDisposition::Clear
            || self.has_operation() && !self.snapshot().released()
        {
            return Err(Submission::NotSubmitted);
        }
        // Unowned evidence is checked before a fresh operation is allocated.
        if !self.has_operation() && self.snapshot().unresolved {
            return Err(Submission::Uncertain);
        }
        let operation = (self.new_operation)();
        if operation == OperationId::EMPTY {
            // Managed's `Guid.NewGuid` cannot fail; a failed generator here
            // starts nothing.
            return Err(Submission::NotSubmitted);
        }
        let dispatch = Dispatch {
            previous_operation: self.operation,
            previous_evidence: self.accepted.take(),
        };
        self.operation = operation;
        self.auto_requested = false;
        self.auto_held = false;
        self.dispatch_pending = true;
        Ok(dispatch)
    }

    /// Managed's `catch when (!dispatched)`: the lease was not taken, so
    /// nothing was dispatched and the previous operation stands.
    pub(super) fn abort_stop(&mut self, dispatch: Dispatch) {
        self.lease = None;
        self.operation = dispatch.previous_operation;
        self.accepted = dispatch.previous_evidence;
        self.dispatch_pending = false;
        self.auto_held = false;
    }

    /// The second half of managed `SubmitAsync(Stop)`, under the lease. A
    /// start the client did not submit releases the lease and restores the
    /// previous operation; any other reply keeps both, because only the
    /// client's later statuses can resolve this exact run.
    pub(super) fn dispatch(&mut self, dispatch: Dispatch, lease: Lease) -> Submission {
        self.lease = Some(lease);
        let result = self.client.start(self.operation, self.settings);
        if result == Submission::NotSubmitted {
            self.abort_stop(dispatch);
        }
        self.dispatch_pending = false;
        if std::mem::take(&mut self.auto_held) {
            // The one Auto of this operation, now that the client has it.
            // Its reply is the controller's to judge, as a direct one is.
            self.auto_requested = true;
            self.held_auto_reply = Some(self.client.request_auto(self.operation));
        }
        result
    }

    /// The client's reply to the held Auto the last `dispatch` forwarded,
    /// once.
    pub(super) fn take_held_auto_reply(&mut self) -> Option<Submission> {
        self.held_auto_reply.take()
    }

    /// Managed `DisposeAsync`'s first half: the client refuses later starts
    /// and latches Auto. It never terminates the owner.
    pub(super) fn close(&mut self) {
        self.client.close();
    }

    /// The client, for the bounded wait of managed `DisposeAsync`, which
    /// runs off the runtime thread.
    pub(super) fn client(&self) -> Arc<dyn GuardianClient> {
        self.client.clone()
    }

    fn failed(&self, reason: &str) -> Snapshot {
        Snapshot {
            stop_confirmed: self
                .accepted
                .as_ref()
                .is_some_and(|accepted| accepted.stop_confirmed),
            unresolved: true,
            failure: Some(reason.into()),
            ..Snapshot::new(
                self.operation,
                self.accepted
                    .as_ref()
                    .map_or(0, |accepted| accepted.revision),
                Phase::RecoveryRequired,
            )
        }
    }
}

#[cfg(test)]
#[path = "fan_stop_backend_tests.rs"]
pub(super) mod tests;
