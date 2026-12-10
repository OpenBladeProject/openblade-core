//! The installed mute indicator roles' Service transport. The Service
//! generation a role holds blocks to acquire and verify, and the COM
//! interfaces of the watched endpoints belong to the thread that bound them,
//! so a role runs on its own thread (see `transport_thread`), where it keeps
//! its report channel and its Core Audio watch.
use std::{io, sync::Arc};

use openblade_platform_windows::{
    agent_diagnostics::{Event as Diagnostic, LightingInputRole, record},
    lighting_input::mute::Event,
};
use tokio::{sync::watch, time::Instant};

use super::{
    MuteFeed,
    loops::{poll, supervise},
};
use crate::{
    service_status::random_guid,
    session_native::{
        feature_lifetime::stopped,
        lighting::decode_reply,
        origin_error,
        scm_peer::WindowsInstalledServiceAuthority,
        service_client::{self, REPORT_REPLY_BUDGET, ReportChannel},
        transport_thread, verify_origin,
    },
};

/// A role's mute request for a request id and a mute state: the request id's
/// text and the request's payload.
pub(in super::super) type Request = fn([u8; 16], bool) -> io::Result<(String, Vec<u8>)>;

/// Run a mute indicator role on its own thread named `name`. `request` builds
/// what the role sends and `start` starts its Core Audio watch.
pub(in super::super) async fn run<F: MuteFeed, W>(
    name: &'static str,
    origin: Arc<crate::loaded_origin::Origin>,
    stop: watch::Receiver<bool>,
    feed: Arc<F>,
    role: LightingInputRole,
    request: Request,
    start: impl FnMut(
        Box<dyn Fn(Event) + Send>,
        Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<W, u32>
    + Send
    + 'static,
) -> io::Result<()> {
    verify_origin(&origin)?;
    transport_thread::host(name, move || {
        transport(origin, stop, feed, role, request, start)
    })
    .await
}

async fn transport<F: MuteFeed, W>(
    origin: Arc<crate::loaded_origin::Origin>,
    mut stop: watch::Receiver<bool>,
    feed: Arc<F>,
    role: LightingInputRole,
    request: Request,
    start: impl FnMut(
        Box<dyn Fn(Event) + Send>,
        Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<W, u32>,
) -> io::Result<()> {
    let authority =
        WindowsInstalledServiceAuthority::from_agent(Arc::clone(&origin)).map_err(origin_error)?;
    let mut channel = ReportChannel::new(Some(&authority));
    // A Service that is not running yet is acquired again by the first request.
    let _ = channel.prime();
    let verify = || verify_origin(&origin);
    let mut watch_stop = stop.clone();
    let work = async {
        tokio::try_join!(
            poll(
                feed.as_ref(),
                role,
                async |muted| send(&mut channel, request, muted).await,
                &verify,
                |notice| record(Diagnostic::LightingInput(notice)),
            ),
            supervise(&feed, role, start, &mut watch_stop, |notice| {
                record(Diagnostic::LightingInput(notice))
            }),
        )
        .map(drop)
    };
    tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        result = work => result,
    }
}

/// One mute request over the held generation: the Service's status for the
/// request; a refusal is an error.
async fn send(channel: &mut ReportChannel<'_>, request: Request, muted: bool) -> io::Result<u8> {
    let (request_id, payload) = request(random_guid()?, muted)?;
    let reply = channel
        .exchange_on(
            &payload,
            || Ok(Instant::now() + REPORT_REPLY_BUDGET),
            service_client::connect_installed,
            service_client::installed_peer,
        )
        .await?;
    decode_reply(&reply, &request_id)
}
