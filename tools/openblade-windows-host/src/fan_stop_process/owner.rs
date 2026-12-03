//! Managed `Program.ExecuteOwner`'s surroundings
//! (`OpenBlade.FanStop.Guardian/Program.cs` 182-363) around the owner
//! engine (`fan_stop_owner`): the cross-process owner exclusion and the
//! LocalSystem session-zero check before any acquisition, the held loop and
//! its 500 ms pacing, each status publication, and the terminal result
//! recorded once before it is published.
//!
//! The engine decides every hardware step. This layer adds no command,
//! never retries one and never invents an Auto: it chooses only between
//! holding, the caller's Auto and the caller's loss, each of which consumes
//! the held owner, so Auto is attempted at most once.

use super::handles::Observed;
use super::lease::{Caller, Cause};
use super::store::{self, RunFiles};
use crate::fan_stop_owner::{
    self as engine, Clock, Failure, Host, OpenRefused, PowerQueryFailed, Recovery, Returning,
    SafetyBinding, Started, StopOwner, StopRequest, Terminal,
};
use core::any::Any;
use core::cell::Cell;
use core::time::Duration;
use openblade_domain::fan_stop::EndReason;
use openblade_domain::fan_stop::FanStopSettings;
use openblade_domain::fan_stop::admission::capture::{
    ControllerSource, SessionSource, SmbiosSource,
};
use openblade_domain::fan_stop::admission::driver::DriverSource;
use openblade_domain::fan_stop::admission::hid::HidSource;
use openblade_domain::fan_stop::admission::host::HostSource;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::guardian::{Snapshot, status, truncated};
use openblade_domain::fan_stop::mailbox::{Mailbox, Options};
use openblade_domain::fan_stop::reservation::OperationId;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;

/// Managed's held-loop wait (`stop.WaitHandle.WaitOne(500 ms)`, 291).
pub const HOLD_INTERVAL: Duration = Duration::from_millis(500);

/// Managed `So6120ServiceDutyPlatform.Acquire`'s refusal of a second owner
/// (92).
pub const OWNER_ACTIVE: &str = "An SO6120 owner is already active.";

/// The failure type a panic after acquisition reports, in place of
/// managed's exception type name.
pub const PANIC: &str = "Panic";

/// The refusal while this build composes no Windows host for the owner.
pub const NO_HOST: &str = "The guardian's Windows host is not composed into this build.";

/// Where the owner publishes its statuses: the Service channel's bounded
/// writer, which keeps only the newest unsent status (managed's channel of
/// one with `DropOldest`). It never blocks the hardware worker.
pub trait Publish {
    fn publish(&self, snapshot: Snapshot);
}

/// The owner process's operating-system checks around the engine.
pub trait OwnerSystem {
    /// The held cross-process exclusion; dropping it releases it.
    type Exclusion;

    /// Managed `RequireSystemSession` (`So6120ServiceDutyPlatform.cs`
    /// 400-405, with `FanStopGuardianTransport.RequireSystem`): LocalSystem,
    /// a 64-bit process, session zero.
    fn require_system_session(&mut self) -> Result<(), Failure>;

    /// Managed's `Global\OpenBlade.SO6120.SupervisedDirectDuty` semaphore,
    /// taken without waiting (85-92). `Ok(None)` when another owner, managed
    /// or native, holds it.
    fn try_exclusion(&mut self) -> Result<Option<Self::Exclusion>, Failure>;

    /// The retained original Service process as observed now (managed
    /// `service.HasExited`, 270 and 295).
    fn service(&mut self) -> Observed;
}

/// Status revisions and publication, shared by the shell and the engine's
/// `ReturningToAutomatic` callback.
struct Status<P> {
    operation: OperationId,
    revision: Cell<i64>,
    sink: P,
}

impl<P: Publish> Status<P> {
    /// Managed `Status()`'s `++revision`.
    fn next(&self) -> i64 {
        let revision = self.revision.get() + 1;
        self.revision.set(revision);
        revision
    }

    fn publish(&self, snapshot: Snapshot) {
        self.sink.publish(snapshot);
    }
}

/// The engine's host as the shell runs it: the operating-system host, the
/// caller's stop and the shell's `ReturningToAutomatic` publication.
pub struct ShellHost<H, K, P> {
    inner: H,
    caller: K,
    status: Rc<Status<P>>,
}

impl<H: Host, K: Caller, P: Publish> Host for ShellHost<H, K, P> {
    type Pin = H::Pin;
    type Port = H::Port;
    type Files = H::Files;
    type Safety = H::Safety;

