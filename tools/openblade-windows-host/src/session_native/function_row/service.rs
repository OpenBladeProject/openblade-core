//! The function row's Service requests: managed `FunctionRowActionExecutor`'s
//! `StepKeyboardBrightnessAsync` and `SetDisplayBrightnessHidUsageAsync`
//! through the Agent's report channel, from the action worker's thread.
//!
//! The worker is a plain thread and the installed Service generation is not
//! `Send`, so the worker owns its channel and a current-thread runtime for
//! the hook run, and blocks on one request at a time, as managed's pump awaits
//! each action. The Service keeps sole HID ownership and its own fresh
//! per-write admission; the Agent sends only these two typed requests.
//!
//! What a request came to (`Reply`) is decided here, from where the exchange
//! stopped: a failure before the write sent nothing, and one after it may
//! have been applied. Nothing is retried. Each effect maps the reply to its
//! executor outcome (`keyboard_brightness`, `display_usage`).
use std::{
    cell::Cell,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Acquire},
    },
    time::Duration,
};

use openblade_platform_windows::{
    agent_diagnostics::NotApplied,
    function_row_hook::executor::{Direction, DisplayBrightnessUsage, EffectOutcome},
};
use openblade_windows_host::reporter_pipe::Response;
use serde::Serialize;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep},
};

use crate::{
    loaded_origin::Origin,
    service_status::{PROTOCOL_VERSION, random_guid},
    session_native::{
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{
            REPORT_REPLY_BUDGET, ReportChannel, connect_installed, installed_peer, request_id_text,
        },
    },
};

/// Managed `ControlOperationStatus`.
pub(crate) const STORED: u8 = 0;
pub(crate) const APPLIED: u8 = 1;
pub(crate) const BLOCKED: u8 = 2;

/// After a stop, how long one exchange may still wait for its reply. A healthy
/// Service answers in milliseconds; one that is hung or reconciling would hold
/// the stop for the whole reply budget. The wait then ends as uncertain, and
/// the request is never sent again.
pub(super) const STOP_REPLY_GRACE: Duration = Duration::from_millis(250);
/// How often a waiting exchange looks for the stop.
const STOP_POLL: Duration = Duration::from_millis(25);

/// Managed `OverrideLifetime.UntilPowerSourceChange`, the lifetime managed's
/// keyboard brightness keys step with.
const UNTIL_POWER_SOURCE_CHANGE: i32 = 0;

/// One typed request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Request {
    KeyboardBrightness(Direction),
    DisplayUsage(DisplayBrightnessUsage),
}

impl Request {
    /// The request id and the payload, members in managed order: the
    /// operation, the body, then the version and request id.
    pub(crate) fn encode(self, id: [u8; 16]) -> io::Result<(String, Vec<u8>)> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Step {
            operation: &'static str,
            direction: i32,
            lifetime: i32,
            version: i32,
            request_id: String,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Usage {
            operation: &'static str,
            usage: u16,
            version: i32,
            request_id: String,
        }
        let request_id = request_id_text(id)?;
        let payload = match self {
            // Managed `KeyboardBrightnessDirection`: Decrease 0, Increase 1.
            Self::KeyboardBrightness(direction) => serde_json::to_vec(&Step {
                operation: "stepKeyboardBrightness",
                direction: match direction {
                    Direction::Decrease => 0,
                    Direction::Increase => 1,
                },
                lifetime: UNTIL_POWER_SOURCE_CHANGE,
                version: PROTOCOL_VERSION,
                request_id: request_id.clone(),
            }),
            // Managed `DisplayBrightnessHidUsage`.
            Self::DisplayUsage(usage) => serde_json::to_vec(&Usage {
                operation: "setDisplayBrightnessHidUsage",
                usage: match usage {
                    DisplayBrightnessUsage::Released => 0x0000,
                    DisplayBrightnessUsage::Held(Direction::Increase) => 0x006F,
                    DisplayBrightnessUsage::Held(Direction::Decrease) => 0x0070,
                },
                version: PROTOCOL_VERSION,
                request_id: request_id.clone(),
            }),
        }?;
        Ok((request_id, payload))
    }

