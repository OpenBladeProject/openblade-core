//! Managed `So6120DirectDutySession` with `So6120OwnedStopSession`
//! (`OpenBlade.FanStop.Core`) for the Service owner: the duty boundary the
//! domain coordinator drives, and the mailbox prerequisites and ledger
//! around every transfer.
//!
//! The ordering is managed's, effect by effect:
//! - a claim, a write admission and every mailbox prepare and publication
//!   capture and assess afresh (`FreshAdmission`), and the prepare and
//!   publication reassess after their durable record (`Reassess`);
//! - each transfer is admitted by the owned-Stop budgets and recorded before
//!   any port I/O (`BeginTransfer`), and its result after it;
//! - an intent is durable before its write is admitted, and a write submits
//!   only against the latest confirmed observation;
//! - any refused admission, failed record or unresolved transfer blocks the
//!   session at once; the first reason is the one the journal's fence
//!   records, as managed's `deferredFence` and `operation.Fence` do.

use super::capacity::{self, Costs};
use super::platform::{OwnedMailbox, Platform};
use super::seams::{Clock, Host, OwnerPacing};
use openblade_domain::fan_stop::admission::capture::Metadata;
use openblade_domain::fan_stop::duty::{
    self, Boundary, Disposition, Raised, ReadResult, RestoreCalls, TransferOutcome, WriteResult,
};
use openblade_domain::fan_stop::journal::{
    Checkpoint, DutyFailure, Entry, Journal, MailboxRequest, MailboxResult, Mutation, Observation,
    Owner, Transfer, mailbox_failure,
};
use openblade_domain::fan_stop::mailbox::{AutoStep, Interrupt, Ledger, Prerequisites, StopStep};
use openblade_domain::fan_stop::reservation::OperationId;

pub(super) struct Session<H: Host, C: Clock> {
    pub(super) platform: Platform<H, C>,
    pub(super) journal: Journal<H::Files>,
    /// Managed `blocked`: no further command is admitted.
    blocked: bool,
    /// The first reason the session blocked, which the operation's fence
    /// records (managed `Fence` and `deferredFence`).
    pending_fence: Option<DutyFailure>,
    /// Managed `latestObservation`.
    latest: Option<Observation>,
    sequence: i64,
    /// Managed `BoardIdentityRefusal`.
    pub(super) board_identity_refusal: Option<String>,
    entry_started: i64,
    auto_started: Option<i64>,
    /// Managed `ownedStopRestoring`.
    restoring: bool,
    /// The largest costs appended so far, which price Auto's reserve.
    costs: Costs,
}

impl<H: Host, C: Clock> Session<H, C> {
    pub(super) fn new(platform: Platform<H, C>, journal: Journal<H::Files>) -> Self {
        Self {
            platform,
            journal,
            blocked: false,
            pending_fence: None,
            latest: None,
            sequence: 0,
            board_identity_refusal: None,
            entry_started: 0,
            auto_started: None,
            restoring: false,
            costs: Costs::default(),
        }
    }

    pub(super) fn blocked(&self) -> bool {
        self.blocked
    }

    pub(super) fn latest_observation(&self) -> Option<&Observation> {
        self.latest.as_ref()
    }

    /// Managed `EnterStopped`: the entry budget starts now.
    pub(super) fn begin_entry(&mut self) {
        self.entry_started = self.platform.clock.now();
    }

    /// Managed `ReturnToAutomatic`: the Auto budget starts now, and entry
    /// admission no longer applies.
    pub(super) fn begin_auto(&mut self) {
        self.restoring = true;
        self.auto_started = Some(self.platform.clock.now());
    }

    /// Managed `Fence`: block now; the first reason is kept for the
    /// operation's durable fence.
    pub(super) fn fence(&mut self, reason: DutyFailure) {
        self.blocked = true;
        self.pending_fence.get_or_insert(reason);
    }

    /// Managed `EnsureCommands`.
    fn ensure_commands(&self) -> Result<(), Raised> {
        if self.blocked { Err(Raised) } else { Ok(()) }
    }

    /// One durable record, measured for Auto's reserve.
    fn append(&mut self, entry: Entry) -> std::io::Result<()> {
        let before = self.journal.bytes();
        let appended = self.journal.append(entry);
        self.costs.record(self.journal.bytes() - before);
        appended
    }

    /// Managed `Store`: a failed record blocks the session.
    pub(super) fn store(&mut self, entry: Entry) -> Result<(), Raised> {
        self.append(entry).map_err(|_| {
            self.fence(DutyFailure::JournalUnresolved);
            Raised
        })
    }

