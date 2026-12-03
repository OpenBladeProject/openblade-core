//! Managed `Program.ExecuteOwner` (`OpenBlade.FanStop.Guardian/Program.cs`)
//! for one owned Stop, with `So6120ServiceStopProgress` and the owned-Stop
//! session entry points (`EnterStopped`, `ObserveStoppedCoast`,
//! `VerifyOwnedStop`, `ContinueStopAdmitted`, `ReturnToAutomatic`).
//!
//! Its terminal rule is managed's catch: a failure with no possible EC
//! mutation, no pending native command and a confirmed native release is
//! [`Terminal::Refused`]; any other failure is [`Terminal::RecoveryRequired`],
//! which retains the port, the pin and the journal and never attempts a
//! replay, an alternate writer or a speculative Auto.

use super::platform::{Delegation, Failure, Platform};
use super::seams::{Clock, Host};
use super::session::{Session, SessionBoundary};
use core::time::Duration;
use openblade_domain::fan_stop::admission::service;
use openblade_domain::fan_stop::duty::{
    COAST_OBSERVATIONS, CoastResult, CommandEvidence, Disposition, Duties, DutyOperation,
    DutyResult, ReadResult, coast_step,
};
use openblade_domain::fan_stop::journal::{
    self, DutyFailure, Entry, Files, Identity, Journal, Recovery as JournalRecovery, Snapshot,
    profile,
};
use openblade_domain::fan_stop::mailbox::{Mailbox, Options, Release};
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::{self, OwnedPowerMonitor, PowerHooks};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use std::io;

/// Managed `Enter`'s default PWM observation budget.
const ENTRY_PWM_OBSERVATIONS: i32 = 8;
/// Managed `ObserveStoppedCoast`'s wait between observations.
const COAST_INTERVAL: Duration = Duration::from_secs(1);
/// Managed's bound on a terminal failure text.
const FAILURE_LIMIT: usize = 1024;

/// The run the Service reserved for this owner (managed
/// `FanStopGuardianReservation`).
#[derive(Clone, Copy, Debug)]
pub struct StopRequest {
    pub operation: OperationId,
    pub service_pid: i32,
    pub service_start_utc_ticks: i64,
    pub settings: FanStopSettings,
}

/// Where the owner stands after [`stop`] or [`StopOwner::hold`].
pub enum Started<H: Host, C: Clock> {
    /// Stop is held: stopped fans were observed and continuation admitted.
    /// `power` is the latest typed power source (`eligibility::power`).
    Holding {
        owner: Box<StopOwner<H, C>>,
        power: i32,
    },
    /// The owner finished.
    Ended(Terminal<H, C>),
}

/// [`StopOwner::hold`]'s result: the same two outcomes.
pub type Held<H, C> = Started<H, C>;

/// The owner's terminal result, which the process shell records and
/// publishes (managed `FanStopGuardianSnapshot`).
pub enum Terminal<H: Host, C: Clock> {
    /// Auto was confirmed, the native port and the pin were released and
    /// the journal is complete (managed phase `Completed`).
    Completed {
        stop_confirmed: bool,
        end_reason: EndReason,
        reason: Option<String>,
    },
    /// Nothing was mutated and nothing is pending; native resources are
    /// released (managed phase `Refused`, `KnownNotSubmitted`).
    Refused { detail: String },
    /// Read-only reconciliation is required (managed `RecoveryRequired`).
    RecoveryRequired(Box<Recovery<H, C>>),
}

/// An owner whose outcome is unknown. It retains everything it held.
pub struct Recovery<H: Host, C: Clock> {
    pub failure: String,
    pub reason: Option<String>,
    pub stop_confirmed: bool,
    pub end_reason: EndReason,
    retained: Retained<H, C>,
}

impl<H: Host, C: Clock> Recovery<H, C> {
    /// Whether this owner still holds the native port (and so the pin).
    pub fn retains_port(&self) -> bool {
        self.retained.mailbox.is_some()
    }

    /// Whether this owner still holds the driver pin.
    pub fn retains_pin(&self) -> bool {
        self.retained.platform.is_some()
    }
}

