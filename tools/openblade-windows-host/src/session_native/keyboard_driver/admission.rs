//! Fresh read-only admission of the exact model's RzCommon keyboard
//! endpoint (managed `RazerSnapTapDriverAdmission.Evaluate` and
//! `TryGetEndpointWithFailure`).
//!
//! A snapshot supplier reports the machine identity, the two driver
//! packages' trust evidence and the present control and keyboard devices.
//! Admission then requires, in managed's order: an exact reviewed model
//! (`profile::find`, never another model's profile), the active console,
//! a complete controller observation with no competing controller, both
//! packages installed and trusted, exactly one control device of the model
//! bound to `RzCommon` under the model's USB interface, and exactly one
//! keyboard collection of the model in the same container whose only upper
//! filter is the model's own `RzDev` service.
//!
//! Package trust follows API-based driver compatibility: the supplier binds
//! each package's identity to the installed package and its signer from
//! successful trust-provider state (`driver_trust::package`), and no file
//! hash, build or thumbprint is an allowlist here. The identity token
//! pins what was admitted, so a changed package, device or container is a
//! different endpoint (`is_current`).
//!
//! Managed then asks its installer whether setup is available and reports
//! a refusal as `DriverMissing`; there is no native installer, so the
//! evaluated refusal is reported as it is.
//!
//! `string.IsNullOrWhiteSpace` is `char::is_whitespace` here: .NET 10's
//! `char.IsWhiteSpace` holds exactly Unicode `White_Space` (U+001C to U+001F
//! are not white space to it, as they were to .NET Framework).
use openblade_domain::ordinal_case::{
    same_ordinal_ignoring_case, starts_with_ordinal_ignoring_case,
};
use openblade_platform_windows::snap_tap::profile::{self, Profile};
use sha2::{Digest, Sha256};

/// One package's trust evidence (managed `RazerDriverApiPackageEvidence`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Evidence {
    pub(crate) installed: bool,
    pub(crate) trusted: bool,
    /// The trusted package's identity, bound to its signer.
    pub(crate) identity: Option<String>,
}

impl Evidence {
    fn trusted(&self) -> bool {
        self.installed
            && self.trusted
            && self
                .identity
                .as_deref()
                .is_some_and(|identity| !identity.chars().all(char::is_whitespace))
    }
}

/// A device's container id, as SetupAPI reports the GUID.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Container(pub(crate) u128);

impl Container {
    /// `Guid.ToString("D")`.
    fn text(self) -> String {
        let hex = format!("{:032x}", self.0);
        format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
    }
}

/// A present RzCommon control interface (managed `RazerSnapTapControlDevice`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Control {
    pub(crate) path: String,
    pub(crate) instance: String,
    pub(crate) service: String,
    pub(crate) container: Container,
    pub(crate) ancestors: Vec<String>,
}

/// A present keyboard collection (managed `RazerSnapTapKeyboardDevice`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Keyboard {
    pub(crate) instance: String,
    pub(crate) upper_filters: Vec<String>,
    pub(crate) container: Container,
    pub(crate) ancestors: Vec<String>,
}

/// Managed `RazerSnapTapDriverSnapshot`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) bios_manufacturer: Option<String>,
    pub(crate) bios_product: Option<String>,
    pub(crate) system_manufacturer: Option<String>,
    pub(crate) system_product: Option<String>,
    pub(crate) common: Evidence,
    pub(crate) device: Evidence,
    pub(crate) controls: Vec<Control>,
    pub(crate) keyboards: Vec<Keyboard>,
    pub(crate) competing_controller: bool,
    pub(crate) controllers_complete: bool,
    pub(crate) active_console: bool,
}

/// Managed `RazerSnapTapAdmissionFailure`, as `Evaluate` and a failed
/// capture report it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    UnsupportedModel,
    InactiveConsoleSession,
    IncompleteControllerObservation,
    CompetingController,
    DriverSetupRequired,
    ManualDriverSetupRequired,
    DriverPackageUntrusted,
    DriverFilesUnavailable,
    ControlIdentityMismatch,
    KeyboardIdentityMismatch,
    DiscoveryFailed,
}

impl Failure {
    /// The managed `RazerSnapTapAdmissionFailure` name.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::UnsupportedModel => "UnsupportedModel",
            Self::InactiveConsoleSession => "InactiveConsoleSession",
            Self::IncompleteControllerObservation => "IncompleteControllerObservation",
            Self::CompetingController => "CompetingController",
            Self::DriverSetupRequired => "DriverSetupRequired",
            Self::ManualDriverSetupRequired => "ManualDriverSetupRequired",
            Self::DriverPackageUntrusted => "DriverPackageUntrusted",
            Self::DriverFilesUnavailable => "DriverFilesUnavailable",
            Self::ControlIdentityMismatch => "ControlIdentityMismatch",
            Self::KeyboardIdentityMismatch => "KeyboardIdentityMismatch",
            Self::DiscoveryFailed => "DiscoveryFailed",
        }
    }
}

/// Managed `RazerSnapTapDriverEndpoint`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Endpoint {
    pub(crate) path: String,
    /// The upper-case hex SHA-256 of everything admitted.
    pub(crate) identity_token: String,
    pub(crate) profile: &'static Profile,
}

/// A capture that could not complete; the supplier keeps its detail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Undiscovered;

/// The read-only machine and device observation.
pub(crate) trait Supplier {
    fn capture(&mut self) -> Result<Snapshot, Undiscovered>;
}

pub(crate) struct Admission<S> {
    supplier: S,
}

impl<S: Supplier> Admission<S> {
    pub(crate) fn new(supplier: S) -> Self {
        Self { supplier }
    }

