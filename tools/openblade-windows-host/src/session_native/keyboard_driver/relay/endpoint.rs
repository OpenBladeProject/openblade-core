//! The Agent's side of the relay: it serves one helper generation's workers,
//! one connection at a time, over the Agent's own Service authority.
//!
//! - **Admission.** A request runs only for the exact device the Agent's
//!   verified, fresh status names, and only an operation that status offers
//!   (`admits`). Anything else is `Denied` and nothing is sent.
//! - **One sequence.** Requests are numbered from 1 on each connection and
//!   carry its nonce. A stale nonce, a repeated, skipped or replayed number
//!   and a malformed frame end the connection; none is answered.
//! - **No replay.** Each admitted request goes to the Service once and its
//!   outcome goes back as it came. The Agent never sends a request again.
//! - **Worker loss.** The Agent keeps what the relayed display-brightness
//!   requests may have left held (`Hold`). When a connection ends while a
//!   press is owed its release, the Agent sends `Released` itself, once,
//!   under the same admission; whatever comes of it, it is never sent again.
//!   A release whose outcome is unknown is never repeated either.
//! - **Status.** The Agent's admission goes to the worker on connecting and
//!   every `period` after, which the worker's lease relies on.
use std::{future::Future, io, time::Duration};

use openblade_domain::function_row::Device;
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _},
    sync::watch,
    time::{MissedTickBehavior, interval},
};

use super::wire::{Frame, Nonce, Operation, Outcome, Reader, Request, RowStatus, ToWorker, Usage};

/// Managed `ControlOperationStatus.Applied` and `Blocked`.
pub(crate) const APPLIED: u8 = 1;
pub(crate) const BLOCKED: u8 = 2;

/// What the relayed display-brightness requests may have left held.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Hold {
    #[default]
    Clear,
    /// A press of this device may hold the usage, and no release of it is
    /// in doubt: the Agent owes it one release if the worker is lost.
    Owed(Device),
    /// A release's outcome is unknown: it is never sent again.
    Doubtful,
}

impl Hold {
    /// The hold after one relayed request. Only an Applied release clears a
    /// press; a press the Service blocked, or that never reached it, changes
    /// nothing; any other press may hold the usage.
    pub(crate) fn after(self, device: Device, operation: Operation, outcome: Outcome) -> Self {
        let untouched = matches!(outcome, Outcome::NotSent | Outcome::Denied);
        match operation {
            Operation::KeyboardBrightness(_) => self,
            Operation::DisplayUsage(Usage::Held(_)) => {
                if untouched || outcome == Outcome::Answered(BLOCKED) {
                    self
                } else {
                    Self::Owed(device)
                }
            }
            Operation::DisplayUsage(Usage::Released) => match outcome {
                Outcome::Answered(APPLIED) => Self::Clear,
                _ if untouched || self == Self::Clear => self,
                _ => Self::Doubtful,
            },
        }
    }
}

/// Whether the Agent's admission `status` takes `operation` for `device`:
/// the exact device it verifies, and an operation its Service offers.
pub(crate) fn admits(status: Option<RowStatus>, device: Device, operation: Operation) -> bool {
    status.is_some_and(|status| {
        status.device == device
            && match operation {
                Operation::KeyboardBrightness(_) => status.keyboard_brightness,
                Operation::DisplayUsage(_) => status.display_usage,
            }
    })
}

/// The Agent's Service and admission.
pub(crate) trait Port {
    /// The Agent's verified, fresh admission now.
    fn status(&self) -> Option<RowStatus>;
    /// One typed operation through the Agent's own Service authority, sent
    /// at most once.
    async fn send(&mut self, operation: Operation) -> Outcome;
}

/// Why a connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// The relay was told to stop.
    Stopped,
    /// The stream ended or failed.
    Closed,
    /// A frame outside the closed set.
    Malformed,
    /// A request carried another connection's nonce.
    StaleNonce,
    /// A request's number was not the next one.
    OutOfSequence,
}

/// What the loss reset did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reset {
    /// No release was owed.
    NotOwed,
    /// The owed release was Applied.
    Released,
    /// The owed release was sent and came to this instead; it stays
    /// unresolved and is never sent again.
    Unconfirmed(Outcome),
    /// The Agent's admission no longer takes the release: it stays
    /// unresolved and is never sent.
    NotAdmitted,
}

/// One helper generation's relay state.
#[derive(Debug, Default)]
pub(crate) struct Endpoint {
    hold: Hold,
}

impl Endpoint {
    #[cfg(test)]
    pub(crate) fn hold(&self) -> Hold {
        self.hold
    }

    /// Serves one connection until it ends or `stop` resolves, then settles
    /// what the worker may have left held.
    pub(crate) async fn serve<S, P>(
        &mut self,
        stream: S,
        nonce: Nonce,
        port: &mut P,
        stop: impl Future<Output = ()>,
        period: Duration,
    ) -> (End, Reset)
    where
        S: AsyncRead + AsyncWrite + Unpin,
        P: Port,
    {
        let end = self.converse(stream, nonce, port, stop, period).await;
        (end, self.settle(port).await)
    }