/// Resources an unresolved owner keeps for the life of its process: no
/// release, cleanup or invented completion (managed `Thread.Sleep(Infinite)`
/// with `GC.KeepAlive`). Dropping it leaks them on purpose.
struct Retained<H: Host, C: Clock> {
    platform: Option<Platform<H, C>>,
    mailbox: Option<Mailbox<H::Port>>,
    journal: Option<Journal<H::Files>>,
}

impl<H: Host, C: Clock> Retained<H, C> {
    const fn none() -> Self {
        Self {
            platform: None,
            mailbox: None,
            journal: None,
        }
    }
}

impl<H: Host, C: Clock> Drop for Retained<H, C> {
    fn drop(&mut self) {
        // Never release an unresolved owner's port or pin in process.
        std::mem::forget(self.mailbox.take());
        std::mem::forget(self.platform.take());
        std::mem::forget(self.journal.take());
    }
}

/// [`StopOwner::read_duty`]'s result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DutyRead {
    /// A full snapshot confirmed zero duty with direct duty still active.
    Confirmed(Snapshot),
    /// The read or its state was unresolved: the session is fenced and Auto
    /// will report recovery without any further command.
    Unresolved,
    /// No owned Stop is available to verify (managed's
    /// `InvalidOperationException`); nothing was sent.
    Unavailable,
}

/// Managed `So6120ServiceStopProgress`.
#[derive(Default)]
struct Progress {
    stop_confirmed: bool,
    incomplete: Option<String>,
    thermal: Option<String>,
}

impl Progress {
    fn completion_reason(&self) -> Option<String> {
        self.incomplete.clone().or_else(|| self.thermal.clone())
    }

    /// Managed `ReturningReason`.
    fn returning_reason(&self) -> String {
        self.completion_reason()
            .unwrap_or_else(|| "Auto requested or continuation admission ended.".into())
    }

    fn record_thermal_exit(&mut self, end_reason: EndReason, rule: Option<&str>) {
        if let (EndReason::ThermalThreshold, Some(rule)) = (end_reason, rule) {
            self.thermal.get_or_insert_with(|| {
                format!("Stop ended (endReason={end_reason:?}; rule={rule}).")
            });
        }
    }

    fn record_entry_failure(&mut self, failure: DutyFailure, detail: Option<&str>) {
        let detail = detail
            .filter(|detail| !detail.trim().is_empty())
            .map(|detail| format!(" {detail}"))
            .unwrap_or_default();
        self.incomplete.get_or_insert_with(|| {
            format!("Stop entry did not complete ({failure:?}).{detail}")
                .chars()
                .take(900)
                .collect()
        });
    }

    fn record_coast(&mut self, coast: CoastResult, end_reason: EndReason, rule: Option<&str>) {
        self.record_thermal_exit(end_reason, rule);
        if coast == CoastResult::Stopped {
            self.stop_confirmed = true;
        } else if !self.stop_confirmed {
            let thermal = match (end_reason, rule) {
                (EndReason::ThermalThreshold, Some(rule)) => format!("; rule={rule}"),
                _ => String::new(),
            };
            self.incomplete.get_or_insert_with(|| {
                format!(
                    "Stopped fans were not confirmed during coast-down ({coast:?}; endReason={end_reason:?}{thermal})."
                )
            });
        }
    }
}

/// What the owner holds when a failure must be classified.
// Transient: built once on a failure path and consumed at once.
#[allow(clippy::large_enum_variant)]
enum Resources<H: Host, C: Clock> {
    Acquired(Platform<H, C>, Mailbox<H::Port>),
    Session(DutyOperation<SessionBoundary<H, C>>),
    /// The port and pin are already released (after Auto).
    Released(CommandEvidence),
}

