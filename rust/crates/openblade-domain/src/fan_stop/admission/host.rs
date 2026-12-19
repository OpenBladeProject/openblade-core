//! The Host stage: managed `WindowsHostIdentitySource.ReadExactIdentity`
//! (`OpenBlade.Protocol/WindowsHostIdentitySource.cs`) for the model-scoped
//! identities every Fan Stop contract uses, over an injected [`HostSource`].
//!
//! The platform must be x64 Windows 11 client (10.0.22000 or later). The
//! manufacturer and the exact product name must equal the contract's in both
//! registry sources, `HARDWARE\DESCRIPTION\System\BIOS` and
//! `SYSTEM\CurrentControlSet\Control\SystemInformation`, read in managed's
//! order; the first failing read is the refusal. SKU and BIOS version are
//! diagnostic metadata: they are read best-effort and never refuse.
//!
//! Managed's two `RegistrySourcesMismatch` checks follow the exact reads.
//! On this model-scoped path each value already equals the same expected
//! text ordinally, so neither check can fail and neither is ported. The
//! developer trial's exact-version path (SKU and BIOS pinned) is not part of
//! the Service's Fan Stop admission and is not ported either.

use super::super::contract::Contract;
use super::SourceError;
use std::format;
use std::string::{String, ToString};

/// Managed `MaximumDiagnosticValueLength`, in UTF-16 code units.
const MAXIMUM_DIAGNOSTIC_VALUE_LENGTH: usize = 256;

/// One of the two registry sources the exact identity reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostKey {
    Bios,
    SystemInformation,
}

impl HostKey {
    /// The `HKLM` subkey, read in the 64-bit registry view.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Bios => r"HARDWARE\DESCRIPTION\System\BIOS",
            Self::SystemInformation => r"SYSTEM\CurrentControlSet\Control\SystemInformation",
        }
    }

    /// The source name managed's failure detail carries.
    pub const fn source(self) -> &'static str {
        match self {
            Self::Bios => "BIOS",
            Self::SystemInformation => "SystemInformation",
        }
    }
}

/// Managed `RuntimeInformation.OSArchitecture`, by the values Windows hosts
/// report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Architecture {
    X86,
    X64,
    Arm,
    Arm64,
}

impl Architecture {
    /// The managed enum name, as failure details print it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::X86 => "X86",
            Self::X64 => "X64",
            Self::Arm => "Arm",
            Self::Arm64 => "Arm64",
        }
    }
}

/// Managed `WindowsPlatformEvidence`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformEvidence {
    pub is_windows: bool,
    /// `InstallationType` is exactly `Client`.
    pub is_workstation: bool,
    /// `Environment.OSVersion.Version`: major, minor, build, revision.
    pub version: (u32, u32, u32, u32),
    pub architecture: Architecture,
}

/// The reads the Host stage performs. Each registry read returns the value
/// when it is a string (`REG_SZ`, or `REG_EXPAND_SZ` left unexpanded), and
/// `None` when the key or value is missing or holds another type.
pub trait HostSource {
    fn platform(&self) -> Result<PlatformEvidence, SourceError>;
    fn registry(&self, key: HostKey, value: &str) -> Result<Option<String>, SourceError>;
}

/// Managed `HostIdentityFailureReason`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum FailureReason {
    PlatformNotSupported = 0,
    PlatformReadFailed = 1,
    RegistryValueMissing = 2,
    RegistryValueMismatch = 3,
    RegistryReadFailed = 4,
}

impl FailureReason {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// Managed `HostIdentityFailureDetail`. A failed read carries the source's
/// error code (managed also records the exception's type name, which a
/// native reader does not have).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailureDetail {
    pub reason: FailureReason,
    pub source: &'static str,
    pub field: &'static str,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub error: Option<SourceError>,
}

/// Managed `HostIdentityEvidence`: the admitted identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Evidence {
    pub manufacturer: String,
    pub product_name: String,
    /// Diagnostic only.
    pub sku: Option<String>,
    /// Diagnostic only.
    pub bios_version: Option<String>,
}

impl Evidence {
    /// Managed `FanStopModelContract.MatchesHost` over admitted evidence.
    pub fn matches(&self, contract: &Contract) -> bool {
        self.manufacturer == contract.manufacturer() && self.product_name == contract.product_name()
    }
}

/// Managed `HostIdentityReadResult`, reduced to admission: the evidence or
/// the first refusal.
pub type HostRead = Result<Evidence, FailureDetail>;

