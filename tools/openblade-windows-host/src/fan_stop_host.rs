//! The guardian process's Windows [`Host`] for the Fan Stop owner (plan
//! slice 5c-2), behind `service-fan-stop-guardian-host-v1`.
//!
//! [`WindowsHost`] answers each owner seam from code that already exists
//! wherever it can:
//!
//! - admission readers, the process facts, the driver pin and the typed
//!   mailbox are slice 5a's (`openblade_platform_windows::fan_stop_admission`
//!   and `fan_stop_port`), unchanged: [`SharedPin`] only shares the pin so
//!   5a's `open_mailbox`, which takes `&Arc<PinnedDriver>`, keeps its own
//!   share and its process latch;
//! - the journal files ([`journal`]) live in the guardian store the Service
//!   already verifies at startup (`fan_stop_store`), through the shared
//!   protected-path primitives;
//! - the adapter-power query ([`adapter_power`]) is the protocol crate's
//!   07/8C codec under the managed reader's policy, over an
//!   [`AdapterChannel`]: in production [`WindowsAdapterChannel`], the shared
//!   control HID transport on the exact control collection;
//! - the safety sampler ([`safety`]) is the domain's `SafetySampler` driven
//!   by a worker and a reader thread, over an injected [`TemperatureSource`]
//!   and the volatile admission the owner itself uses: in production
//!   [`Temperatures`] ([`temperature`]), the installed CPU temperature helper
//!   and NVML through the readers the Service's live readings use.
//!
//! The process shell (slice 5c-1, `fan_stop_process`) owns every signal:
//! the stop request, the delegated reservation and the original Service's
//! liveness reach the host as closures in a [`Shell`], and the shell
//! publishes the statuses itself. The shell also holds the cross-process
//! owner exclusion and runs its session-zero and SYSTEM checks before it
//! builds a host; the owner rechecks SYSTEM in session 0 at every capture
//! through [`Host::system_session`]. It builds the host for the run `stop`
//! runs, on the clock `stop` reads, and `stop` refuses a host whose
//! [`Host::run`] is another run's.

pub mod adapter_power;
pub mod journal;
pub mod safety;
pub mod temperature;
#[cfg(test)]
mod tests;

pub use adapter_power::{AdapterChannel, ChannelFailure, QueryReport, WindowsAdapterChannel};
pub use safety::{SamplerWorker, TemperatureSource};
pub use temperature::Temperatures;

use crate::fan_stop_owner::{
    Clock, Host, OpenRefused, PowerQueryFailed, Returning, SafetyBinding, VolatileSources,
};
use journal::{GuardianStorage, RunJournal};
use openblade_domain::fan_stop::FanStopSettings;
use openblade_domain::fan_stop::admission::SourceError;
use openblade_domain::fan_stop::admission::capture::{
    ControllerSource, Controllers, SessionSource, SmbiosSource,
};
use openblade_domain::fan_stop::admission::driver::{DriverSource, HeldDriver};
use openblade_domain::fan_stop::admission::hid::HidSource;
use openblade_domain::fan_stop::admission::host::HostSource;
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::mailbox::{Mailbox, Options};
use openblade_domain::fan_stop::reservation::OperationId;
use openblade_domain::fan_stop::sampler::SessionMetadata;
use openblade_platform_windows::fan_stop_admission::{
    PROCESS_WINDOWS, PROCESS_X64, PinFailure, PinnedDriver, WindowsAdmissionReaders,
    pin_driver_file,
};
use openblade_platform_windows::fan_stop_port::{self, InpOutPort, OpenFailure};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The owner's one monotonic clock: 100 ns ticks of `Instant` since the
/// clock was made, starting at 1 so no stamp reads as unset. Clones share
/// the origin, and clocks that share it compare equal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> i64 {
        let ticks = self.origin.elapsed().as_nanos() / 100;
        i64::try_from(ticks).unwrap_or(i64::MAX - 1) + 1
    }

    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// A shared driver pin. Slice 5a's `open_mailbox` takes its own share of the
/// pin, so the file stays held until both the owner's and the port's shares
/// are dropped. Every `HeldDriver` read is the pin's own.
#[derive(Debug)]
pub struct SharedPin<T = PinnedDriver>(Arc<T>);

impl<T> SharedPin<T> {
    pub fn new(pin: T) -> Self {
        Self(Arc::new(pin))
    }
}

impl<T: HeldDriver> HeldDriver for SharedPin<T> {
    fn is_held(&self) -> bool {
        self.0.is_held()
    }

