//! Managed's lighting policy operations on exact RZ09-0581 (slice L4a):
//! the typed refusal ladders managed runs for the four operations it
//! refuses on this model, the OpenBlade keyboard lighting control mode, and
//! the status members they publish (`service_status::lighting_policy`).
//!
//! | Request | Managed | Native |
//! |---|---|---|
//! | `setIndependentLightingOverride` | IndependentLighting.cs 20-24: no gate, the published capability | the same, `independent_override` |
//! | `pushUniformLightingFrame` | ServiceControlRuntime.cs 5497-5534: no gate, the low-power gate, the delegation and the cached status | the same, `uniform_frame` |
//! | `setKeyboardLightingControlMode(WindowsDynamicLighting)` | 3739-3745: under the gate, the published LampArray capability | the same refusal before the gate: it reads nothing the gate orders |
//! | `setKeyboardLightingControlMode(OpenBlade)` | 3726-3851: under the gate, compare, save, publish | the same under the gate and the device-free preferences capture (`keep_openblade_control`) |
//! | `reportWindowsDynamicLightingAdvisory` | WindowsDynamicLighting.cs 69-91: under the gate, the session, then the verified listed model | the same, `advisory_report` |
//!
//! None of them reaches the lighting job, the renderer or a store other
//! than the preferences: the exact model has no independent lighting
//! contract, uniform frame or LampArray, so each ladder ends in managed's
//! refusal there. A ladder that would admit a request to a backend native
//! does not have (a capability no native record publishes) replies
//! managed's unsupported text and changes nothing.
//!
//! Deviation, named by a test: the uniform ladder reads any external power
//! as unavailable controls, since native's metadata publishes every
//! external power as unknown (3), where managed may admit fresh evidence and
//! then refuse on the capability.
use super::*;
use crate::{
    installed::readiness::thermal_mutation::ReadCustody,
    installed::readiness::thermal_storage::{PreferencesSave, QUARANTINE_BLOCKED},
    service_status::{LightingView, Snapshot, StatusRequest},
};
use openblade_domain::lighting_policy::{self as policy, ControlMode, Ownership, Reply};

/// A served lighting policy request (`StatusRequest::serves`).
pub(in super::super::super) enum PolicyRequest {
    Independent,
    Uniform,
    ControlMode(ControlMode),
    Advisory {
        model: String,
        #[cfg_attr(not(feature = "service-dynamic-lighting-v1"), allow(dead_code))]
        advisory: i32,
    },
}

impl PolicyRequest {
    /// The policy request a decoded lighting policy request names. The
    /// codec admitted its body (`StatusRequest::validate`).
    pub(in super::super::super) fn of(request: &StatusRequest) -> Option<Self> {
        Some(match request {
            StatusRequest::SetIndependentLightingOverride { .. } => Self::Independent,
            StatusRequest::PushUniformLightingFrame { .. } => Self::Uniform,
            StatusRequest::SetKeyboardLightingControlMode { .. } => {
                Self::ControlMode(request.lighting_control_mode()?)
            }
            StatusRequest::ReportWindowsDynamicLightingAdvisory {
                model_number,
                advisory,
                ..
            } => Self::Advisory {
                model: model_number.clone(),
                advisory: *advisory,
            },
            _ => return None,
        })
    }
}

/// Native's refusal when the request capture cannot read the saved
/// preferences, as a thermal policy request words it.
const PREFERENCES_UNAVAILABLE: &str = "Saved configuration or the current session is unavailable";

pub(super) fn reply(reply: Reply) -> Outcome {
    Outcome {
        status: reply.status as u8,
        message: reply.message.into(),
    }
}

/// A ladder that admits a request to a backend native does not implement:
/// managed's unsupported-operation text as a Failed result. Managed's
/// dispatcher answers an operation it does not serve with `success: false`
/// and no body (`StatusResponse::unsupported`); this reply keeps the
/// successful response frame of the operations native serves. Only a
/// capability no native record publishes reaches it, so no exact model's
/// request does.
fn no_backend() -> Outcome {
    Outcome {
        status: FAILED,
        message: crate::service_status::UNSUPPORTED.into(),
    }
}

