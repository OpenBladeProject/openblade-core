//! Managed `ServiceAmbientLightingLoop` and `ServiceAudioMeterLightingLoop`:
//! sample the screen or the playback peak and send keyboard frames, only
//! while the Service publishes that renderer's ownership.
//!
//! `run` follows the feed: it renders the configuration the latest status
//! asks for, replaces the render when the configuration changes and stops it
//! the moment the ownership is withdrawn, dropping what it sampled with. One
//! configuration is published at a time, so ambient and meter never run
//! together.
//!
//! `render` is the loop of one configuration, generic over its source so the
//! whole schedule runs against a scripted clock and sink. As managed, a
//! source failure recreates the source after a second, and a failed or
//! unaccepted send keeps it.
use std::{io, time::Duration};

use openblade_platform_windows::agent_diagnostics::{
    LightingInputNotice as Notice, LightingInputRole,
};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use super::{
    cadence::{Cadence, Pacer, Rate},
    feed::Feed,
    render::Frame,
    status::Frames,
    wire::APPLIED,
};

/// Managed `FailureRetryDelay` of both loops.
pub(super) const FAILURE_RETRY_DELAY: Duration = Duration::from_secs(1);

/// What a render samples each frame: the screen, or the playback peak with
/// its decay.
pub(super) trait Source {
    /// The next frame, or the Win32 error or `HRESULT` that failed it.
    fn sample(&mut self) -> Result<Frame, u32>;
}

impl Frames {
    pub(super) fn role(self) -> LightingInputRole {
        match self {
            Self::Ambient { .. } => LightingInputRole::AmbientAwareness,
            Self::Meter { .. } => LightingInputRole::AudioMeter,
        }
    }

    pub(super) fn rate(self) -> Rate {
        match self {
            Self::Ambient { rate, .. } | Self::Meter { rate, .. } => rate,
        }
    }
}

/// Follow the feed: render each configuration it publishes until the
/// configuration changes or is withdrawn. `render` runs one configuration
/// until it fails fatally (the Origin is lost). A published ownership the
/// role cannot render is reported once while the reason lasts.
pub(super) async fn run(
    feed: &Feed,
    mut render: impl AsyncFnMut(Frames) -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut changes = feed.subscribe();
    let mut reported = None;
    loop {
        changes.borrow_and_update();
        let Some(frames) = feed.frames() else {
            let ineligible = feed
                .ineligible()
                .map(|(role, reason)| Notice::FramesIneligible(role, reason));
            if ineligible != reported {
                reported = ineligible;
                if let Some(notice) = ineligible {
                    report(notice);
                }
            }
            if changes.changed().await.is_err() {
                return Ok(());
            }
            continue;
        };
        reported = None;
        tokio::select! {
            biased;
            () = replaced(feed, &mut changes, frames) => (),
            result = render(frames) => result?,
        }
    }
}

/// Ends once the feed no longer asks for `frames`.
async fn replaced(feed: &Feed, changes: &mut watch::Receiver<u64>, frames: Frames) {
    while feed.frames() == Some(frames) {
        if changes.changed().await.is_err() {
            // The feed is gone: nothing replaces the render, which ends with its caller.
            std::future::pending::<()>().await;
        }
    }
}

/// One configuration's loop, as managed's `RenderAsync`. Origin loss
/// (`verify`) ends it; every other failure is reported and retried after
/// `FAILURE_RETRY_DELAY`.
///
/// `create` makes the source (a failure is a source failure) and `send` makes
/// one request, answering with the Service's status; a refusal is an error.
pub(super) async fn render<S: Source>(
    frames: Frames,
    mut create: impl FnMut() -> Result<S, u32>,
    mut send: impl AsyncFnMut(Frame) -> io::Result<u8>,
    verify: impl Fn() -> io::Result<()>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let role = frames.role();
    let rate = frames.rate();
    let mut source: Option<S> = None;
    let mut cadence = Cadence::new(rate);
    let mut pacer = Pacer::new(rate, Instant::now());
    // The notice last reported, so a failure that repeats every retry is one
    // line. A frame the Service applies clears it.
    let mut last = None;
    let mut note = |notice: Notice, last: &mut Option<Notice>| {
        if last.replace(notice) != Some(notice) {
            report(notice);
        }
    };
    loop {
        verify()?;
        let now = Instant::now();
        let sampled = match source.as_mut() {
            Some(source) => source.sample(),
            None => match create() {
                Ok(created) => source.insert(created).sample(),
                Err(code) => Err(code),
            },
        };
        let frame = match sampled {
            Ok(frame) => frame,
            Err(code) => {
                // Native source failures recreate their resources.
                source = None;
                pacer.reset(now);
                note(Notice::SourceFailed(role, code), &mut last);
                sleep(FAILURE_RETRY_DELAY).await;
                continue;
            }
        };
        let decision = cadence.evaluate(&frame, now);
        if decision.send {
            match send(frame).await {
                Ok(APPLIED) => {
                    cadence.record_sent(frame, Instant::now());
                    last = None;
                }
                outcome => {
                    // Managed throws for any status but Applied; the source is kept.
                    let notice = match outcome {
                        Ok(status) => Notice::NotAccepted(role, status),
                        Err(error) => Notice::RequestFailed(role, error.kind()),
                    };
                    pacer.reset(Instant::now());
                    note(notice, &mut last);
                    sleep(FAILURE_RETRY_DELAY).await;
                    continue;
                }
            }
        }
        if let Some(wait) = pacer.wait(decision.next_interval, Instant::now()) {
            sleep(wait).await;
        }
    }
}
