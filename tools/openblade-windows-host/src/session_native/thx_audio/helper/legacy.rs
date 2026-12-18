//! Managed `LegacyThxAudioCommand`, inside the helper process: the exact
//! RZ09-0482, RZ09-0483 and RZ09-0484 THX 2.6.5 COM service, manual spatial
//! audio control only.
//!
//! Each request connects afresh and releases the connection before it
//! answers. A read verifies the service's current output against the exact
//! active Realtek output and its listening mode against the requested
//! endpoint. A spatial write repeats the full admission (same model and
//! stack, still writable) immediately before its submission, reads and
//! verifies the output once more, sets the switch, and must read it back.
//! From the setter on, every fault is indeterminate. Reading and the
//! connection's release never select an output, listening mode, processing
//! mode or EQ configuration, and no other setting is admitted.
//!
//! The remembered `(model, stack)` identity is set by the first successful
//! connection; a later request under another identity is refused and ends
//! the helper.
//!
//! Deliberate differences from managed (also in
//! `docs/windows-native-agent-thx-audio.md`):
//! - A failed HRESULT names the exception `Marshal.ThrowExceptionForHR`
//!   raises for it only within the recorded facilities (`hresult`); any other
//!   failure is a `COMException`. `0x8013153B` names
//!   `OperationCanceledException`, which managed lets escape the helper; here
//!   it is an ordinary failure, indeterminate after a possible submission.
//! - A `HardwareIds` value that is not valid UTF-16 is an
//!   `InvalidDataException`, where managed names `DecoderFallbackException`.
//! - A registry string is compared with every trailing NUL trimmed, as the
//!   shared `driver_trust` registry read does; .NET trims one, so managed
//!   refuses a pinned value stored with several NULs that this accepts.
pub(crate) mod com;
pub(crate) mod hresult;
pub(crate) mod output;
pub(crate) mod server;
#[cfg(not(test))]
pub(crate) mod windows;

use super::super::{
    admission::{Admission, AdmissionSource, Profile},
    wire::{Availability, Endpoint, FeatureAccess, State, Status},
};
use super::{HelperRequest, ResponseLine, SPATIAL};

const IDENTITY_CHANGED: &str = "The THX device or driver stack identity changed.";
const SPATIAL_ONLY: &str = "Only spatial audio control is admitted for this THX version.";
const READ_ONLY: &str = "This THX stack is read-only.";
const WRITE_ADMISSION_CHANGED: &str = "THX write admission changed.";
const READBACK: &str = "The THX mutation could not be confirmed by readback.";
const OUTPUT_MISMATCH: &str = "The selected THX output does not match the exact active Realtek output. \
                               Select the output currently used by Windows.";
const INVALID_DATA: &str = "InvalidDataException";

/// Managed `LegacyThxAudioNativeState`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NativeState {
    pub(crate) output_device_id: String,
    pub(crate) spatial_enabled: bool,
    pub(crate) listening_mode_is_headphones: bool,
}

/// Managed `ILegacyThxAudioNativeAdapter` once connected: dropping it is
/// managed `Dispose`. An error is the managed exception type name.
pub(crate) trait Native {
    fn read(&mut self) -> Result<NativeState, &'static str>;
    /// Any error may follow a submission.
    fn set_spatial(&mut self, enabled: bool) -> Result<(), &'static str>;
}

/// The command's sources: the adapter's construction (managed
/// `createNative`) and the exact default output (managed
/// `WindowsThxActiveOutput.ReadExactDefaultOutputId`).
pub(crate) trait Backend {
    type Native: Native;
    fn connect(&mut self) -> Result<Self::Native, &'static str>;
    /// The default output's endpoint ID when it is the exact output of
    /// `profile`'s codec with `endpoint`'s form factor, else `None`.
    fn default_output(
        &mut self,
        profile: &'static Profile,
        endpoint: Endpoint,
    ) -> Result<Option<String>, &'static str>;
}

/// What ended a request: managed `OutputMismatchException`, or another
/// exception by its type name.
enum Fault {
    Mismatch,
    Exception(&'static str),
}

impl From<&'static str> for Fault {
    fn from(name: &'static str) -> Self {
        Self::Exception(name)
    }
}

pub(crate) struct Command<B> {
    backend: B,
    /// Managed `admittedIdentity`: the model and stack of the first
    /// connection.
    admitted: Option<(&'static str, String)>,
}

fn result(status: Status, error: &str) -> ResponseLine {
    ResponseLine::new(status, Availability::Available, Some(error.into()))
}

/// Managed's state: the spatial switch, with the EQ observed only and no
/// application profiles. The native EQ buffer and processing modes do not
/// establish the V4 EQ switch, band geometry or preset semantics.
fn state(endpoint: Endpoint, spatial_enabled: bool) -> State {
    State {
        endpoint,
        spatial_enabled,
        equalizer_enabled: false,
        selected_preset_id: None,
        presets: Vec::new(),
        equalizer: FeatureAccess::ObservedOnly,
        selected_native_profile_id: None,
        equalizer_bands: Vec::new(),
        factory_preset_curves: Vec::new(),
        sound_normalization: None,
        voice_clarity: None,
        application_profiles: FeatureAccess::Unavailable,
        application_profile_catalog: Vec::new(),
        application_automation_paused: false,
        system_effects_disabled: None,
    }
}

impl<B: Backend> Command<B> {
    pub(crate) fn new(backend: B) -> Self {
        Self {
            backend,
            admitted: None,
        }
    }