/// Managed `LightingRendererOwnershipState` of a native renderer.
pub(super) fn ownership(effect: Effect) -> Ownership {
    match effect {
        Effect::Static => Ownership::Static,
        Effect::Spectrum => Ownership::Spectrum,
        Effect::Breathing { .. } => Ownership::Breathing,
        Effect::Wave { .. } => Ownership::Wave,
        Effect::Wheel { .. } => Ownership::Wheel,
        Effect::Tidal { .. } => Ownership::Tidal,
        Effect::Starlight { .. } => Ownership::Starlight,
        Effect::Fire => Ownership::Fire,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Reactive { .. } => Ownership::Reactive,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Ripple { .. } => Ownership::Ripple,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::AmbientAwareness => Ownership::AmbientAwareness,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::AudioMeter => Ownership::AudioMeter,
        #[cfg(feature = "service-lighting-effects-v2")]
        Effect::Sequence { .. } => Ownership::Sequence,
    }
}

impl Runtime {
    /// Installs the runtime's public status projection on `mailbox`'s
    /// reader, once, as the runtime is composed: managed's
    /// `LightingRendererOwnership`, a machine fact every view carries
    /// whether or not a user's policy can be read. A retained user policy
    /// (`ReadSource::retain_policy`), which each request replaces, decides
    /// none of it (`ReadSource::project_public`).
    pub(in super::super) fn retain_public_status(&self, mailbox: &MailboxSource) {
        let MailboxSource::Reader(reader) = mailbox else {
            return;
        };
        let runtime = self.clone();
        let custody = reader.custody();
        reader.retain_public(Rc::new(move |status| {
            status
                .with_lighting_ownership(runtime.lighting_ownership(custody.as_ref()))
                .with_lighting_suppressions(runtime.lighting.suppressions.get().reasons())
        }));
        #[cfg(feature = "service-dynamic-lighting-v1")]
        self.retain_advisory(reader);
    }

    /// The renderer this process owns, as managed publishes it: none once a
    /// low-power boundary ended it, even before a tick retires it, and none
    /// while the device is lost.
    ///
    /// Managed publishes None for an unverified device
    /// (ServiceControlRuntime.cs 19952, 20187), which in its steady state
    /// is a lost one: absent, removed or re-arrived and not yet verified.
    /// Native's published `deviceVerified` holds only on a device-reading
    /// mutation's own publication, so it is not that condition. Native's
    /// equivalent is the custody refusing the renderer's own frames
    /// (`ReadCustody::authorize_frame`): its sticky revocation when the
    /// device's original custody is lost, the loaded origin's lifetime and
    /// the active lifecycle epoch. A renderer that custody refuses cannot
    /// draw, so it owns nothing.
    pub(super) fn lighting_ownership(&self, custody: &dyn ReadCustody) -> Ownership {
        if self.crossed_low_power() || custody.authorize_frame().is_none() {
            return Ownership::None;
        }
        match self.lighting.renderer() {
            Some(renderer) => ownership(renderer.effect),
            // A frame the host input drew ended the renderer: managed publishes
            // Faulted until the next renderer or relinquish.
            #[cfg(feature = "service-lighting-input-v1")]
            None if self.lighting.faulted.get() => Ownership::Faulted,
            None => Ownership::None,
        }
    }

    /// The committed lighting preferences in the active client's view of a
    /// policy projection (`project_saved_members`). Other views keep the
    /// masked values and read nothing.
    pub(in super::super) fn project_lighting_preferences(
        &self,
        projected: Snapshot,
        store: &Storage,
    ) -> io::Result<Snapshot> {
        if !projected.carries_lighting_preferences() {
            return Ok(projected);
        }
        let preferences = store.lighting_preferences()?;
        Ok(projected.with_lighting_preferences(preferences))
    }