/// Runs one owned Stop for `request`: firmware selection, command-free
/// acquisition, the USB-C entry read, the journaled direct-zero entry, the
/// bounded coast observation and, when Stop is not held, Auto.
pub fn stop<H: Host, C: Clock>(request: StopRequest, mut host: H, clock: C) -> Started<H, C> {
    let progress = Progress::default();
    if !request.settings.is_well_formed() {
        return Started::Ended(refused(
            &Failure::new(
                "InvalidDataException",
                "Guardian reservation has an invalid Stop policy.",
            ),
            0,
        ));
    }
    // A journal already in this run's root is an earlier owner's evidence.
    // Managed refuses it only at journal creation, after opening the port;
    // the owner resolves it first, read-only, with nothing opened.
    let files = host.journal_files();
    if let Some(terminal) = earlier_journal(&files) {
        return Started::Ended(terminal);
    }
    let contract =
        match service::admit_firmware(host.process_x64(), host.host_source(), host.smbios_source())
        {
            Ok(contract) => contract,
            Err(refusal) => {
                return Started::Ended(refused(
                    &Failure::new("InvalidDataException", refusal.message()),
                    0,
                ));
            }
        };
    let controller_session = host.new_guid();
    let identity = Identity::for_service(
        &contract.evidence(),
        request.operation,
        controller_session,
        request.service_pid,
        request.service_start_utc_ticks,
    );
    let delegation = Delegation {
        service_pid: request.service_pid,
        service_start_utc_ticks: request.service_start_utc_ticks,
        settings: request.settings,
    };
    let (mut platform, port) =
        match Platform::acquire(host, clock, contract, identity.clone(), delegation) {
            Ok(acquired) => acquired,
            Err(failure) => return Started::Ended(refused(&failure, 0)),
        };
    let mailbox = Mailbox::new(contract, port, Options::DEFAULT);
    if platform.host.stop_requested() {
        let failure = Failure::new("OperationCanceledException", "The operation was canceled.");
        return Started::Ended(fail(
            Resources::Acquired(platform, mailbox),
            failure,
            &progress,
            EndReason::None,
        ));
    }
    let power = match platform.read_power_source() {
        Ok(power) => power,
        Err(query) => {
            let failure = Failure::new(
                "So6120ServicePowerReadException",
                format!(
                    "The adapter read did not establish a resolved native operation ({}).",
                    query.error
                ),
            );
            return Started::Ended(fail(
                Resources::Acquired(platform, mailbox),
                failure,
                &progress,
                EndReason::None,
            ));
        }
    };
    // Evidence scope, not a firmware command contract: the attended trials
    // and caller-loss validation cover exact RZ09-0581 at USB-C Balanced
    // only, and no reviewed source makes the Stop or Auto commands depend
    // on the adapter (`sampler::entry_power_admitted`). Managed parity;
    // widening it needs attended validation and an owner decision.
    if !sampler::entry_power_admitted(power) {
        let failure = Failure::new(
            "InvalidDataException",
            "Stop entry requires a resolved USB-C power source.",
        );
        return Started::Ended(fail(
            Resources::Acquired(platform, mailbox),
            failure,
            &progress,
            EndReason::None,
        ));
    }
    let journal = match Journal::create(files, &identity) {
        Ok(journal) => journal,
        Err(error) => {
            let failure = Failure::new("IOException", error.to_string());
            return Started::Ended(fail(
                Resources::Acquired(platform, mailbox),
                failure,
                &progress,
                EndReason::None,
            ));
        }
    };
    let boundary = SessionBoundary::new(Session::new(platform, journal), mailbox);
    let run = Run {
        operation: DutyOperation::new(identity.owner, boundary, false),
        progress,
        monitor: OwnedPowerMonitor::new(power),
        stopped_observed: false,
        end_reason: EndReason::None,
        caller_request: false,
    };
    run.enter()
}

/// The owner's check of an existing journal in its run root: absent is
/// clear; a complete one ended this run already; anything else needs
/// read-only reconciliation.
fn earlier_journal<H: Host, C: Clock>(files: &impl Files) -> Option<Terminal<H, C>> {
    let bytes = match files.read(journal::MAXIMUM_FILE_BYTES) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            return Some(recovery_without_resources(format!(
                "The run's journal could not be inspected ({:?}); it needs read-only reconciliation.",
                error.kind()
            )));
        }
        Ok(bytes) => bytes,
    };
    let inspection = journal::inspect_bytes(&bytes);
    Some(match inspection.recovery() {
        JournalRecovery::Complete => refused(
            &Failure::new(
                "IOException",
                "This run's journal is already complete; a completed journal is never a capability to resume.",
            ),
            0,
        ),
        JournalRecovery::ReadOnlyReconciliation => recovery_without_resources(format!(
            "An earlier owner's journal for this run is unresolved (records={}; fenced={}; corrupt={}); it needs read-only reconciliation.",
            inspection.records, inspection.fenced, inspection.corrupt
        )),
    })
}

