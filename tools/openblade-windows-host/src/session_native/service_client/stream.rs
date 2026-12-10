//! The Agent's request-class stream channel (managed `ServiceClient`'s
//! reactive-pulse and ambient-frame connections, ServiceClient.cs 384-436).
//!
//! A lighting input role sends many small requests of one class, and opening
//! a pipe for each would put a connect on every frame. One channel owns one
//! pipe for one request class, opened lazily and kept between exchanges.
//!
//! - One request is in flight: an exchange takes the channel by `&mut`, and
//!   the next request is written only after the previous reply was read, so a
//!   reply can never be matched to a later request.
//! - Every exchange checks the held Service generation and the pipe peer
//!   before its first byte and again before the reply is accepted. A full
//!   proof (`verify_live_process`: origin, package, SCM, process metadata)
//!   runs when a generation is acquired, on a new pipe, on the first exchange
//!   after any failure, and once `PROOF_INTERVAL` has passed since the last
//!   one. Between full proofs an exchange makes only the cheap checks, on the
//!   generation (`unchanged`: its original process still runs, its origin
//!   trust is live) and on the pipe (its peer is still the Service process).
//!   A cheap check that doubts falls back to the full proof, which alone
//!   classifies the failure, so every refusal is the one a full proof makes.
//!   Managed makes no per-frame identity proof at all.
//! - A retryable transport failure before the request is answered, or a
//!   capacity reply, is retried once, on a new pipe; only a capacity reply
//!   waits first, for managed's delay, since the Service can still be
//!   releasing the slot of the pipe it just lost. Everything else is final:
//!   a failed connect (managed connects outside its retry), a verification
//!   that fails once the reply was read (a resend would repeat an answered
//!   request), a refusal and a reply without a result (both `InvalidData`,
//!   as managed's `InvalidDataException`).
//! - Any error, a capacity reply, a refusal, an invalid reply and a canceled
//!   exchange all drop the pipe, so stale framing is never reused. The pipe
//!   is out of the channel for the whole exchange and returns only after a
//!   reply with a result, so dropping the future needs no cleanup of its own.
//!
//! Unlike managed, the connect is bounded by `REPORT_CONNECT_BUDGET`; the
//! reply wait is not, as managed's, and ends when the role drops the exchange.
use std::{io, num::NonZeroU32, time::Duration};

use openblade_windows_host::reporter_pipe::Response;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep, timeout_at},
};

use super::{
    Held, INITIAL_RECONNECT_DELAY, InstalledServiceAuthority, InstalledServiceGeneration,
    REPORT_CONNECT_BUDGET, ReportChannel, retryable,
};
use crate::service_frame::{read_payload, write_payload};

/// Managed `ServiceResponseErrorCode.CapacityUnavailable`.
const CAPACITY_UNAVAILABLE: i32 = 0;
/// One retry, as managed's `attempt == 0`.
const ATTEMPTS: usize = 2;
/// How long a full generation proof holds for the exchanges after it, on both
/// sides of an exchange. The cheap checks see a Service process that exited
/// (the held handle; the status watcher ends the roles too) and a lost origin
/// (`Origin::lifetime`, which every `verify_origin` latches, and the roles
/// verify it on each send). What only a full proof sees is the SCM
/// registration reconfigured, or its image path changed, while the same
/// process keeps serving: that stays unseen for at most this long. The
/// roles' origin cadences are private to each module, so none is shared.
pub(super) const PROOF_INTERVAL: Duration = Duration::from_secs(1);

/// What one attempt ended with, before the retry decision.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Ended {
    /// A valid reply that is not a capacity refusal.
    Answered,
    /// The Service has no room for another connection right now.
    Capacity,
    /// A transport failure of this kind before the request was answered.
    Failed(io::ErrorKind),
    /// A failure managed does not retry: the connect, a refusal, an invalid
    /// reply, and a verification that failed once the reply was read.
    Final,
}

/// What an exchange does after an attempt.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Next {
    Done,
    /// Retry at once on a new pipe.
    Retry,
    /// Retry on a new pipe after the capacity delay.
    RetryAfterDelay(Duration),
}