    fn path(&self) -> &str {
        self.0.path()
    }

    fn bytes(&self) -> Result<u64, SourceError> {
        self.0.bytes()
    }
}

/// Slice 5a's open failure as the owner's refusal: managed's exception type
/// and message.
pub fn open_refused(failure: OpenFailure) -> OpenRefused {
    OpenRefused {
        kind: match failure {
            OpenFailure::OwnerActive => "InvalidOperationException",
            OpenFailure::Device { .. } => "Win32Exception",
        },
        message: failure.message().to_owned(),
    }
}

/// Slice 5a's pin failure as the owner's refusal text. A refusal carries
/// managed's message; a failed read names its Windows error.
pub fn pin_refusal(failure: PinFailure) -> String {
    match failure {
        PinFailure::Refused(refusal) => refusal.message().to_owned(),
        PinFailure::Read(error) => format!(
            "The InpOut driver file could not be read (hresult=0x{:08X}).",
            error.code
        ),
    }
}

/// Managed `RequireSystem` with `RequireSystemSession`: the process's
/// primary token is LocalSystem's (`WindowsIdentity.IsSystem`) in session 0.
/// The capture's own session read separately requires the process session
/// to be 0.
fn local_system_session_zero(identity: &crate::windows_token::Identity) -> bool {
    identity.primary && identity.session == 0 && identity.sid == "S-1-5-18"
}

/// A fresh random GUID (managed `Guid.NewGuid`). `CoCreateGuid` draws from
/// the system RNG; should it ever fail, the empty GUID is returned, which
/// the owner refuses before acquisition (a controller session) or the
/// journal refuses before recording (a request or transfer).
#[allow(unsafe_code)]
pub fn random_operation_id() -> OperationId {
    use windows_sys::{Win32::System::Com::CoCreateGuid, core::GUID};

    let mut id = GUID::from_u128(0);
    // SAFETY: CoCreateGuid writes into an owned GUID-sized allocation.
    if unsafe { CoCreateGuid(&mut id) } < 0 {
        return OperationId::EMPTY;
    }
    guid_operation_id(&id)
}

fn guid_operation_id(id: &windows_sys::core::GUID) -> OperationId {
    let [a, b, c, d, e, f, g, h] = id.data4;
    OperationId::parse(&format!(
        "{:08x}-{:04x}-{:04x}-{a:02x}{b:02x}-{c:02x}{d:02x}{e:02x}{f:02x}{g:02x}{h:02x}",
        id.data1, id.data2, id.data3
    ))
    .unwrap_or(OperationId::EMPTY)
}

/// A signal the shell answers from its own state.
pub type Signal = Box<dyn FnMut() -> bool>;
/// A signal the shell answers from any thread.
pub type SharedSignal = Arc<dyn Fn() -> bool + Send + Sync>;
/// What the process shell (slice 5c-1, `fan_stop_process::handles`)
/// supplies: its signals. The host performs no I/O for any of them. The
/// shell also publishes the `ReturningToAutomatic` status itself, around
/// this host (`fan_stop_process::owner::ShellHost`).
pub struct Shell {
    /// The caller asked for Auto or was lost: managed's linked stop token
    /// over the Service and proxy signals.
    pub stop_requested: SharedSignal,
    /// The Service's reservation for this run is unchanged (managed
    /// `store.ReadReservation(operation) == reservation`).
    pub ownership_still_delegated: Signal,
    /// The original Service process still runs: same PID, session 0 and
    /// start time (managed `OriginalServiceStillRunning`). The sampler's
    /// reader thread calls it too, once per cycle.
    pub original_service_running: SharedSignal,
}

/// The sampler reader thread's volatile-admission reads: the session and
/// controller readers, and the shell's Service liveness.
pub struct SamplerSources<R> {
    readers: R,
    original_service_running: SharedSignal,
}

impl<R> SamplerSources<R> {
    pub fn new(readers: R, original_service_running: SharedSignal) -> Self {
        Self {
            readers,
            original_service_running,
        }
    }
}

impl<R: SessionSource + ControllerSource> VolatileSources for SamplerSources<R> {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        self.readers.session()
    }

    fn controllers(&self) -> Result<Controllers, SourceError> {
        self.readers.controllers()
    }

    fn original_service_running(&mut self) -> bool {
        (self.original_service_running)()
    }
}