fn recovery_without_resources<H: Host, C: Clock>(failure: String) -> Terminal<H, C> {
    Terminal::RecoveryRequired(Box::new(Recovery {
        failure: truncate(failure),
        reason: None,
        stop_confirmed: false,
        end_reason: EndReason::None,
        retained: Retained::none(),
    }))
}

fn truncate(text: String) -> String {
    if text.chars().count() <= FAILURE_LIMIT {
        text
    } else {
        text.chars().take(FAILURE_LIMIT).collect()
    }
}

/// Managed's `Refused` publication for a clean failure.
fn refused<H: Host, C: Clock>(failure: &Failure, resolved_commands: i32) -> Terminal<H, C> {
    Terminal::Refused {
        detail: truncate(format!(
            "Stop admission refused; no EC mutation and no pending native command. Resolved EC commands: {resolved_commands}. ({}): {}",
            failure.kind, failure.message
        )),
    }
}

/// Managed `ExecuteOwner`'s catch: release and refuse only when nothing may
/// have been mutated, no native operation is pending and the port closes;
/// otherwise retain everything for read-only reconciliation.
fn fail<H: Host, C: Clock>(
    resources: Resources<H, C>,
    failure: Failure,
    progress: &Progress,
    end_reason: EndReason,
) -> Terminal<H, C> {
    let (mut platform, mailbox, journal, evidence) = match resources {
        Resources::Acquired(platform, mailbox) => {
            let evidence = mailbox.evidence();
            (Some(platform), Some(mailbox), None, evidence)
        }
        Resources::Session(operation) => {
            let boundary = operation.into_boundary();
            let evidence = boundary.mailbox.evidence();
            (
                Some(boundary.session.platform),
                Some(boundary.mailbox),
                Some(boundary.session.journal),
                evidence,
            )
        }
        Resources::Released(evidence) => (None, None, None, evidence),
    };
    if let Some(platform) = &mut platform {
        platform.stop_monitoring();
    }
    let native_unresolved = platform.as_ref().is_some_and(Platform::power_unresolved);
    let mut mailbox = mailbox;
    if failure.kind != "So6120ServiceNativeReleaseException"
        && !native_unresolved
        && evidence.clean_no_mutation()
    {
        let release = mailbox.take().map_or(Release::Closed, Mailbox::close);
        drop(journal);
        if release == Release::Closed {
            if let Some(platform) = &mut platform {
                platform.release_pin();
            }
            return refused(&failure, evidence.commands_completed);
        }
        // An unconfirmed native release retains the pin and exclusion.
        return recovery(
            Retained {
                platform,
                mailbox: None,
                journal: None,
            },
            &Failure::new(
                "So6120ServiceNativeReleaseException",
                "Native acquisition release is unresolved; owner exclusion is retained.",
            ),
            progress,
            end_reason,
        );
    }
    recovery(
        Retained {
            platform,
            mailbox,
            journal,
        },
        &failure,
        progress,
        end_reason,
    )
}

fn recovery<H: Host, C: Clock>(
    retained: Retained<H, C>,
    failure: &Failure,
    progress: &Progress,
    end_reason: EndReason,
) -> Terminal<H, C> {
    Terminal::RecoveryRequired(Box::new(Recovery {
        failure: truncate(format!(
            "Owned fan session needs read-only reconciliation ({}): {}",
            failure.kind, failure.message
        )),
        reason: progress.completion_reason(),
        stop_confirmed: progress.stop_confirmed,
        end_reason,
        retained,
    }))
}

/// One owned Stop in progress, after its session exists.
struct Run<H: Host, C: Clock> {
    operation: DutyOperation<SessionBoundary<H, C>>,
    progress: Progress,
    monitor: OwnedPowerMonitor,
    stopped_observed: bool,
    end_reason: EndReason,
    /// The caller asked for Auto or was lost (`StopOwner::auto`).
    caller_request: bool,
}

