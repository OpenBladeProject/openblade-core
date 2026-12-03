//! The Fan Stop guardian's InpOut byte port (managed
//! `So6120InpOutBytePort`, `So6120OwnedInpOutHandle` and
//! `So6120NativeAcquisition.OpenDevice`, `OpenBlade.FanStop.Core`), behind
//! the `fan-stop-port` feature.
//!
//! [`open_mailbox`] is the only way in: it opens `\\.\inpoutx64` from a
//! [`PinnedDriver`] and hands the port straight to the domain's typed
//! [`Mailbox`]. [`InpOutPort`] has no public constructor or method of its
//! own, and the mailbox never exposes its port, so no caller can reach the
//! byte channel. Its only requests are the reviewed InpOut byte IOCTLs on
//! the fixed index/data pair `0x300`/`0x301`
//! (`docs/so6120-host-mailbox-contract.md`): select one of the six mailbox
//! fields, read the data port, or write it. There is no other port,
//! register or IOCTL.
//!
//! The acquisition order is managed's: the caller pins the driver file and
//! re-admits with the pin held (`So6120ServiceDutyPlatform.Acquire`), then
//! opens the device here. At most one port exists in the process: opening
//! takes the process [`Latch`] before the device, as managed takes its
//! `Global\OpenBlade.SO6120.SupervisedDirectDuty` semaphore, and the port
//! holds it, with its own share of the pin, until its handle has closed. A
//! release that is not known to have closed cleanly keeps both for the
//! process lifetime, as managed retains an unresolved owner, so no later
//! port opens in this process.
//!
//! Managed opens the device synchronously and blocks in `DeviceIoControl`.
//! Here it is opened for overlapped I/O, so a request the driver stack pends
//! is bounded by its budget: one that has not completed when the budget
//! ends is cancelled and drained for [`DRAIN`]. One that still has not
//! completed reports `MAY_HAVE_PERFORMED`, keeps its buffers allocated for
//! the I/O that may still finish, and fences the port: every later call is
//! refused unperformed and the release is reported failed.
//!
//! That bound covers only pended requests. The reviewed driver completes its
//! byte IOCTLs inside dispatch (`docs/so6120-host-mailbox-contract.md`), so
//! a stall there blocks `DeviceIoControl` whatever the budget, exactly as it
//! blocks managed: the budget is not a watchdog for the guardian. The result
//! mapping is otherwise managed's `Exchange`.

mod native;
#[cfg(test)]
mod tests;

use crate::fan_stop_admission::PinnedDriver;
use core::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use openblade_domain::fan_stop::{
    contract::Contract,
    journal::{PortResult, port_effect},
    mailbox::{BytePort, Mailbox, MailboxField, Options, PortRaised, Release},
};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{ERROR_INVALID_HANDLE, ERROR_IO_PENDING};

/// InpOut's reviewed byte read IOCTL (`METHOD_BUFFERED`, any access).
const READ_BYTE: u32 = 0x9C40_2004;
/// InpOut's reviewed byte write IOCTL (`METHOD_BUFFERED`, any access).
const WRITE_BYTE: u32 = 0x9C40_2008;
/// The mailbox index port `0x300`, little-endian as the IOCTL takes it.
const INDEX_PORT: [u8; 2] = [0x00, 0x03];
/// The mailbox data port `0x301`.
const DATA_PORT: [u8; 2] = [0x01, 0x03];
/// How long a cancelled IOCTL may take to complete before the port gives
/// up on it.
const DRAIN: Duration = Duration::from_millis(250);

/// The process's one port exclusion.
static OWNER: Latch = Latch::new();

/// One reviewed InpOut byte request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Request {
    code: u32,
    input: [u8; 3],
    input_length: usize,
    /// Whether one output byte is requested.
    reads: bool,
}

impl Request {
    /// Managed `SelectIndex`: write the field's index to the index port.
    const fn select(field: MailboxField) -> Self {
        Self {
            code: WRITE_BYTE,
            input: [INDEX_PORT[0], INDEX_PORT[1], field.index()],
            input_length: 3,
            reads: false,
        }
    }

    /// Managed `ReadData`: read one byte from the data port.
    const fn read() -> Self {
        Self {
            code: READ_BYTE,
            input: [DATA_PORT[0], DATA_PORT[1], 0],
            input_length: 2,
            reads: true,
        }
    }

    /// Managed `WriteData`: write one byte to the data port.
    const fn write(value: u8) -> Self {
        Self {
            code: WRITE_BYTE,
            input: [DATA_PORT[0], DATA_PORT[1], value],
            input_length: 3,
            reads: false,
        }
    }

