//! Managed `SessionAudioRequestDispatcher.DispatchCoreAsync`:
//! discovery is admission only, Read and Connect go to the helper client, and
//! a mutation passes the dispatcher's own checks before the client answers
//! it. The confirmed map and the mutation pause follow managed exactly.
//!
//! Explicit requests and automatic profile applications both pass through
//! here (`dispatch` and `dispatch_automatic`); `Operations` serializes them and
//! reports the coordinator's pause in `applicationAutomationPaused`. The helper client reports every failure
//! as a result, as the managed client does, so managed's handlers for a
//! throwing worker have no native counterpart.
use super::{
    Cancel,
    admission::{Admission, AdmissionSource},
    base_audio::{self, Proof},
    helper::{HelperRequest, WorkerResult},
    wire::{
        ApplicationMode, Availability, Endpoint, FeatureAccess, Mutation, Operation, Request,
        Response, State, Status,
    },
};
use std::{
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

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

/// Managed `ReadBaseAudioDiagnostics` catches every exception, so a panic while
/// the proof is read becomes its catch-all proof and leaves the rest of the
/// discovery reply intact. A panic has no .NET type; `Exception` names it.
fn contained_base_audio(admission: &impl AdmissionSource) -> Option<Proof> {
    catch_unwind(AssertUnwindSafe(|| admission.base_audio()))
        .unwrap_or_else(|_| Some(base_audio::failed_proof("Exception")))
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

    /// Managed `DispatchAsync` for an explicit request without an automation
    /// provider: `applicationAutomationPaused` is `false`. `Operations` adds
    /// the coordinator around it.
    pub(super) async fn dispatch(&mut self, request: &Request, cancel: &Cancel) -> Response {
        let mut response = self
            .dispatch_core(&request.request_id, &request.operation, true, cancel)
            .await;
        if let Some(state) = &mut response.state {
            state.application_automation_paused = false;
        }
        response
    }

    /// Managed `DispatchAutomationAsync`: a Read neither clears an uncertain
    /// write's pause nor runs while it holds, as Connect.
    pub(super) async fn dispatch_automatic(
        &mut self,
        id: &str,
        operation: &Operation,
        cancel: &Cancel,
    ) -> Response {
        self.dispatch_core(id, operation, false, cancel).await
    }

    async fn dispatch_core(
        &mut self,
        id: &str,
        operation: &Operation,
        explicit: bool,
        cancel: &Cancel,
    ) -> Response {
        match operation {
            Operation::Discover => self.discover(id, explicit).await,
            Operation::Read(endpoint) if explicit => self.read(id, *endpoint, true, cancel).await,
            Operation::Read(_) | Operation::Connect(_) if self.mutations_paused => Response::new(
                id,
                Status::Unavailable,
                Availability::Available,
                Some(PAUSED.into()),
                None,
            ),
            Operation::Read(endpoint) | Operation::Connect(endpoint) => {
                self.read(id, *endpoint, false, cancel).await
            }
            Operation::Mutation(mutation) => self.mutate(id, mutation, cancel).await,
        }
    }

    /// Discovery is observational and loads no native code. An explicit
    /// discovery also carries the base-audio proof, which changes neither
    /// THX availability nor the helper's own fresh admission.
    async fn discover(&self, id: &str, explicit: bool) -> Response {
        let admission = self.admission.clone();
        let Ok((current, base_audio)) = tokio::task::spawn_blocking(move || {
            let current = admission.check();
            (
                current,
                explicit
                    .then(|| contained_base_audio(&*admission))
                    .flatten(),
            )
        })
        .await
        else {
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
        let mut response = if current.is_available() {
            Response::new(id, Status::Succeeded, *availability, None, None)
        } else {
            Response::new(id, Status::Unavailable, *availability, error.clone(), None)
        };
        response.base_audio = base_audio;
        response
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
            .execute(HelperRequest::read(endpoint), cancel)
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
        let request = HelperRequest::from(mutation);
        let result = self.worker.execute(request.clone(), cancel).await;
        self.complete(id, &request, result)
    }

    /// Managed `Complete`.
    fn complete(&mut self, id: &str, request: &HelperRequest, result: WorkerResult) -> Response {
        let endpoint = request.endpoint();
        if result.status == Status::Succeeded
            && let Some(state) = result
                .state
                .as_ref()
                .filter(|state| state.endpoint == endpoint && request.matches(state))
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

#[cfg(test)]
mod tests;
