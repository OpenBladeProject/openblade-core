//! Managed `WindowsThxAudioAdmissionSource.Check` and `ThxAudioCompatibility`:
//! the exact model profiles and the admission order, messages and
//! availability mapping, over a [`Host`] that supplies each fresh Windows
//! observation. Nothing here loads the native client or opens the audio
//! backend; discovery and the helper both run it before every operation.
//!
//! Each profile admits the typed writes managed declares for it (every V4
//! and legacy 2.6.5 profile does), so an admitted stack reports
//! `Available`. Admission is a gate only: the helper reruns it before every
//! request and again immediately before a write's first possible
//! submission. A legacy stack is admitted through its bound packages and
//! the APO its HKLM COM registration names; it needs no native component.
pub(super) mod driver_api;
pub(super) mod windows;

use super::wire::Availability;

/// .NET `OrdinalIgnoreCase` for the identifiers compared here: the shared
/// comparer over managed's recorded case table. It maps one character to
/// one and keeps managed's exclusions, so neither a full case mapping (sharp
/// s to `SS`) nor a non-ASCII letter whose upper case is ASCII (dotless i,
/// long s, Kelvin sign) matches.
pub(super) use openblade_domain::ordinal_case::same_ordinal_ignoring_case as eq_ci;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Backend {
    V4,
    Legacy265,
}

/// `ThxAudioCompatibilityProfile`: an exact model, its host product name,
/// USB product ID, THX product ID, codec hardware IDs and driver stack.
#[derive(Debug)]
pub(super) struct Profile {
    pub(super) model_number: &'static str,
    pub(super) product_name: &'static str,
    pub(super) usb_product_id: &'static str,
    pub(super) product_id: &'static str,
    pub(super) codec_hardware_ids: &'static [&'static str],
    pub(super) service_name: &'static str,
    pub(super) service_executable: &'static str,
    /// The APO package's API members (`.dll` and `_data.bin`) in the
    /// managed stack's declared order.
    pub(super) apo_members: &'static [&'static str],
    pub(super) backend: Backend,
    /// Managed `MutationAllowed`: whether the typed writes are admitted.
    pub(super) mutation_allowed: bool,
}

/// Sonya12's signed extension INF speaker child hardware IDs
/// (`ThxAudioCompatibility.Sonya12CodecIds`).
const SONYA12_CODEC_IDS: &[&str] = &[
    r"SOUNDWIRE\SDCA_FUNCTION_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&SUBSYS_30101A58&AGGREGATEDSPEAKER",
    r"SOUNDWIRE\SDCA_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&SUBSYS_30101A58&AGGREGATEDSPEAKER",
    r"SOUNDWIRE\SDCA_FUNCTION_10&MAN_025D&FUNC_0721&TYPE_06&VER_01&ADR_01&LID_03&UID_00&SUBSYS_30101A58&DynamicEnumSpeaker0",
    r"SOUNDWIRE\SDCA_FUNCTION_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58&DYNAMICENUMSPEAKER0",
    r"SOUNDWIRE\SDCA_FUNCTION_10&MAN_025D&FUNC_1320&TYPE_01&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58&DYNAMICENUMSPEAKER0",
    r"SOUNDWIRE\SDCA_10&MAN_025D&FUNC_0721&TYPE_06&VER_01&ADR_01&LID_03&UID_00&SUBSYS_30101A58&DynamicEnumSpeaker0",
    r"SOUNDWIRE\SDCA_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58&DynamicEnumSpeaker0",
];

const RZNB12_APO_MEMBERS: &[&str] = &[
    "thx_rznb12_apo4_data.bin",
    "thx_rznb12_apo4.dll",
    "thx_rznb12_apo4_grpc.dll",
];
const RZNB11_APO_MEMBERS: &[&str] = &[
    "thx_rznb11_apo4_data.bin",
    "thx_rznb11_apo4_grpc.dll",
    "thx_rznb11_apo4.dll",
];

const fn v4(
    model_number: &'static str,
    product_name: &'static str,
    usb_product_id: &'static str,
    product_id: &'static str,
    codec_hardware_ids: &'static [&'static str],
) -> Profile {
    let rznb12 = matches!(product_id.as_bytes(), b"rznb12");
    Profile {
        model_number,
        product_name,
        usb_product_id,
        product_id,
        codec_hardware_ids,
        service_name: if rznb12 {
            "thx_rznb12_service"
        } else {
            "thx_rznb11_service"
        },
        service_executable: if rznb12 {
            "thx_rznb12_svc.exe"
        } else {
            "thx_rznb11_svc.exe"
        },
        apo_members: if rznb12 {
            RZNB12_APO_MEMBERS
        } else {
            RZNB11_APO_MEMBERS
        },
        backend: Backend::V4,
        mutation_allowed: true,
    }
}