    /// Managed `FreshAdmission`: any refusal blocks with `AdmissionRefused`.
    fn fresh_admission(&mut self) -> Result<Metadata, Raised> {
        self.ensure_commands()?;
        self.platform.fresh_admission().map_err(|_| {
            self.fence(DutyFailure::AdmissionRefused);
            Raised
        })
    }

    /// Managed `Reassess`.
    fn reassess(&mut self, metadata: &Metadata) -> Result<(), Raised> {
        self.platform.reassess(metadata).map_err(|_| {
            self.fence(DutyFailure::AdmissionRefused);
            Raised
        })
    }

    /// Managed `SessionEntryAllowed` for the owned Stop: Auto is always
    /// allowed; entry needs no stop request, its 45 s budget and, when
    /// thermal admission is checked, the refreshed or cached entry hook.
    pub(super) fn entry_allowed(&mut self, refresh: bool, check_thermal: bool) -> bool {
        let cancelled = self.platform.host.stop_requested();
        let elapsed = self.platform.clock.now() - self.entry_started;
        let platform = &mut self.platform;
        duty::owned_stop_entry_allowed(self.restoring, cancelled, elapsed, check_thermal, || {
            // The managed hooks repeat the stop check before their read.
            !platform.host.stop_requested()
                && if refresh {
                    platform.refresh_entry_admission()
                } else {
                    platform.cached_entry_admission()
                }
        })
    }

    /// Managed `SessionTransactionAllowed` for the owned Stop.
    fn transaction_allowed(&self) -> bool {
        let now = self.platform.clock.now();
        duty::owned_stop_transaction_allowed(
            self.restoring,
            self.auto_started.map(|started| now - started),
        )
    }

    /// Managed `ContinueStopAdmitted` past its entry and restore checks,
    /// which the caller holds: no mailbox or journal I/O.
    pub(super) fn continue_stop_admitted(&mut self) -> bool {
        !self.blocked
            && !self.restoring
            && !self.platform.host.stop_requested()
            && self.platform.continue_stop_admission()
    }
}

impl<H: Host, C: Clock> Prerequisites for Session<H, C> {
    fn request_id(&mut self) -> OperationId {
        self.platform.host.new_guid()
    }

    /// Managed `Boundary.Prepare`.
    fn prepare(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt> {
        if request.write_value.is_some() && !self.entry_allowed(false, true) {
            return Ok(false);
        }
        let evidence = self.fresh_admission().map_err(|_| Interrupt::Raised)?;
        self.store(Entry::RequestPrepared(*request))
            .map_err(|_| Interrupt::Raised)?;
        self.reassess(&evidence).map_err(|_| Interrupt::Raised)?;
        Ok(true)
    }

    /// Managed `Boundary.AdmitPublication`.
    fn admit_publication(&mut self, request: &MailboxRequest) -> Result<bool, Interrupt> {
        if request.write_value.is_some() && !self.entry_allowed(false, true) {
            return Ok(false);
        }
        let evidence = self.fresh_admission().map_err(|_| Interrupt::Raised)?;
        self.store(Entry::Publication(request.id))
            .map_err(|_| Interrupt::Raised)?;
        self.reassess(&evidence).map_err(|_| Interrupt::Raised)?;
        if request.write_value.is_some() && !self.entry_allowed(false, true) {
            return Ok(false);
        }
        Ok(true)
    }
}

impl<H: Host, C: Clock> Ledger for Session<H, C> {
    /// Managed `Transfer`'s start: the session's budget, then a durable
    /// start record before any I/O.
    fn begin(&mut self, transfer: &MailboxRequest) -> Result<bool, Raised> {
        self.ensure_commands()?;
        if !self.transaction_allowed() {
            return Ok(false);
        }
        self.store(Entry::TransferBegin(Transfer {
            id: transfer.id,
            register: transfer.register,
            write_value: transfer.write_value,
        }))?;
        Ok(true)
    }

