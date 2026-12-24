//! The worker's side of the relay: one connection to its own Agent, never
//! reopened.
//!
//! - **Requests.** The action pump asks for one typed operation at a time
//!   (`Client::request`) and blocks until its outcome. A request waits in a
//!   queue of one; a second while it is taken is `NotSent`, as is any
//!   request after the connection ended. Nothing is sent twice.
//! - **Outcomes.** A request that was written and got no matching reply
//!   within `REPLY_WAIT` is `Uncertain` (a reply of the other kind, a
//!   Service answer to a panel step or the reverse, does not match), and so is one whose connection
//!   failed after the write: the action guard latches on it, as managed's
//!   does on a thrown request, and the connection ends.
//! - **Status.** Each `Status` the Agent pushes is admitted for `LEASE` from
//!   its arrival (`Shared`), so an Agent that stops pushing ages out. Its
//!   numbers must rise and every frame must carry the connection's nonce.
//!   The Agent's count of Fn resets has no lease: the last one stands.
//! - **End.** Any frame outside the protocol, a stale nonce, an out-of-order
//!   number, a reply nobody asked for, a failed stream and a missed hello
//!   end the connection; the status is then unknown and the end is the
//!   observation's fault.
use std::{
    io,
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use openblade_domain::function_row::{Device, PrimaryMode};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _},
    sync::{mpsc, oneshot},
    time::timeout,
};

use super::wire::{
    DriverMode, Nonce, Operation, Outcome, Published, Reader, Request, RowStatus, ToWorker,
};

/// How long one pushed status stays admitted: two of the Agent's pushes.
pub(crate) const LEASE: Duration = Duration::from_secs(1);
/// How long the Agent may take to greet a new connection.
pub(crate) const HELLO_WAIT: Duration = Duration::from_secs(5);
/// How long a written request waits for its reply: the Agent's connect and
/// reply budgets for one Service request (two and thirteen seconds), and a
/// second more. A panel step ends within it: it waits at most four seconds
/// for the display operation gate, then runs one resolving read, one write
/// and its reply read within the brightness worker's own limits (`RELAYED_STEP_LIMIT`, about
/// fourteen seconds), and past the gate wait it submits nothing.
pub(crate) const REPLY_WAIT: Duration = Duration::from_secs(16);
// A relayed panel step ends before the worker gives up on its reply.
#[cfg(openblade_function_row_brightness)]
const _: () = assert!(
    crate::session_native::display_query::RELAYED_STEP_LIMIT.as_millis() < REPLY_WAIT.as_millis()
);

/// Why the connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// Every client handle was dropped.
    Stopped,
    /// The stream ended or failed.
    Closed,
    /// A frame outside the closed set, or one that broke its order.
    Malformed,
    /// A frame carried another connection's nonce.
    StaleNonce,
    /// A status or reply number was not the expected one.
    OutOfSequence,
    /// No hello, or no reply to a written request, in time.
    TimedOut,
}

const PRESENT: u64 = 1 << 8;
/// The status's bits; the lease's end is above them.
const STATUS_BITS: u32 = 16;
/// The latest lease end the word holds, in milliseconds: about 8,900 years.
const LEASE_MAX: u64 = u64::MAX >> STATUS_BITS;

pub(super) fn pack(status: RowStatus) -> u64 {
    let device = match status.device {
        Device::Rz09_0581 => 1,
        Device::Rz09_0528 => 2,
        Device::Rz09_0484 => 3,
    };
    let primary = match status.primary {
        None => 0,
        Some(PrimaryMode::FunctionKeys) => 1,
        Some(PrimaryMode::MultimediaKeys) => 2,
    };
    let driver = match status.driver_mode {
        DriverMode::Unknown => 0,
        DriverMode::Inactive => 1,
        DriverMode::Active => 2,
    };
    PRESENT
        | device
        | primary << 2
        | driver << 4
        | u64::from(status.keyboard_brightness) << 6
        | u64::from(status.display_usage) << 7
        | u64::from(status.panel_step) << 9
        | u64::from(status.host_row) << 10
}

pub(super) fn unpack(word: u64) -> Option<RowStatus> {
    if word & PRESENT == 0 {
        return None;
    }
    Some(RowStatus {
        device: match word & 3 {
            1 => Device::Rz09_0581,
            2 => Device::Rz09_0528,
            3 => Device::Rz09_0484,
            _ => return None,
        },
        primary: match word >> 2 & 3 {
            1 => Some(PrimaryMode::FunctionKeys),
            2 => Some(PrimaryMode::MultimediaKeys),
            _ => None,
        },
        driver_mode: match word >> 4 & 3 {
            1 => DriverMode::Inactive,
            2 => DriverMode::Active,
            _ => DriverMode::Unknown,
        },
        keyboard_brightness: word >> 6 & 1 != 0,
        display_usage: word >> 7 & 1 != 0,
        panel_step: word >> 9 & 1 != 0,
        host_row: word >> 10 & 1 != 0,
    })
}