    async fn converse<S, P>(
        &mut self,
        stream: S,
        nonce: Nonce,
        port: &mut P,
        stop: impl Future<Output = ()>,
        period: Duration,
    ) -> End
    where
        S: AsyncRead + AsyncWrite + Unpin,
        P: Port,
    {
        let (mut input, mut output) = tokio::io::split(stream);
        if write(&mut output, ToWorker::Hello.encode(&nonce))
            .await
            .is_err()
        {
            return End::Closed;
        }
        let mut frames = Reader::default();
        let mut expected = 1u32;
        let mut published = 0u32;
        let mut ticks = interval(period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tokio::pin!(stop);
        loop {
            let message = tokio::select! {
                biased;
                () = &mut stop => return End::Stopped,
                frame = frames.frame(&mut input) => {
                    let request = match frame.map(|frame| Request::decode(&frame)) {
                        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                            return End::Malformed;
                        }
                        Err(_) => return End::Closed,
                        Ok(Err(_)) => return End::Malformed,
                        Ok(Ok((_, carried))) if carried != nonce => return End::StaleNonce,
                        Ok(Ok((request, _))) if request.sequence != expected => {
                            return End::OutOfSequence;
                        }
                        Ok(Ok((request, _))) => request,
                    };
                    expected = expected.wrapping_add(1);
                    let outcome = self.relay(request, port).await;
                    ToWorker::Reply { sequence: request.sequence, outcome }
                }
                _ = ticks.tick() => {
                    published = published.wrapping_add(1);
                    ToWorker::Status { sequence: published, status: port.status() }
                }
            };
            if write(&mut output, message.encode(&nonce)).await.is_err() {
                return End::Closed;
            }
        }
    }

    /// One admitted request, sent once; its outcome as it came.
    async fn relay<P: Port>(&mut self, request: Request, port: &mut P) -> Outcome {
        if !admits(port.status(), request.device, request.operation) {
            return Outcome::Denied;
        }
        let outcome = port.send(request.operation).await;
        self.hold = self.hold.after(request.device, request.operation, outcome);
        outcome
    }

    /// The worker can no longer release what it pressed: the owed release,
    /// once.
    async fn settle<P: Port>(&mut self, port: &mut P) -> Reset {
        let Hold::Owed(device) = self.hold else {
            return Reset::NotOwed;
        };
        let release = Operation::DisplayUsage(Usage::Released);
        if !admits(port.status(), device, release) {
            self.hold = Hold::Doubtful;
            return Reset::NotAdmitted;
        }
        match port.send(release).await {
            Outcome::Answered(APPLIED) => {
                self.hold = Hold::Clear;
                Reset::Released
            }
            outcome => {
                self.hold = Hold::Doubtful;
                Reset::Unconfirmed(outcome)
            }
        }
    }
}

async fn write<W: AsyncWrite + Unpin>(output: &mut W, frame: Frame) -> io::Result<()> {
    output.write_all(frame.as_bytes()).await?;
    output.flush().await
}

/// What the relay reports, for the Agent's diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Notice {
    /// A client that is not this helper's own worker was turned away.
    PeerRefused,
    /// A connection ended, and what its end left held was settled.
    Ended(End, Reset),
}

/// The relay's connections, as the Agent's pipe accepts them.
pub(crate) trait Listener {
    type Stream: AsyncRead + AsyncWrite + Unpin;
    /// The next client, and whether it is this helper's own worker.
    async fn accept(&mut self) -> io::Result<(Self::Stream, bool)>;
    /// A fresh nonce for one connection.
    fn nonce(&mut self) -> io::Result<Nonce>;
}

/// Resolves once `stop` holds true or its sender is gone.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

/// Serves this helper generation's workers, one connection at a time, until
/// `stop`. A refused client is dropped unanswered and the next is awaited.
/// Each connection settles its hold as it ends, so a failed accept or nonce
/// ends the relay with nothing owed.
pub(crate) async fn run<L: Listener, P: Port>(
    listener: &mut L,
    port: &mut P,
    endpoint: &mut Endpoint,
    mut stop: watch::Receiver<bool>,
    period: Duration,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    loop {
        let accepted = tokio::select! {
            biased;
            () = stopped(&mut stop) => return Ok(()),
            accepted = listener.accept() => accepted?,
        };
        let (stream, own) = accepted;
        if !own {
            drop(stream);
            report(Notice::PeerRefused);
            continue;
        }
        let nonce = listener.nonce()?;
        let (end, reset) = endpoint
            .serve(stream, nonce, port, stopped(&mut stop.clone()), period)
            .await;
        report(Notice::Ended(end, reset));
        if end == End::Stopped {
            return Ok(());
        }
    }
}