    /// One served lighting policy request: its reply, and whether the saved
    /// preferences changed, so the status is published again. `status`
    /// reads the latest published status where managed reads its cached one.
    pub(in super::super::super) async fn lighting_policy(
        &self,
        mailbox: &MailboxSource,
        caller: Caller,
        sid: &str,
        request: PolicyRequest,
        status: &dyn Fn() -> LightingView,
    ) -> io::Result<(Outcome, bool)> {
        verify_retained_failure(&self.fatal)?;
        let refused = |outcome: Outcome| Ok((outcome, false));
        match request {
            // The ladder admits nothing the exact model's record publishes.
            PolicyRequest::Independent => refused(
                policy::independent_override(status().supports_independent)
                    .map_or_else(no_backend, reply),
            ),
            PolicyRequest::Uniform => refused(
                policy::uniform_frame(status().uniform(self.lighting_low_power()))
                    .map_or_else(no_backend, reply),
            ),
            PolicyRequest::ControlMode(mode) => {
                if let Some(refusal) = policy::control_mode_refusal(mode, status().lamp_array) {
                    return refused(reply(refusal));
                }
                match mode {
                    ControlMode::OpenBlade => {
                        self.keep_openblade_control(mailbox, caller, sid).await
                    }
                    // Native has no LampArray backend to delegate to.
                    ControlMode::WindowsDynamicLighting => refused(no_backend()),
                }
            }
            #[cfg(feature = "service-dynamic-lighting-v1")]
            PolicyRequest::Advisory { model, advisory } => {
                let _serial = self.gate.lock().await;
                verify_retained_failure(&self.fatal)?;
                let controls = self.reports_for_console(caller, sid);
                let verified = status().verified_model;
                if let Some(refusal) =
                    policy::advisory_report(controls, verified.as_deref(), &model)
                {
                    return refused(reply(refusal));
                }
                // The codec admits the two advisories alone.
                let advisory =
                    openblade_domain::dynamic_lighting::Advisory::from_wire(advisory.into())
                        .ok_or(io::ErrorKind::InvalidData)?;
                self.record_advisory(sid, caller.session, model, advisory);
                Ok((reply(policy::ADVISORY_RECORDED), true))
            }
            #[cfg(not(feature = "service-dynamic-lighting-v1"))]
            PolicyRequest::Advisory { model, .. } => {
                let _serial = self.gate.lock().await;
                verify_retained_failure(&self.fatal)?;
                let controls = caller.logon == Logon::Interactive
                    && caller.control_session == Some(caller.session);
                let verified = status().verified_model;
                refused(
                    policy::advisory_report(controls, verified.as_deref(), &model)
                        // This composition records no observation.
                        .map_or_else(no_backend, reply),
                )
            }
        }
    }