    fn process_windows(&self) -> bool {
        self.inner.process_windows()
    }
    fn process_x64(&self) -> bool {
        self.inner.process_x64()
    }
    fn host_source(&self) -> &dyn HostSource {
        self.inner.host_source()
    }
    fn smbios_source(&self) -> &dyn SmbiosSource {
        self.inner.smbios_source()
    }
    fn hid_source(&self) -> &dyn HidSource {
        self.inner.hid_source()
    }
    fn session_source(&self) -> &dyn SessionSource {
        self.inner.session_source()
    }
    fn driver_source(&self) -> &dyn DriverSource {
        self.inner.driver_source()
    }
    fn controller_source(&self) -> &dyn ControllerSource {
        self.inner.controller_source()
    }
    fn system_session(&self) -> bool {
        self.inner.system_session()
    }
    fn ownership_still_delegated(&mut self) -> bool {
        self.inner.ownership_still_delegated()
    }
    fn original_service_running(&mut self) -> bool {
        self.inner.original_service_running()
    }
    fn new_guid(&mut self) -> OperationId {
        self.inner.new_guid()
    }
    /// Managed's linked `stop` token: either caller channel.
    fn stop_requested(&self) -> bool {
        self.caller.stopped().is_some() || self.inner.stop_requested()
    }
    fn developer_attempt_refusal(&mut self) -> Option<String> {
        self.inner.developer_attempt_refusal()
    }
    fn pin_driver(
        &mut self,
        windows_directory: &str,
        metadata_file_path: Option<&str>,
    ) -> Result<Self::Pin, String> {
        self.inner.pin_driver(windows_directory, metadata_file_path)
    }
    fn open_mailbox(
        &mut self,
        pin: &Self::Pin,
        contract: &'static Contract,
        options: Options,
    ) -> Result<Mailbox<Self::Port>, OpenRefused> {
        self.inner.open_mailbox(pin, contract, options)
    }
    fn query_adapter_power(
        &mut self,
        contract: &'static Contract,
    ) -> Result<i32, PowerQueryFailed> {
        self.inner.query_adapter_power(contract)
    }
    fn journal_files(&mut self) -> Self::Files {
        self.inner.journal_files()
    }
    fn start_safety(
        &mut self,
        settings: FanStopSettings,
        binding: SafetyBinding,
    ) -> Result<Self::Safety, String> {
        self.inner.start_safety(settings, binding)
    }
    /// `Program.cs` 299-301. The shell owns this publication; the
    /// operating-system host's own callback is not called.
    fn returning_to_automatic(&mut self, returning: &Returning) {
        let status = &self.status;
        status.publish(status::returning(
            status.operation,
            status.next(),
            returning.stop_confirmed,
            returning.stopped_observed,
            returning.end_reason,
            returning.reason.clone(),
        ));
    }
}

/// The engine's types as the shell runs them.
pub type Owned<H, K, P, C> = StopOwner<ShellHost<H, K, P>, C>;
type End<H, K, P, C> = Terminal<ShellHost<H, K, P>, C>;
type ShellRecovery<H, K, P, C> = Recovery<ShellHost<H, K, P>, C>;

/// How the owner process ends.
pub enum Exit<X, H: Host, K: Caller, P: Publish, C: Clock> {
    /// The terminal result was recorded, then published: the process exits
    /// 0 once the Service channel has sent it.
    Ended(
        #[cfg_attr(
            not(test),
            allow(dead_code, reason = "the process exits; tests read it")
        )]
        Snapshot,
    ),
    /// Read-only reconciliation is required: managed `Thread.Sleep(Infinite)`
    /// with `GC.KeepAlive`. The process keeps everything here until the
    /// operating system ends it, never releasing it in process.
    Parked(Box<Parked<X, H, K, P, C>>),
}

/// What a parked owner retains, for the life of the process.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "held for the life of the process, never read")
)]
pub struct Parked<X, H: Host, K: Caller, P: Publish, C: Clock> {
    /// The exclusion, still held after an unresolved owner outcome. A
    /// recording failure after a confirmed release has already released it
    /// (managed releases it in `acquisition.Dispose()`, 307).
    pub exclusion: Option<X>,
    /// The engine's unresolved owner, with its port, pin and journal. `None`
    /// after a recording failure, and after a panic, whose unwind left the
    /// engine's pin and port retained in `Kept`.
    pub recovery: Option<Box<ShellRecovery<H, K, P, C>>>,
    /// The `RecoveryRequired` status published.
    pub status: Snapshot,
}

