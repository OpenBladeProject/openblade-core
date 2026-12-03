//! The Driver stage and the driver file pin: managed
//! `So6120WindowsSupervisedMetadata.ReadDriverMetadata`,
//! `So6120SupervisedAdmission.MatchesDriver` and `IsConfiguredDriverPath`,
//! and the decisions of `So6120NativeAcquisition.PinDriverFile`.
//!
//! The reviewed InpOut driver is admitted as raw port access, by its exact
//! file: `%windir%\System32\Drivers\inpoutx64.sys`, configured as the
//! `inpoutx64` service's `ImagePath`, a running kernel driver whose DOS
//! device is `\Device\inpoutx64`, and exactly 15008 bytes with the reviewed
//! SHA-256. This is raw hardware admission, not the installed-driver API
//! compatibility policy (AGENTS.md rule 6 and "API-based driver
//! compatibility"): an updated InpOut build is refused until it is reviewed.
//!
//! Path and digest text compare as managed's `OrdinalIgnoreCase` for ASCII
//! letters only. A non-ASCII case variant that managed would accept is
//! refused here, which is stricter and never admits more.

use super::SourceError;
use sha2::{Digest, Sha256};
use std::string::String;

/// Managed `DriverName`: the SCM service and DOS device name.
pub const DRIVER_NAME: &str = "inpoutx64";
/// Managed `DriverRelativePath`, under the Windows directory.
pub const DRIVER_RELATIVE_PATH: &str = r"System32\Drivers\inpoutx64.sys";
/// Managed `DriverTarget`: the DOS device's NT target.
pub const DRIVER_TARGET: &str = r"\Device\inpoutx64";
/// The `HKLM` service key whose `ImagePath` names the configured driver.
pub const DRIVER_SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\inpoutx64";
/// Managed `ServiceType.KernelDriver`.
pub const SERVICE_KERNEL_DRIVER: u32 = 1;
/// Managed `ServiceControllerStatus.Running`.
pub const SERVICE_RUNNING: u32 = 4;

/// A reviewed driver file: its exact length and uppercase SHA-256.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DriverReview {
    pub bytes: u64,
    pub sha256: &'static str,
}

/// Managed `DriverBytes` and `DriverHash`: the reviewed InpOut x64 driver.
pub const INPOUT_DRIVER: DriverReview = DriverReview {
    bytes: 15008,
    sha256: "F8965FDCE668692C3785AFA3559159F9A18287BC0D53ABB21902895A8ECF221B",
};

/// The SCM state of the driver service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServiceState {
    /// `SERVICE_STATUS.dwServiceType`.
    pub service_type: u32,
    /// `SERVICE_STATUS.dwCurrentState`.
    pub status: u32,
}

/// A measured driver file: its length and, when that equals the reviewed
/// length, its uppercase SHA-256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriverContent {
    pub bytes: u64,
    pub sha256: Option<String>,
}

/// A driver file pin the owner already holds (managed's `FileStream
/// driverPin`): opened share-read, so it cannot be written or replaced.
pub trait HeldDriver {
    /// The pin's handle is still open.
    fn is_held(&self) -> bool;
    /// The path the pin was opened by.
    fn path(&self) -> &str;
    /// The held file's current length.
    fn bytes(&self) -> Result<u64, SourceError>;
}

/// The reads the Driver stage performs.
pub trait DriverSource {
    /// The Windows directory (managed `SpecialFolder.Windows`).
    fn windows_directory(&self) -> Result<String, SourceError>;
    /// The service key's `ImagePath` as a string, unexpanded; `None` when it
    /// is missing or not a string.
    fn configured_image_path(&self) -> Result<Option<String>, SourceError>;
    /// The `inpoutx64` service's SCM type and status. A missing service is
    /// an error.
    fn service(&self) -> Result<ServiceState, SourceError>;
    /// Whether the file's own attributes carry `FILE_ATTRIBUTE_REPARSE_POINT`.
    /// A missing file is an error.
    fn is_reparse_point(&self, path: &str) -> Result<bool, SourceError>;
    /// Opens the file share-read and measures it; the digest is computed
    /// only at the reviewed length.
    fn content(&self, path: &str) -> Result<DriverContent, SourceError>;
    /// The `inpoutx64` DOS device's first target, if it has one.
    fn dos_target(&self) -> Option<String>;
}

/// Managed `So6120DriverMetadata`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DriverMetadata {
    pub windows_directory: String,
    pub configured_path: String,
    /// The expected path, present only when it is the configured image and
    /// not a reparse point.
    pub file_path: Option<String>,
    pub service: ServiceState,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
    pub dos_target: Option<String>,
}

/// .NET `Path.IsPathFullyQualified` on Windows: a drive with a separator
/// (`C:\`), or two leading separators (`\\server`, `\\?\`, `\\.\`).
pub fn is_path_fully_qualified(path: &str) -> bool {
    let separator = |byte: u8| byte == b'\\' || byte == b'/';
    match path.as_bytes() {
        [first, second, ..] if separator(*first) => *second == b'?' || separator(*second),
        [drive, b':', third, ..] => drive.is_ascii_alphabetic() && separator(*third),
        _ => false,
    }
}

