//! Selected installed Session Audio v2 endpoint (`agent-thx-audio-v1`): the
//! managed `SessionAudioPipeServer` over `SessionAudioRequestDispatcher` for
//! discovery, Read, Connect and the five explicit typed writes, on the
//! managed Audio.v2 pipe name and protected one-SID ACL, and the managed
//! automatic application profiles (`automation`) through the same dispatcher. Reads and writes run
//! in an isolated helper process of this image (`helper`), exactly as the
//! managed Agent isolates them; discovery runs the same admission in-process
//! and loads no native code. An explicit discovery also carries the
//! observational `baseAudio` proof (`base_audio`).
//!
//! The helper serves the V4 vendor client on RZ09-0581, RZ09-0528 and
//! RZ09-0530, and the legacy THX 2.6.5 COM service (manual spatial audio
//! only) on RZ09-0482, RZ09-0483 and RZ09-0484 (`helper::legacy`).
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
//! - The base-audio proof's own differences are listed in `base_audio`.
//! - The legacy 2.6.5 COM backend's own differences are listed in
//!   `helper::legacy`.
//! - The automation's own differences are listed in `automation`.
pub(super) mod admission;
mod automation;
mod base_audio;
mod dispatcher;
pub(crate) mod helper;
mod operations;
mod profiles;
pub(super) mod wire;

#[cfg(not(test))]
pub(crate) use automation::{Automation, publish_status};

use super::feature_lifetime::stopped;
use dispatcher::Worker;
use operations::Operations;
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

    /// Whether cancellation was requested or its owner is gone.
    pub(super) fn is_cancelled(&self) -> bool {
        *self.0.borrow() || self.0.has_changed().is_err()
    }

    /// Resolves once cancellation was requested or its owner is gone.
    pub(super) async fn cancelled(&self) {
        let mut receiver = self.0.clone();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

/// Managed `UiPreferenceStore.DefaultPath`.
#[cfg(not(test))]
const PREFERENCES: [&str; 2] = ["OpenBlade", "preferences.json"];

/// One listener and one serialized request, as managed serves them, and
/// automatic application profiles through the same dispatcher.
#[cfg(not(test))]
pub(super) async fn run(
    origin: std::sync::Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    automation: Automation,
) -> io::Result<()> {
    use super::diagnostics;
    use openblade_windows_host::pipe::Endpoint;
    let result = async {
        super::verify_origin(&origin)?;
        let preferences = PREFERENCES
            .iter()
            .fold(super::user_environment::local_app_data()?, |path, part| {
                path.join(part)
            });
        let endpoint = Endpoint::current_user_audio().map_err(diagnostics::listener)?;
        let _claim = endpoint.claim().map_err(diagnostics::claim)?;
        let admission = std::sync::Arc::new(admission::windows::Source);
        let client = helper::client::Client::new(helper::windows::WindowsFactory::new(&origin));
        let operations = Operations::new(
            dispatcher::Dispatcher::new(admission, client),
            automation.coordinator().clone(),
        );
        let environment = automation::windows::Session::new(preferences.clone());
        let mut sources =
            automation::windows::Sources::start(automation.coordinator().clone(), preferences)?;
        let result = serve_endpoint(
            &mut stop,
            &operations,
            &environment,
            sources.failed(),
            || async {
                let pipe = endpoint.next_listener().await?;
                pipe.connect().await?;
                Ok(pipe)
            },
            |pipe| endpoint.identity.authorize(pipe),
            || origin.verify(),
        )
        .await;
        sources.stop().await;
        // Managed disposes the client with the server: the helper is closed
        // and its exit confirmed or it is terminated.
        operations.into_dispatcher().worker().shutdown().await;
        result
    }
    .await;
    // Nothing is applied after the role ends, however it ended.
    automation.coordinator().retire();
    result
}

/// The endpoint and the automation runner until stop, a fatal endpoint error
/// or a source failure. Each of those ends the endpoint first, whose started
/// dispatch is awaited, and then retires the automation, whose running
/// application is canceled and awaited.
async fn serve_endpoint<S, F, A, W>(
    stop: &mut watch::Receiver<bool>,
    operations: &Operations<A, W>,
    environment: &impl automation::Environment,
    failed: impl Future<Output = io::Error>,
    accept: impl FnMut() -> F,
    authorize: impl Fn(&S) -> io::Result<()>,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Future<Output = io::Result<S>>,
    A: admission::AdmissionSource,
    W: Worker,
{
    let coordinator = operations.coordinator();
    let (halt, mut halted) = watch::channel(false);
    let mut serving = halted.clone();
    let ended = async {
        let failure = tokio::select! {
            () = stopped(stop) => None,
            () = stopped(&mut halted) => None,
            error = failed => Some(error),
        };
        halt.send_replace(true);
        failure
    };
    let served = async {
        let result = run_connections(&mut serving, operations, accept, authorize, verify).await;
        halt.send_replace(true);
        coordinator.retire();
        result
    };
    let runner = coordinator
        .run(async |target, cancel| operations.automate(&target, environment, &cancel).await);
    let ((), failure, result) = tokio::join!(runner, ended, served);
    failure.map_or(result, Err)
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
    operations: &Operations<A, W>,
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
        match serve(&mut pipe, stop, operations, &authorize, &verify).await {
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
    operations: &Operations<A, W>,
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
    let work = operations.dispatch(&request, &cancel);
    tokio::pin!(work);
    let end = tokio::select! {
        biased;
        _ = stopped(stop) => None,
        error = origin_invalid(&verify) => Some(Err(error)),
        _ = sleep(deadline) => None,
        response = &mut work => Some(Ok(response)),
    };
    let response = match end {
        Some(Ok(Some(response))) => response,
        // Only a canceled dispatch answers nothing, and only serve cancels.
        Some(Ok(None)) => return Ok(()),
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