/// One owned Stop in the owner process, for the run the Service reserved.
pub struct Owner<S, F, P, K> {
    pub request: StopRequest,
    pub system: S,
    pub files: F,
    pub publish: P,
    pub caller: K,
}

impl<S, F, P, K> Owner<S, F, P, K>
where
    S: OwnerSystem,
    F: RunFiles,
    P: Publish,
    K: Caller + Clone,
{
    /// Runs the owned Stop to its end. `make` builds the operating-system
    /// host and clock only after the exclusion is held; nothing before it
    /// opens a device, a driver or the journal.
    pub fn execute<H: Host, C: Clock>(
        self,
        make: impl FnOnce() -> Result<(H, C), Failure>,
    ) -> Exit<S::Exclusion, H, K, P, C> {
        let Self {
            request,
            mut system,
            files,
            publish,
            caller,
        } = self;
        let run = Run {
            files,
            status: Rc::new(Status {
                operation: request.operation,
                revision: Cell::new(0),
                sink: publish,
            }),
        };
        // 202-204: the caller's stop and the policy, before any status.
        if caller.stopped().is_some() {
            return run.conclude(
                engine::refused(&Failure::canceled(), 0, EndReason::None),
                None,
            );
        }
        if !request.settings.is_well_formed() {
            let failure = Failure::new(
                "InvalidDataException",
                "Guardian reservation has an invalid Stop policy.",
            );
            return run.conclude(engine::refused(&failure, 0, EndReason::None), None);
        }
        run.status
            .publish(status::starting(request.operation, run.status.next()));
        // `Acquire` (75, 85-92): LocalSystem in session zero, then the
        // exclusion, before the first admission read or any native open.
        if let Err(failure) = system.require_system_session() {
            return run.conclude(engine::refused(&failure, 0, EndReason::None), None);
        }
        let exclusion = match system.try_exclusion() {
            Ok(Some(exclusion)) => exclusion,
            Ok(None) => {
                let failure = Failure::new("InvalidOperationException", OWNER_ACTIVE);
                return run.conclude(engine::refused(&failure, 0, EndReason::None), None);
            }
            Err(failure) => {
                return run.conclude(engine::refused(&failure, 0, EndReason::None), None);
            }
        };
        // Acquisition has begun: a panic from here on parks with the
        // exclusion and whatever the unwind retained (managed's catch,
        // 324-361). The engine keeps its pin and port in `Kept`, which never
        // releases on drop. Only the status revision and the publication are
        // used after a panic, and neither is left half-updated.
        let mut exclusion = Some(exclusion);
        let owned = panic::catch_unwind(AssertUnwindSafe(|| {
            let (host, clock) = match make() {
                Ok(made) => made,
                Err(failure) => {
                    return run.conclude(
                        engine::refused(&failure, 0, EndReason::None),
                        exclusion.take(),
                    );
                }
            };
            let host = ShellHost {
                inner: host,
                caller: caller.clone(),
                status: run.status.clone(),
            };
            let terminal = match engine::stop(request, host, clock) {
                Started::Holding { owner, power } => run.hold(*owner, power, &mut system, &caller),
                Started::Ended(terminal) => terminal,
            };
            run.conclude(terminal, exclusion.take())
        }));
        owned.unwrap_or_else(|panic| run.panicked(panic.as_ref(), exclusion))
    }
}

/// Managed `RunOwnerAsync`'s refusal when the Service channel did not start
/// (`Program.cs` 109-116), named by `error`, the managed exception type:
/// recorded, never published, and nothing was acquired.
pub fn record_startup_refusal(
    files: &impl RunFiles,
    operation: OperationId,
    error: &str,
) -> io::Result<()> {
    store::record_owner_result(files, &status::startup_refused(operation, error))
}

struct Run<F, P> {
    files: F,
    status: Rc<Status<P>>,
}

