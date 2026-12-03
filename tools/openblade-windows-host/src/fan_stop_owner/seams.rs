//! The guardian process's seams: every operating-system effect the owner
//! composition needs, injected so the composition stays offline-testable.
//!
//! Slice 5a supplies the Windows implementations (the InpOut byte port, the
//! HID and controller readers, the adapter-power query) and slice 5c the
//! process shell (stop signal, journal run root, sampler worker). The owner
//! never reaches past these traits.

use core::time::Duration;
use openblade_domain::fan_stop::EndReason;
use openblade_domain::fan_stop::FanStopSettings;
use openblade_domain::fan_stop::admission::capture::{
    ControllerSource, SessionSource, SmbiosSource,
};
use openblade_domain::fan_stop::admission::driver::{DriverSource, HeldDriver};
use openblade_domain::fan_stop::admission::hid::HidSource;
use openblade_domain::fan_stop::admission::host::HostSource;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::journal::Files;
use openblade_domain::fan_stop::mailbox::{BytePort, Mailbox, Options};
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::SafetySnapshot;

/// The owner's one monotonic clock, in 100 ns ticks.
///
/// Capture stamps, per-command assessment, power and sampler ages, entry
/// and Auto budgets and the mailbox deadlines all read this clock: managed
/// `Assess` requires the capture's stamp clock to be its own
/// (`ReferenceEquals(metadata.Stamp.Clock, clock)`), and the domain leaves
/// that to the caller (`admission::capture::Stamp`). Clones share it.
pub trait Clock: Clone {
    fn now(&self) -> i64;
    /// Waits `duration`: mailbox poll pacing, and the coast interval in
    /// steps between which the owner reads the caller's stop. The owned
    /// Stop's transfers are not cancellable (managed passes
    /// `CancellationToken.None`), so this never returns early.
    fn wait(&self, duration: Duration);
}

/// Why no mailbox was opened (slice 5a's `fan_stop_port::OpenFailure`):
/// managed's exception type name and message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenRefused {
    /// `InvalidOperationException` for an owner already active in the
    /// process, `Win32Exception` for a failed device open.
    pub kind: &'static str,
    pub message: String,
}

/// A 07/8C adapter-power query that was entered and did not return a typed
/// reply: whether it reached the device is unknown (managed
/// `So6120ServicePowerReadException`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PowerQueryFailed {
    /// The failure's type name, for diagnostics.
    pub error: String,
}

/// The guardian worker's safety sampler (managed `So6120ServiceSafetySampler`):
/// an independent worker that observes volatile admission and the CPU and
/// GPU temperatures through `openblade_domain::fan_stop::sampler::SafetySampler`.
/// The owner consumes its immutable proofs and never reads a sensor itself.
pub trait Safety {
    /// Managed `WaitForInitialAsync`: waits, bounded by the maximum sample
    /// age, for the first cycle, then [`Safety::read_fresh`].
    fn wait_initial(&mut self) -> SafetySnapshot;
    /// Managed `BeginOwnedStopAsync`: later cycles sample the owned Stop;
    /// waits, bounded, for the first owned cycle.
    fn begin_owned_stop(&mut self) -> SafetySnapshot;
    /// Managed `ReadFresh`.
    fn read_fresh(&mut self) -> SafetySnapshot;
    /// Managed `Current`.
    fn current(&self) -> SafetySnapshot;
    /// Managed `End`: the first reason wins.
    fn end(&mut self, reason: EndReason, detail: &str);
    /// Managed `Dispose` (`StopMonitoring`): no further cycle.
    fn stop(&mut self);
}

/// The guardian process's operating-system seams.
pub trait Host {
    /// The share-read driver file pin (`openblade_platform_windows::
    /// fan_stop_admission::PinnedDriver` in production).
    type Pin: HeldDriver;
    /// The EC host-mailbox byte port. It exists only inside the typed
    /// [`Mailbox`] that [`Host::open_mailbox`] returns, which never exposes
    /// it (`openblade_platform_windows::fan_stop_port::InpOutPort`).
    type Port: BytePort;
    /// This run's direct-duty journal file. Its `read` returns
    /// `ErrorKind::NotFound` when the file, or the run root holding it, does
    /// not exist; that is the only read the owner treats as no earlier
    /// journal.
    type Files: Files;
    /// The safety sampler worker.
    type Safety: Safety;

    /// Managed `OperatingSystem.IsWindows()` and an x64 process.
    fn process_windows(&self) -> bool;
    fn process_x64(&self) -> bool;

