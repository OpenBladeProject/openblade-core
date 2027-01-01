//! The base-audio diagnostic's Windows reads: managed
//! `WindowsThxBaseAudioAdmission.ReadInventory`, `ResolveStoreInf`,
//! `VerifyPinnedPackage` and `VerifyInbox`, and the dispatcher's default
//! sensitive tokens. Every call reads only: the device inventory, the driver
//! store, the bound package files and their catalogs, and the Windows
//! servicing catalogs. None installs, binds or changes anything.
use super::super::super::base_audio::{
    self, Failure, Host, MAXIMUM_DEVICES, Node, Proof, Recipe, RecipeFile, compare_ignoring_case,
    matches_install_root, starts_with_any,
};
use super::super::{Fault, Profile, eq_ci};
use super::host::exact_host_profile;
use super::{
    DeviceSet, MAXIMUM_PROPERTY, STRING, STRING_LIST, devnode_property, hardware_ids, terminated,
};
use crate::driver_trust::{
    paths,
    windows::base_audio::{
        CatalogFault, open_shared, sha256_hex, verify_catalog_members_unpinned,
        verify_servicing_member,
    },
};
use crate::service_install_identity::known_folder;
use openblade_domain::ordinal_case::{
    ends_with_ordinal_ignoring_case, starts_with_ordinal_ignoring_case,
};
use std::{io, path::Path, ptr::null};
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_Status, CR_SUCCESS, SetupGetInfDriverStoreLocationW,
            },
            Properties::{
                DEVPKEY_Device_Class, DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_DriverInfPath,
                DEVPKEY_Device_DriverInfSection, DEVPKEY_Device_DriverProvider,
                DEVPKEY_Device_DriverVersion, DEVPKEY_Device_HardwareIds, DEVPKEY_Device_Parent,
                DEVPKEY_Device_Service,
            },
        },
        Foundation::{DEVPROPKEY, GetLastError},
        System::WindowsProgramming::{GetComputerNameW, GetUserNameW},
        UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_System, FOLDERID_Windows},
    },
    core::GUID,
};

/// Managed `SetupGetInfDriverStoreLocation`'s buffer, in UTF-16 units.
const STORE_LOCATION_BUFFER: usize = 260;

/// The Windows host of one base-audio capture.
struct Windows;

/// Managed `ReadBaseAudioDiagnostics` over `CaptureBaseAudioForDiagnostics`
/// and `RedactDefault`.
pub(in crate::session_native::thx_audio) fn proof() -> Option<Proof> {
    base_audio::diagnostic_proof(
        base_audio::capture_for_diagnostics(&Windows),
        &sensitive_tokens(),
    )
}

/// An admission observation's exception, by its managed type.
fn failure(fault: Fault) -> Failure {
    match fault {
        Fault::Win32(code) => Failure::win32(code),
        Fault::Cryptographic(message) => Failure::cryptographic(message),
        Fault::Other(type_name) => Failure::new(type_name, type_name),
    }
}

/// A file or path error: .NET's exception for its Windows error, or an
/// `IOException`.
fn file_failure(error: &io::Error) -> Failure {
    match error.raw_os_error() {
        Some(code) => Failure::file_error(code as u32),
        None => Failure::new("IOException", error.to_string()),
    }
}

fn catalog_failure(fault: CatalogFault) -> Failure {
    match fault {
        CatalogFault::File(error) => file_failure(&error),
        CatalogFault::Windows(code) => Failure::win32(code),
        CatalogFault::Untrusted(message) => Failure::cryptographic(message),
        CatalogFault::Invalid(message) => Failure::invalid_data(message),
    }
}

fn folder(id: &GUID) -> Result<String, Failure> {
    known_folder(id)
        .map_err(|error| file_failure(&error))?
        .into_os_string()
        .into_string()
        .map_err(|_| Failure::invalid_data("A Windows folder is not valid Unicode."))
}