/// A held owned Stop: the only handle that can verify, hold or end it.
pub struct StopOwner<H: Host, C: Clock> {
    run: Run<H, C>,
}

impl<H: Host, C: Clock> StopOwner<H, C> {
    /// The typed duty read of a held Stop (managed `VerifyOwnedStop`): one
    /// journaled snapshot that must show zero duty with direct duty active.
    pub fn read_duty(&mut self) -> DutyRead {
        match self.run.verify_owned_stop() {
            Ok(ReadResult {
                disposition: Disposition::Confirmed,
                observation: Some(observation),
            }) => DutyRead::Confirmed(observation.snapshot),
            Ok(_) => DutyRead::Unresolved,
            Err(_) => DutyRead::Unavailable,
        }
    }

    /// One iteration of managed's held-Stop loop: continuation admission,
    /// and a typed power refresh when the last one is due. The shell waits
    /// 500 ms between calls.
    pub fn hold(mut self) -> Held<H, C> {
        let run = &mut self.run;
        if run.stop_requested() || !run.session().continue_stop_admitted() {
            return Started::Ended(self.run.finish());
        }
        if run.session().platform.power_observation_due() {
            match run.before_held_stop() {
                Err(failure) => return Started::Ended(self.run.fail(failure)),
                Ok(false) => {
                    if run.monitor.end_reason() != EndReason::None {
                        run.end_reason = run.monitor.end_reason();
                    }
                    return Started::Ended(self.run.finish());
                }
                Ok(true) => {}
            }
        }
        let power = run.monitor.current();
        Started::Holding {
            owner: Box::new(self),
            power,
        }
    }

    /// The caller's Auto: ends Stop through the owned handback.
    pub fn auto(mut self) -> Terminal<H, C> {
        self.run.caller_request = true;
        self.run.finish()
    }

    /// The caller was lost: the same Auto handback, exactly once.
    pub fn caller_lost(self) -> Terminal<H, C> {
        self.auto()
    }
}

/// The domain power monitor's effects over a held session.
struct Hooks<'a, H: Host, C: Clock> {
    run: &'a mut Run<H, C>,
}

impl<H: Host, C: Clock> PowerHooks for Hooks<'_, H, C> {
    type Error = Failure;

    fn continuation(&mut self) -> bool {
        self.run.session().continue_stop_admitted()
    }

    fn read_power(&mut self) -> Result<i32, Failure> {
        self.run
            .session()
            .platform
            .read_power_source()
            .map_err(|query| Failure::new("So6120ServicePowerReadException", query.error))
    }

    /// Managed `ExecuteOwner`'s verification callback.
    fn verify_owned_stopped(&mut self) -> Result<bool, Failure> {
        let verification = self.run.verify_owned_stop()?;
        let Some(observation) = verification
            .observation
            .filter(|_| verification.disposition == Disposition::Confirmed)
        else {
            return Err(Failure::new(
                "InvalidDataException",
                "Power change altered owned fan state.",
            ));
        };
        if observation.snapshot.tach1 != 0 || observation.snapshot.tach2 != 0 {
            self.run.stopped_observed = false;
            return Ok(false);
        }
        Ok(self.run.session().platform.continue_stop_admission())
    }
}

impl<H: Host, C: Clock> Run<H, C> {
    fn session(&mut self) -> &mut Session<H, C> {
        &mut self.operation.boundary_mut().session
    }

    fn stop_requested(&mut self) -> bool {
        self.caller_request || self.session().platform.host.stop_requested()
    }

    fn fail(self, failure: Failure) -> Terminal<H, C> {
        let progress = self.progress;
        fail(
            Resources::Session(self.operation),
            failure,
            &progress,
            self.end_reason,
        )
    }

