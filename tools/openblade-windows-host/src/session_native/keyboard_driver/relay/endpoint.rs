//! The Agent's side of the relay: it serves one helper generation's workers,
//! one connection at a time, over the Agent's own Service authority.
//!
//! - **Admission.** A request runs only for the exact device the Agent's
//!   verified, fresh status names, and only an operation that status offers
//!   (`admits`). Anything else is `Denied` and nothing is sent. The one
//!   exception is the release the endpoint owes (`Hold::Owed`): it goes to
//!   the Service whatever the status says of the usage, and also without a
//!   status, as managed and the Windows hook send every release; a status
//!   that names another device still denies it (`releases`).
//! - **Panel steps.** A panel step runs through the Agent's own brightness
//!   route (`Port::step`), as the Windows hook's does, for the exact
//!   device; a route that is not published answers `NotApplied` itself. A
//!   step never latches the endpoint and never touches the hold: the
//!   Display endpoint's recovery record holds a step in doubt.
//! - **One sequence.** Requests are numbered from 1 on each connection and
//!   carry its nonce. A stale nonce, a repeated, skipped or replayed number
//!   and a malformed frame end the connection; none is answered.
//! - **No replay.** Each admitted request goes to the Service once and its
//!   outcome goes back as it came. The Agent never sends a request again.
//! - **Ambiguity latch.** An outcome that leaves a submission in doubt
//!   (`ambiguous`) latches the endpoint: from then on it denies every
//!   request, on this and every later connection of the helper generation,
//!   except the one display-brightness release it still owes. Nothing on the
//!   endpoint clears the latch. Each helper the driver coordinator launches
//!   gets a new endpoint, under the coordinator's own launch and recovery
//!   rules; a worker the helper restarts does not. The latch is reported
//!   when it is set.
//! - **Worker loss.** The Agent keeps what the relayed display-brightness
//!   requests may have left held (`Hold`), classified as the Windows hook's
//!   executor classifies the same Service replies
//!   (`function_row::service::display_usage`). When a connection ends while
//!   a press is owed its release, the Agent sends `Released` itself unless
//!   its current status names another device. A release that was certainly
//!   not submitted stays owed and is tried again at the next settle, as
//!   managed retries it; one that may have been submitted is never sent
//!   again. The relay's end
//!   settles too when no connection is open, as after a stop between
//!   workers; the relay's port bounds what it sends after a stop
//!   (`fence`).
//! - **Status.** The Agent's admission goes to the worker on connecting and
//!   every `period` after, which the worker's lease relies on, and at once
//!   when the Agent resets its Fn input. Nothing is pushed while a request
//!   runs: a reset then waits for the reply, while the worker's lease on the
//!   status before it lapses. A stop ends
//!   the connection even while a write waits on a worker that stopped
//!   reading.
use std::{future::Future, io, time::Duration};

use openblade_domain::function_row::Device;
use openblade_platform_windows::function_row_hook::executor::{
    Direction as ServiceDirection, DisplayBrightnessUsage, EffectOutcome,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt as _},
    sync::watch,
    time::{MissedTickBehavior, interval},
};

use super::wire::{
    Direction, Frame, Nonce, Operation, Outcome, Panel, Published, Reader, Request, RowStatus,
    ToWorker, Usage,
};
use crate::session_native::function_row::{Request as ServiceRequest, display_usage};

/// Managed `ControlOperationStatus.Applied` and `Blocked`, which the tests
/// answer with.
#[cfg(test)]
pub(crate) const APPLIED: u8 = 1;
#[cfg(test)]
pub(crate) const BLOCKED: u8 = 2;

/// The Agent's typed Service request for a relayed operation; none for a
/// panel step, which the Agent performs itself.
pub(crate) fn service_request(operation: Operation) -> Option<ServiceRequest> {
    Some(match operation {
        Operation::KeyboardBrightness(way) => ServiceRequest::KeyboardBrightness(direction(way)),
        Operation::DisplayUsage(usage) => ServiceRequest::DisplayUsage(display(usage)),
        Operation::PanelStep { .. } => return None,
    })
}