/// `UnicodeEncoding(throwOnInvalidBytes: true)`: unpaired surrogates raise
/// `DecoderFallbackException`.
fn utf16(value: &[u8]) -> Result<Vec<u16>, Failure> {
    let units: Vec<u16> = value
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    if char::decode_utf16(units.iter().copied()).any(|unit| unit.is_err()) {
        return Err(Failure::new(
            "DecoderFallbackException",
            "Unable to translate Unicode character.",
        ));
    }
    Ok(units)
}

/// Managed `ReadString`.
fn string(node: u32, key: &DEVPROPKEY) -> Result<String, Failure> {
    let (kind, value) = devnode_property(node, key).map_err(failure)?;
    if kind == 0 {
        return Ok(String::new());
    }
    if kind != STRING || value.len() < 2 || !value.len().is_multiple_of(2) {
        return Err(Failure::invalid_data("Invalid device string."));
    }
    terminated(&utf16(&value)?)
        .map_err(|_| Failure::invalid_data("Invalid native identity string."))
}

/// Managed `ReadList`: an absent value is empty, and so is the single NUL
/// Windows returns for an empty compatible-ID list (`ParseCompatibleIds`).
fn list(node: u32, key: &DEVPROPKEY, compatible: bool) -> Result<Vec<String>, Failure> {
    let (kind, value) = devnode_property(node, key).map_err(failure)?;
    if kind == 0 || (compatible && kind == STRING_LIST && value == [0, 0]) {
        return Ok(Vec::new());
    }
    if kind != STRING_LIST
        || value.len() < 4
        || value.len() > MAXIMUM_PROPERTY
        || !value.len().is_multiple_of(2)
    {
        return Err(Failure::invalid_data(
            "Invalid device HardwareIds metadata.",
        ));
    }
    utf16(&value)?;
    hardware_ids(&value, kind).map_err(failure)
}

/// Managed `EnsureNoReparsePoints` and path errors.
fn ensure_plain(path: &str) -> Result<(), Failure> {
    paths::ensure_no_reparse_points(path, |component| {
        use std::os::windows::fs::MetadataExt;
        Ok(std::fs::symlink_metadata(component)?.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0)
    })
    .map_err(|error| file_failure(&error))
}

/// Managed `ResolveStoreInf`: a published INF's bound copy in the driver
/// store.
fn resolve_store_inf(published: &str) -> Result<String, Failure> {
    if paths::file_name(published) != published
        || !ends_with_ordinal_ignoring_case(published, ".inf")
    {
        return Err(Failure::invalid_data("Invalid published INF name."));
    }
    let windows = folder(&FOLDERID_Windows)?;
    let inf = paths::combine(&paths::combine(&windows, "INF"), published);
    let name: Vec<u16> = inf.encode_utf16().chain([0]).collect();
    let mut buffer = [0u16; STORE_LOCATION_BUFFER];
    let mut required = 0;
    // SAFETY: The name is terminated, no platform or locale is passed, and
    // the buffer has the advertised capacity.
    if unsafe {
        SetupGetInfDriverStoreLocationW(
            name.as_ptr(),
            null(),
            null(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &mut required,
        )
    } == 0
    {
        // SAFETY: Reads this thread's last-error value.
        return Err(Failure::win32(unsafe { GetLastError() }));
    }
    let path = buffer
        .get(..required as usize)
        .filter(|units| units.len() >= 2)
        .ok_or(())
        .and_then(|units| terminated(units).map_err(drop))
        .map_err(|()| Failure::invalid_data("Invalid native identity string."))?;
    let store = paths::combine(
        &paths::combine(&folder(&FOLDERID_System)?, "DriverStore"),
        "FileRepository",
    ) + "\\";
    if !paths::full_path(&path).is_some_and(|full| starts_with_ordinal_ignoring_case(&full, &store))
    {
        return Err(Failure::invalid_data(
            "The bound INF is outside the Windows driver store.",
        ));
    }
    ensure_plain(&path)?;
    Ok(path)
}

/// `Path.GetDirectoryName` of a bound file's full path.
fn directory(path: &str) -> Result<&str, Failure> {
    paths::parent(path).ok_or_else(|| Failure::new("ArgumentNullException", "path2"))
}

fn user_name() -> Option<String> {
    let mut buffer = [0u16; 257];
    let mut length = buffer.len() as u32;
    // SAFETY: The buffer holds `length` UTF-16 units.
    (unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut length) } != 0).then(|| text(&buffer))
}