    /// Managed `Transfer`'s result: recorded unless the journal already
    /// failed, then an unresolved outcome blocks the session.
    fn finish(&mut self, result: &MailboxResult, outcome: TransferOutcome) -> Result<(), Raised> {
        let recorded = if self.journal.faulted() {
            Ok(())
        } else if outcome == TransferOutcome::NotSubmitted {
            self.store(Entry::TransferNotSubmitted(result.clone()))
        } else {
            self.store(Entry::TransferResult(result.clone()))
        };
        if outcome == TransferOutcome::Unresolved {
            self.fence(DutyFailure::CommandUnresolved);
        }
        recorded
    }
}

/// The boundary the domain `DutyOperation` drives: the session, its
/// mailbox and the mailbox's pacing, borrowed apart per call.
///
/// The mailbox is declared first so that, should it ever be dropped
/// rather than kept, the port closes before the session's pin is released
/// (managed `session.Dispose()` before `acquisition.Dispose()`).
pub(super) struct SessionBoundary<H: Host, C: Clock> {
    pub(super) mailbox: OwnedMailbox<H>,
    pub(super) session: Session<H, C>,
    pacing: OwnerPacing<C>,
}

impl<H: Host, C: Clock> SessionBoundary<H, C> {
    pub(super) fn new(session: Session<H, C>, mailbox: OwnedMailbox<H>) -> Self {
        let pacing = OwnerPacing(session.platform.clock.clone());
        Self {
            mailbox,
            session,
            pacing,
        }
    }

    /// Whether a caller's read, one more snapshot, still leaves the journal
    /// room for the held Stop's remaining verifications and the most an
    /// owned Auto (`calls`) appends.
    pub(super) fn admits_caller_read(&self, calls: RestoreCalls) -> bool {
        let costs = &self.session.costs;
        let commands = self.mailbox.snapshot_commands();
        capacity::admits(
            self.session.journal.records(),
            self.session.journal.bytes(),
            capacity::snapshot(costs, commands),
            capacity::reserve(costs, calls, commands),
        )
    }

    #[cfg(test)]
    pub(super) fn auto_price(&self, calls: RestoreCalls) -> capacity::Price {
        capacity::auto(&self.session.costs, calls, self.mailbox.snapshot_commands())
    }

    /// A mailbox fence blocks the session with the same reason.
    fn sync_fence(&mut self) {
        if let Some(reason) = self.mailbox.fence() {
            self.session.fence(reason);
        }
    }

    /// Managed `ReadSnapshot`'s and `WriteAndConfirm`'s disposition rule:
    /// unresolved once blocked.
    fn disposition(&self, otherwise: Disposition) -> Disposition {
        if self.session.blocked {
            Disposition::Unresolved
        } else {
            otherwise
        }
    }
}

impl<H: Host, C: Clock> Boundary for SessionBoundary<H, C> {
    fn cancelled(&mut self) -> bool {
        // Managed passes `CancellationToken.None` to the owned Stop's
        // coordinator; a caller's stop acts through entry admission.
        false
    }

    /// Managed `ClaimEntry`: fresh admission, then the durable claim.
    fn claim_entry(&mut self, owner: &Owner, captured_profile: i32) -> Result<bool, Raised> {
        self.session.fresh_admission()?;
        self.session.store(Entry::EntryClaim {
            owner: owner.clone(),
            profile: captured_profile,
        })?;
        Ok(true)
    }

