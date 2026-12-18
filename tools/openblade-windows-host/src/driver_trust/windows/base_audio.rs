//! The catalog trust the THX base-audio diagnostic needs
//! (`session_native::thx_audio::base_audio`), as managed checks it:
//! `RazerDriverPackageTrust.VerifyCatalogMembers(..., cacheOnly: true)` for a
//! bound package and `WindowsInboxAudioTrust.VerifyFile` for an inbox member.
//! Both are read-only.
//!
//! A bound package's catalog is checked for Windows trust without a
//! publisher decision, as managed checks it: every catalog and member file
//! is already pinned by length and SHA-256 in the reviewed recipe before this
//! runs. `verify_catalog_members` and its publisher pins are unchanged for
//! every other caller. An inbox member's servicing catalog must be signed by
//! Microsoft Windows, as managed requires.
//!
//! Failures keep managed's exception kinds ([`CatalogFault`]), because the
//! diagnostic names the exception type.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr::null,
};

use openblade_domain::ordinal_case::starts_with_ordinal_ignoring_case;
use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Security::{
        Cryptography::Catalog::{
            CATALOG_INFO, CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2,
            CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
            CryptCATCatalogInfoFromContext,
        },
        WinTrust::{
            DRIVER_ACTION_VERIFY, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA_0,
            WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
        },
    },
    Storage::FileSystem::FILE_SHARE_READ,
};

use super::{
    CatalogAdmin, LockedFile, ensure_no_reparse_points, verify_catalog_member, verify_object,
    verify_signed_file, wide,
};
use crate::driver_trust::{matches_publisher, paths};

/// The publisher of a Windows servicing catalog.
const MICROSOFT_WINDOWS_PUBLISHER: &str =
    "CN=Microsoft Windows, O=Microsoft Corporation, L=Redmond, S=Washington, C=US";
/// Managed `WindowsInboxAudioTrust`'s member size bound.
const MAXIMUM_INBOX_MEMBER: u64 = 64 * 1024 * 1024;
/// Managed's enumeration bound over the catalogs holding one hash.
const MAXIMUM_CATALOGS: usize = 64;

/// A managed exception of these checks, by kind.
#[derive(Debug)]
pub(crate) enum CatalogFault {
    /// A path, reparse or open failure: managed's `IOException` family,
    /// from the Windows error when there is one.
    File(io::Error),
    /// `Win32Exception` with its Windows error.
    Windows(u32),
    /// `CryptographicException` with its message.
    Untrusted(String),
    /// `InvalidDataException` with its message.
    Invalid(String),
}

fn file_fault(error: io::Error) -> CatalogFault {
    CatalogFault::File(error)
}

fn last_windows_error() -> CatalogFault {
    CatalogFault::Windows(io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32)
}

/// Managed `EnsureNoReparsePoints`, then a read handle that shares reads
/// only.
pub(crate) fn open_shared(path: &str) -> Result<File, CatalogFault> {
    ensure_no_reparse_points(path).map_err(file_fault)?;
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(file_fault)
}

/// The SHA-256 of an open file's content from its start, in upper-case hex.
pub(crate) fn sha256_hex(file: &mut File) -> Result<String, CatalogFault> {
    file.seek(SeekFrom::Start(0)).map_err(file_fault)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(file_fault)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect())
}

fn locked(path: &str, file: File) -> Result<LockedFile, CatalogFault> {
    let length = file.metadata().map_err(file_fault)?.len();
    Ok(LockedFile {
        path: path.to_owned(),
        file,
        length,
    })
}

/// Managed `VerifyCatalogTrust`: the catalog's Windows trust, whoever
/// signed it.
fn verify_catalog_trust(catalog: &LockedFile) -> Result<(), CatalogFault> {
    let path = wide(&catalog.path);
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: catalog.file.as_raw_handle(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let (status, _) = verify_object(
        WTD_CHOICE_FILE,
        WINTRUST_DATA_0 { pFile: &mut info },
        WINTRUST_ACTION_GENERIC_VERIFY_V2,
        false,
        "driver catalog",
    )
    .map_err(|error| CatalogFault::Untrusted(error.to_string()))?;
    rejected(status)
}

fn rejected(status: i32) -> Result<(), CatalogFault> {
    if status == 0 {
        Ok(())
    } else {
        Err(CatalogFault::Untrusted(format!(
            "Windows rejected driver package trust (0x{:08X}).",
            status as u32
        )))
    }
}

/// Managed `VerifyMember` with SHA-256: the member's membership in the
/// catalog. A Windows API failure is a `Win32Exception`; a hash Windows
/// cannot size is a `CryptographicException`.
fn verify_member(catalog: &str, member: &str) -> Result<(), CatalogFault> {
    let file = open_shared(member)?;
    let member = locked(member, file)?;
    let status = verify_catalog_member(catalog, &member, "SHA256").map_err(|error| match error
        .raw_os_error()
    {
        Some(code) => CatalogFault::Windows(code as u32),
        None => CatalogFault::Untrusted(error.to_string()),
    })?;
    rejected(status)
}

/// Managed `RazerDriverPackageTrust.VerifyCatalogMembers(root, catalog,
/// members, cacheOnly: true)` over full paths: the catalog's Windows trust,
/// then each member's SHA-256 membership, in order.
pub(crate) fn verify_catalog_members_unpinned(
    catalog: &str,
    members: &[String],
) -> Result<(), CatalogFault> {
    let file = open_shared(catalog)?;
    let catalog_file = locked(catalog, file)?;
    verify_catalog_trust(&catalog_file)?;
    for member in members {
        verify_member(catalog, member)?;
    }
    Ok(())
}

struct CatalogContext<'a> {
    admin: &'a CatalogAdmin,
    handle: isize,
}