    /// Managed `EnterStopped`, then `ExecuteOwner`'s branch on its result.
    fn enter(mut self) -> Started<H, C> {
        if self.stop_requested() {
            return Started::Ended(self.fail(Failure::new(
                "OperationCanceledException",
                "The operation was canceled.",
            )));
        }
        self.session().begin_entry();
        let entry = if self.session().entry_allowed(true, true) {
            // Zero is the destination: unchanged staging bytes are skipped
            // and FE is published last.
            self.operation
                .enter(profile::BALANCED, Duties::STOP, ENTRY_PWM_OBSERVATIONS)
        } else {
            self.operation.declined(DutyFailure::AdmissionRefused)
        };
        let stopped = entry.success() && entry.direct_entry_confirmed;
        if !stopped {
            let session = self.session();
            let refusal = session
                .board_identity_refusal
                .clone()
                .or_else(|| session.platform.entry_refusal.clone());
            self.progress
                .record_entry_failure(entry.failure, refusal.as_deref());
        }
        if entry.commands_fenced || entry.cleanup_checkpoint.is_none() {
            let detail = self
                .session()
                .board_identity_refusal
                .clone()
                .or_else(|| self.session().platform.entry_refusal.clone())
                .map(|refusal| format!(" {refusal}"))
                .unwrap_or_default();
            let message = format!(
                "Stop entry did not establish an owned cleanup checkpoint ({:?}).{detail}",
                entry.failure
            );
            return Started::Ended(self.fail(Failure::new("InvalidDataException", message)));
        }
        if !stopped {
            return Started::Ended(self.finish());
        }
        self.session().platform.begin_owned_stop();
        let coast = match self.observe_stopped_coast() {
            Ok(coast) => coast,
            Err(failure) => return Started::Ended(self.fail(failure)),
        };
        let (end_reason, rule) = self.session().platform.safety_end();
        self.progress.record_coast(coast, end_reason, rule);
        if coast == CoastResult::Stopped {
            self.stopped_observed = true;
        }
        if coast == CoastResult::Unresolved {
            return Started::Ended(self.fail(Failure::new(
                "InvalidDataException",
                "Stopped-fan coast observation is unresolved.",
            )));
        }
        // A completed tach-zero observation stays history, but held Stop is
        // published only while the independent sampler still admits it.
        let retain = coast == CoastResult::Stopped
            && self.session().platform.continue_stop_admission()
            && match self.before_held_stop() {
                Ok(retain) => retain,
                Err(failure) => return Started::Ended(self.fail(failure)),
            };
        if self.monitor.end_reason() != EndReason::None {
            self.end_reason = self.monitor.end_reason();
        }
        if retain {
            let power = self.monitor.current();
            Started::Holding {
                owner: Box::new(StopOwner { run: self }),
                power,
            }
        } else {
            Started::Ended(self.finish())
        }
    }

    fn before_held_stop(&mut self) -> Result<bool, Failure> {
        let mut monitor = self.monitor;
        let result = monitor.before_held_stop(&mut Hooks { run: self });
        self.monitor = monitor;
        result
    }

    fn before_coast_observation(&mut self) -> Result<bool, Failure> {
        let mut monitor = self.monitor;
        let result = monitor.before_coast_observation(&mut Hooks { run: self });
        self.monitor = monitor;
        result
    }

    /// Managed `ObserveStoppedCoast`: at most four observations, one second
    /// apart, each after continuation and power admission.
    fn observe_stopped_coast(&mut self) -> Result<CoastResult, Failure> {
        for _ in 0..COAST_OBSERVATIONS {
            if self.stop_requested() || !self.session().continue_stop_admitted() {
                return Ok(CoastResult::AutomaticRequired);
            }
            self.session().platform.clock.wait(COAST_INTERVAL);
            if self.stop_requested() {
                return Ok(CoastResult::AutomaticRequired);
            }
            // A lower source is verified by the observation below.
            if !self.before_coast_observation()? || !self.session().continue_stop_admitted() {
                return Ok(CoastResult::AutomaticRequired);
            }
            if let Some(coast) = coast_step(&self.verify_owned_stop()?, false) {
                return Ok(coast);
            }
        }
        Ok(CoastResult::AutomaticRequired)
    }

    /// Managed `VerifyOwnedStop`: refused unsent while the session is
    /// blocked or no confirmed Stop exists.
    fn verify_owned_stop(&mut self) -> Result<ReadResult, Failure> {
        if self.session().blocked() || self.operation.latest().is_none() {
            return Err(Failure::new(
                "InvalidOperationException",
                "No confirmed owned Stop is available to verify.",
            ));
        }
        Ok(self.operation.verify_owned_stop())
    }