    /// Managed `SetKeyboardLightingControlModeAsync(OpenBlade)`: under the
    /// gate, Stored "already" unless the committed preferences delegate the
    /// keyboard, otherwise save the mode, leaving the override policy, and
    /// publish. Managed compares its in-memory preferences, which are its
    /// defaults while the configuration is quarantined, so a quarantined
    /// aggregate replies "already" too.
    ///
    /// It takes the device-free preferences capture
    /// (`Runtime::preferences_storage`): the session's exact identity, with
    /// no lifecycle, power or competing-controller admission, since managed
    /// admits it with the active session and an admitted configuration and
    /// touches no device.
    async fn keep_openblade_control(
        &self,
        mailbox: &MailboxSource,
        caller: Caller,
        sid: &str,
    ) -> io::Result<(Outcome, bool)> {
        const MODE: ControlMode = ControlMode::OpenBlade;
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        let refused = |outcome: Outcome| Ok((outcome, false));
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return refused(Outcome::blocked(ACTIVE_USER));
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return refused(Outcome::blocked(CUSTODY));
        };
        reader.custody().verify_integrity()?;
        let unavailable =
            |error: io::Error| Outcome::blocked(format!("{PREFERENCES_UNAVAILABLE}: {error}"));
        let storage = match self.preferences_storage(sid, caller.session, reader.custody()) {
            Ok(storage) => storage,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return refused(unavailable(error)),
        };
        // The projection a preference save retains, so this user's
        // preferences show in status.
        reader.retain_policy(self.thermal_policy(sid.into(), caller.session, reader.custody()));
        match storage.lighting_delegated() {
            Ok(true) => {}
            Ok(false) => return refused(reply(policy::control_mode_unchanged(MODE))),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return refused(unavailable(error)),
        }
        let saved = match storage.save_lighting_preferences(|preferences| {
            let changed = preferences.keyboard_lighting_control_mode != MODE.wire();
            preferences.keyboard_lighting_control_mode = MODE.wire();
            changed
        }) {
            Ok(saved) => saved,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                PreferencesSave::Rejected(format!("The requested intent was rejected: {error}"))
            }
        };
        Ok(match saved {
            PreferencesSave::Stored(_) => {
                let saved = reply(policy::control_mode_saved(MODE));
                // Managed `history.RecordSummary(Stored, message)`, as a
                // stored profile save records (`record_stored_profiles`).
                #[cfg(feature = "service-diagnostics-export-v1")]
                self.diagnostic_history
                    .record_summary("Stored", &saved.message);
                (saved, true)
            }
            PreferencesSave::Unchanged(_) => (reply(policy::control_mode_unchanged(MODE)), false),
            PreferencesSave::Quarantined => (Outcome::blocked(QUARANTINE_BLOCKED), false),
            PreferencesSave::Rejected(message) => (
                Outcome {
                    status: FAILED,
                    message,
                },
                false,
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const VECTORS: &str = include_str!("../../../../tests/data/lighting-policy-vectors.json");

    /// Managed `ProductionLightingPort.OwnershipFor` of every effect a native
    /// renderer draws; Off has no renderer, and the host-rendered effects
    /// (Reactive, Ripple, Ambient Awareness, Audio Meter and Sequence) have
    /// one only with `service-lighting-effects-v2`.
    #[test]
    fn a_renderer_publishes_managed_ownership() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let rgb = Default::default();
        let mut replayed = 0;
        for row in vectors["ownership"].as_array().unwrap() {
            let effect = match row["effect"].as_str().unwrap() {
                "Static" => Effect::Static,
                "Spectrum" => Effect::Spectrum,
                "Breathing" => Effect::Breathing {
                    mode: ColorMode::Random,
                    primary: None,
                    secondary: None,
                },
                "Wave" => Effect::Wave { rightward: true },
                "Wheel" => Effect::Wheel {
                    counterclockwise: false,
                },
                "Tidal" => Effect::Tidal {
                    primary: rgb,
                    secondary: rgb,
                    random: false,
                    rightward: true,
                },
                "Starlight" => Effect::Starlight {
                    mode: ColorMode::Single,
                    primary: Some(rgb),
                    secondary: None,
                    duration: 5_000_000,
                },
                "Fire" => Effect::Fire,
                #[cfg(feature = "service-lighting-effects-v2")]
                "Reactive" => Effect::Reactive {
                    color: rgb,
                    fade: 5_000_000,
                },
                #[cfg(feature = "service-lighting-effects-v2")]
                "Ripple" => Effect::Ripple { color: rgb },
                #[cfg(feature = "service-lighting-effects-v2")]
                "AmbientAwareness" => Effect::AmbientAwareness,
                #[cfg(feature = "service-lighting-effects-v2")]
                "AudioMeter" => Effect::AudioMeter,
                #[cfg(feature = "service-lighting-effects-v2")]
                "Sequence" => Effect::Sequence { digest: [0; 32] },
                _ => continue,
            };
            assert_eq!(
                i64::from(ownership(effect).wire()),
                row["ownership"].as_i64().unwrap(),
                "{row}"
            );
            replayed += 1;
        }
        assert_eq!(
            replayed,
            8 + if cfg!(feature = "service-lighting-effects-v2") {
                5
            } else {
                0
            }
        );
    }
}