impl<F: RunFiles, P: Publish> Run<F, P> {
    /// The held loop (259-292): the caller's stop, the Service's exit, then
    /// continuation and the due power refresh (`StopOwner::hold`), a
    /// `Stopped` status whenever the confirmed power source changes, and
    /// the 500 ms wait a stop ends early.
    fn hold<H: Host, K: Caller, C: Clock, S: OwnerSystem>(
        &self,
        mut owner: Owned<H, K, P, C>,
        mut power: i32,
        system: &mut S,
        caller: &K,
    ) -> End<H, K, P, C> {
        let operation = self.status.operation;
        self.status
            .publish(status::stopped(operation, self.status.next(), power));
        loop {
            match caller.stopped() {
                Some(Cause::Auto) => return owner.auto(),
                Some(Cause::Lost) => return owner.caller_lost(),
                None => {}
            }
            // The Service's own exit ends Stop even before a channel
            // reports it (managed 270, 295).
            if !system.service().running() {
                return owner.caller_lost();
            }
            match owner.hold() {
                Started::Ended(terminal) => return terminal,
                Started::Holding {
                    owner: next,
                    power: current,
                } => {
                    owner = *next;
                    if current != power {
                        power = current;
                        self.status
                            .publish(status::stopped(operation, self.status.next(), power));
                    }
                }
            }
            caller.pause(HOLD_INTERVAL);
        }
    }

    /// The engine's terminal result: `PublishTerminal` (record, then
    /// publish) for Completed and Refused, after their native release lets
    /// the exclusion go; `RecoveryRequired` published and parked with the
    /// exclusion still held.
    fn conclude<X, H: Host, K: Caller, C: Clock>(
        &self,
        terminal: End<H, K, P, C>,
        exclusion: Option<X>,
    ) -> Exit<X, H, K, P, C> {
        let operation = self.status.operation;
        match terminal {
            Terminal::Completed {
                stop_confirmed,
                end_reason,
                reason,
            } => {
                drop(exclusion);
                let result = status::completed(
                    operation,
                    self.status.next(),
                    stop_confirmed,
                    end_reason,
                    reason.clone(),
                );
                self.record(result, stop_confirmed, end_reason, reason)
            }
            Terminal::Refused { detail, end_reason } => {
                drop(exclusion);
                let result = status::refused(operation, self.status.next(), end_reason, detail);
                self.record(result, false, end_reason, None)
            }
            Terminal::RecoveryRequired(recovery) => {
                let published = status::recovery(
                    operation,
                    self.status.next(),
                    recovery.stop_confirmed,
                    recovery.end_reason,
                    recovery.reason.clone(),
                    recovery.failure.clone(),
                );
                self.status.publish(published.clone());
                Exit::Parked(Box::new(Parked {
                    exclusion,
                    recovery: Some(recovery),
                    status: published,
                }))
            }
        }
    }

    /// A panic after acquisition began. Unlike managed's catch, which can
    /// prove from its session that no EC command was sent and then refuse,
    /// a panic carries no such evidence: the run is left for read-only
    /// reconciliation, published and never recorded, and the process parks
    /// with `exclusion` if the unwind had not yet passed it on.
    fn panicked<X, H: Host, K: Caller, C: Clock>(
        &self,
        payload: &(dyn Any + Send),
        exclusion: Option<X>,
    ) -> Exit<X, H, K, P, C> {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("The owner panicked.");
        let failure = truncated(&format!(
            "Owned fan session needs read-only reconciliation ({PANIC}): {message}"
        ));
        let published = status::recovery(
            self.status.operation,
            self.status.next(),
            false,
            EndReason::None,
            None,
            failure,
        );
        self.status.publish(published.clone());
        Exit::Parked(Box::new(Parked {
            exclusion,
            recovery: None,
            status: published,
        }))
    }

    /// `PublishTerminal` (195-199): the result is durable before the
    /// Service can see it. A recording failure, a second owner's earlier
    /// result included, leaves this run for read-only reconciliation, as
    /// managed's catch does (324-361).
    fn record<X, H: Host, K: Caller, C: Clock>(
        &self,
        result: Snapshot,
        stop_confirmed: bool,
        end_reason: EndReason,
        reason: Option<String>,
    ) -> Exit<X, H, K, P, C> {
        match store::record_owner_result(&self.files, &result) {
            Ok(()) => {
                self.status.publish(result.clone());
                Exit::Ended(result)
            }
            Err(error) => {
                let failure = truncated(&format!(
                    "Owned fan session needs read-only reconciliation ({}): {error}",
                    store::exception(&error)
                ));
                let published = status::recovery(
                    self.status.operation,
                    self.status.next(),
                    stop_confirmed,
                    end_reason,
                    reason,
                    failure,
                );
                self.status.publish(published.clone());
                Exit::Parked(Box::new(Parked {
                    exclusion: None,
                    recovery: None,
                    status: published,
                }))
            }
        }
    }
}