/// Managed's retry rule: the first attempt only, and only a retryable
/// transport failure (`IsRetryableTransportFailure`) or a capacity refusal.
/// A refused identity, a malformed reply and an unsupported transport are
/// final.
pub(super) fn next(attempt: usize, ended: &Ended) -> Next {
    if attempt + 1 >= ATTEMPTS {
        return Next::Done;
    }
    match ended {
        Ended::Answered | Ended::Final => Next::Done,
        Ended::Capacity => Next::RetryAfterDelay(INITIAL_RECONNECT_DELAY),
        Ended::Failed(kind) => {
            if retryable(&io::Error::from(*kind)) {
                Next::Retry
            } else {
                Next::Done
            }
        }
    }
}

/// The Service refused for lack of capacity, twice.
#[derive(Debug)]
struct CapacityUnavailable;

impl std::fmt::Display for CapacityUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Service capacity is temporarily unavailable")
    }
}

impl std::error::Error for CapacityUnavailable {}

/// Whether an exchange ended on the Service's capacity refusal.
pub(in crate::session_native) fn is_capacity_unavailable(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<CapacityUnavailable>())
}

fn capacity_unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, CapacityUnavailable)
}

fn is_capacity(response: &Response) -> bool {
    !response.success && response.error_code == Some(CAPACITY_UNAVAILABLE)
}

/// One request class's pipe.
pub(in crate::session_native) struct StreamChannel<'a, S> {
    /// Holds the verified Service generation across exchanges.
    generation: ReportChannel<'a>,
    /// The held pipe and when it, with the held generation, last passed a full
    /// proof. Only a reply that carries a result puts it back, so a new pipe,
    /// a retry and a reconnect always prove in full.
    pipe: Option<(S, Instant)>,
}

impl<'a, S: AsyncRead + AsyncWrite + Unpin> StreamChannel<'a, S> {
    pub(in crate::session_native) fn new(
        authority: Option<&'a dyn InstalledServiceAuthority>,
    ) -> Self {
        Self {
            generation: ReportChannel::new(authority),
            pipe: None,
        }
    }

    /// Send `payload`, whose request id is `request_id`, and return the
    /// Service's reply, which carries a result. A capacity refusal is retried
    /// once; any other refusal, and a reply without a result, is
    /// `InvalidData`, as managed throws for them. `connect` opens a new pipe
    /// and `peer` reads a pipe's server identity.
    pub(in crate::session_native) async fn exchange_on(
        &mut self,
        payload: &[u8],
        request_id: &str,
        mut connect: impl AsyncFnMut() -> io::Result<S>,
        peer: impl Fn(&S) -> io::Result<(u32, u32)>,
    ) -> io::Result<Response> {
        let mut attempt = 0;
        loop {
            let result = self.attempt(payload, request_id, &mut connect, &peer).await;
            let ended = match &result {
                Ok(Some(_)) => Ended::Answered,
                Ok(None) => Ended::Capacity,
                Err(Failure::Transport(error)) => Ended::Failed(error.kind()),
                Err(Failure::Final(_)) => Ended::Final,
            };
            match next(attempt, &ended) {
                Next::Done => {
                    return match result {
                        Ok(reply) => reply.ok_or_else(capacity_unavailable),
                        Err(Failure::Transport(error) | Failure::Final(error)) => Err(error),
                    };
                }
                Next::Retry => (),
                Next::RetryAfterDelay(delay) => sleep(delay).await,
            }
            attempt += 1;
        }
    }