    /// Managed `ClaimExit`.
    fn claim_exit(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised> {
        self.session.fresh_admission()?;
        self.session.store(Entry::ExitClaim(checkpoint.clone()))?;
        Ok(true)
    }

    /// Managed `ReadSnapshot`: the mailbox's snapshot, numbered and recorded
    /// before it becomes the latest observation.
    fn read_duty(&mut self) -> Result<ReadResult, Raised> {
        self.session.ensure_commands()?;
        let before = self.session.journal.bytes();
        let read = self.mailbox.read_duty(&mut self.session, &mut self.pacing);
        self.sync_fence();
        if let Some(observed) = read.board_ssid_mismatch {
            let expected = self.mailbox.contract().board_ssid().unwrap_or_default();
            self.session.board_identity_refusal = Some(format!(
                "Reported EC family mismatch (expected SSID={expected:04X}; observed SSID={observed:04X})."
            ));
        }
        let Some(timed) = read
            .snapshot
            .filter(|_| read.disposition == Disposition::Confirmed)
        else {
            return Ok(ReadResult {
                disposition: self.disposition(Disposition::DefinitelyUnsubmitted),
                observation: None,
            });
        };
        self.session.sequence += 1;
        let observation = timed.observe(
            self.session.platform.identity.owner.clone(),
            self.session.sequence,
        );
        self.session
            .store(Entry::Observation(observation.clone()))?;
        let snapshot = self.session.journal.bytes() - before;
        self.session.costs.snapshot(snapshot);
        self.session.latest = Some(observation.clone());
        Ok(ReadResult {
            disposition: Disposition::Confirmed,
            observation: Some(observation),
        })
    }

    /// Managed `RecordIntent`.
    fn record_intent(
        &mut self,
        owner: &Owner,
        mutation: &Mutation,
        observation: &Observation,
    ) -> Result<bool, Raised> {
        self.session.ensure_commands()?;
        self.session.store(Entry::Intent {
            owner: owner.clone(),
            mutation: mutation.clone(),
            observation: observation.clone(),
        })?;
        Ok(true)
    }

    /// Managed `AdmitWrite`: the entry budget without thermal admission,
    /// then fresh admission, this owner and the latest observed controls.
    fn admit_write(&mut self, owner: &Owner, mutation: &Mutation) -> Result<bool, Raised> {
        if !self.session.entry_allowed(false, false) {
            return Ok(false);
        }
        self.session.fresh_admission()?;
        Ok(*owner == self.session.platform.identity.owner
            && self
                .session
                .latest
                .as_ref()
                .is_some_and(|latest| latest.snapshot.controls == mutation.expected))
    }

    /// Managed `WriteAndConfirm` for the owned Stop: the latest observation
    /// must be the one the write was planned from, entry writes refresh
    /// entry admission first, and the mailbox submits one typed step.
    fn submit(&mut self, mutation: &Mutation, before: &Observation) -> Result<WriteResult, Raised> {
        self.session.ensure_commands()?;
        if self.session.latest.as_ref() != Some(before)
            || before.snapshot.controls != mutation.expected
        {
            self.session.fence(DutyFailure::StateChanged);
            return Ok(WriteResult {
                disposition: Disposition::Unresolved,
                transaction: None,
            });
        }
        if !self.session.restoring && !self.session.entry_allowed(true, true) {
            return Ok(WriteResult {
                disposition: Disposition::DefinitelyUnsubmitted,
                transaction: Some(MailboxResult::unsubmitted(
                    mailbox_failure::ADMISSION_REFUSED,
                )),
            });
        }
        let before = self.session.journal.bytes();
        let result = if self.session.restoring {
            AutoStep::for_mutation(mutation.register, mutation.value)
                .map(|step| self.mailbox.auto(step, &mut self.session, &mut self.pacing))
        } else {
            StopStep::for_mutation(mutation.register, mutation.value)
                .map(|step| self.mailbox.stop(step, &mut self.session, &mut self.pacing))
        };
        let write = self.session.journal.bytes() - before;
        self.session.costs.write(write);
        self.sync_fence();
        let transaction = match result {
            Some(result) => result.transaction,
            // Not one of this direction's typed steps: refused unsent.
            None => Some(MailboxResult::unsubmitted(mailbox_failure::INVALID_REQUEST)),
        };
        let confirmed = transaction.as_ref().is_some_and(MailboxResult::success);
        Ok(WriteResult {
            disposition: self.disposition(if confirmed {
                Disposition::Confirmed
            } else {
                Disposition::DefinitelyUnsubmitted
            }),
            transaction,
        })
    }

    /// Managed `RecordNotSubmitted`.
    fn record_not_submitted(
        &mut self,
        owner: &Owner,
        mutation: &Mutation,
        reason: DutyFailure,
    ) -> Result<bool, Raised> {
        self.session.ensure_commands()?;
        self.session.store(Entry::IntentNotSubmitted {
            owner: owner.clone(),
            mutation: mutation.clone(),
            reason: reason.wire(),
        })?;
        Ok(true)
    }

    /// Managed `RecordCheckpoint`.
    fn record_checkpoint(&mut self, checkpoint: &Checkpoint) -> Result<bool, Raised> {
        self.session.ensure_commands()?;
        self.session.store(Entry::Checkpoint(checkpoint.clone()))?;
        Ok(true)
    }

    /// Managed `RecordFence`: blocks the session and records the session's
    /// first reason when it blocked first, as managed's session fence
    /// reaches the operation before the operation's own reason does.
    fn record_fence(&mut self, owner: &Owner, reason: DutyFailure) -> Result<bool, Raised> {
        self.session.blocked = true;
        let reason = self.session.pending_fence.take().unwrap_or(reason);
        Ok(self
            .session
            .append(Entry::Fence {
                owner: owner.clone(),
                reason: reason.wire(),
            })
            .is_ok())
    }
}