    /// Managed `Execute`, after the helper's admission routed the request
    /// here for the admitted legacy `profile`.
    pub(crate) fn execute(
        &mut self,
        admission: &impl AdmissionSource,
        request: &HelperRequest,
        current: &Admission,
        profile: &'static Profile,
    ) -> ResponseLine {
        if self.admitted.as_ref().is_some_and(|(model, stack)| {
            *model != profile.model_number || *stack != current.driver_stack_identity
        }) {
            return result(Status::Unavailable, IDENTITY_CHANGED);
        }
        let spatial = match request {
            HelperRequest::Read { .. } => None,
            HelperRequest::SetProperty {
                property_id, value, ..
            } if property_id == SPATIAL => Some(*value),
            _ => return result(Status::Failed, SPATIAL_ONLY),
        };
        if spatial.is_some() && !current.mutation_allowed {
            return result(Status::Unavailable, READ_ONLY);
        }
        let mut submitted = false;
        match self.connected(
            admission,
            request.endpoint(),
            spatial,
            current,
            profile,
            &mut submitted,
        ) {
            Ok(response) => response,
            Err(fault) => {
                let status = if submitted {
                    Status::Indeterminate
                } else {
                    Status::Failed
                };
                match fault {
                    Fault::Mismatch => result(status, OUTPUT_MISMATCH),
                    Fault::Exception(name) => result(
                        status,
                        &format!("Legacy THX settings could not be confirmed: {name}."),
                    ),
                }
            }
        }
    }

    /// The request over one connection, which drops before the response.
    fn connected(
        &mut self,
        admission: &impl AdmissionSource,
        endpoint: Endpoint,
        spatial: Option<bool>,
        current: &Admission,
        profile: &'static Profile,
        submitted: &mut bool,
    ) -> Result<ResponseLine, Fault> {
        let mut native = self.backend.connect()?;
        self.admitted = Some((profile.model_number, current.driver_stack_identity.clone()));
        let before = native.read()?;
        self.verify(&before, profile, endpoint)?;
        let after = match spatial {
            None => before,
            Some(value) => {
                // A connection and read are not write admission: repeat the
                // exact host, component and controller checks immediately
                // before the submission.
                let fresh = admission.check();
                if !fresh.is_available()
                    || !fresh.mutation_allowed
                    || fresh.profile != current.profile
                    || fresh.driver_stack_identity != current.driver_stack_identity
                {
                    return Ok(ResponseLine::new(
                        Status::Unavailable,
                        fresh.availability,
                        Some(
                            fresh
                                .error
                                .unwrap_or_else(|| WRITE_ADMISSION_CHANGED.into()),
                        ),
                    ));
                }
                let state = native.read()?;
                self.verify(&state, profile, endpoint)?;
                *submitted = true;
                native.set_spatial(value)?;
                native.read()?
            }
        };
        self.verify(&after, profile, endpoint)?;
        if spatial.is_some_and(|value| after.spatial_enabled != value) {
            return Ok(result(Status::Indeterminate, READBACK));
        }
        drop(native);
        let mut response = ResponseLine::new(Status::Succeeded, current.availability, None);
        response.state = Some(state(endpoint, after.spatial_enabled));
        Ok(response)
    }

    /// Managed `VerifyOutput`: the service's output is the exact default
    /// output, and its listening mode is the requested endpoint's.
    fn verify(
        &mut self,
        state: &NativeState,
        profile: &'static Profile,
        endpoint: Endpoint,
    ) -> Result<(), Fault> {
        let active = self.backend.default_output(profile, endpoint)?;
        if !active.is_some_and(|active| active.eq_ignore_ascii_case(&state.output_device_id))
            || state.listening_mode_is_headphones != (endpoint == Endpoint::Headphones)
        {
            return Err(Fault::Mismatch);
        }
        Ok(())
    }
}

/// Managed `ParseOutputDevice`: an 80-unit buffer holding a non-empty,
/// terminated, printable ASCII endpoint ID.
pub(crate) fn parse_output_device(value: &[u16]) -> Result<String, &'static str> {
    if value.len() != 80 {
        return Err(INVALID_DATA);
    }
    match value.iter().position(|unit| *unit == 0) {
        Some(end) if end > 0 && value[..end].iter().all(|unit| (0x20..=0x7e).contains(unit)) => {
            Ok(value[..end]
                .iter()
                .map(|unit| char::from(*unit as u8))
                .collect())
        }
        _ => Err(INVALID_DATA),
    }
}

/// Managed `ParseBoolean`: an int32 BOOL that is exactly 0 or 1.
pub(crate) fn parse_boolean(value: i32) -> Result<bool, &'static str> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(INVALID_DATA),
    }
}

/// Managed `ValidateMutationResult`: the HRESULT, then the notification
/// size within its fixed 4096-byte buffer. Either error may follow a
/// submission.
pub(crate) fn validate_mutation_result(result: i32, size: u64) -> Result<(), &'static str> {
    hresult::check(result)?;
    if size > 4096 {
        return Err(INVALID_DATA);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
