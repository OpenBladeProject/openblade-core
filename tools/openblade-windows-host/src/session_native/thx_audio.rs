//! Selected installed Session Audio v2 endpoint (`agent-thx-audio-v1`): the
//! managed `SessionAudioPipeServer` over `SessionAudioRequestDispatcher` for
//! discovery, Read, Connect and the five explicit typed writes, on the
//! managed Audio.v2 pipe name and protected one-SID ACL. Reads and writes run
//! in an isolated helper process of this image (`helper`), exactly as the
//! managed Agent isolates them; discovery runs the same admission in-process
//! and loads no native code.
//!
//! A write passes the dispatcher's checks against the last confirmed read,
//! then the helper's fresh admission, its both-endpoint read of the same
//! stack identity, a second admission and a full read immediately before the
//! first possible submission, and an explicit readback. An uncertain write is
//! never replayed: writes pause until an explicit successful Read.
//!
//! Deliberate differences from managed (also in
//! `docs/windows-native-agent-thx-audio.md`):
//! - Requests are read in the encoding the managed codec writes, as for the
//!   Session GPU endpoint.
//! - Discovery never carries the optional `baseAudio` diagnostic proof.
//! - The legacy 2.6.5 COM backend is not served: its models answer
//!   `LegacyComponentsUnavailable` after host and controller admission.
//! - Profile automation is not served, so `applicationAutomationPaused` is
//!   always `false` and an application profile is applied only by an
//!   explicit Tray request.
pub(super) mod admission;
mod dispatcher;
pub(crate) mod helper;
mod profiles;
pub(super) mod wire;

use super::feature_lifetime::stopped;
use dispatcher::{Dispatcher, Worker};
use std::{future::Future, io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::watch,
    time::{sleep, timeout},
};
use wire::{Operation, Request};

/// Managed `SessionAudioPipeServer.FrameReadTimeout` and `FrameWriteTimeout`.
const FRAME_TIMEOUT: Duration = Duration::from_secs(2);
/// Managed `DiscoverDispatchTimeout` and `ReadDispatchTimeout`.
const READ_DISPATCH_TIMEOUT: Duration = Duration::from_secs(10);
/// Managed `MutationDispatchTimeout`.
const MUTATION_DISPATCH_TIMEOUT: Duration = Duration::from_secs(15);
const ORIGIN_POLL: Duration = Duration::from_millis(250);

/// A dispatch's cancellation, observed by the helper client.
#[derive(Clone)]
pub(super) struct Cancel(watch::Receiver<bool>);

impl Cancel {
    pub(super) fn new() -> (watch::Sender<bool>, Self) {
        let (sender, receiver) = watch::channel(false);
        (sender, Self(receiver))
    }