/// The relayed answer to a panel step: the Windows hook's route outcome
/// (`display_brightness::KeyEffects::relayed`).
#[cfg(any(test, openblade_function_row_brightness))]
pub(crate) fn panel(outcome: EffectOutcome<u8>) -> Panel {
    match outcome {
        EffectOutcome::Confirmed(level) => Panel::Changed(level),
        EffectOutcome::NoOp => Panel::Unchanged,
        EffectOutcome::Unsupported
        | EffectOutcome::NotSubmitted
        | EffectOutcome::PossiblySubmitted => Panel::NotApplied,
    }
}

pub(crate) fn direction(direction: Direction) -> ServiceDirection {
    match direction {
        Direction::Decrease => ServiceDirection::Decrease,
        Direction::Increase => ServiceDirection::Increase,
    }
}

fn display(usage: Usage) -> DisplayBrightnessUsage {
    match usage {
        Usage::Released => DisplayBrightnessUsage::Released,
        Usage::Held(way) => DisplayBrightnessUsage::Held(direction(way)),
    }
}

/// What a relayed display-brightness outcome says about its submission, by
/// the Windows hook's classification of the same reply. A request the relay
/// denied never reached the Service.
fn submission(usage: Usage, outcome: Outcome) -> EffectOutcome<()> {
    display_usage(display(usage), super::reply(outcome)).0
}

/// Whether `outcome` leaves a Service submission in doubt: no verified reply
/// after the write, a refusal (which managed also answers for an exception
/// inside the runtime), or a display-brightness answer the hook's executor
/// counts as possibly submitted.
pub(crate) fn ambiguous(operation: Operation, outcome: Outcome) -> bool {
    match operation {
        Operation::KeyboardBrightness(_) => {
            matches!(outcome, Outcome::Uncertain | Outcome::Refused)
        }
        Operation::DisplayUsage(usage) => {
            submission(usage, outcome) == EffectOutcome::PossiblySubmitted
        }
        // As in the Windows hook (`display_brightness::KeyEffects::adjust`):
        // a step in doubt is held by the Display endpoint's recovery record,
        // which pauses every brightness write until a read resolves it, so
        // the relay has nothing left to latch.
        Operation::PanelStep { .. } => false,
    }
}

/// What the relayed display-brightness requests may have left held.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Hold {
    #[default]
    Clear,
    /// A press of this device may hold the usage, and no release of it is
    /// in doubt: the Agent owes it one release if the worker is lost.
    Owed(Device),
    /// A release may have been submitted unconfirmed: it is never sent again.
    Doubtful,
}

impl Hold {
    /// The hold after one relayed request. Only an applied release clears a
    /// press. A press or release that was certainly not submitted changes
    /// nothing, so an owed release stays owed. Any other press may hold the
    /// usage, and any other release of a held usage leaves it in doubt.
    pub(crate) fn after(self, device: Device, operation: Operation, outcome: Outcome) -> Self {
        let Operation::DisplayUsage(usage) = operation else {
            return self;
        };
        match (usage, submission(usage, outcome)) {
            (Usage::Held(_), EffectOutcome::Confirmed(()) | EffectOutcome::PossiblySubmitted) => {
                Self::Owed(device)
            }
            (Usage::Released, EffectOutcome::Confirmed(())) => Self::Clear,
            (Usage::Released, EffectOutcome::PossiblySubmitted) if self != Self::Clear => {
                Self::Doubtful
            }
            _ => self,
        }
    }
}

/// Whether the Agent's admission `status` takes `operation` for `device`:
/// the exact device it verifies, and an operation its Service offers. A
/// panel step needs the device only: the route answers for itself.
pub(crate) fn admits(status: Option<RowStatus>, device: Device, operation: Operation) -> bool {
    status.is_some_and(|status| {
        status.device == device
            && match operation {
                Operation::KeyboardBrightness(_) => status.keyboard_brightness,
                Operation::DisplayUsage(_) => status.display_usage,
                Operation::PanelStep { .. } => true,
            }
    })
}

