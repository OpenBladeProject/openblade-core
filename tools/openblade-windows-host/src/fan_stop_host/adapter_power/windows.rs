//! The production [`AdapterChannel`]: the 07/8C query over the shared
//! control HID transport (`openblade_platform_windows::control_hid`), as
//! managed `ProductionBatteryFactory` drives `WindowsRazerHidSession`.
//!
//! Each exchange selects the exact control collection afresh from the
//! present HID interfaces under the admission rule (every target path
//! identified, exactly one control collection) and opens it as managed's
//! control opener does: read/write, or zero access after that open is
//! denied with `ERROR_ACCESS_DENIED` (feature reports need no data access).
//! Whichever access it holds, the opened collection must describe the
//! contract's control identity, and the query is submitted only after the
//! caller's `admit` check passes on it. A set, the managed 30 ms settle,
//! a fresh identity check and a get follow, all within managed's 3 s
//! exchange timeout and the caller's deadline. The reply must carry report
//! ID 0 at a length the HID class driver reports for the 91-byte buffer.
//! A failure after selection names, for diagnostics, the open's errors
//! (both, when the zero-access retry failed too) or the open it held, as
//! managed's probe classifies it (`Ready` or `ReadyWithAccessFallback`).
//!
//! A report still pending at its deadline is cancelled and drained for
//! managed's 5 s cleanup window. One that does not drain keeps its storage
//! and the handle for the process lifetime, as the Service keeps an
//! unretired lease; a handle whose removal watch fails to retire is kept
//! the same way.
use super::{AdapterChannel, ChannelFailure, QueryReport};
use openblade_domain::fan_stop::admission::hid::{
    HidIdentity, HidSource, candidates_admitted, read_candidates,
};
use openblade_domain::fan_stop::contract::Contract;
use openblade_platform_windows::control_hid::{
    FeatureOperation, FeatureReport, HidAccess, HidDescriptor, HidHandle, HidOpened,
};
use openblade_platform_windows::fan_stop_admission::WindowsAdmissionReaders;
use openblade_protocol::REPORT_LENGTH;
use openblade_protocol::feature_report::{SETTLE, report_id_zero_reply};
use std::io;
use std::time::{Duration, Instant};

/// The feature report: report ID 0, then the 90-byte query.
const FRAME: usize = REPORT_LENGTH + 1;
/// Managed `ProductionBatteryFactory.DefaultExchangeTimeout`.
const EXCHANGE: Duration = Duration::from_secs(3);
/// Managed `ProductionBatteryFactory.DefaultCleanupDrainTimeout`.
const CLEANUP_DRAIN: Duration = Duration::from_secs(5);

const OPEN_FAILED: ChannelFailure = ChannelFailure {
    error: "IOException",
    detail: None,
};
const READ_FAILED: ChannelFailure = ChannelFailure {
    error: "NativeDeviceReadException",
    detail: None,
};
const TIMED_OUT: ChannelFailure = ChannelFailure {
    error: "NativeDeviceReadTimeoutException",
    detail: None,
};

impl FeatureReport<FRAME> for QueryReport {
    fn feature_report(&self) -> [u8; FRAME] {
        let mut frame = [0; FRAME];
        frame[1..].copy_from_slice(&self.0);
        frame
    }
}

/// The guardian's control collection channel. It holds no handle between
/// exchanges.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsAdapterChannel;

impl AdapterChannel for WindowsAdapterChannel {
    fn exchange(
        &mut self,
        contract: &'static Contract,
        query: &QueryReport,
        deadline: Instant,
        admit: &mut dyn FnMut() -> bool,
    ) -> Result<[u8; REPORT_LENGTH], ChannelFailure> {
        exchange_through(
            &mut Transport,
            &WindowsAdmissionReaders,
            contract,
            query,
            deadline,
            admit,
        )
    }
}

/// How an exchange holds the selected collection.
trait Opener {
    type Opened: Collection;
    /// The opened collection and which open succeeded.
    fn open(&mut self, path: &str, access: HidAccess) -> io::Result<(Self::Opened, HidOpened)>;
    /// Ends the exchange's hold on `opened`.
    fn close(&mut self, opened: Self::Opened);
}

/// The shared control HID transport.
struct Transport;

impl Opener for Transport {
    type Opened = Opened;

    fn open(&mut self, path: &str, access: HidAccess) -> io::Result<(Opened, HidOpened)> {
        let handle = HidHandle::open(path, access)?;
        let opened = handle.opened();
        Ok((
            Opened {
                handle,
                stuck: false,
            },
            opened,
        ))
    }

    /// Retires the removal watch; a stuck report or a failed retirement
    /// keeps the handle for the process lifetime.
    fn close(&mut self, opened: Opened) {
        let Opened { mut handle, stuck } = opened;
        if stuck || handle.retire().is_err() {
            std::mem::forget(handle);
        }
    }
}

/// One exchange: select the contract's control collection, open it and
/// run [`transact`] on it, whichever access the open obtained.
fn exchange_through<O: Opener>(
    opener: &mut O,
    source: &dyn HidSource,
    contract: &Contract,
    query: &QueryReport,
    deadline: Instant,
    admit: &mut dyn FnMut() -> bool,
) -> Result<[u8; REPORT_LENGTH], ChannelFailure> {
    let path = select(source, contract).ok_or(OPEN_FAILED)?;
    let (mut opened, access) =
        opener
            .open(&path, HidAccess::ReadWriteOrMetadata)
            .map_err(|error| ChannelFailure {
                // An `AccessFallbackFailed` error names both opens' errors.
                detail: Some(format!("control HID open failed: {error}")),
                ..OPEN_FAILED
            })?;
    let reply =
        transact(&mut opened, contract, query, deadline, admit).map_err(|failure| ChannelFailure {
            detail: Some(format!("control HID opened as {}", classification(access))),
            ..failure
        });
    opener.close(opened);
    reply
}