    /// Resolves once cancellation was requested or its owner is gone.
    pub(super) async fn cancelled(&self) {
        let mut receiver = self.0.clone();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

/// One listener and one serialized request, as managed serves them.
#[cfg(not(test))]
pub(super) async fn run(
    origin: std::sync::Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
) -> io::Result<()> {
    use super::diagnostics;
    use openblade_windows_host::pipe::Endpoint;
    super::verify_origin(&origin)?;
    let endpoint = Endpoint::current_user_audio().map_err(diagnostics::listener)?;
    let _claim = endpoint.claim().map_err(diagnostics::claim)?;
    let admission = std::sync::Arc::new(admission::windows::Source);
    let client = helper::client::Client::new(helper::windows::WindowsFactory::new(&origin));
    let mut dispatcher = Dispatcher::new(admission, client);
    let result = run_connections(
        &mut stop,
        &mut dispatcher,
        || async {
            let pipe = endpoint.next_listener().await?;
            pipe.connect().await?;
            Ok(pipe)
        },
        |pipe| endpoint.identity.authorize(pipe),
        || origin.verify(),
    )
    .await;
    // Managed disposes the client with the server: the helper is closed and
    // its exit confirmed or it is terminated.
    dispatcher.worker().shutdown().await;
    result
}

#[derive(Debug)]
enum ServeError {
    Connection(io::Error),
    Fatal(io::Error),
}

impl From<io::Error> for ServeError {
    fn from(error: io::Error) -> Self {
        Self::Connection(error)
    }
}

impl From<tokio::time::error::Elapsed> for ServeError {
    fn from(error: tokio::time::error::Elapsed) -> Self {
        Self::Connection(error.into())
    }
}

async fn origin_invalid(verify: &impl Fn() -> io::Result<()>) -> io::Error {
    loop {
        if let Err(error) = verify() {
            return error;
        }
        sleep(ORIGIN_POLL).await;
    }
}

fn origin_fatal(error: io::Error) -> ServeError {
    ServeError::Fatal(super::origin_error(error))
}

/// Only an accepted connection's errors are contained here; listener and
/// installed-origin failures end the endpoint.
async fn run_connections<S, F, A, W>(
    stop: &mut watch::Receiver<bool>,
    dispatcher: &mut Dispatcher<A, W>,
    mut accept: impl FnMut() -> F,
    authorize: impl Fn(&S) -> io::Result<()>,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Future<Output = io::Result<S>>,
    A: admission::AdmissionSource,
    W: Worker,
{
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        verify().map_err(super::origin_error)?;
        let mut pipe = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            result = accept() => result.map_err(super::diagnostics::listener)?,
        };
        match serve(&mut pipe, stop, dispatcher, &authorize, &verify).await {
            Ok(()) => (),
            Err(ServeError::Connection(error)) => drop(error),
            Err(ServeError::Fatal(error)) => return Err(error),
        }
    }
}

/// Managed `SessionAgentPipeServer.ServeConnectionAsync`: a malformed or
/// stalled frame closes the connection without a reply; Stop, the dispatch
/// deadline and origin loss cancel the dispatch, wait for it to end and
/// write nothing.
async fn serve<S, A, W>(
    pipe: &mut S,
    stop: &mut watch::Receiver<bool>,
    dispatcher: &mut Dispatcher<A, W>,
    authorize: impl Fn(&S) -> io::Result<()>,
    verify: impl Fn() -> io::Result<()>,
) -> Result<(), ServeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: admission::AdmissionSource,
    W: Worker,
{
    if *stop.borrow() {
        return Ok(());
    }
    let body = tokio::select! {
        biased;
        _ = stopped(stop) => return Ok(()),
        result = timeout(FRAME_TIMEOUT, read_frame(pipe)) => result??,
    };
    verify().map_err(origin_fatal)?;
    authorize(pipe)?;
    let request = Request::parse(&body)?;
    verify().map_err(origin_fatal)?;
    if *stop.borrow() {
        return Ok(());
    }
    let deadline = match request.operation {
        Operation::Mutation(_) => MUTATION_DISPATCH_TIMEOUT,
        _ => READ_DISPATCH_TIMEOUT,
    };
    let (cancel_sender, cancel) = Cancel::new();
    let work = dispatcher.dispatch(&request, &cancel);
    tokio::pin!(work);
    let end = tokio::select! {
        biased;
        _ = stopped(stop) => None,
        error = origin_invalid(&verify) => Some(Err(error)),
        _ = sleep(deadline) => None,
        response = &mut work => Some(Ok(response)),
    };
    let response = match end {
        Some(Ok(response)) => response,
        interrupted => {
            // Every started dispatch is awaited: the helper client retires
            // its child before the next request may start one.
            let _ = cancel_sender.send(true);
            let _ = work.await;
            return match interrupted {
                Some(Err(error)) => Err(origin_fatal(error)),
                _ => Ok(()),
            };
        }
    };
    if *stop.borrow() {
        return Ok(());
    }
    // An invalid response fails the write, as managed `WriteResponseAsync`.
    let frame = response.frame()?;
    verify().map_err(origin_fatal)?;
    authorize(pipe)?;
    tokio::select! {
        biased;
        _ = stopped(stop) => Ok(()),
        result = timeout(FRAME_TIMEOUT, pipe.write_all(&frame)) => { result??; Ok(()) },
    }
}

async fn read_frame(pipe: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let length = pipe.read_i32_le().await?;
    if !(1..=wire::MAX_FRAME as i32).contains(&length) {
        return Err(wire::invalid("invalid Session Audio frame length"));
    }
    let mut body = vec![0; length as usize];
    pipe.read_exact(&mut body).await?;
    Ok(body)
}

#[cfg(test)]
mod test_json;
#[cfg(test)]
mod tests;