    /// One exchange on the held pipe or a new one: the reply, `None` for a
    /// capacity refusal, or the failure. The pipe goes back to the channel
    /// only after a reply that carries a result.
    async fn attempt(
        &mut self,
        payload: &[u8],
        request_id: &str,
        connect: &mut impl AsyncFnMut() -> io::Result<S>,
        peer: &impl Fn(&S) -> io::Result<(u32, u32)>,
    ) -> Result<Option<Response>, Failure> {
        // The pipe and its proof leave the channel for the whole attempt, so a
        // failure of any step, a failed admission included, drops the pipe.
        let (held_pipe, proved) = match self.pipe.take() {
            Some((pipe, at)) => (
                Some(pipe),
                Some(at).filter(|at| at.elapsed() < PROOF_INTERVAL),
            ),
            None => (None, None),
        };
        // Cheap checks only on a held pipe within the interval of a full proof
        // and with a generation that reports nothing changed; otherwise the
        // generation is proved again or acquired, and every check is full.
        let held_pid = self.generation.generation.as_ref().map(|(_, pid)| *pid);
        let (admitted, held_pipe, mut proved_at, cheap) =
            match proved.and_then(|at| Some((self.take_unchanged()?, at))) {
                Some((admitted, at)) => (admitted, held_pipe, at, true),
                None => {
                    let admitted = self.generation.admit()?;
                    // A pipe proved against another Service process, after a
                    // restart, is dropped: a new pipe is opened and proved.
                    let held_pipe = held_pipe.filter(|_| held_pid == Some(admitted.1));
                    (admitted, held_pipe, Instant::now(), false)
                }
            };
        let mut held = Held {
            slot: &mut self.generation.generation,
            admitted: Some(admitted),
        };
        // Managed connects outside its retry: a connect failure is final.
        let mut pipe = match held_pipe {
            Some(pipe) => pipe,
            None => timeout_at(Instant::now() + REPORT_CONNECT_BUDGET, connect())
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))
                .and_then(|connected| connected)
                .map_err(Failure::Final)?,
        };
        held.check(&pipe, peer, cheap, &mut proved_at)?;
        write_payload(&mut pipe, payload).await?;
        let reply = read_payload(&mut pipe).await?;
        // The reply may come long after the write, so the interval is read
        // again. The request was answered, so a resend would repeat it: a
        // failure to prove the reply's origin is final.
        let cheap = cheap && proved_at.elapsed() < PROOF_INTERVAL;
        held.check(&pipe, peer, cheap, &mut proved_at)
            .map_err(Failure::Final)?;
        let response = Response::decode(&reply, request_id).map_err(Failure::Final)?;
        if is_capacity(&response) {
            return Ok(None);
        }
        if !response.success {
            return Err(Failure::Final(io::Error::new(
                io::ErrorKind::InvalidData,
                "the Service refused the request",
            )));
        }
        if response.result.is_none() {
            return Err(Failure::Final(io::Error::new(
                io::ErrorKind::InvalidData,
                "the Service reply is missing its result body",
            )));
        }
        self.pipe = Some((pipe, proved_at));
        Ok(Some(response))
    }

    /// The held generation, taken out of the channel without a proof, if it
    /// reports nothing changed; otherwise it stays held for `admit`'s full proof.
    fn take_unchanged(&mut self) -> Option<(Box<dyn InstalledServiceGeneration + 'a>, NonZeroU32)> {
        let slot = &mut self.generation.generation;
        match slot.take() {
            Some((generation, pid)) if generation.unchanged() => Some((generation, pid)),
            held => {
                *slot = held;
                None
            }
        }
    }
}

impl Held<'_, '_> {
    /// Check the generation and the pipe peer on one side of an exchange. A
    /// `cheap` check passes if the generation reports nothing changed and the
    /// peer is still the Service process. Anything else, and every check that
    /// is not `cheap`, is the full `verify`, so a refusal is always a full
    /// proof's: only a full proof classifies a failure as Retired or Denied.
    /// A full proof that passes restarts the interval at `proved_at`.
    fn check<S>(
        &mut self,
        stream: &S,
        peer: &impl Fn(&S) -> io::Result<(u32, u32)>,
        cheap: bool,
        proved_at: &mut Instant,
    ) -> io::Result<()> {
        if cheap && self.unchanged(stream, peer) {
            return Ok(());
        }
        self.verify(stream, peer)?;
        *proved_at = Instant::now();
        Ok(())
    }

    fn unchanged<S>(&self, stream: &S, peer: &impl Fn(&S) -> io::Result<(u32, u32)>) -> bool {
        let Some((generation, pid)) = &self.admitted else {
            return false;
        };
        generation.unchanged() && peer(stream).is_ok_and(|actual| actual == (pid.get(), 0))
    }
}

/// How an attempt failed: a transport failure that may be retried, or one
/// that managed does not retry.
enum Failure {
    Transport(io::Error),
    Final(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Transport(error)
    }
}