/// .NET `Path.Combine(directory, DRIVER_RELATIVE_PATH)`.
pub fn expected_driver_path(windows_directory: &str) -> String {
    if windows_directory.is_empty() {
        return DRIVER_RELATIVE_PATH.into();
    }
    let separated = windows_directory.ends_with(['\\', '/']);
    std::format!(
        "{windows_directory}{}{DRIVER_RELATIVE_PATH}",
        if separated { "" } else { "\\" }
    )
}

fn same(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

/// Managed `IsConfiguredDriverPath`: the expected path, or the relative,
/// `\SystemRoot\` or `%SystemRoot%\` forms of the reviewed image path.
pub fn is_configured_driver_path(path: &str, expected: &str) -> bool {
    let under = |root: &str| same(path, &std::format!("{root}{DRIVER_RELATIVE_PATH}"));
    same(path, expected)
        || same(path, DRIVER_RELATIVE_PATH)
        || under(r"\SystemRoot\")
        || under(r"%SystemRoot%\")
}

/// Managed `MatchesDriver`: the configured, running kernel driver at the
/// expected path, with the reviewed length, digest and DOS target.
pub fn matches_driver(driver: &DriverMetadata) -> bool {
    let expected = expected_driver_path(&driver.windows_directory);
    is_path_fully_qualified(&driver.windows_directory)
        && driver
            .file_path
            .as_deref()
            .is_some_and(|path| same(path, &expected))
        && is_configured_driver_path(&driver.configured_path, &expected)
        && driver.service.service_type == SERVICE_KERNEL_DRIVER
        && driver.service.status == SERVICE_RUNNING
        && driver.bytes == Some(INPOUT_DRIVER.bytes)
        && driver
            .sha256
            .as_deref()
            .is_some_and(|sha256| same(sha256, INPOUT_DRIVER.sha256))
        && driver
            .dos_target
            .as_deref()
            .is_some_and(|target| same(target, DRIVER_TARGET))
}

/// Managed `ReadDriverMetadata`. With `pin`, the held file supplies the
/// length and its earlier reviewed digest; the file is not hashed again.
pub fn read_metadata(
    source: &dyn DriverSource,
    pin: Option<&dyn HeldDriver>,
) -> Result<DriverMetadata, SourceError> {
    let windows_directory = source.windows_directory()?;
    if !is_path_fully_qualified(&windows_directory) {
        return Err(SourceError::IO);
    }
    let expected = expected_driver_path(&windows_directory);
    let configured_path = source.configured_image_path()?.unwrap_or_default();
    let service = source.service()?;
    if !is_configured_driver_path(&configured_path, &expected)
        || source.is_reparse_point(&expected)?
    {
        return Ok(DriverMetadata {
            windows_directory,
            configured_path,
            file_path: None,
            service,
            bytes: None,
            sha256: None,
            dos_target: None,
        });
    }
    let (bytes, sha256) = match pin {
        Some(pin) => {
            // Only the reviewed acquisition supplies a live pin; its
            // share-read open prevents writes and path replacement.
            if !pin.is_held() || !same(pin.path(), &expected) {
                return Err(SourceError::IO);
            }
            let bytes = pin.bytes()?;
            (
                bytes,
                (bytes == INPOUT_DRIVER.bytes).then(|| INPOUT_DRIVER.sha256.into()),
            )
        }
        None => {
            let content = source.content(&expected)?;
            let sha256 = content
                .sha256
                .filter(|_| content.bytes == INPOUT_DRIVER.bytes);
            (content.bytes, sha256)
        }
    };
    Ok(DriverMetadata {
        windows_directory,
        configured_path,
        file_path: Some(expected),
        service,
        bytes: Some(bytes),
        sha256,
        dos_target: source.dos_target(),
    })
}

// ------------------------------------------------------------------- pin

/// Why `PinDriverFile` refused, with managed's message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinRefusal {
    /// The Windows directory is not fully qualified, the admitted metadata
    /// names another file, or a path component is a reparse point.
    PathUnavailable,
    /// The held file's length or digest is not the reviewed driver's.
    ContentDiffers,
}

impl PinRefusal {
    /// Managed's `InvalidOperationException` message.
    pub const fn message(self) -> &'static str {
        match self {
            Self::PathUnavailable => "The reviewed InpOut disk path is unavailable.",
            Self::ContentDiffers => "The locked InpOut disk file differs from the reviewed driver.",
        }
    }
}

/// `PinDriverFile`'s path rule: the expected path under a fully qualified
/// Windows directory, and the one the admitted metadata named.
pub fn pin_path(
    windows_directory: &str,
    metadata_file_path: Option<&str>,
) -> Result<String, PinRefusal> {
    let expected = expected_driver_path(windows_directory);
    if is_path_fully_qualified(&expected)
        && metadata_file_path.is_some_and(|path| same(path, &expected))
    {
        Ok(expected)
    } else {
        Err(PinRefusal::PathUnavailable)
    }
}

/// `PinDriverFile`'s content rule over the held file: the reviewed length,
/// then the reviewed digest of exactly those bytes.
pub fn pin_content(review: &DriverReview, bytes: u64, content: &[u8]) -> Result<(), PinRefusal> {
    if bytes == review.bytes
        && u64::try_from(content.len()).is_ok_and(|length| length == review.bytes)
        && sha256_hex(content) == review.sha256
    {
        Ok(())
    } else {
        Err(PinRefusal::ContentDiffers)
    }
}

/// Uppercase hex SHA-256, as managed's `Convert.ToHexString`.
pub fn sha256_hex(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| std::format!("{byte:02X}"))
        .collect()
}
