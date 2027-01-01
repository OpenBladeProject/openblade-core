//! Managed `SessionThxAudioAutomationController.ApplyCoreAsync`: one
//! application of a target through the dispatcher.
//!
//! It reads the target's output (which never clears an uncertain write's
//! pause), refuses a target the read cannot carry out, and then sends only
//! the writes whose readback differs: the application profile or the preset,
//! spatial audio, the equalizer switch, voice clarity and, on the speakers,
//! sound normalization. Before each request it checks cancellation, the
//! active input session, a fresh read of the integration preference, the
//! session again and that the active output is still the target's. Once a
//! write may have been submitted, any failure is Indeterminate.
use super::super::{
    Cancel,
    wire::{
        ApplicationMode, Endpoint, EnhancementKind, Mutation, Operation, Response, State, Status,
    },
};
use super::Target;
use openblade_domain::profile_set::{
    model::{ThxApplicationAudioOutput, ThxEnhancement, ThxEqualizerPreset},
    text,
};
use std::future::Future;

/// Managed `DispatchAutomationAsync`, held for one whole application.
pub(in crate::session_native::thx_audio) trait Port {
    /// `None` when the request could not be dispatched, as managed's
    /// dispatcher throws for a canceled token before it starts.
    fn dispatch(
        &mut self,
        operation: Operation,
        cancel: &Cancel,
    ) -> impl Future<Output = Option<Response>>;
}

/// The session checks managed injects into the controller.
pub(in crate::session_native::thx_audio) trait Environment {
    /// Managed `WindowsThxForegroundSource.IsActiveInputSession`.
    fn active_session(&self) -> bool;
    /// A fresh read of the per-user integration preference; a failed read is
    /// `false`.
    fn integration_enabled(&self) -> impl Future<Output = bool>;
    /// Managed `WindowsThxActiveOutput.Read`; `Err` when the read failed in a
    /// way managed's caller sees as an exception.
    fn active_output(&self) -> impl Future<Output = Result<Option<Endpoint>, ()>>;
}

/// Why an application stopped early: managed `OperationFailure` or any other
/// exception.
enum Stop {
    Status(Status),
    Fault,
}

/// Managed `ApplyCoreAsync`.
pub(in crate::session_native::thx_audio) async fn apply(
    target: &Target,
    port: &mut impl Port,
    environment: &impl Environment,
    cancel: &Cancel,
) -> Status {
    // The coordinator builds targets only from well-formed settings.
    if !target.settings.application_routing_enabled {
        return Status::Unavailable;
    }
    let mut application = Application {
        target,
        port,
        environment,
        cancel,
        submitted: false,
    };
    match application.run().await {
        Ok(status) => status,
        Err(_) if application.submitted => Status::Indeterminate,
        Err(Stop::Status(status)) => status,
        Err(Stop::Fault) => Status::Failed,
    }
}

struct Application<'a, P, E> {
    target: &'a Target,
    port: &'a mut P,
    environment: &'a E,
    cancel: &'a Cancel,
    submitted: bool,
}