/// Called as each moved count of Fn resets arrives.
type ResetListener = Box<dyn Fn() + Send + Sync>;

/// What the function-row observer reads: the last pushed status with its
/// lease, as one word, the Agent's Fn resets, and how the connection ended.
pub(crate) struct Shared {
    epoch: Instant,
    /// The status in the low `STATUS_BITS`, the lease's end in milliseconds
    /// after `epoch` above them.
    status: AtomicU64,
    /// The Agent's count of Fn resets, stored before the status it came
    /// with: a reader that loads the status first never pairs a status with
    /// an older count.
    resets: AtomicU32,
    on_reset: OnceLock<ResetListener>,
    end: OnceLock<End>,
}

impl Shared {
    pub(crate) fn new(epoch: Instant) -> Self {
        Self {
            epoch,
            status: AtomicU64::new(0),
            resets: AtomicU32::new(0),
            on_reset: OnceLock::new(),
            end: OnceLock::new(),
        }
    }

    fn millis(&self, at: Instant) -> u64 {
        u64::try_from(at.saturating_duration_since(self.epoch).as_millis())
            .unwrap_or(u64::MAX)
            .min(LEASE_MAX)
    }

    /// The last status while its lease holds at `now`.
    pub(crate) fn status(&self, now: Instant) -> Option<RowStatus> {
        let word = self.status.load(SeqCst);
        (self.millis(now) < word >> STATUS_BITS)
            .then(|| unpack(word))
            .flatten()
    }

    /// The last status pushed, whether or not its lease still holds: none
    /// before the first, after a push of none, and once the connection ended.
    pub(crate) fn latest(&self) -> Option<RowStatus> {
        unpack(self.status.load(SeqCst))
    }

    /// The Agent's Fn resets, as last pushed.
    pub(crate) fn resets(&self) -> u32 {
        self.resets.load(SeqCst)
    }

    /// Calls `listener` as each later count that moved arrives, on the
    /// connection's thread and before the status it came with is readable.
    /// It must not wait. One connection has one listener.
    pub(crate) fn on_reset(&self, listener: ResetListener) {
        let set = self.on_reset.set(listener).is_ok();
        debug_assert!(set, "a second Fn reset listener");
    }

    /// The Agent's count of Fn resets. Any other count is a reset, or a run
    /// of them, so it may wrap.
    fn count(&self, resets: u32) {
        if self.resets.swap(resets, SeqCst) != resets
            && let Some(listener) = self.on_reset.get()
        {
            listener();
        }
    }

    pub(super) fn publish(&self, published: Published, until: Instant) {
        let word = published.status.map_or(0, pack) | self.millis(until) << STATUS_BITS;
        self.count(published.resets);
        self.status.store(word, SeqCst);
    }

    /// How the connection ended, once it has.
    pub(crate) fn end(&self) -> Option<End> {
        self.end.get().copied()
    }

    fn finish(&self, end: End) {
        self.status.store(0, SeqCst);
        let _ = self.end.set(end);
    }

    /// A pushed `status` leased until `until`, with the last resets, for the
    /// function row's tests.
    #[cfg(test)]
    pub(crate) fn lease(&self, status: Option<RowStatus>, until: Instant) {
        let resets = self.resets();
        self.publish(Published { resets, status }, until);
    }

    /// The Agent reset its Fn input, for the function row's tests.
    #[cfg(test)]
    pub(crate) fn reset(&self) {
        self.count(self.resets().wrapping_add(1));
    }

    /// The connection ended with `end`, for the function row's tests.
    #[cfg(test)]
    pub(crate) fn close(&self, end: End) {
        self.finish(end);
    }
}

/// One request waiting for the connection.
pub(crate) struct Pending {
    operation: Operation,
    reply: oneshot::Sender<Outcome>,
}

/// The action pump's handle. The connection lives while any handle does.
#[derive(Clone)]
pub(crate) struct Client {
    requests: mpsc::Sender<Pending>,
}

impl Client {
    /// The handle and the receiving end the connection serves.
    pub(crate) fn channel() -> (Self, mpsc::Receiver<Pending>) {
        let (requests, receiver) = mpsc::channel(1);
        (Self { requests }, receiver)
    }

    /// One operation, blocking until its outcome. Call it off the
    /// connection's runtime.
    pub(crate) fn request(&self, operation: Operation) -> Outcome {
        let (reply, outcome) = oneshot::channel();
        if self
            .requests
            .try_send(Pending { operation, reply })
            .is_err()
        {
            // Busy, or the connection ended: nothing was written.
            return Outcome::NotSent;
        }
        // A request dropped unanswered never left the queue.
        outcome.blocking_recv().unwrap_or(Outcome::NotSent)
    }