/// Whether the release owed for `device` may go out under `status`: any
/// status of that device, whatever it says of the usage, and no status at
/// all. Managed's executor and the Windows hook send every release
/// unconditionally, and the Service asks a release for none of a press's
/// device checks (`hid::set_usage`); only a status that names another device
/// stops it.
pub(crate) fn releases(status: Option<RowStatus>, device: Device) -> bool {
    status.is_none_or(|status| status.device == device)
}

/// The Agent's Service, brightness route and admission.
pub(crate) trait Port {
    /// The Agent's verified, fresh admission now, with its Fn resets so far.
    fn published(&self) -> Published;
    /// Resolves once per Fn reset, or run of them, since the last call.
    async fn reset(&mut self);
    /// One typed Service operation through the Agent's own Service
    /// authority, sent at most once.
    async fn send(&mut self, operation: Operation) -> Outcome;
    /// One panel step through the Agent's own brightness route, with its
    /// OSD, run at most once. `press` starts a press's repeats afresh.
    async fn step(&mut self, direction: Direction, press: bool) -> Panel;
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
    /// The owed release was applied.
    Released,
    /// The owed release was certainly not submitted (managed's lost
    /// release): it stays owed and is tried again at the next settle.
    Lost(Outcome),
    /// The owed release may have been submitted unconfirmed: it is never
    /// sent again.
    Unconfirmed(Outcome),
    /// The Agent's status names another device: the release stays owed.
    NotAdmitted,
}

/// One helper generation's relay state.
#[derive(Debug, Default)]
pub(crate) struct Endpoint {
    hold: Hold,
    /// The outcome that latched the endpoint (`ambiguous`).
    latched: Option<Outcome>,
}

impl Endpoint {
    #[cfg(test)]
    pub(crate) fn hold(&self) -> Hold {
        self.hold
    }

    /// The outcome that latched this endpoint, if one has.
    #[cfg(test)]
    pub(crate) fn latched(&self) -> Option<Outcome> {
        self.latched
    }

    /// Serves one connection until it ends or `stop` resolves, then settles
    /// what the worker may have left held. A latch is reported as it is set.
    pub(crate) async fn serve<S, P>(
        &mut self,
        stream: S,
        nonce: Nonce,
        port: &mut P,
        stop: impl Future<Output = ()>,
        period: Duration,
        mut report: impl FnMut(Notice),
    ) -> (End, Reset)
    where
        S: AsyncRead + AsyncWrite + Unpin,
        P: Port,
    {
        let end = self
            .converse(stream, nonce, port, stop, period, &mut report)
            .await;
        (end, self.settle(port, &mut report).await)
    }