    /// A stopping run still releases a held usage; it starts nothing new.
    fn withdrawable(self) -> bool {
        self != Self::DisplayUsage(DisplayBrightnessUsage::Released)
    }
}

/// What came of one request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reply {
    /// The Service's verified `ControlOperationStatus`.
    Answered(u8),
    /// The Service refused the request instead of answering with a result.
    /// Managed answers an exception inside the runtime that way, so it does
    /// not establish that nothing was applied.
    Refused,
    /// Nothing was written: the connection, its verification, the encoding or
    /// a stopping run ended it first.
    NotSent(io::ErrorKind),
    /// The request was written and no verified reply came back.
    Uncertain(io::ErrorKind),
}

impl Reply {
    /// Why the request did not do what the effect needs, unless the
    /// `accepted` status answered it.
    fn reason(self, accepted: impl Fn(u8) -> bool) -> Option<NotApplied> {
        match self {
            Self::Answered(status) if accepted(status) => None,
            Self::Answered(status) => Some(NotApplied::NotAccepted(status)),
            Self::Refused => Some(NotApplied::RequestRefused),
            Self::NotSent(kind) => Some(NotApplied::RequestNotSent(kind)),
            Self::Uncertain(kind) => Some(NotApplied::RequestUncertain(kind)),
        }
    }
}

/// Managed `StepKeyboardBrightnessAsync` with `EnsureAccepted`: Stored and
/// Applied are done. Anything else ends the step there with its notice, and
/// the run goes on, as managed's pump does after the error. That includes a
/// Failed or refused answer and a written request with no verified reply,
/// which the Service may have applied: a step leaves nothing held, and the
/// Service owns and latches its own doubt about a write. Nothing is retried.
pub(crate) fn keyboard_brightness(reply: Reply) -> (EffectOutcome<()>, Option<NotApplied>) {
    let outcome = match reply {
        Reply::Answered(STORED | APPLIED) => EffectOutcome::Confirmed(()),
        Reply::Answered(_) | Reply::Refused | Reply::NotSent(_) | Reply::Uncertain(_) => {
            EffectOutcome::Unsupported
        }
    };
    (
        outcome,
        reply.reason(|status| matches!(status, STORED | APPLIED)),
    )
}

/// Managed `SetDisplayBrightnessHidUsageAsync` with `EnsureApplied`. Only
/// Applied holds or releases the usage. Blocked is the Service's positive
/// finding that it submitted nothing: a press then takes the WMI route
/// (`NotSubmitted`), and a release stays owed. An unsent request changed
/// nothing either: a press ends without a route, as managed's pump goes on
/// after the error, and a release stays owed. Anything else may have left the
/// usage held, which managed neutralizes and the executor releases once at
/// reset (`PossiblySubmitted`); a possibly submitted release is never sent
/// again.
pub(crate) fn display_usage(
    usage: DisplayBrightnessUsage,
    reply: Reply,
) -> (EffectOutcome<()>, Option<NotApplied>) {
    let press = usage != DisplayBrightnessUsage::Released;
    let outcome = match reply {
        Reply::Answered(APPLIED) => EffectOutcome::Confirmed(()),
        Reply::Answered(BLOCKED) => EffectOutcome::NotSubmitted,
        Reply::NotSent(_) if press => EffectOutcome::Unsupported,
        Reply::NotSent(_) => EffectOutcome::NotSubmitted,
        Reply::Answered(_) | Reply::Refused | Reply::Uncertain(_) => {
            EffectOutcome::PossiblySubmitted
        }
    };
    // A press the Service blocks takes the WMI route, as managed's does.
    let reason = reply.reason(|status| status == APPLIED || press && status == BLOCKED);
    (outcome, reason)
}

/// The Service port of one hook run.
pub(crate) trait Service {
    fn send(&mut self, request: Request) -> Reply;
}