    fn input(&self) -> &[u8] {
        &self.input[..self.input_length]
    }
}

/// A terminal IOCTL completion: managed `So6120InpOutNativeResult` with the
/// output byte. `native_error` is zero on success.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Completion {
    succeeded: bool,
    bytes_returned: u32,
    value: u8,
    native_error: u32,
}

/// How issuing an IOCTL went.
enum Issued<P> {
    /// It completed before the issuing call returned, or failed outright.
    Done(Completion),
    /// It is in flight.
    Pending(P),
    /// Its buffers or event could not be prepared: nothing was sent.
    Unsent(u32),
}

/// The owned device's calls. Implemented by the Win32 device; tests script
/// it.
trait DeviceIo {
    type Pending: PendingIo;
    fn issue(&mut self, request: &Request) -> Issued<Self::Pending>;
    /// Closes the handle, returning the Win32 error when it fails.
    fn close(self) -> Result<(), u32>;
}

/// One in-flight IOCTL.
trait PendingIo {
    /// Waits up to `timeout` for terminal completion.
    fn wait(&mut self, timeout: Duration) -> Option<Completion>;
    /// Requests cancellation; completion must still be awaited.
    fn cancel(&mut self);
    /// Gives up on an IOCTL that never completed. Its buffers stay
    /// allocated for the rest of the process, since the driver may still
    /// write them.
    fn abandon(self);
}

/// Why no port was opened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFailure {
    /// A port is open in this process, or an earlier one was not released
    /// cleanly and keeps the exclusion for the process (managed's
    /// `run.WaitOne(0)` refusal).
    OwnerActive,
    /// The device open failed (managed `OpenDevice`'s `Win32Exception`).
    Device { native_error: u32 },
}

impl OpenFailure {
    /// Managed's exception message.
    pub const fn message(&self) -> &'static str {
        match self {
            Self::OwnerActive => "An SO6120 owner is already active.",
            Self::Device { .. } => "The fixed zero-access InpOut open failed.",
        }
    }
}

/// A process-wide single-owner exclusion: taken before a port's device
/// opens and given back only by a clean release.
#[derive(Debug)]
struct Latch(AtomicBool);

impl Latch {
    const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// The exclusion, unless another port holds or retained it.
    fn take(&'static self) -> Option<Exclusion> {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(Exclusion(self))
    }
}