    /// The admission readers (managed `So6120WindowsSupervisedMetadata`).
    fn host_source(&self) -> &dyn HostSource;
    fn smbios_source(&self) -> &dyn SmbiosSource;
    fn hid_source(&self) -> &dyn HidSource;
    fn session_source(&self) -> &dyn SessionSource;
    fn driver_source(&self) -> &dyn DriverSource;
    fn controller_source(&self) -> &dyn ControllerSource;

    /// The Service still delegates this run: its reservation is unchanged
    /// (managed `() => store.ReadReservation(operation) == reservation`).
    fn ownership_still_delegated(&mut self) -> bool;
    /// The original Service process is still running: same PID, session 0
    /// and start time (managed `OriginalServiceStillRunning`).
    fn original_service_running(&mut self) -> bool;

    /// A fresh GUID: the journal's controller session and each mailbox
    /// request and transfer identifier.
    fn new_guid(&mut self) -> OperationId;

    /// The caller asked for Auto or was lost (managed's linked `stop`
    /// token: Service and proxy signals). The shell sets it from its own
    /// threads; the owner reads it between steps.
    fn stop_requested(&self) -> bool;

    /// Managed `VerifyDeveloperAttempt`: a protected developer attempt
    /// marker blocks product Stop. `Some` names the refusal.
    fn developer_attempt_refusal(&mut self) -> Option<String>;

    /// Managed `So6120NativeAcquisition.PinDriverFile` at the expected path
    /// under `windows_directory`, which the owner reads afresh for this pin,
    /// and which the admitted metadata (`metadata_file_path`) must also name.
    fn pin_driver(
        &mut self,
        windows_directory: &str,
        metadata_file_path: Option<&str>,
    ) -> Result<Self::Pin, String>;

    /// Managed `OpenDevice` and `AttachWindowsHandle`: `contract`'s typed
    /// mailbox over the reviewed device, opened while `pin` holds the driver
    /// file (`fan_stop_port::open_mailbox` in production, which refuses a
    /// second owner in the process). The mailbox holds its own share of the
    /// pin and the process exclusion until `Mailbox::close` reports
    /// `Release::Closed`; a failed release keeps both. An `Err` holds
    /// nothing.
    fn open_mailbox(
        &mut self,
        pin: &Self::Pin,
        contract: &'static Contract,
        options: Options,
    ) -> Result<Mailbox<Self::Port>, OpenRefused>;

    /// The 07/8C adapter-power query under the delegated HID lease (managed
    /// `FanStopAdapterPowerReader.ReadAsync`): the `AdapterPowerState` wire
    /// value of a typed reply.
    fn query_adapter_power(&mut self) -> Result<i32, PowerQueryFailed>;

    /// This run's journal file in its run root. Binding it performs no I/O;
    /// see [`Host::Files`] for its absent-file contract.
    fn journal_files(&mut self) -> Self::Files;

    /// Prepares the CPU reader, bounded (managed `PrepareAsync` within
    /// 10 s), and starts the sampler worker for `settings`. `Err` names the
    /// preparation outcome; nothing is left running.
    fn start_safety(&mut self, settings: FanStopSettings) -> Result<Self::Safety, String>;

    /// Managed `publish(Status(ReturningToAutomatic, ...))` before the Auto
    /// handback (`Program.cs` 295-301). The process shell publishes it
    /// (`fan_stop_process`); it performs no device I/O.
    fn returning_to_automatic(&mut self, returning: &Returning);
}

/// What `Program.cs` 299-301 publishes before the Auto handback.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Returning {
    /// Stopped fans were observed and no later verification contradicted
    /// them (managed `stoppedObserved`): the status's confirmed state.
    pub stopped_observed: bool,
    /// A coast observation ever confirmed stopped fans (managed
    /// `progress.StopConfirmed`).
    pub stop_confirmed: bool,
    pub end_reason: EndReason,
    /// Managed `progress.ReturningReason`.
    pub reason: String,
}

/// The mailbox pacing of an owned Stop: the owner's clock, no cancellation.
pub(super) struct OwnerPacing<C: Clock>(pub(super) C);

impl<C: Clock> openblade_domain::fan_stop::mailbox::Pacing for OwnerPacing<C> {
    fn now(&mut self) -> i64 {
        self.0.now()
    }

    fn cancelled(&mut self) -> bool {
        // Managed `Transfer` replaces the token with `CancellationToken.None`
        // whenever owned-Stop hooks exist: a caller's stop is honoured by
        // entry admission, never by abandoning a running transaction.
        false
    }

    fn wait(
        &mut self,
        duration: Duration,
    ) -> Result<(), openblade_domain::fan_stop::mailbox::Interrupt> {
        self.0.wait(duration);
        Ok(())
    }
}