/// Managed's `BatteryValidationProbeClassification` of the held open
/// (`BatteryValidationProbe.cs` 368-374).
const fn classification(opened: HidOpened) -> &'static str {
    match opened {
        HidOpened::AccessFallback => "ReadyWithAccessFallback",
        HidOpened::ReadWrite | HidOpened::Metadata => "Ready",
    }
}

/// The path of the contract's one control collection, when the present
/// interfaces satisfy the admission rule.
fn select(source: &dyn HidSource, contract: &Contract) -> Option<String> {
    let candidates = read_candidates(source, contract).ok()?;
    if !candidates_admitted(contract, &candidates) {
        return None;
    }
    candidates
        .into_iter()
        .find(|candidate| {
            candidate
                .identity
                .is_some_and(|hid| hid.is_control(contract))
        })
        .map(|candidate| candidate.path)
}

/// Whether an opened collection is the contract's control collection.
fn describes_control(descriptor: io::Result<HidDescriptor>, contract: &Contract) -> bool {
    descriptor.is_ok_and(|descriptor| {
        HidIdentity {
            vendor_id: descriptor.vendor_id,
            product_id: descriptor.product_id,
            usage_page: descriptor.usage_page,
            usage: descriptor.usage,
            feature_report_byte_length: descriptor.feature_report_byte_length,
            version_number: descriptor.version_number,
        }
        .is_control(contract)
    })
}

/// How one report ended when it returned nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fault {
    Failed,
    TimedOut,
}

impl Fault {
    const fn failure(self) -> ChannelFailure {
        match self {
            Self::Failed => READ_FAILED,
            Self::TimedOut => TIMED_OUT,
        }
    }
}

/// The opened collection's reads and reports.
trait Collection {
    fn describe(&self) -> io::Result<HidDescriptor>;
    /// Sends `query` and waits for its completion until `until`.
    fn set(&mut self, query: &QueryReport, until: Instant) -> Result<(), Fault>;
    /// Retrieves the reply until `until`: its driver-reported length and
    /// buffer.
    fn get(&mut self, until: Instant) -> Result<(usize, [u8; FRAME]), Fault>;
}

/// One exchange on an opened collection.
fn transact(
    collection: &mut dyn Collection,
    contract: &Contract,
    query: &QueryReport,
    deadline: Instant,
    admit: &mut dyn FnMut() -> bool,
) -> Result<[u8; REPORT_LENGTH], ChannelFailure> {
    let until = deadline.min(Instant::now() + EXCHANGE);
    // Managed rechecks its deadline immediately before each report
    // (`WindowsRazerHidSession.cs` 565-569, 663-669): a late exchange
    // returns without issuing it.
    let late = || Instant::now() >= until;
    if !describes_control(collection.describe(), contract) || !admit() {
        return Err(OPEN_FAILED);
    }
    if late() {
        return Err(TIMED_OUT);
    }
    collection.set(query, until).map_err(Fault::failure)?;
    let now = Instant::now();
    if now >= until {
        return Err(TIMED_OUT);
    }
    std::thread::sleep(SETTLE.min(until - now));
    if !describes_control(collection.describe(), contract) {
        return Err(READ_FAILED);
    }
    if late() {
        return Err(TIMED_OUT);
    }
    let (length, frame) = collection.get(until).map_err(Fault::failure)?;
    let reply = report_id_zero_reply(length, &frame).ok_or(READ_FAILED)?;
    Ok(reply
        .try_into()
        .expect("a report-ID-0 reply carries 90 bytes"))
}

struct Opened {
    handle: HidHandle,
    /// A report that did not drain: the handle is kept.
    stuck: bool,
}

impl Opened {
    fn run(
        &mut self,
        operation: io::Result<FeatureOperation<FRAME>>,
        until: Instant,
    ) -> Result<(usize, [u8; FRAME]), Fault> {
        let mut operation = operation.map_err(|_| Fault::Failed)?;
        operation.issue(&self.handle).map_err(|_| Fault::Failed)?;
        let mut slot = Some(operation);
        match FeatureOperation::wait(&self.handle, &mut slot, until) {
            Some(completion) => completion.map_err(|_| Fault::Failed),
            None => {
                let until = Instant::now() + CLEANUP_DRAIN;
                self.stuck = !FeatureOperation::drain(&self.handle, &mut slot, until);
                Err(Fault::TimedOut)
            }
        }
    }
}

impl Collection for Opened {
    fn describe(&self) -> io::Result<HidDescriptor> {
        self.handle.describe()
    }

    fn set(&mut self, query: &QueryReport, until: Instant) -> Result<(), Fault> {
        self.run(FeatureOperation::set(query), until).map(|_| ())
    }

    fn get(&mut self, until: Instant) -> Result<(usize, [u8; FRAME]), Fault> {
        self.run(FeatureOperation::get(), until)
    }
}

#[cfg(test)]
mod tests;