const fn legacy(
    model_number: &'static str,
    product_name: &'static str,
    usb_product_id: &'static str,
    codec_hardware_ids: &'static [&'static str],
) -> Profile {
    Profile {
        model_number,
        product_name,
        usb_product_id,
        product_id: "thx-2.6.5",
        codec_hardware_ids,
        service_name: "VSSrv",
        service_executable: "VSSrv.exe",
        apo_members: &[],
        backend: Backend::Legacy265,
        // As managed declares it: the spatial switch only.
        mutation_allowed: true,
    }
}

/// `ThxAudioCompatibility.Profiles`, in managed order.
pub(super) static PROFILES: [Profile; 6] = [
    v4(
        "RZ09-0581",
        "Blade 16 - RZ09-0581",
        "02E0",
        "rznb12",
        SONYA12_CODEC_IDS,
    ),
    v4(
        "RZ09-0528",
        "Blade 16 - RZ09-0528",
        "02C6",
        "rznb11",
        &[r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A58300E"],
    ),
    v4(
        "RZ09-0530",
        "Blade 14 - RZ09-0530",
        "02C5",
        "rznb11",
        &[r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A582023"],
    ),
    legacy(
        "RZ09-0482",
        "Blade 14 - RZ09-0482",
        "029D",
        &[r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A582020"],
    ),
    legacy(
        "RZ09-0483",
        "Blade 16 - RZ09-0483",
        "029F",
        &[r"INTELAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A583006"],
    ),
    legacy(
        "RZ09-0484",
        "Blade 18 - RZ09-0484",
        "02A0",
        &[r"INTELAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A583007"],
    ),
];

/// `ThxAudioCompatibility.ExcludedModels`: product name and reason.
const EXCLUDED: [(&str, &str); 1] = [(
    "Blade 15 Base Model (Early 2020) - RZ09-0328",
    "This model's factory audio uses Dolby Atmos. The THX driver stacks are not applicable.",
)];

/// Both registry sources' host names (`HARDWARE\DESCRIPTION\System\BIOS` and
/// `SYSTEM\CurrentControlSet\Control\SystemInformation`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct HostNames {
    pub(super) bios_manufacturer: Option<String>,
    pub(super) bios_product: Option<String>,
    pub(super) system_manufacturer: Option<String>,
    pub(super) system_product: Option<String>,
}

/// Managed `MatchesHost`: Razer and the exact product name in both sources.
pub(super) fn matches_host(profile: &Profile, names: &HostNames) -> bool {
    names.bios_manufacturer.as_deref() == Some("Razer")
        && names.system_manufacturer.as_deref() == Some("Razer")
        && names.bios_product.as_deref() == Some(profile.product_name)
        && names.system_product.as_deref() == Some(profile.product_name)
}

/// Managed `MatchesUsb`: `USB\VID_1532&PID_xxxx`, case-insensitively, then
/// the end of the ID or `\` or `&`.
pub(super) fn matches_usb(profile: &Profile, instance_id: &str) -> bool {
    let prefix = format!(r"USB\VID_1532&PID_{}", profile.usb_product_id);
    instance_id.len() >= prefix.len()
        && instance_id.is_char_boundary(prefix.len())
        && instance_id[..prefix.len()].eq_ignore_ascii_case(&prefix)
        && matches!(
            instance_id.as_bytes().get(prefix.len()),
            None | Some(b'\\' | b'&')
        )
}

/// Managed `MatchesCodec`: any hardware ID equal to an admitted codec ID,
/// case-insensitively.
pub(super) fn matches_codec<'a>(
    profile: &Profile,
    hardware_ids: impl IntoIterator<Item = &'a str>,
) -> bool {
    hardware_ids.into_iter().any(|actual| {
        profile
            .codec_hardware_ids
            .iter()
            .any(|expected| eq_ci(actual, expected))
    })
}

/// The one-to-one upper-case mapping of `ToUpperInvariant`; a character
/// without one stays itself. It is not `OrdinalIgnoreCase`'s, which keeps
/// a dotless i or a long s apart from its ASCII upper case.
pub(super) fn simple_upper(character: char) -> char {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(single), None) => single,
        _ => character,
    }
}