    /// Managed `TryGetEndpointWithFailure` from a fresh capture.
    pub(crate) fn endpoint(&mut self) -> Result<Endpoint, Failure> {
        let snapshot = self
            .supplier
            .capture()
            .map_err(|Undiscovered| Failure::DiscoveryFailed)?;
        evaluate(&snapshot)
    }

    /// Managed `IsCurrent`: a fresh capture admits the same path and
    /// identity.
    pub(crate) fn is_current(&mut self, endpoint: &Endpoint) -> bool {
        self.endpoint().is_ok_and(|current| {
            same_ordinal_ignoring_case(&current.path, &endpoint.path)
                && current.identity_token == endpoint.identity_token
        })
    }
}

/// Managed `Evaluate`.
pub(crate) fn evaluate(snapshot: &Snapshot) -> Result<Endpoint, Failure> {
    let profile = profile::find(
        snapshot.bios_manufacturer.as_deref(),
        snapshot.bios_product.as_deref(),
        snapshot.system_manufacturer.as_deref(),
        snapshot.system_product.as_deref(),
    )
    .ok_or(Failure::UnsupportedModel)?;
    if !snapshot.active_console {
        return Err(Failure::InactiveConsoleSession);
    }
    if !snapshot.controllers_complete {
        return Err(Failure::IncompleteControllerObservation);
    }
    if snapshot.competing_controller {
        return Err(Failure::CompetingController);
    }
    if driver_missing(snapshot, profile) {
        return Err(if profile.automatic_installation_available {
            Failure::DriverSetupRequired
        } else {
            Failure::ManualDriverSetupRequired
        });
    }
    let (common, device) = (&snapshot.common, &snapshot.device);
    let (Some(common_identity), Some(device_identity)) = (
        common
            .trusted()
            .then_some(common.identity.as_deref())
            .flatten(),
        device
            .trusted()
            .then_some(device.identity.as_deref())
            .flatten(),
    ) else {
        return Err(if !common.installed || !device.installed {
            Failure::DriverFilesUnavailable
        } else {
            Failure::DriverPackageUntrusted
        });
    };

    let control_prefix = profile.control_instance_prefix();
    let control_ancestor = profile.control_ancestor_prefix();
    let control = single(snapshot.controls.iter().filter(|control| {
        control.container != Container::default()
            && starts_with_ordinal_ignoring_case(&control.instance, &control_prefix)
            && control.service == "RzCommon"
            && has_ancestor(&control.ancestors, &control_ancestor)
    }))
    .filter(|control| !control.path.chars().all(char::is_whitespace))
    .ok_or(Failure::ControlIdentityMismatch)?;

    let keyboard_prefix = profile.keyboard_instance_prefix();
    let keyboard_ancestor = profile.keyboard_ancestor_prefix();
    let service = profile.device_service();
    let keyboard = single(snapshot.keyboards.iter().filter(|keyboard| {
        keyboard.container == control.container
            && starts_with_ordinal_ignoring_case(&keyboard.instance, &keyboard_prefix)
            && matches!(&keyboard.upper_filters[..], [filter] if same_ordinal_ignoring_case(filter, &service))
            && has_ancestor(&keyboard.ancestors, &keyboard_ancestor)
    }))
    .ok_or(Failure::KeyboardIdentityMismatch)?;

    let identity = [
        "Razer",
        profile.product_name,
        common_identity,
        device_identity,
        &upper_invariant(&control.path),
        &upper_invariant(&control.instance),
        &control.container.text(),
        &upper_invariant(&keyboard.instance),
    ]
    .join("\n");
    let digest = Sha256::digest(identity.as_bytes());
    let mut identity_token = String::with_capacity(64);
    for byte in digest {
        identity_token.push_str(&format!("{byte:02X}"));
    }
    Ok(Endpoint {
        path: control.path.clone(),
        identity_token,
        profile,
    })
}

/// Managed `IsDriverMissing`: a package is absent, no installed package is
/// untrusted, and the model's keyboard collection is present under the
/// model's USB interface, so setup can provide the missing stack.
fn driver_missing(snapshot: &Snapshot, profile: &Profile) -> bool {
    let (common, device) = (&snapshot.common, &snapshot.device);
    if (common.installed && !common.trusted())
        || (device.installed && !device.trusted())
        || (common.installed && device.installed)
    {
        return false;
    }
    let prefix = profile.keyboard_instance_prefix();
    single(
        snapshot
            .keyboards
            .iter()
            .filter(|keyboard| starts_with_ordinal_ignoring_case(&keyboard.instance, &prefix)),
    )
    .is_some_and(|keyboard| {
        keyboard.container != Container::default()
            && has_ancestor(&keyboard.ancestors, &profile.keyboard_ancestor_prefix())
    })
}

fn single<T>(mut candidates: impl Iterator<Item = T>) -> Option<T> {
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn has_ancestor(ancestors: &[String], prefix: &str) -> bool {
    ancestors
        .iter()
        .any(|ancestor| starts_with_ordinal_ignoring_case(ancestor, prefix))
}

/// `ToUpperInvariant`: each character's one-to-one upper case, if it has
/// one; the invariant culture leaves a dotless i as it is. .NET maps a Greek
/// letter with iota subscript (U+1F80 and others) to its single title-case
/// form, which Rust spells as two characters and so leaves alone, and the
/// two disagree on letters newer than .NET's Unicode tables. Neither reaches
/// the token: device instance ids, and the interface paths built from them,
/// are ASCII.
fn upper_invariant(text: &str) -> String {
    text.chars()
        .map(|character| {
            if character == '\u{131}' {
                return character;
            }
            let mut upper = character.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => character,
            }
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests;