fn machine_name() -> Option<String> {
    let mut buffer = [0u16; 32];
    let mut length = buffer.len() as u32;
    // SAFETY: The buffer holds `length` UTF-16 units.
    (unsafe { GetComputerNameW(buffer.as_mut_ptr(), &mut length) } != 0).then(|| text(&buffer))
}

fn text(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `UserModeDiagnosticTextRedactor.CreateDefaultSensitiveTokens`: the user
/// and machine names, the current directory, this image's directory, the
/// profile and the local application data folder. A token that cannot be
/// read is skipped; `redact_text` drops blank and repeated ones.
fn sensitive_tokens() -> Vec<String> {
    let mut tokens = Vec::new();
    tokens.extend(user_name());
    tokens.extend(machine_name());
    tokens.extend(std::env::current_dir().ok().as_deref().map(path_text));
    tokens.extend(
        std::env::current_exe()
            .ok()
            .and_then(|image| image.parent().map(path_text))
            .map(|directory| directory.trim_end_matches(['\\', '/']).to_owned()),
    );
    tokens.extend(
        known_folder(&FOLDERID_Profile)
            .ok()
            .as_deref()
            .map(path_text),
    );
    tokens.extend(
        known_folder(&FOLDERID_LocalAppData)
            .ok()
            .as_deref()
            .map(path_text),
    );
    tokens
}

impl Host for Windows {
    fn exact_host_profile(&self) -> Result<Option<&'static Profile>, Failure> {
        exact_host_profile().map_err(failure)
    }

    fn inventory(&self, profile: &Profile) -> Result<Vec<Node>, Failure> {
        let devices = DeviceSet::present().map_err(failure)?;
        let recipe = base_audio::for_model(profile.model_number)?;
        let mut result = Vec::new();
        for index in 0..MAXIMUM_DEVICES as u32 {
            let Some(device) = devices.device(index).map_err(failure)? else {
                return Ok(result);
            };
            let id = devices.instance_id(&device).map_err(failure)?;
            if !starts_with_any(&id, &[r"PCI\", r"HDAUDIO\", r"INTELAUDIO\", r"SOUNDWIRE\"]) {
                if starts_with_ordinal_ignoring_case(&id, r"USB\VID_1532&") {
                    result.push(Node {
                        id,
                        ..Node::default()
                    });
                }
                continue;
            }
            let node = device.DevInst;
            let hardware_ids = list(node, &DEVPKEY_Device_HardwareIds, false)?;
            let compatible_ids = list(node, &DEVPKEY_Device_CompatibleIds, true)?;
            let mut candidate = Node {
                id,
                hardware_ids,
                compatible_ids,
                ..Node::default()
            };
            // Only root matches and the Intel audio descendants can affect
            // the evaluation.
            if starts_with_any(&candidate.id, &[r"PCI\", r"HDAUDIO\"])
                && !matches_install_root(&candidate, &recipe.root_hardware_ids)
            {
                continue;
            }
            // SAFETY: The outputs are writable and the devnode is present.
            if unsafe {
                CM_Get_DevNode_Status(&mut candidate.status, &mut candidate.problem, node, 0)
            } != CR_SUCCESS
            {
                return Err(Failure::invalid_data("Device status was not readable."));
            }
            candidate.published_inf = string(node, &DEVPKEY_Device_DriverInfPath)?;
            candidate.parent = string(node, &DEVPKEY_Device_Parent)?;
            if candidate.parent.is_empty() {
                return Err(Failure::invalid_data("Audio node parent was not readable."));
            }
            if !candidate.published_inf.is_empty() {
                candidate.store_inf = resolve_store_inf(&candidate.published_inf)?;
            }
            candidate.section = string(node, &DEVPKEY_Device_DriverInfSection)?;
            candidate.provider = string(node, &DEVPKEY_Device_DriverProvider)?;
            candidate.version = string(node, &DEVPKEY_Device_DriverVersion)?;
            candidate.service = string(node, &DEVPKEY_Device_Service)?;
            candidate.class = string(node, &DEVPKEY_Device_Class)?;
            result.push(candidate);
        }
        Err(Failure::invalid_data(
            "The device inventory exceeded its bound.",
        ))
    }

    fn verify_pinned(&self, node: &Node, recipe: &Recipe) -> Result<String, Failure> {
        let original = paths::file_name(&node.store_inf);
        let mut packages = recipe
            .packages
            .iter()
            .filter(|package| eq_ci(&package.inf_name, original));
        let (Some(package), None) = (packages.next(), packages.next()) else {
            return Err(Failure::new(
                "InvalidOperationException",
                "Sequence contains no matching element",
            ));
        };
        let root = directory(&node.store_inf)?;
        let mut files: Vec<&RecipeFile> = Vec::new();
        for file in package.files.iter().chain(
            recipe
                .files
                .iter()
                .filter(|file| eq_ci(&file.name, &package.catalog_file)),
        ) {
            if !files.iter().any(|known| eq_ci(&known.name, &file.name)) {
                files.push(file);
            }
        }
        // Each member stays open, sharing only reads, until the catalog
        // check below is done.
        let mut held = Vec::with_capacity(files.len());
        for file in &files {
            let path = paths::combine(root, &file.name);
            let mut handle = open_shared(&path).map_err(catalog_failure)?;
            let length = handle
                .metadata()
                .map_err(|error| file_failure(&error))?
                .len();
            if length != file.length
                || !eq_ci(
                    &sha256_hex(&mut handle).map_err(catalog_failure)?,
                    &file.sha256,
                )
            {
                return Err(Failure::invalid_data(format!(
                    "Bound member {} differs from its reviewed hash.",
                    file.name
                )));
            }
            held.push(handle);
        }
        let members: Vec<String> = package
            .files
            .iter()
            .filter(|file| !eq_ci(&file.name, &package.catalog_file))
            .map(|file| paths::combine(root, &file.name))
            .collect();
        verify_catalog_members_unpinned(&paths::combine(root, &package.catalog_file), &members)
            .map_err(catalog_failure)?;
        drop(held);
        files.sort_by(|left, right| compare_ignoring_case(&left.name, &right.name));
        let identities: Vec<String> = files
            .iter()
            .map(|file| format!("{}:{}", file.name, file.sha256))
            .collect();
        Ok(format!("{original}={}", identities.join(",")))
    }

    fn verify_inbox(&self, inf: &str, sys: &str, bound_store_inf: &str) -> Result<String, Failure> {
        let store_inf = if bound_store_inf.is_empty() {
            resolve_store_inf(inf)?
        } else {
            bound_store_inf.to_owned()
        };
        if !eq_ci(paths::file_name(&store_inf), inf) {
            return Err(Failure::invalid_data("Unexpected inbox original INF."));
        }
        let root = directory(&store_inf)?;
        let catroot = paths::combine(&folder(&FOLDERID_System)?, "CatRoot") + "\\";
        let verify = |path: &str| verify_servicing_member(path, &catroot).map_err(catalog_failure);
        Ok(format!(
            "{},{}",
            verify(&store_inf)?,
            verify(&paths::combine(root, sys))?
        ))
    }
}