/// A managed exception reaching admission's handlers, by type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// `Win32Exception` with its native error code.
    Win32(u32),
    /// `CryptographicException` with its message.
    Cryptographic(String),
    /// Another exception, by its managed type name.
    Other(&'static str),
}

impl Fault {
    pub(super) fn type_name(&self) -> &'static str {
        match self {
            Self::Win32(_) => "Win32Exception",
            Self::Cryptographic(_) => "CryptographicException",
            Self::Other(name) => name,
        }
    }

    /// Managed `DescribeVerificationFailure`.
    pub(super) fn describe(&self) -> String {
        match self {
            Self::Cryptographic(message) => message.clone(),
            Self::Win32(code) => format!("Win32 error {code} (0x{code:08X})"),
            Self::Other(name) => (*name).to_owned(),
        }
    }
}

/// Managed `HasPinnedNativeDll` over `GetNativeDllPath`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NativeComponent {
    Verified,
    Missing,
    Incompatible,
}

/// The legacy APO class's in-process server key (managed
/// `LegacyApoKey`, THXRTAPO.inf's `OUT_FX_MODE_HOST_CLSID`).
pub(super) const LEGACY_APO_KEY: &str =
    r"SOFTWARE\Classes\CLSID\{68650828-CA0F-4196-9096-5F50931AF10A}\InProcServer32";

/// The fresh Windows observations admission reads. Each call takes a new
/// snapshot; no result survives a request.
pub(super) trait Host: driver_api::PackageFiles {
    /// A user token that is not LocalSystem, in a session above 0.
    fn interactive_user(&self) -> Result<bool, Fault>;
    fn host_names(&self) -> Result<HostNames, Fault>;
    /// Managed `HasExactDeviceIdentities`: a present exact USB device and a
    /// present device with an exact codec hardware ID.
    fn device_identities(&self, profile: &Profile) -> Result<bool, Fault>;
    /// Managed `IsCompetingControllerRunning`.
    fn competing_controller(&self) -> Result<bool, Fault>;
    fn native_component(&self) -> NativeComponent;
    /// Managed `GetLegacyApoPath`: the HKLM 64-bit default value of
    /// [`LEGACY_APO_KEY`] as managed `GetValue` returns it
    /// (an expandable string expanded), or empty when the key or a string
    /// value is absent.
    fn legacy_apo_path(&self) -> Result<String, Fault>;
    /// Managed `TryGetRunningServiceBinary`: the normalized configured image
    /// of a running own-process service that runs from it.
    fn running_service_binary(&self, service: &str) -> Result<Option<String>, Fault>;
    /// Managed `ReadInventory`: the relevant present devnodes.
    fn driver_inventory(&self) -> Result<Vec<driver_api::Node>, Fault>;
}

/// Managed `ThxAudioAdmission`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Admission {
    pub(super) availability: Availability,
    pub(super) error: Option<String>,
    pub(super) profile: Option<&'static Profile>,
    pub(super) mutation_allowed: bool,
    pub(super) requires_endpoint_probe: bool,
    pub(super) driver_stack_identity: String,
}

/// Profiles are compared by their exact model: each model has one profile.
impl PartialEq for Profile {
    fn eq(&self, other: &Self) -> bool {
        self.model_number == other.model_number
    }
}
impl Eq for Profile {}

impl Admission {
    fn refused(
        availability: Availability,
        error: String,
        profile: Option<&'static Profile>,
    ) -> Self {
        Self {
            availability,
            error: Some(error),
            profile,
            mutation_allowed: false,
            requires_endpoint_probe: false,
            driver_stack_identity: String::new(),
        }
    }

    /// Managed `IsAvailable`.
    pub(super) fn is_available(&self) -> bool {
        self.availability.is_available() && self.profile.is_some() && self.error.is_none()
    }
}

/// Managed `IThxAudioAdmissionSource`, with the dispatcher's base-audio
/// diagnostic provider, which only an explicit discovery runs.
pub(super) trait AdmissionSource: Send + Sync + 'static {
    fn check(&self) -> Admission;

    /// Managed `ReadBaseAudioDiagnostics` over the production provider: the
    /// sanitized proof, or none when the host has no reviewed recipe. The
    /// default, like a dispatcher without a provider, has none.
    fn base_audio(&self) -> Option<super::base_audio::Proof> {
        None
    }
}

const UNVERIFIED_HOST: &str =
    "The exact Razer model, USB identity, and signed-package audio codec could not be verified.";
const CONTROLLER_ACTIVE: &str =
    "Razer Synapse or THX Spatial Audio is active. Close it before controlling THX audio.";