impl Drop for CatalogContext<'_> {
    fn drop(&mut self) {
        if self.handle != 0 {
            // SAFETY: The context came from CryptCATAdminEnumCatalogFromHash
            // on this admin context and was not released.
            unsafe { CryptCATAdminReleaseCatalogContext(self.admin.0, self.handle, 0) };
        }
    }
}

/// Managed `WindowsInboxAudioTrust.VerifyFile`: the member's `name:SHA256`
/// once a Microsoft Windows servicing catalog under `catroot` that Windows
/// trusts lists it. Another catalog's cryptographic rejection moves on to
/// the next; any other failure ends the check.
pub(crate) fn verify_servicing_member(path: &str, catroot: &str) -> Result<String, CatalogFault> {
    let mut file = open_shared(path)?;
    let length = file.metadata().map_err(file_fault)?.len();
    if !(1..=MAXIMUM_INBOX_MEMBER).contains(&length) {
        return Err(CatalogFault::Invalid(
            "Unexpected inbox audio member size.".into(),
        ));
    }
    let identity = format!("{}:{}", paths::file_name(path), sha256_hex(&mut file)?);
    let mut admin = 0;
    let algorithm = wide("SHA256");
    // SAFETY: The subsystem and algorithm are valid and no policy is passed.
    if unsafe {
        CryptCATAdminAcquireContext2(
            &mut admin,
            &DRIVER_ACTION_VERIFY,
            algorithm.as_ptr(),
            null(),
            0,
        )
    } == 0
    {
        return Err(last_windows_error());
    }
    let admin = CatalogAdmin(admin);
    let mut hash = [0u8; 32];
    let mut hash_length = hash.len() as u32;
    // SAFETY: The buffer has the advertised size.
    if unsafe {
        CryptCATAdminCalcHashFromFileHandle2(
            admin.0,
            file.as_raw_handle(),
            &mut hash_length,
            hash.as_mut_ptr(),
            0,
        )
    } == 0
        || hash_length as usize != hash.len()
    {
        return Err(CatalogFault::Untrusted(
            "Windows could not hash the inbox audio member.".into(),
        ));
    }
    let mut context = CatalogContext {
        admin: &admin,
        handle: 0,
    };
    for _ in 0..MAXIMUM_CATALOGS {
        // Advancing the enumeration releases the previous context.
        // SAFETY: The hash buffer has the given length and the previous
        // context belongs to this admin context.
        context.handle = unsafe {
            CryptCATAdminEnumCatalogFromHash(
                admin.0,
                hash.as_ptr(),
                hash_length,
                0,
                &mut context.handle,
            )
        };
        if context.handle == 0 {
            break;
        }
        let mut info = CATALOG_INFO {
            cbStruct: size_of::<CATALOG_INFO>() as u32,
            wszCatalogFile: [0; 260],
        };
        // SAFETY: The context is current and the record's size is set.
        if unsafe { CryptCATCatalogInfoFromContext(context.handle, &mut info, 0) } == 0 {
            return Err(last_windows_error());
        }
        let end = info
            .wszCatalogFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(info.wszCatalogFile.len());
        let catalog = String::from_utf16_lossy(&info.wszCatalogFile[..end]);
        let under_catroot = paths::full_path(&catalog)
            .is_some_and(|full| starts_with_ordinal_ignoring_case(&full, catroot));
        if !under_catroot {
            continue;
        }
        let catalog_file = open_shared(&catalog)?;
        let catalog_file = locked(&catalog, catalog_file)?;
        let trusted = verify_signed_file(&catalog_file, "servicing catalog")
            .map_err(|error| CatalogFault::Untrusted(error.to_string()))
            .and_then(|subject| {
                if matches_publisher(&subject, &[MICROSOFT_WINDOWS_PUBLISHER]) {
                    Ok(())
                } else {
                    Err(CatalogFault::Untrusted(
                        "The servicing catalog publisher is not Microsoft Windows.".into(),
                    ))
                }
            })
            .and_then(|()| verify_catalog_members_unpinned(&catalog, &[path.to_owned()]));
        match trusted {
            Ok(()) => return Ok(identity),
            // Another current servicing catalog may be usable.
            Err(CatalogFault::Untrusted(_)) => {}
            Err(fault) => return Err(fault),
        }
    }
    Err(CatalogFault::Untrusted(
        "No trusted Microsoft Windows servicing catalog contains this inbox audio member.".into(),
    ))
}