impl<S: Service + ?Sized> Service for &mut S {
    fn send(&mut self, request: Request) -> Reply {
        (**self).send(request)
    }
}

/// Resolves `STOP_REPLY_GRACE` after the run is canceled and the request is
/// written, whichever came last. Before the write only the connect budget
/// bounds an exchange.
async fn stop_grace(canceled: &AtomicBool, written: &Cell<bool>) {
    while !(canceled.load(Acquire) && written.get()) {
        sleep(STOP_POLL).await;
    }
    sleep(STOP_REPLY_GRACE).await;
}

/// One exchange over `channel`. A `canceled` run withdraws a request that is
/// not a release right up to its write, and once stopped waits no longer than
/// `STOP_REPLY_GRACE` for the reply to a written one: that request is
/// `Uncertain` and never sent again.
pub(crate) async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    channel: &mut ReportChannel<'_>,
    request: Request,
    canceled: &AtomicBool,
    connect: impl AsyncFnOnce() -> io::Result<S>,
    peer: impl Fn(&S) -> io::Result<(u32, u32)>,
) -> Reply {
    let (request_id, payload) = match random_guid().and_then(|id| request.encode(id)) {
        Ok(encoded) => encoded,
        Err(error) => return Reply::NotSent(error.kind()),
    };
    let written = Cell::new(false);
    let exchange = channel.exchange_on(
        &payload,
        || {
            if request.withdrawable() && canceled.load(Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // Called after the peer verified, immediately before the write.
            written.set(true);
            Ok(Instant::now() + REPORT_REPLY_BUDGET)
        },
        connect,
        peer,
    );
    let result = tokio::select! {
        biased;
        result = exchange => result,
        () = stop_grace(canceled, &written) => Err(io::ErrorKind::Interrupted.into()),
    };
    match result {
        Ok(reply) => {
            match Response::decode(&reply, &request_id).and_then(Response::mutation_status) {
                Ok(Some(status)) => Reply::Answered(status),
                Ok(None) => Reply::Refused,
                Err(error) => Reply::Uncertain(error.kind()),
            }
        }
        Err(error) if written.get() => Reply::Uncertain(error.kind()),
        Err(error) => Reply::NotSent(error.kind()),
    }
}

/// The installed Service, on the action worker's thread.
struct Installed<'a> {
    runtime: tokio::runtime::Runtime,
    channel: ReportChannel<'a>,
    canceled: Arc<AtomicBool>,
}

impl Service for Installed<'_> {
    fn send(&mut self, request: Request) -> Reply {
        let Self {
            runtime,
            channel,
            canceled,
        } = self;
        runtime.block_on(exchange(
            channel,
            request,
            canceled,
            connect_installed,
            installed_peer,
        ))
    }
}

/// A Service the run could not reach: every request is unsent.
struct Unreachable(io::ErrorKind);

impl Service for Unreachable {
    fn send(&mut self, _: Request) -> Reply {
        Reply::NotSent(self.0)
    }
}

/// Run `work` with the installed Service as this thread's port, for the
/// length of one hook run. The generation is acquired up front, so the first
/// key does not hash the installed package inside its own budget; `primed`
/// is told once that is done, so the hook can start routing after it.
pub(crate) fn serve<R>(
    origin: &Arc<Origin>,
    canceled: Arc<AtomicBool>,
    primed: impl FnOnce(),
    work: impl FnOnce(&mut dyn Service) -> R,
) -> R {
    let authority = WindowsInstalledServiceAuthority::from_agent(Arc::clone(origin));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match (authority, runtime) {
        (Ok(authority), Ok(runtime)) => {
            let mut channel = ReportChannel::new(Some(&authority));
            // A Service that is not running yet is acquired by the first request.
            let _ = channel.prime();
            primed();
            work(&mut Installed {
                runtime,
                channel,
                canceled,
            })
        }
        (Err(error), _) | (_, Err(error)) => {
            primed();
            work(&mut Unreachable(error.kind()))
        }
    }
}
