//! Managed `SessionAudioRequestDispatcher` for explicit Tray requests:
//! discovery is admission only, Read and Connect go to the helper client, and
//! a mutation passes the dispatcher's own checks before the client answers
//! it. The confirmed map and the mutation pause follow managed exactly.
//!
//! Stage 1 has no automation, so no operation is dispatched as an automatic
//! one and `applicationAutomationPaused` is always `false` (managed without a
//! provider). The helper client reports every failure as a result, as the
//! managed client does, so managed's handlers for a throwing worker have no
//! native counterpart.
use super::{
    Cancel,
    admission::{Admission, AdmissionSource},
    helper::{HelperRequest, WorkerResult},
    profiles,
    wire::{
        ApplicationMode, Availability, Endpoint, EnhancementKind, FeatureAccess, Mutation,
        Operation, Request, Response, State, Status,
    },
};
use std::{future::Future, sync::Arc};

/// Managed `IThxAudioWorker`: the helper process client.
pub(super) trait Worker {
    fn execute(
        &mut self,
        request: HelperRequest,
        cancel: &Cancel,
    ) -> impl Future<Output = WorkerResult>;
}

pub(super) struct Dispatcher<A, W> {
    admission: Arc<A>,
    worker: W,
    confirmed: [Option<State>; 2],
    mutations_paused: bool,
}

const PAUSED: &str = "An explicit THX read is required after an uncertain write.";
const READ_FIRST: &str = "Read THX state before changing it.";