const NATIVE_COMPONENT: &str = "ThxV4Native_v1.1.1.0.dll";

/// Managed `Check`, in its order.
pub(super) fn check(host: &impl Host) -> Admission {
    let mut found = None;
    match admit(host, &mut found) {
        Ok(admission) => admission,
        Err(fault) => {
            let error = format!(
                "THX audio admission could not be verified: {}.",
                fault.type_name()
            );
            match found {
                None => Admission::refused(Availability::UnsupportedModel, error, None),
                Some(profile) => {
                    Admission::refused(components_unavailable(profile), error, Some(profile))
                }
            }
        }
    }
}

fn components_unavailable(profile: &Profile) -> Availability {
    match profile.backend {
        Backend::V4 => Availability::ComponentsUnavailable,
        Backend::Legacy265 => Availability::LegacyComponentsUnavailable,
    }
}

fn admit(host: &impl Host, found: &mut Option<&'static Profile>) -> Result<Admission, Fault> {
    if !host.interactive_user()? {
        return Ok(Admission::refused(
            Availability::UnsupportedModel,
            "THX audio requires an interactive Windows user session.".into(),
            None,
        ));
    }
    let names = host.host_names()?;
    let exclusion = (names.bios_manufacturer.as_deref() == Some("Razer")
        && names.system_manufacturer.as_deref() == Some("Razer")
        && names.bios_product == names.system_product)
        .then(|| {
            EXCLUDED
                .iter()
                .find(|(product, _)| names.bios_product.as_deref() == Some(*product))
                .map(|(_, reason)| *reason)
        })
        .flatten();
    // Managed `SingleOrDefault`: at most one profile carries a product name.
    let profile = PROFILES
        .iter()
        .find(|profile| matches_host(profile, &names));
    *found = profile;
    let Some(profile) = profile else {
        return Ok(Admission::refused(
            Availability::UnsupportedModel,
            exclusion.unwrap_or(UNVERIFIED_HOST).into(),
            None,
        ));
    };
    if !host.device_identities(profile)? {
        return Ok(Admission::refused(
            Availability::UnsupportedModel,
            exclusion.unwrap_or(UNVERIFIED_HOST).into(),
            None,
        ));
    }
    if host.competing_controller()? {
        return Ok(Admission::refused(
            Availability::ControllerActive,
            CONTROLLER_ACTIVE.into(),
            Some(profile),
        ));
    }
    let identity = match components(host, profile)? {
        Ok(identity) => identity,
        Err(error) => {
            return Ok(Admission::refused(
                components_unavailable(profile),
                error,
                Some(profile),
            ));
        }
    };
    Ok(Admission {
        availability: if profile.mutation_allowed {
            Availability::Available
        } else {
            Availability::AvailableReadOnly
        },
        error: None,
        profile: Some(profile),
        mutation_allowed: profile.mutation_allowed,
        requires_endpoint_probe: profile.backend == Backend::V4,
        driver_stack_identity: identity,
    })
}

/// Managed `HasCompatibleComponents`: the stack identity, or the component
/// error. Only a V4 stack loads the native component; a legacy stack's APO
/// is the one its COM registration names.
fn components(
    host: &impl Host,
    profile: &'static Profile,
) -> Result<Result<String, String>, Fault> {
    let registered_apo = match profile.backend {
        Backend::V4 => {
            match host.native_component() {
                NativeComponent::Verified => (),
                NativeComponent::Missing => {
                    return Ok(Err(format!(
                        "The pinned THX native component {NATIVE_COMPONENT} is missing."
                    )));
                }
                NativeComponent::Incompatible => {
                    return Ok(Err(format!(
                        "The pinned THX native component {NATIVE_COMPONENT} is incompatible or unreadable."
                    )));
                }
            }
            None
        }
        Backend::Legacy265 => Some(host.legacy_apo_path()?),
    };
    let evidence = driver_api::capture(host, profile, registered_apo.as_deref());
    if !evidence.trusted {
        return Ok(Err(evidence.error.unwrap_or_else(|| {
            "The installed THX API packages are unavailable.".into()
        })));
    }
    // Managed `HasRunningPinnedService`: the same service still runs from
    // the bound binary.
    let running = host.running_service_binary(profile.service_name)?;
    if !running.is_some_and(|binary| eq_ci(&binary, &evidence.service_binary)) {
        return Ok(Err(format!(
            "THX service {} is missing, stopped, or does not match {}.",
            profile.service_name, profile.service_executable
        )));
    }
    Ok(Ok(evidence.identity))
}

#[cfg(test)]
mod tests;
