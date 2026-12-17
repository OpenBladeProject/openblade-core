//! Automatic THX application profiles: managed
//! `ServiceThxAudioAutomationLoop`, `ThxAudioAutomationCoordinator` and
//! `SessionThxAudioAutomationController`, through the same dispatcher and
//! helper as the explicit Tray writes.
//!
//! The status watcher hands every verified, fresh status to `publish_status`
//! (managed `Observe`) and every reconnect to `Coordinator::mark_unavailable`.
//! A foreground thread reports the foreground executable and the active
//! Realtek output (managed `WindowsThxForegroundSource`), and a preference
//! poller reports the per-user integration preference. The coordinator keeps
//! one replaceable destination and runs at most one application at a time: a
//! changed destination is applied after the running one ends, while a
//! withdrawn destination, a manual operation and stop cancel it. An
//! application that may have submitted a write and did not confirm it pauses
//! automation until an explicit Tray read or write succeeds, and that read
//! never replays the destination.
//!
//! Each application holds the dispatcher for its whole batch, as managed
//! `RunAutomationAsync` holds `operationGate`. Before every request it checks
//! cancellation, the active input session, a fresh read of the integration
//! preference and that the active output is still the target's; the helper
//! then runs its own fresh admission before every request and again before a
//! write's first possible submission.
//!
//! Deliberate differences from managed are in
//! `docs/windows-native-agent-thx-audio.md`.
mod controller;
mod coordinator;
mod output;
mod preference;
mod status;
#[cfg(not(test))]
pub(super) mod windows;

pub(super) use controller::{Environment, Port, apply};
pub(super) use coordinator::Coordinator;
pub(super) use status::Projection;

use super::super::service_client::StatusUpdate;
use super::wire::Endpoint;
use crate::service_status::Snapshot;
use openblade_domain::profile_set::{
    model::{ThxApplicationRule, ThxAudioProfile, ThxEndpoint},
    text,
};
use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::oneshot;

/// The automation the status watcher, the sources and the endpoint share.
#[derive(Clone, Default)]
pub(crate) struct Automation {
    coordinator: Arc<Coordinator>,
    projection: Arc<Mutex<Projection>>,
}

impl Automation {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(super) fn coordinator(&self) -> &Arc<Coordinator> {
        &self.coordinator
    }

    /// Managed `Observe` over verified Service status.
    fn observe(&self, snapshot: &Snapshot) {
        // The projection holds only decoded values; a panic cannot tear it.
        let settings = self
            .projection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .settings(snapshot.thx_audio_automation());
        self.coordinator.observe(settings);
    }
}

/// Hand a verified, fresh status to the automation, as managed
/// `ServiceThxAudioAutomationLoop` hands every connected status to `Observe`
/// and every reconnect to `MarkUnavailable`. A status that fails
/// verification marks the automation unavailable before its error ends the
/// watcher.
pub(crate) fn publish_status(
    automation: &Automation,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let verified = match update {
        StatusUpdate::Opened(initial) => verify()
            .and_then(|()| initial.require_fresh())
            .map(|()| initial.snapshot()),
        StatusUpdate::Event(observation) => verify()
            .and_then(|()| observation.require_fresh())
            .map(|()| &observation.snapshot),
        StatusUpdate::Reconnecting => {
            automation.coordinator.mark_unavailable();
            return Ok(());
        }
    };
    match verified {
        Ok(snapshot) => {
            automation.observe(snapshot);
            Ok(())
        }
        Err(error) => {
            automation.coordinator.mark_unavailable();
            Err(error)
        }
    }
}

/// The failure the sources' thread reports. Before it is stopped the thread
/// ends only with a failure, so one that ended without reporting it, as a
/// panic does, is a failure too: the role must not continue with a frozen
/// foreground.
async fn sources_failure(report: oneshot::Receiver<io::Error>) -> io::Error {
    report
        .await
        .unwrap_or_else(|_| io::Error::other("The THX automation sources ended unexpectedly."))
}

/// Managed `ThxAudioAutomationTarget`: well-formed settings with application
/// routing on, the rule for the foreground executable if any, the active
/// output and the normalized executable name.
#[derive(Clone, Debug)]
pub(super) struct Target {
    settings: Arc<ThxAudioProfile>,
    rule: Option<ThxApplicationRule>,
    endpoint: Endpoint,
    executable: String,
}

impl Target {
    /// Managed `ReconcileCore`'s target for well-formed settings: the first
    /// rule whose name matches the executable ignoring ordinal case.
    pub(super) fn new(
        settings: Arc<ThxAudioProfile>,
        endpoint: Endpoint,
        executable: String,
    ) -> Self {
        let rule = settings
            .application_rules
            .iter()
            .find(|rule| text::same_ordinal_ignoring_case(&rule.executable_name, &executable))
            .cloned();
        Self {
            settings,
            rule,
            endpoint,
            executable,
        }
    }

    /// Managed key equality: the serialized targets are equal. Gains compare
    /// by their bits, as their round-trip text does.
    fn same(&self, other: &Self) -> bool {
        let settings = Arc::ptr_eq(&self.settings, &other.settings) || {
            let (left, right) = (&*self.settings, &*other.settings);
            left.application_routing_enabled == right.application_routing_enabled
                && same_endpoint(&left.speakers, &right.speakers)
                && same_endpoint(&left.headphones, &right.headphones)
                && left.application_rules == right.application_rules
        };
        settings
            && self.rule == other.rule
            && self.endpoint == other.endpoint
            && self.executable == other.executable
    }

    fn endpoint_settings(&self) -> &ThxEndpoint {
        match self.endpoint {
            Endpoint::Speakers => &self.settings.speakers,
            Endpoint::Headphones => &self.settings.headphones,
        }
    }
}

fn same_endpoint(left: &ThxEndpoint, right: &ThxEndpoint) -> bool {
    let curves = left
        .equalizer_curves
        .0
        .iter()
        .zip(&right.equalizer_curves.0)
        .all(|(left, right)| {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| left.to_bits() == right.to_bits())
        });
    left.spatial_enabled == right.spatial_enabled
        && left.equalizer_enabled == right.equalizer_enabled
        && left.selected_preset == right.selected_preset
        && curves
        && left.voice_clarity == right.voice_clarity
        && left.sound_normalization == right.sound_normalization
}

/// Managed key comparison of two optional targets.
fn same_key(left: Option<&Target>, right: Option<&Target>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.same(right),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;