    /// `ExecuteOwner` after Stop: the end reason, then managed
    /// `ReturnToAutomatic` from the latest checkpoint, the native release
    /// and the journal's completion check.
    fn finish(mut self) -> Terminal<H, C> {
        if self.stop_requested() {
            self.end_reason = EndReason::CallerRequest;
        } else if self.end_reason == EndReason::None {
            let (sampler_end, _) = self.session().platform.safety_end();
            self.end_reason = if sampler_end == EndReason::None {
                EndReason::SafetyCondition
            } else {
                sampler_end
            };
        }
        let (_, rule) = self.session().platform.safety_end();
        self.progress.record_thermal_exit(self.end_reason, rule);
        // Program.cs publishes `ReturningToAutomatic` before `ReturnToAutomatic`.
        let (stopped, reason) = (self.stopped_observed, self.progress.returning_reason());
        self.session()
            .platform
            .host
            .returning_to_automatic(stopped, &reason);
        // Managed `BeginInvocation`: a fenced session admits no Auto.
        if self.session().blocked() {
            return self.fail(Failure::new(
                "InvalidOperationException",
                "The session is fenced; no commands are admitted.",
            ));
        }
        if self.operation.latest().is_none() {
            return self.fail(Failure::new(
                "InvalidOperationException",
                "No unused in-memory cleanup checkpoint.",
            ));
        }
        self.session().begin_auto();
        let automatic = self.restore();
        if !automatic.success()
            || !automatic.normal_mode_observed
            || !automatic.cleanup_confirmed
            || automatic.commands_fenced
        {
            let message = format!("Auto handback is unresolved ({:?}).", automatic.failure);
            return self.fail(Failure::new("InvalidDataException", message));
        }
        self.release()
    }

    /// Managed `RestoreWorkflow`: Auto, then the durable completion.
    fn restore(&mut self) -> DutyResult {
        let mut result = self.operation.restore();
        if !result.success() {
            return result;
        }
        let owner = self.session().platform.identity.owner.clone();
        let generation = self
            .operation
            .latest()
            .map_or(0, |checkpoint| checkpoint.generation);
        let observation_sequence = self
            .session()
            .latest_observation()
            .map_or(0, |observation| observation.sequence);
        let completed = self.session().store(Entry::Complete {
            owner,
            generation,
            observation_sequence,
        });
        if completed.is_err() {
            // Managed `Store` fences the operation at once.
            self.operation.fence(DutyFailure::JournalUnresolved);
            result.failure = DutyFailure::JournalUnresolved;
            result.cleanup_checkpoint = None;
            result.commands_fenced = true;
            result.durable_fence_confirmed = self.operation.durable_fence_confirmed();
        }
        result
    }

    /// Managed `session.Dispose()` then `acquisition.Dispose()`: the port
    /// closes before the pin is released, then the journal must inspect
    /// complete.
    fn release(self) -> Terminal<H, C> {
        let Self {
            operation,
            progress,
            end_reason,
            ..
        } = self;
        let boundary = operation.into_boundary();
        let evidence = boundary.mailbox.evidence();
        let mut platform = boundary.session.platform;
        let journal = boundary.session.journal;
        platform.stop_monitoring();
        if boundary.mailbox.close() != Release::Closed {
            return recovery(
                Retained {
                    platform: Some(platform),
                    mailbox: None,
                    journal: Some(journal),
                },
                &Failure::new(
                    "So6120ServiceNativeReleaseException",
                    "Native release is unresolved; driver pin and exclusion remain retained.",
                ),
                &progress,
                end_reason,
            );
        }
        platform.release_pin();
        // Native close and journal completion are independent proofs.
        let complete = journal::inspect(journal.files())
            .is_ok_and(|inspection| inspection.recovery() == JournalRecovery::Complete);
        drop(journal);
        drop(platform);
        if !complete {
            return fail(
                Resources::Released(evidence),
                Failure::new("InvalidDataException", "Guardian journal is not complete."),
                &progress,
                end_reason,
            );
        }
        Terminal::Completed {
            stop_confirmed: progress.stop_confirmed,
            end_reason,
            reason: progress.completion_reason(),
        }
    }
}