impl<A: AdmissionSource, W: Worker> Dispatcher<A, W> {
    pub(super) fn new(admission: Arc<A>, worker: W) -> Self {
        Self {
            admission,
            worker,
            confirmed: [None, None],
            mutations_paused: false,
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn worker(&mut self) -> &mut W {
        &mut self.worker
    }

    /// Managed `DispatchAsync` for an explicit request.
    pub(super) async fn dispatch(&mut self, request: &Request, cancel: &Cancel) -> Response {
        let id = request.request_id.as_str();
        let mut response = match &request.operation {
            Operation::Discover => self.discover(id).await,
            Operation::Read(endpoint) => self.read(id, *endpoint, true, cancel).await,
            Operation::Connect(_) if self.mutations_paused => Response::new(
                id,
                Status::Unavailable,
                Availability::Available,
                Some(PAUSED.into()),
                None,
            ),
            Operation::Connect(endpoint) => self.read(id, *endpoint, false, cancel).await,
            Operation::Mutation(mutation) => self.mutate(id, mutation, cancel).await,
        };
        if let Some(state) = &mut response.state {
            state.application_automation_paused = false;
        }
        response
    }

    /// Discovery is observational and loads no native code.
    async fn discover(&self, id: &str) -> Response {
        let admission = self.admission.clone();
        let Ok(current) = tokio::task::spawn_blocking(move || admission.check()).await else {
            // Managed's catch-all reply for an unexpected dispatcher failure.
            return Response::new(
                id,
                Status::Failed,
                Availability::Available,
                Some("THX audio request failed: TaskCanceledException.".into()),
                None,
            );
        };
        let Admission {
            availability,
            error,
            ..
        } = &current;
        if current.is_available() {
            Response::new(id, Status::Succeeded, *availability, None, None)
        } else {
            Response::new(id, Status::Unavailable, *availability, error.clone(), None)
        }
    }

    /// Managed `ExecuteReadAsync`. The helper performs fresh full admission
    /// itself, so the dispatcher does not repeat it.
    async fn read(
        &mut self,
        id: &str,
        endpoint: Endpoint,
        clear_pause: bool,
        cancel: &Cancel,
    ) -> Response {
        let result = self
            .worker
            .execute(HelperRequest::Read(endpoint), cancel)
            .await;
        if result.status == Status::Succeeded
            && let Some(state) = result
                .state
                .as_ref()
                .filter(|state| state.endpoint == endpoint)
        {
            self.confirmed[endpoint.index()] = Some(state.clone());
            if clear_pause {
                self.mutations_paused = false;
            }
            return Response::new(
                id,
                result.status,
                result.availability,
                None,
                Some(state.clone()),
            );
        }
        self.invalidate_confirmed(endpoint, &result);
        Response::new(
            id,
            if result.status == Status::Indeterminate {
                Status::Failed
            } else {
                result.status
            },
            result.availability,
            Some(
                result
                    .error
                    .unwrap_or_else(|| "THX state could not be read.".into()),
            ),
            None,
        )
    }

    async fn mutate(&mut self, id: &str, mutation: &Mutation, cancel: &Cancel) -> Response {
        let endpoint = mutation.endpoint();
        let refuse = |status, error: &str| {
            Response::new(
                id,
                status,
                Availability::Available,
                Some(error.into()),
                None,
            )
        };
        let prior = match &self.confirmed[endpoint.index()] {
            Some(prior) if !self.mutations_paused => prior,
            _ => return refuse(Status::Unavailable, READ_FIRST),
        };
        match mutation {
            Mutation::SetEqualizer { .. } if prior.equalizer != FeatureAccess::Available => {
                return refuse(
                    Status::Failed,
                    "The current THX backend does not expose an equalizer switch.",
                );
            }
            Mutation::SelectPreset { preset_id, .. }
                if !prior.presets.iter().any(|preset| &preset.id == preset_id) =>
            {
                return refuse(
                    Status::Failed,
                    "The preset ID was not returned by the latest THX read.",
                );
            }
            Mutation::ApplyApplicationProfile {
                executable_name,
                mode,
                ..
            } if !supports_application_profile(prior, executable_name, *mode) => {
                return refuse(
                    Status::Failed,
                    "The application profile was not returned by the latest THX read.",
                );
            }
            _ => (),
        }
        let result = self
            .worker
            .execute(HelperRequest::Mutation(mutation.clone()), cancel)
            .await;
        self.complete(id, mutation, result)
    }

    /// Managed `Complete`.
    fn complete(&mut self, id: &str, mutation: &Mutation, result: WorkerResult) -> Response {
        let endpoint = mutation.endpoint();
        if result.status == Status::Succeeded
            && let Some(state) = result
                .state
                .as_ref()
                .filter(|state| state.endpoint == endpoint && matches(mutation, state))
        {
            let mut state = state.clone();
            // The Windows-effects observation is refreshed by reads only.
            if let Some(previous) = &self.confirmed[endpoint.index()] {
                state.system_effects_disabled = previous.system_effects_disabled;
            }
            self.confirmed[endpoint.index()] = Some(state.clone());
            return Response::new(
                id,
                Status::Succeeded,
                result.availability,
                None,
                Some(state),
            );
        }
        self.invalidate_confirmed(endpoint, &result);
        if matches!(result.status, Status::Indeterminate | Status::Succeeded) {
            self.confirmed[endpoint.index()] = None;
            self.mutations_paused = true;
            return Response::new(
                id,
                Status::Indeterminate,
                result.availability,
                Some(result.error.unwrap_or_else(|| {
                    "The THX mutation could not be confirmed by readback.".into()
                })),
                None,
            );
        }
        Response::new(
            id,
            result.status,
            result.availability,
            Some(
                result
                    .error
                    .unwrap_or_else(|| "The THX mutation failed.".into()),
            ),
            None,
        )
    }

    /// Admission covers the whole stack, not just the requested output.
    fn invalidate_confirmed(&mut self, endpoint: Endpoint, result: &WorkerResult) {
        if result.status == Status::Unavailable || !result.availability.is_available() {
            self.confirmed = [None, None];
        } else {
            self.confirmed[endpoint.index()] = None;
        }
    }
}

/// Managed `SupportsApplicationProfile`.
fn supports_application_profile(
    state: &State,
    executable_name: &str,
    mode: ApplicationMode,
) -> bool {
    state.application_profiles == FeatureAccess::Available
        && state
            .application_profile_catalog
            .iter()
            .find(|profile| profile.executable_name == executable_name)
            .is_some_and(|profile| match mode {
                ApplicationMode::Immersive => profile.supports_immersive,
                ApplicationMode::Competitive => profile.supports_competitive,
            })
}

/// Managed `Matches`: the confirmed readback shows the requested value.
fn matches(mutation: &Mutation, state: &State) -> bool {
    match mutation {
        Mutation::SetSpatial { enabled, .. } => state.spatial_enabled == *enabled,
        Mutation::SetEqualizer { enabled, .. } => state.equalizer_enabled == *enabled,
        Mutation::SelectPreset {
            preset_id,
            gains_db,
            ..
        } => {
            state.selected_preset_id.as_deref() == Some(preset_id.as_str())
                && state.equalizer_bands.len() == gains_db.len()
                && state
                    .equalizer_bands
                    .iter()
                    .zip(gains_db)
                    .all(|(band, gain)| (band.gain_db - gain).abs() <= 0.0001)
        }
        Mutation::SetEnhancement {
            kind,
            enabled,
            level_percent,
            ..
        } => match kind {
            EnhancementKind::SoundNormalization => state.sound_normalization,
            EnhancementKind::VoiceClarity => state.voice_clarity,
        }
        .is_some_and(|actual| {
            actual.enabled == *enabled
                && (!*enabled || level_percent.is_none_or(|level| actual.level_percent == level))
        }),
        Mutation::ApplyApplicationProfile {
            executable_name,
            mode,
            ..
        } => {
            state.spatial_enabled
                && profiles::resolve(executable_name, *mode).is_some_and(|preset| {
                    state.selected_native_profile_id.as_deref() == Some(preset)
                })
        }
    }
}

#[cfg(test)]
mod tests;