/// A taken [`Latch`]. It has no `Drop`: an exclusion that is dropped
/// rather than given back stays taken for the process.
#[derive(Debug)]
struct Exclusion(&'static Latch);

impl Exclusion {
    fn give_back(self) {
        self.0.0.store(false, Ordering::Release);
    }
}

const fn refused(native_error: u32) -> PortResult {
    PortResult {
        succeeded: false,
        bytes_returned: 0,
        value: 0,
        native_error: native_error as i32,
        effect: port_effect::NOT_PERFORMED,
    }
}

/// Managed `Exchange`'s mapping: performed only when the call succeeded
/// and a read returned exactly one byte, whose value it then carries.
fn mapped(request: &Request, completion: Completion) -> PortResult {
    let usable = completion.succeeded && (!request.reads || completion.bytes_returned == 1);
    PortResult {
        succeeded: completion.succeeded,
        bytes_returned: completion.bytes_returned,
        value: if usable && request.reads {
            completion.value
        } else {
            0
        },
        native_error: completion.native_error as i32,
        effect: if usable {
            port_effect::PERFORMED
        } else {
            port_effect::MAY_HAVE_PERFORMED
        },
    }
}

/// The device until its one release, then that release's outcome.
#[derive(Debug)]
enum State<D> {
    Open(D),
    Released(Release),
}

/// The port over its device, holding `K`, its share of the driver pin, and
/// the process exclusion.
#[derive(Debug)]
struct Port<D: DeviceIo, K> {
    state: State<D>,
    /// Given back on a clean release; kept for the process otherwise.
    hold: Option<(K, Exclusion)>,
    /// An IOCTL never completed: no further call is issued.
    unresolved: bool,
}

impl<D: DeviceIo, K: Clone> Port<D, K> {
    /// Takes `latch`, then a hold on `pin`, then opens the device. A failed
    /// open gives both back.
    fn open(
        latch: &'static Latch,
        pin: &K,
        open: impl FnOnce() -> Result<D, u32>,
    ) -> Result<Self, OpenFailure> {
        let exclusion = latch.take().ok_or(OpenFailure::OwnerActive)?;
        let pin = pin.clone();
        match open() {
            Ok(device) => Ok(Self {
                state: State::Open(device),
                hold: Some((pin, exclusion)),
                unresolved: false,
            }),
            Err(native_error) => {
                drop(pin);
                exclusion.give_back();
                Err(OpenFailure::Device { native_error })
            }
        }
    }
}

impl<D: DeviceIo, K> Port<D, K> {
    fn select(&mut self, field: MailboxField, budget: Duration) -> PortResult {
        self.exchange(Request::select(field), budget)
    }

    fn read(&mut self, budget: Duration) -> PortResult {
        self.exchange(Request::read(), budget)
    }

    fn write(&mut self, value: u8, budget: Duration) -> PortResult {
        self.exchange(Request::write(value), budget)
    }

    fn exchange(&mut self, request: Request, budget: Duration) -> PortResult {
        let device = match &mut self.state {
            State::Open(device) if !self.unresolved => device,
            _ => return refused(ERROR_INVALID_HANDLE),
        };
        let completion = match device.issue(&request) {
            Issued::Unsent(native_error) => return refused(native_error),
            Issued::Done(completion) => completion,
            Issued::Pending(mut pending) => match pending.wait(budget) {
                Some(completion) => completion,
                None => {
                    pending.cancel();
                    match pending.wait(DRAIN) {
                        Some(completion) => completion,
                        None => {
                            pending.abandon();
                            self.unresolved = true;
                            return PortResult {
                                succeeded: false,
                                bytes_returned: 0,
                                value: 0,
                                native_error: ERROR_IO_PENDING as i32,
                                effect: port_effect::MAY_HAVE_PERFORMED,
                            };
                        }
                    }
                }
            },
        };
        mapped(&request, completion)
    }

    /// Closes the device once; every later release repeats the outcome. A
    /// failed close, or an IOCTL that never completed, is a failed release,
    /// and the pin and exclusion are then kept for the process lifetime.
    fn release(&mut self) -> Release {
        // Until the close returns, the port reads as released unresolved.
        let unresolved = Release::Failed {
            native_error: ERROR_IO_PENDING as i32,
        };
        let release = match core::mem::replace(&mut self.state, State::Released(unresolved)) {
            State::Released(release) => release,
            State::Open(device) => match device.close() {
                Err(native_error) => Release::Failed {
                    native_error: native_error as i32,
                },
                Ok(()) if self.unresolved => unresolved,
                Ok(()) => Release::Closed,
            },
        };
        self.state = State::Released(release);
        if let Some((pin, exclusion)) = self.hold.take() {
            if release == Release::Closed {
                // Managed disposes the pin, then releases its semaphore.
                drop(pin);
                exclusion.give_back();
            } else {
                core::mem::forget(pin);
            }
        }
        release
    }
}

impl<D: DeviceIo, K> Drop for Port<D, K> {
    fn drop(&mut self) {
        // An implicit release discards its evidence; `BytePort::release`
        // returns it.
        let _ = self.release();
    }
}

/// The guardian's InpOut port. It exists only inside the [`Mailbox`] that
/// [`open_mailbox`] returns.
#[derive(Debug)]
pub struct InpOutPort(Port<native::Device, Arc<PinnedDriver>>);

impl BytePort for InpOutPort {
    fn select(&mut self, field: MailboxField, budget: Duration) -> Result<PortResult, PortRaised> {
        Ok(self.0.select(field, budget))
    }

    fn read(&mut self, budget: Duration) -> Result<PortResult, PortRaised> {
        Ok(self.0.read(budget))
    }

    fn write(&mut self, value: u8, budget: Duration) -> Result<PortResult, PortRaised> {
        Ok(self.0.write(value, budget))
    }

    fn release(mut self) -> Release {
        self.0.release()
    }
}

/// Opens `\\.\inpoutx64` while `pin` is held and returns `contract`'s typed
/// mailbox over it (managed `OpenDevice` then `AttachWindowsHandle`).
///
/// The caller has pinned the driver file and re-admitted with that pin
/// (`So6120ServiceDutyPlatform.Acquire`). The open is refused while another
/// port holds, or after one retained, the process exclusion. It asks for no
/// access rights and shares read, write and delete, as managed's does, and
/// adds only the overlapped flag.
pub fn open_mailbox(
    pin: &Arc<PinnedDriver>,
    contract: &'static Contract,
    options: Options,
) -> Result<Mailbox<InpOutPort>, OpenFailure> {
    let port = Port::open(&OWNER, pin, native::Device::open)?;
    Ok(Mailbox::new(contract, InpOutPort(port), options))
}