/// The guardian's Windows host for one run.
///
/// `A` is the exact control collection channel the 07/8C query uses, and
/// `F` makes the activation's temperature source each time the owner starts
/// its sampler.
pub struct WindowsHost<A, F> {
    operation: OperationId,
    clock: MonotonicClock,
    readers: WindowsAdmissionReaders,
    shell: Shell,
    channel: A,
    temperatures: F,
}

impl<A, F, T> WindowsHost<A, F>
where
    A: AdapterChannel,
    F: FnMut() -> T,
    T: TemperatureSource,
{
    /// The host of the run `operation`, on `clock`: the request's run and the
    /// clock `stop` reads (`fan_stop_process::host`). It performs no I/O.
    pub fn new(
        operation: OperationId,
        clock: MonotonicClock,
        shell: Shell,
        channel: A,
        temperatures: F,
    ) -> Self {
        Self {
            operation,
            clock,
            readers: WindowsAdmissionReaders,
            shell,
            channel,
            temperatures,
        }
    }
}

impl<A, F> WindowsHost<A, F> {
    /// The clock the host's sampler worker reads.
    #[cfg(test)]
    pub(crate) fn clock(&self) -> MonotonicClock {
        self.clock
    }
}

impl<A, F, T> Host for WindowsHost<A, F>
where
    A: AdapterChannel,
    F: FnMut() -> T,
    T: TemperatureSource,
{
    type Pin = SharedPin;
    type Port = InpOutPort;
    type Files = RunJournal<GuardianStorage>;
    type Safety = SamplerWorker<MonotonicClock>;

    fn process_windows(&self) -> bool {
        PROCESS_WINDOWS
    }

    fn process_x64(&self) -> bool {
        PROCESS_X64
    }

    fn host_source(&self) -> &dyn HostSource {
        &self.readers
    }

    fn smbios_source(&self) -> &dyn SmbiosSource {
        &self.readers
    }

    fn hid_source(&self) -> &dyn HidSource {
        &self.readers
    }

    fn session_source(&self) -> &dyn SessionSource {
        &self.readers
    }

    fn driver_source(&self) -> &dyn DriverSource {
        &self.readers
    }

    fn controller_source(&self) -> &dyn ControllerSource {
        &self.readers
    }

    fn system_session(&self) -> bool {
        crate::windows_token::process_token()
            .and_then(|token| crate::windows_token::Identity::read(&token))
            .is_ok_and(|identity| local_system_session_zero(&identity))
    }

    fn ownership_still_delegated(&mut self) -> bool {
        (self.shell.ownership_still_delegated)()
    }

    fn original_service_running(&mut self) -> bool {
        (self.shell.original_service_running)()
    }

    fn new_guid(&mut self) -> OperationId {
        random_operation_id()
    }

    fn stop_requested(&self) -> bool {
        (self.shell.stop_requested)()
    }

    fn developer_attempt_refusal(&mut self) -> Option<String> {
        crate::fan_stop_store::developer_attempt_refusal()
    }

    fn pin_driver(
        &mut self,
        windows_directory: &str,
        metadata_file_path: Option<&str>,
    ) -> Result<SharedPin, String> {
        pin_driver_file(windows_directory, metadata_file_path)
            .map(SharedPin::new)
            .map_err(pin_refusal)
    }

    fn open_mailbox(
        &mut self,
        pin: &SharedPin,
        contract: &'static Contract,
        options: Options,
    ) -> Result<Mailbox<InpOutPort>, OpenRefused> {
        fan_stop_port::open_mailbox(&pin.0, contract, options).map_err(open_refused)
    }

    fn query_adapter_power(
        &mut self,
        contract: &'static Contract,
    ) -> Result<i32, PowerQueryFailed> {
        adapter_power::read(contract, &mut self.channel, &self.readers)
    }

    fn run(&self) -> OperationId {
        self.operation
    }

    fn journal_files(&mut self) -> RunJournal<GuardianStorage> {
        RunJournal::new(GuardianStorage, self.operation.compact())
    }

    fn start_safety(
        &mut self,
        settings: FanStopSettings,
        binding: SafetyBinding,
    ) -> Result<SamplerWorker<MonotonicClock>, String> {
        SamplerWorker::start(
            settings,
            binding,
            self.clock,
            (self.temperatures)(),
            SamplerSources::new(
                WindowsAdmissionReaders,
                self.shell.original_service_running.clone(),
            ),
            &*self.shell.stop_requested,
        )
    }

    /// The process shell publishes this status around the host
    /// (`fan_stop_process::owner::ShellHost`); the host has nothing to do.
    fn returning_to_automatic(&mut self, _: &Returning) {}
}