/// Managed `ReadExactIdentity` against `contract`'s model-scoped identity.
pub fn read_exact_identity(source: &dyn HostSource, contract: &Contract) -> HostRead {
    if let Some(failure) = platform_failure(source) {
        return Err(failure);
    }
    let manufacturer = contract.manufacturer();
    let product = contract.product_name();
    let bios_manufacturer = read_exact(source, HostKey::Bios, "SystemManufacturer", manufacturer)?;
    let bios_product = read_exact(source, HostKey::Bios, "SystemProductName", product)?;
    let sku = read_optional(source, HostKey::Bios, "SystemSKU");
    let bios_version = read_optional(source, HostKey::Bios, "BIOSVersion");
    read_exact(
        source,
        HostKey::SystemInformation,
        "SystemManufacturer",
        manufacturer,
    )?;
    read_exact(
        source,
        HostKey::SystemInformation,
        "SystemProductName",
        product,
    )?;
    Ok(Evidence {
        manufacturer: bios_manufacturer,
        product_name: bios_product,
        sku,
        bios_version,
    })
}

fn platform_failure(source: &dyn HostSource) -> Option<FailureDetail> {
    let evidence = match source.platform() {
        Ok(evidence) => evidence,
        Err(error) => {
            return Some(FailureDetail {
                reason: FailureReason::PlatformReadFailed,
                source: "Platform",
                field: "Evidence",
                expected: None,
                actual: None,
                error: Some(error),
            });
        }
    };
    let mismatch = |field, expected: &str, actual: String| {
        Some(FailureDetail {
            reason: FailureReason::PlatformNotSupported,
            source: "Platform",
            field,
            expected: Some(bounded(expected)),
            actual: Some(bounded(&actual)),
            error: None,
        })
    };
    let (major, minor, build, revision) = evidence.version;
    if !evidence.is_windows {
        mismatch("IsWindows", "True", "False".into())
    } else if !evidence.is_workstation {
        mismatch("IsWorkstation", "True", "False".into())
    } else if evidence.architecture != Architecture::X64 {
        mismatch("Architecture", "X64", evidence.architecture.name().into())
    } else if major != 10 || minor != 0 || build < 22000 {
        mismatch(
            "Version",
            "10.0.22000 or later",
            format!("{major}.{minor}.{build}.{revision}"),
        )
    } else {
        None
    }
}

/// Managed `TryReadExact`: a present, non-blank value equal to `expected`.
fn read_exact(
    source: &dyn HostSource,
    key: HostKey,
    field: &'static str,
    expected: &str,
) -> Result<String, FailureDetail> {
    let failure = |reason, expected: Option<&str>, actual: Option<&str>, error| FailureDetail {
        reason,
        source: key.source(),
        field,
        expected: expected.map(bounded),
        actual: actual.map(bounded),
        error,
    };
    match source.registry(key, field) {
        Err(error) => Err(failure(
            FailureReason::RegistryReadFailed,
            None,
            None,
            Some(error),
        )),
        Ok(Some(actual)) if !blank(&actual) => {
            if actual == expected {
                Ok(actual)
            } else {
                Err(failure(
                    FailureReason::RegistryValueMismatch,
                    Some(expected),
                    Some(&actual),
                    None,
                ))
            }
        }
        Ok(_) => Err(failure(
            FailureReason::RegistryValueMissing,
            Some(expected),
            None,
            None,
        )),
    }
}

/// Managed `TryReadOptionalValue`: a failed or blank read is absent.
fn read_optional(source: &dyn HostSource, key: HostKey, field: &str) -> Option<String> {
    source
        .registry(key, field)
        .ok()
        .flatten()
        .filter(|value| !blank(value))
}

fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Managed `Bounded`: at most 256 UTF-16 code units. This cuts at the last
/// whole character inside the bound, where managed could split a pair.
fn bounded(value: &str) -> String {
    let mut units = 0;
    let end = value
        .char_indices()
        .find(|(_, character)| {
            units += character.len_utf16();
            units > MAXIMUM_DIAGNOSTIC_VALUE_LENGTH
        })
        .map_or(value.len(), |(index, _)| index);
    value[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::bounded;
    use std::string::String;

    #[test]
    fn diagnostic_values_keep_at_most_256_utf16_units() {
        let long: String = "a".repeat(300);
        assert_eq!(bounded(&long).len(), 256);
        assert_eq!(bounded("short"), "short");
        // A pair straddling the bound is left out whole.
        let straddle = std::format!("{}\u{1F600}", "a".repeat(255));
        assert_eq!(bounded(&straddle), "a".repeat(255));
    }
}