    /// `request` from a task, for tests on a paused clock.
    #[cfg(test)]
    pub(crate) async fn request_async(&self, operation: Operation) -> Outcome {
        let (reply, outcome) = oneshot::channel();
        if self
            .requests
            .try_send(Pending { operation, reply })
            .is_err()
        {
            return Outcome::NotSent;
        }
        outcome.await.unwrap_or(Outcome::NotSent)
    }
}

/// Serves one connection for `device` until it ends, then records the end in
/// `shared`. Every written request gets its outcome before this returns.
pub(crate) async fn run<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    mut requests: mpsc::Receiver<Pending>,
    shared: &Shared,
    device: Device,
) -> End {
    let (mut input, mut output) = tokio::io::split(stream);
    let mut connection = Connection {
        frames: Reader::default(),
        nonce: [0; 16],
        published: 0,
        shared,
    };
    let end = async {
        connection.nonce = match timeout(HELLO_WAIT, connection.frames.frame(&mut input)).await {
            Err(_) => return End::TimedOut,
            Ok(Err(error)) => return closed(&error),
            Ok(Ok(frame)) => match ToWorker::decode(&frame) {
                Ok((ToWorker::Hello, nonce)) => nonce,
                _ => return End::Malformed,
            },
        };
        let mut sequence = 0u32;
        loop {
            tokio::select! {
                biased;
                frame = connection.frames.frame(&mut input) => {
                    // Between requests only a status may come.
                    match frame {
                        Err(error) => return closed(&error),
                        Ok(frame) => match connection.unsolicited(ToWorker::decode(&frame)) {
                            Some(end) => return end,
                            None => continue,
                        },
                    }
                }
                pending = requests.recv() => {
                    let Some(pending) = pending else { return End::Stopped };
                    sequence = sequence.wrapping_add(1);
                    let request = Request { sequence, device, operation: pending.operation };
                    let (outcome, end) = connection.exchange(&mut input, &mut output, request).await;
                    let _ = pending.reply.send(outcome);
                    if let Some(end) = end {
                        return end;
                    }
                }
            }
        }
    }
    .await;
    shared.finish(end);
    end
}

fn closed(error: &io::Error) -> End {
    if error.kind() == io::ErrorKind::InvalidData {
        End::Malformed
    } else {
        End::Closed
    }
}

struct Connection<'a> {
    frames: Reader,
    nonce: Nonce,
    published: u32,
    shared: &'a Shared,
}

impl Connection<'_> {
    /// A frame no request waits for: a status, or the end.
    fn unsolicited(
        &mut self,
        decoded: Result<(ToWorker, Nonce), super::wire::Malformed>,
    ) -> Option<End> {
        match decoded {
            Err(_) | Ok((ToWorker::Hello | ToWorker::Reply { .. }, _)) => Some(End::Malformed),
            Ok((_, nonce)) if nonce != self.nonce => Some(End::StaleNonce),
            Ok((
                ToWorker::Status {
                    sequence,
                    published,
                },
                _,
            )) => {
                if sequence <= self.published {
                    return Some(End::OutOfSequence);
                }
                self.published = sequence;
                let now = tokio::time::Instant::now().into_std();
                self.shared.publish(published, now + LEASE);
                None
            }
        }
    }

    /// Writes one request and waits for its reply, taking statuses as they
    /// come. Anything but the matching reply after the write is `Uncertain`
    /// and ends the connection.
    async fn exchange<R, W>(
        &mut self,
        input: &mut R,
        output: &mut W,
        request: Request,
    ) -> (Outcome, Option<End>)
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let frame = request.encode(&self.nonce);
        let written = async {
            output.write_all(frame.as_bytes()).await?;
            output.flush().await
        };
        if written.await.is_err() {
            return (Outcome::Uncertain, Some(End::Closed));
        }
        let reply = timeout(REPLY_WAIT, async {
            loop {
                let frame = match self.frames.frame(input).await {
                    Ok(frame) => frame,
                    Err(error) => return Err(closed(&error)),
                };
                match ToWorker::decode(&frame) {
                    Ok((ToWorker::Reply { sequence, outcome }, nonce)) => {
                        return if nonce != self.nonce {
                            Err(End::StaleNonce)
                        } else if sequence != request.sequence {
                            Err(End::OutOfSequence)
                        } else if !outcome.answers(request.operation) {
                            // A Service answer to a panel step, or the reverse.
                            Err(End::Malformed)
                        } else {
                            Ok(outcome)
                        };
                    }
                    decoded => {
                        if let Some(end) = self.unsolicited(decoded) {
                            return Err(end);
                        }
                    }
                }
            }
        })
        .await;
        match reply {
            Ok(Ok(outcome)) => (outcome, None),
            Ok(Err(end)) => (Outcome::Uncertain, Some(end)),
            Err(_) => (Outcome::Uncertain, Some(End::TimedOut)),
        }
    }
}