impl<P: Port, E: Environment> Application<'_, P, E> {
    async fn run(&mut self) -> Result<Status, Stop> {
        let endpoint = self.target.endpoint;
        let read = self.send(Operation::Read(endpoint)).await?;
        let Some(mut state) = read
            .state
            .filter(|state| read.status == Status::Succeeded && state.endpoint == endpoint)
        else {
            return Ok(match read.status {
                Status::Succeeded => Status::Failed,
                status => status,
            });
        };
        let settings = self.target.endpoint_settings();
        if state.voice_clarity.is_none()
            || settings.sound_normalization.is_some() && state.sound_normalization.is_none()
        {
            return Ok(Status::Unavailable);
        }
        let advertised =
            self.target.rule.as_ref().and_then(|rule| {
                mode(rule.output).map(|mode| (rule.executable_name.as_str(), mode))
            });
        let preset = self.preset();
        if let Some((executable, mode)) = advertised {
            let supported = state
                .application_profile_catalog
                .iter()
                .find(|profile| {
                    text::same_ordinal_ignoring_case(&profile.executable_name, executable)
                })
                .is_some_and(|profile| match mode {
                    ApplicationMode::Immersive => profile.supports_immersive,
                    ApplicationMode::Competitive => profile.supports_competitive,
                });
            if !supported {
                return Ok(Status::Unavailable);
            }
        } else if !preset_id(preset)
            .is_some_and(|id| state.presets.iter().any(|preset| preset.id == id))
        {
            return Ok(Status::Unavailable);
        }
        if let Some((executable, mode)) = advertised {
            state = self
                .change(Mutation::ApplyApplicationProfile {
                    endpoint,
                    executable_name: executable.to_owned(),
                    mode,
                })
                .await?;
        } else {
            let id = preset_id(preset).ok_or(Stop::Fault)?;
            let gains = settings
                .equalizer_curves
                .0
                .get(preset.0 as usize)
                .ok_or(Stop::Fault)?;
            if state.selected_preset_id.as_deref() != Some(id)
                || !state
                    .equalizer_bands
                    .iter()
                    .map(|band| band.gain_db)
                    .eq(gains.iter().copied())
            {
                state = self
                    .change(Mutation::SelectPreset {
                        endpoint,
                        preset_id: id.to_owned(),
                        gains_db: gains.clone(),
                    })
                    .await?;
            }
        }
        let spatial = self.target.rule.is_some() || settings.spatial_enabled;
        if state.spatial_enabled != spatial {
            state = self
                .change(Mutation::SetSpatial {
                    endpoint,
                    enabled: spatial,
                })
                .await?;
        }
        if state.equalizer_enabled != settings.equalizer_enabled {
            state = self
                .change(Mutation::SetEqualizer {
                    endpoint,
                    enabled: settings.equalizer_enabled,
                })
                .await?;
        }
        if !matches(state.voice_clarity, settings.voice_clarity) {
            state = self
                .change(enhancement(
                    endpoint,
                    EnhancementKind::VoiceClarity,
                    settings.voice_clarity,
                ))
                .await?;
        }
        if let Some(normalization) = settings.sound_normalization
            && !matches(state.sound_normalization, normalization)
        {
            self.change(enhancement(
                endpoint,
                EnhancementKind::SoundNormalization,
                normalization,
            ))
            .await?;
        }
        Ok(Status::Succeeded)
    }

    /// Managed `Preset`: a rule's preset output, else the selected preset.
    fn preset(&self) -> ThxEqualizerPreset {
        match self.target.rule.as_ref().map(|rule| rule.output) {
            Some(ThxApplicationAudioOutput::GAME) => ThxEqualizerPreset::GAME,
            Some(ThxApplicationAudioOutput::MOVIE) => ThxEqualizerPreset::MOVIE,
            Some(ThxApplicationAudioOutput::MUSIC) => ThxEqualizerPreset::MUSIC,
            Some(ThxApplicationAudioOutput::VOICE) => ThxEqualizerPreset::VOICE,
            Some(ThxApplicationAudioOutput::CUSTOM) => ThxEqualizerPreset::CUSTOM,
            _ => self.target.endpoint_settings().selected_preset,
        }
    }

    /// Managed `Send`.
    async fn send(&mut self, operation: Operation) -> Result<Response, Stop> {
        if self.cancel.is_cancelled() {
            return Err(Stop::Fault);
        }
        let environment = self.environment;
        if !environment.active_session()
            || !environment.integration_enabled().await
            || !environment.active_session()
            || environment
                .active_output()
                .await
                .map_err(|()| Stop::Fault)?
                != Some(self.target.endpoint)
        {
            return Err(Stop::Status(Status::Unavailable));
        }
        if self.cancel.is_cancelled() {
            return Err(Stop::Fault);
        }
        if !matches!(operation, Operation::Read(_)) {
            self.submitted = true;
        }
        self.port
            .dispatch(operation, self.cancel)
            .await
            .ok_or(Stop::Fault)
    }

    /// Managed `Change`: a write whose readback is not the target output's
    /// confirmed state stops the application.
    async fn change(&mut self, mutation: Mutation) -> Result<State, Stop> {
        let response = self.send(Operation::Mutation(mutation)).await?;
        match response.state {
            Some(state)
                if response.status == Status::Succeeded
                    && state.endpoint == self.target.endpoint =>
            {
                Ok(state)
            }
            _ => Err(Stop::Status(match response.status {
                Status::Succeeded => Status::Indeterminate,
                status => status,
            })),
        }
    }
}

/// The application mode of an advertised rule output.
fn mode(output: ThxApplicationAudioOutput) -> Option<ApplicationMode> {
    match output {
        ThxApplicationAudioOutput::IMMERSIVE => Some(ApplicationMode::Immersive),
        ThxApplicationAudioOutput::COMPETITIVE => Some(ApplicationMode::Competitive),
        _ => None,
    }
}

/// Managed `PresetId`: the lowercase preset name.
fn preset_id(preset: ThxEqualizerPreset) -> Option<&'static str> {
    Some(match preset {
        ThxEqualizerPreset::GAME => "game",
        ThxEqualizerPreset::MOVIE => "movie",
        ThxEqualizerPreset::MUSIC => "music",
        ThxEqualizerPreset::VOICE => "voice",
        ThxEqualizerPreset::CUSTOM => "custom",
        _ => return None,
    })
}

/// Managed `Matches`.
fn matches(current: Option<super::super::wire::Enhancement>, requested: ThxEnhancement) -> bool {
    current.is_some_and(|current| {
        current.enabled == requested.enabled
            && (!requested.enabled || current.level_percent == requested.level_percent)
    })
}

/// A typed enhancement write; disabling one carries no level.
fn enhancement(endpoint: Endpoint, kind: EnhancementKind, requested: ThxEnhancement) -> Mutation {
    Mutation::SetEnhancement {
        endpoint,
        kind,
        enabled: requested.enabled,
        level_percent: requested.enabled.then_some(requested.level_percent),
    }
}