    async fn converse<S, P>(
        &mut self,
        stream: S,
        nonce: Nonce,
        port: &mut P,
        stop: impl Future<Output = ()>,
        period: Duration,
        report: &mut impl FnMut(Notice),
    ) -> End
    where
        S: AsyncRead + AsyncWrite + Unpin,
        P: Port,
    {
        let (mut input, mut output) = tokio::io::split(stream);
        tokio::pin!(stop);
        let mut message = ToWorker::Hello;
        let mut frames = Reader::default();
        let mut expected = 1u32;
        let mut published = 0u32;
        let mut ticks = interval(period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // A worker that stops reading must not hold the stop up.
            let written = tokio::select! {
                biased;
                () = &mut stop => return End::Stopped,
                written = write(&mut output, message.encode(&nonce)) => written,
            };
            if written.is_err() {
                return End::Closed;
            }
            message = tokio::select! {
                biased;
                () = &mut stop => return End::Stopped,
                // Before the next request, which could hold it back.
                () = port.reset() => status(&mut published, port),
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
                    let outcome = self.relay(request, port, report).await;
                    ToWorker::Reply { sequence: request.sequence, outcome }
                }
                _ = ticks.tick() => status(&mut published, port),
            };
        }
    }

    /// Whether `request` is the release this endpoint owes: the one request
    /// a latched endpoint still takes, which is the neutralization managed
    /// sends after a press in doubt, never a repeat of the request in doubt.
    fn owed_release(&self, request: Request) -> bool {
        request.operation == Operation::DisplayUsage(Usage::Released)
            && self.hold == Hold::Owed(request.device)
    }

    /// One admitted request, sent once; its outcome as it came.
    async fn relay<P: Port>(
        &mut self,
        request: Request,
        port: &mut P,
        report: &mut impl FnMut(Notice),
    ) -> Outcome {
        let status = port.published().status;
        let admitted = if self.owed_release(request) {
            releases(status, request.device)
        } else {
            self.latched.is_none() && admits(status, request.device, request.operation)
        };
        if !admitted {
            return Outcome::Denied;
        }
        if let Operation::PanelStep { direction, press } = request.operation {
            return Outcome::Panel(port.step(direction, press).await);
        }
        let outcome = port.send(request.operation).await;
        self.record(request.device, request.operation, outcome, report);
        outcome
    }

    fn record(
        &mut self,
        device: Device,
        operation: Operation,
        outcome: Outcome,
        report: &mut impl FnMut(Notice),
    ) {
        self.hold = self.hold.after(device, operation, outcome);
        if self.latched.is_none() && ambiguous(operation, outcome) {
            self.latched = Some(outcome);
            report(Notice::Latched(outcome));
        }
    }

    /// The worker can no longer release what it pressed: the owed release,
    /// under the Agent's current admission.
    async fn settle<P: Port>(&mut self, port: &mut P, report: &mut impl FnMut(Notice)) -> Reset {
        let Hold::Owed(device) = self.hold else {
            return Reset::NotOwed;
        };
        let release = Operation::DisplayUsage(Usage::Released);
        if !releases(port.published().status, device) {
            return Reset::NotAdmitted;
        }
        let outcome = port.send(release).await;
        self.record(device, release, outcome, report);
        match self.hold {
            Hold::Clear => Reset::Released,
            Hold::Owed(_) => Reset::Lost(outcome),
            Hold::Doubtful => Reset::Unconfirmed(outcome),
        }
    }
}

/// The next numbered status.
fn status(sequence: &mut u32, port: &impl Port) -> ToWorker {
    *sequence = sequence.wrapping_add(1);
    ToWorker::Status {
        sequence: *sequence,
        published: port.published(),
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
    /// This outcome latched the endpoint: every later request but the owed
    /// release is denied.
    Latched(Outcome),
    /// A connection ended, and what its end left held was settled.
    Ended(End, Reset),
    /// The relay ended with no connection open and a release still owed,
    /// which it tried to send.
    Settled(Reset),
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
/// Each connection settles its hold as it ends. A stop between connections,
/// or a failed accept or nonce, settles what the last one left owed once
/// more before the relay ends.
pub(crate) async fn run<L: Listener, P: Port>(
    listener: &mut L,
    port: &mut P,
    endpoint: &mut Endpoint,
    mut stop: watch::Receiver<bool>,
    period: Duration,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let ended = loop {
        let accepted = tokio::select! {
            biased;
            () = stopped(&mut stop) => break Ok(()),
            accepted = listener.accept() => accepted,
        };
        let (stream, own) = match accepted {
            Ok(accepted) => accepted,
            Err(error) => break Err(error),
        };
        if !own {
            drop(stream);
            report(Notice::PeerRefused);
            continue;
        }
        let nonce = match listener.nonce() {
            Ok(nonce) => nonce,
            Err(error) => break Err(error),
        };
        let (end, reset) = endpoint
            .serve(
                stream,
                nonce,
                port,
                stopped(&mut stop.clone()),
                period,
                &mut report,
            )
            .await;
        report(Notice::Ended(end, reset));
        if end == End::Stopped {
            return Ok(());
        }
    };
    let reset = endpoint.settle(port, &mut report).await;
    if reset != Reset::NotOwed {
        report(Notice::Settled(reset));
    }
    ended
}
