//! The Fan Stop guardian's protected storage under machine data
//! (`<ProgramData>\OpenBlade`): the reservation store `FanStopGuardian`
//! that the Service inspects at start and the guardian's run roots below
//! it (managed `FanStopGuardianStore`), and the developer attempt marker
//! (managed `So6120ServiceDutyPlatform.VerifyDeveloperAttempt`).
//!
//! Managed `FanStopGuardianTransport.VerifyProtectedPath` refuses a reparse
//! point on the path, an untrusted owner and an untrusted principal's
//! mutation right. Here machine data is pinned from its drive down through
//! the shared protected-path helpers, the root takes the policy every
//! installed record under it takes and its ancestors the plain directory
//! policies, and every directory below it is opened relative to its pinned
//! parent without following a reparse point and verified as a plain disk
//! directory whose owner and DACL pass [`verify_protected_directory`].
//! Nothing on the way can be replaced between a check and the open below it.

use crate::windows_protected_path::{self as paths, Policy};
use openblade_domain::fan_stop::reservation::{
    DIRECTORY, Files, Inspect, OWNER_RESULT, OperationId,
};
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::{ffi::OsStr, fs::File, io};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    FILE_OPEN_REPARSE_POINT, FILE_WRITE_THROUGH,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, READ_CONTROL, SYNCHRONIZE,
};

/// Managed `VerifyProtectedPath`'s rule check (FanStopGuardianTransport.cs
/// 106-113): the rights no Allow rule of an untrusted principal may grant,
/// `Write | Delete | DeleteSubdirectoriesAndFiles | ChangePermissions |
/// TakeOwnership`, and the generic rights an inherit-only grant carries
/// unmapped, which map to them on the child they apply to.
const MUTATION: u32 = 0x0000_0116 // Write: WriteData, AppendData, WriteEA, WriteAttributes.
    | 0x0000_0040 // DeleteSubdirectoriesAndFiles.
    | 0x0001_0000 // Delete.
    | 0x0004_0000 // ChangePermissions.
    | 0x0008_0000 // TakeOwnership.
    | 0x1000_0000 // GENERIC_ALL.
    | 0x4000_0000; // GENERIC_WRITE.
/// Managed's trusted principals: SYSTEM, Administrators, TrustedInstaller.
const TRUSTED: [&[u8]; 3] = [
    paths::SYSTEM,
    paths::ADMINISTRATORS,
    paths::TRUSTED_INSTALLER,
];

/// Which Allow rules a check reads.
#[cfg_attr(
    not(any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )),
    allow(
        dead_code,
        reason = "only the guardian and its client verify the guardian image"
    )
)]
#[derive(Clone, Copy, Eq, PartialEq)]
enum Rules {
    /// Explicit, inherited and inherit-only rules alike: the store's rule.
    All,
    /// Only rules that apply to the object itself, since an inherit-only
    /// rule grants nothing on it: the installed image's rule.
    Effective,
}

/// Whether the self-relative `descriptor`'s DACL grants no untrusted
/// principal a mutation right (`MUTATION`) through `rules`. `None`, which
/// refuses too, for a descriptor it cannot parse.
fn no_untrusted_mutation(descriptor: &[u8], rules: Rules) -> Option<bool> {
    // SE_SELF_RELATIVE and SE_DACL_PRESENT.
    if paths::word(descriptor, 2)? & 0x8004 != 0x8004 {
        return None;
    }
    let acl = descriptor.get(usize::try_from(paths::dword(descriptor, 16)?).ok()?..)?;
    let acl = acl.get(..usize::from(paths::word(acl, 2)?))?;
    let mut aces = acl.get(8..)?;
    for _ in 0..paths::word(acl, 4)? {
        let length = usize::from(paths::word(aces, 2)?);
        let ace = aces.get(..length)?;
        let trustee = ace.get(8..)?;
        let trustee = trustee.get(..8 + 4 * usize::from(*trustee.get(1)?))?;
        let applies = rules == Rules::All || *ace.get(1)? & paths::INHERIT_ONLY_ACE == 0;
        // ACCESS_ALLOWED_ACE_TYPE; the directory policy refuses every other
        // kind but a deny.
        if applies
            && *ace.first()? == 0
            && paths::dword(ace, 4)? & MUTATION != 0
            && !TRUSTED.contains(&trustee)
        {
            return Some(false);
        }
        aces = aces.get(length..)?;
    }
    Some(true)
}

/// The store's DACL rule, as managed's `GetAccessRules(true, true)` reads
/// it: explicit, inherited and inherit-only Allow rules alike. The
/// directory policy leaves an inherit-only grant to the child that inherits
/// it; this refuses it on the directory itself. Setup creates the store
/// with a protected SYSTEM and Administrators DACL, which carries no
/// template.
fn grants_no_untrusted_mutation(descriptor: &[u8]) -> Option<bool> {
    no_untrusted_mutation(descriptor, Rules::All)
}

/// A trusted owner, and no mutation right for an untrusted principal
/// through `rules`.
fn owned_by_trusted(descriptor: &[u8], rules: Rules) -> Option<bool> {
    let owner = paths::sid(paths::section(descriptor, 4)?)?;
    if !TRUSTED.contains(&owner) {
        return Some(false);
    }
    no_untrusted_mutation(descriptor, rules)
}

/// Managed's whole `VerifyProtectedPath` rule on a store file: a trusted
/// owner and the store's DACL rule.
fn trusted(descriptor: &[u8]) -> Option<bool> {
    owned_by_trusted(descriptor, Rules::All)
}

/// The same check on an installed image and its directory, over the rules
/// that apply to the object itself. Program Files carries inherit-only
/// templates such as `(A;OICIIOID;GA;;;CO)`, which grant nothing on the
/// directory and which managed accepts; an effective grant, generic rights
/// included, is refused as before. The store never takes this rule.
#[cfg_attr(
    not(any(
        feature = "service-fan-stop-guardian-host-v1",
        feature = "service-fan-stop-guardian-client-v1"
    )),
    allow(
        dead_code,
        reason = "only the guardian and its client verify the guardian image"
    )
)]
fn trusted_image(descriptor: &[u8]) -> Option<bool> {
    owned_by_trusted(descriptor, Rules::Effective)
}

/// Managed `VerifyProtectedPath(path, directory: true)` on a held handle: a
/// plain disk directory, not a reparse point, whose owner and DACL pass the
/// plain directory policy and which grants no untrusted principal a
/// mutation right.
pub(crate) fn verify_protected_directory(directory: &File) -> io::Result<()> {
    paths::directory_info(directory)?;
    paths::verify_security(directory, Policy::Directory { extra_rights: 0 })?;
    paths::verify_descriptor(directory, grants_no_untrusted_mutation)
}

/// Managed `VerifyProtectedPath(path, directory: false)` on a held store
/// file: a plain file with one link, not a reparse point, with a trusted
/// owner and the store's DACL rule.
pub(crate) fn verify_protected_file(file: &File) -> io::Result<()> {
    paths::check_regular_file(file)?;
    paths::verify_descriptor(file, trusted)
}

/// Managed `VerifyProtectedPath` on the guardian's installed image or its
/// directory: a trusted owner and no effective untrusted mutation right.
#[cfg(any(
    feature = "service-fan-stop-guardian-host-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
fn verify_trusted_image(file: &File) -> io::Result<()> {
    paths::verify_descriptor(file, trusted_image)
}

/// Managed `RequireSystem`'s identity: LocalSystem in a 64-bit process.
#[cfg(any(
    feature = "service-fan-stop-guardian-host-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
pub(crate) fn local_system(identity: &crate::windows_token::Identity) -> bool {
    cfg!(target_pointer_width = "64") && identity.sid == "S-1-5-18"
}

/// Managed `FanStopGuardianTransport.RequireSystem`: LocalSystem in a
/// 64-bit process. The Service's client and the guardian both require it.
#[cfg(any(
    feature = "service-fan-stop-guardian-host-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
pub(crate) fn require_local_system() -> io::Result<()> {
    use crate::windows_token::{Identity, process_token};
    if local_system(&Identity::read(&process_token()?)?) {
        return Ok(());
    }
    Err(paths::denied(
        "The fan guardian requires the installed LocalSystem service.",
    ))
}

/// Managed `VerifyProtectedPath` on an installed image and its directory
/// (`WindowsFanStopGuardianClient.cs` 38-39, `RetainPeer` 76, and the
/// guardian's own image and the Service's): the directory pinned from the
/// drive and verified, then the image opened below it without following a
/// reparse point, a plain file, and verified.
#[cfg(any(
    feature = "service-fan-stop-guardian-host-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
pub(crate) fn verify_installed_image(image: &std::path::Path) -> io::Result<()> {
    let local = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Guardian paths must be local absolute paths.",
        )
    };
    let parent = image.parent().ok_or_else(local)?;
    let name = image.file_name().ok_or_else(local)?;
    let (directory, _ancestors, _) = paths::pin_root(parent)?;
    verify_trusted_image(&directory)?;
    let file = paths::open_relative(
        &directory,
        name,
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    verify_trusted_image(&file)
}

/// Verifies the store file `name` below the held `directory` and reads at
/// most `limit + 1` bytes of it: managed's `VerifyProtectedPath` then
/// `FileMode.Open`, on one handle.
pub(crate) fn read_protected_file(
    directory: &File,
    name: &str,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let file = paths::open_relative(
        directory,
        OsStr::new(name),
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    verify_protected_file(&file)?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Creates the store file `name` below the held `directory` with `bytes`,
/// refusing an existing entry, and makes it durable before it returns:
/// managed's `FileMode.CreateNew` with `WriteThrough` and `Flush(true)`.
pub(crate) fn create_protected_file(directory: &File, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = paths::open_relative(
        directory,
        OsStr::new(name),
        FILE_GENERIC_WRITE,
        FILE_SHARE_READ,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_WRITE_THROUGH,
    )?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// `<ProgramData>\OpenBlade`, pinned from its drive down: the root takes
/// the policy every installed record under it takes, its parent the fixed
/// ProgramData policy and every other ancestor the ancestor policy. The
/// ancestors stay held with the root.
pub(crate) struct MachineData {
    root: File,
    _ancestors: Vec<File>,
}

impl MachineData {
    /// `<ProgramData>OpenBlade`, unverified.
    fn path() -> io::Result<PathBuf> {
        Ok(crate::service_install_identity::known_folder(
            &windows_sys::Win32::UI::Shell::FOLDERID_ProgramData,
        )?
        .join("OpenBlade"))
    }

    pub(crate) fn pin() -> io::Result<Self> {
        let (root, ancestors, _) = paths::pin_root(&Self::path()?)?;
        paths::require_ntfs(&root)?;
        paths::verify_security(&root, Policy::ROOT)?;
        for (i, parent) in ancestors.iter().enumerate() {
            paths::verify_security(
                parent,
                if i + 1 == ancestors.len() {
                    Policy::PROGRAM_DATA
                } else {
                    Policy::ANCESTOR
                },
            )?;
        }
        Ok(Self {
            root,
            _ancestors: ancestors,
        })
    }

    /// The protected directory `name` below the root, or `None` when it
    /// does not exist.
    pub(crate) fn directory(&self, name: &str) -> io::Result<Option<File>> {
        open_protected_directory(&self.root, name)
    }
}

/// The protected directory `name` below the held `parent`, or `None` when
/// it does not exist. Every other failure, a refused policy included, is
/// an error.
pub(crate) fn open_protected_directory(parent: &File, name: &str) -> io::Result<Option<File>> {
    let directory = match paths::open_directory(parent, OsStr::new(name)) {
        Ok(directory) => directory,
        Err(error) if paths::missing_leaf(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    verify_protected_directory(&directory)?;
    Ok(Some(directory))
}

/// The guardian store `<ProgramData>\OpenBlade\FanStopGuardian`, verified,
/// or `None` when it does not exist (managed `InspectStartup`'s
/// `Directory.Exists`).
pub fn open_store() -> io::Result<Option<File>> {
    MachineData::pin()?.directory(DIRECTORY)
}

/// The Service's side of the guardian store (managed `FanStopGuardianStore`
/// as `WindowsFanStopGuardianClient` uses it, `FanStopGuardianTransport.cs`
/// 157-223): the startup inspection, the reservation before a launch, its
/// completed or not-started receipt, and the owner's terminal result. The
/// schema and transitions are `openblade_domain::fan_stop::reservation`'s.
///
/// Every call pins machine data and verifies the store afresh, as managed
/// verifies each path it touches; each file is then opened relative to the
/// held store, without following a reparse point, and verified on its own
/// handle before it is read or renamed.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReservationStore;

impl ReservationStore {
    /// `<ProgramData>\OpenBlade\FanStopGuardian` as the guardian's command
    /// line names it, the only store it admits.
    pub fn path() -> io::Result<PathBuf> {
        Ok(MachineData::path()?.join(DIRECTORY))
    }

    fn open(self) -> io::Result<File> {
        open_store()?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "The guardian store does not exist.",
            )
        })
    }
}

impl Inspect for ReservationStore {
    fn verify_store(&self) -> io::Result<bool> {
        Ok(open_store()?.is_some())
    }

    /// Managed enumerates every entry and compares names ignoring case;
    /// opening the name would follow the directory's own case rule. The
    /// names looked up are ASCII, and against an ASCII name
    /// `OrdinalIgnoreCase` is ASCII case folding.
    fn contains(&self, name: &str) -> io::Result<bool> {
        let mut found = false;
        each_name(&self.open()?, |entry| {
            found |= String::from_utf16(entry).is_ok_and(|entry| entry.eq_ignore_ascii_case(name));
        })?;
        Ok(found)
    }
}

impl Files for ReservationStore {
    fn create_store(&self) -> io::Result<()> {
        let machine = MachineData::pin()?;
        let store = paths::open_relative(
            &machine.root,
            OsStr::new(DIRECTORY),
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        verify_protected_directory(&store)
    }

    fn create_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        create_protected_file(&self.open()?, name, bytes)
    }

    fn read(&self, name: &str, limit: usize) -> io::Result<Vec<u8>> {
        read_protected_file(&self.open()?, name, limit)
    }

    /// Managed `File.Move`, on the verified source's own handle: a rename
    /// within the store that refuses an existing target.
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let file = paths::open_relative(
            &self.open()?,
            OsStr::new(from),
            DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        verify_protected_file(&file)?;
        paths::rename_same_directory(&file, to, false)
    }

    fn read_owner_result(&self, operation: OperationId, limit: usize) -> io::Result<Vec<u8>> {
        let root =
            open_protected_directory(&self.open()?, &operation.compact())?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "The guardian run root does not exist.",
                )
            })?;
        read_protected_file(&root, OWNER_RESULT, limit)
    }
}

/// Calls `visit` with each entry name of the held `directory`, read through
/// that handle.
#[allow(unsafe_code)] // The handle-relative directory enumeration.
fn each_name(directory: &File, mut visit: impl FnMut(&[u16])) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        Storage::FileSystem::{
            FILE_ID_BOTH_DIR_INFO, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
            GetFileInformationByHandleEx,
        },
    };

    let short = || io::Error::new(io::ErrorKind::InvalidData, "short directory entry");
    let mut buffer = vec![0u64; 8192];
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        // SAFETY: directory owns a live directory handle; the aligned
        // allocation is writable and its exact byte capacity is supplied.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(());
            }
            return Err(error);
        }
        class = FileIdBothDirectoryInfo;
        // SAFETY: buffer owns this many initialized bytes while it is parsed.
        let bytes =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8) };
        let dword = |entry: &[u8], at: usize| {
            entry
                .get(at..at + 4)
                .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize)
                .ok_or_else(short)
        };
        let start = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
        let mut offset = 0;
        loop {
            let entry = bytes.get(offset..).ok_or_else(short)?;
            let next = dword(entry, 0)?;
            let length = dword(
                entry,
                std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength),
            )?;
            if length % 2 != 0 {
                return Err(short());
            }
            let name: Vec<u16> = entry
                .get(start..start + length)
                .ok_or_else(short)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| u16::from_le_bytes(*v))
                .collect();
            visit(&name);
            if next == 0 {
                break;
            }
            if next < start + length {
                return Err(short());
            }
            offset = offset.checked_add(next).ok_or_else(short)?;
        }
    }
}

/// Whether the held `directory` is the guardian store under machine data
/// ([`open_store`]), the one the Service inspects at start and the guardian
/// host keeps each run's journal in. `false` when that store does not
/// exist.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) fn is_guardian_store(directory: &File) -> io::Result<bool> {
    match open_store()? {
        Some(store) => same_directory(directory, &store),
        None => Ok(false),
    }
}

/// Whether two held handles name the same directory: the same volume and
/// file index.
#[cfg(any(test, feature = "service-fan-stop-guardian-host-v1"))]
fn same_directory(first: &File, second: &File) -> io::Result<bool> {
    let identity = |file| paths::handle_information(file).map(|info| paths::file_identity(&info));
    Ok(identity(first)? == identity(second)?)
}

/// Managed `VerifyDeveloperAttempt`'s refusal text.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) const DEVELOPER_ATTEMPT: &str = "A developer attempt marker blocks product Stop. Use build/Archive-So6120CompletedDeveloperAttempt.ps1 -EvidenceDirectory <reviewed-evidence> for read-only verification; only its explicit -Archive option from an administrator console can preserve and archive the matching independently completed attempt. No production bypass is admitted.";

/// Managed `VerifyDeveloperAttempt`: a protected
/// `DeveloperValidation\SO6120\attempt.json` under machine data blocks
/// product Stop. An absent directory or marker admits; a present marker,
/// or any path that cannot be verified, refuses.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) fn developer_attempt_refusal() -> Option<String> {
    use windows_sys::{
        Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT},
        Win32::Storage::FileSystem::{
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            READ_CONTROL, SYNCHRONIZE,
        },
    };

    let found = || -> io::Result<bool> {
        let machine = MachineData::pin()?;
        // Managed verifies only the attempt directory; its parent is only
        // traversed, so it is opened without following a reparse point and
        // must be a plain directory.
        let validation =
            match paths::open_directory(&machine.root, OsStr::new("DeveloperValidation")) {
                Ok(validation) => validation,
                Err(error) if paths::missing_leaf(&error) => return Ok(false),
                Err(error) => return Err(error),
            };
        paths::directory_info(&validation)?;
        let Some(directory) = open_protected_directory(&validation, "SO6120")? else {
            return Ok(false);
        };
        let marker = match paths::open_relative(
            &directory,
            OsStr::new("attempt.json"),
            READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        ) {
            Ok(marker) => marker,
            Err(error) if paths::missing_leaf(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        // Managed verifies the marker, then refuses whether or not it passes.
        paths::check_regular_file(&marker)?;
        Ok(true)
    };
    match found() {
        Ok(false) => None,
        Ok(true) => Some(DEVELOPER_ATTEMPT.into()),
        Err(error) => Some(format!(
            "The developer attempt marker could not be verified ({error})."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &[u8] = &[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0];
    const INHERIT_ONLY: u8 = 0x0b; // Object, container and inherit-only.
    /// One ACE: its kind, flags, mask and trustee.
    type Ace = (u8, u8, u32, &'static [u8]);

    /// A self-relative descriptor whose DACL holds `aces` of (kind, flags,
    /// mask, trustee).
    fn descriptor(aces: &[Ace]) -> Vec<u8> {
        let mut acl = Vec::new();
        for (kind, flags, mask, trustee) in aces {
            acl.extend([*kind, *flags]);
            acl.extend(u16::try_from(8 + trustee.len()).unwrap().to_le_bytes());
            acl.extend(mask.to_le_bytes());
            acl.extend(*trustee);
        }
        let mut bytes = vec![1, 0];
        bytes.extend(0x8004u16.to_le_bytes());
        bytes.extend([0u8; 12]);
        bytes.extend(20u32.to_le_bytes());
        bytes.extend([2, 0]);
        bytes.extend(u16::try_from(8 + acl.len()).unwrap().to_le_bytes());
        bytes.extend(u16::try_from(aces.len()).unwrap().to_le_bytes());
        bytes.extend([0, 0]);
        bytes.extend(acl);
        bytes
    }

    /// Managed `GetAccessRules(true, true)` refuses an untrusted principal's
    /// mutation right whatever its inheritance, inherit-only included, and
    /// admits read rights, denies and the trusted principals' grants.
    #[test]
    fn the_store_refuses_every_untrusted_mutation_grant() {
        let read = 0x0012_00a9;
        let admitted: [&[Ace]; 4] = [
            &[
                (0, 0, 0x001f_01ff, TRUSTED[0]),
                (0, 0, 0x001f_01ff, TRUSTED[1]),
            ],
            &[
                (0, INHERIT_ONLY, 0x1000_0000, TRUSTED[2]),
                (0, 0x10, read, USERS),
            ],
            &[
                (1, INHERIT_ONLY, 0x001f_01ff, USERS),
                (0, INHERIT_ONLY, read, USERS),
            ],
            &[(0, INHERIT_ONLY, 0x8000_0000 | 0x2000_0000, USERS)],
        ];
        for aces in admitted {
            assert_eq!(
                grants_no_untrusted_mutation(&descriptor(aces)),
                Some(true),
                "{aces:?}"
            );
        }
        for (flags, mask) in [
            (INHERIT_ONLY, 0x0000_0002),
            (INHERIT_ONLY, 0x0000_0040),
            (INHERIT_ONLY, 0x0001_0000),
            (INHERIT_ONLY, 0x0004_0000),
            (INHERIT_ONLY, 0x0008_0000),
            (INHERIT_ONLY, 0x1000_0000),
            (INHERIT_ONLY, 0x4000_0000),
            (INHERIT_ONLY | 0x10, 0x0000_0004),
            (0, 0x0000_0100),
        ] {
            let aces: &[Ace] = &[(0, 0, 0x001f_01ff, TRUSTED[0]), (0, flags, mask, USERS)];
            assert_eq!(
                grants_no_untrusted_mutation(&descriptor(aces)),
                Some(false),
                "{flags:#x} {mask:#x}"
            );
        }
        // Without a present DACL, or truncated, nothing is admitted.
        let mut absent = descriptor(&[]);
        absent[2] = 0;
        assert_eq!(grants_no_untrusted_mutation(&absent), None);
        let full = descriptor(&[(0, 0, read, USERS)]);
        assert_eq!(grants_no_untrusted_mutation(&full[..full.len() - 1]), None);
    }

    const SYSTEM: &[u8] = paths::SYSTEM;
    const GENERIC_ALL: u32 = 0x1000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    /// A self-relative descriptor with `owner` and an Allow (0) or Deny (1)
    /// `(kind, flags, mask, trustee)` DACL.
    fn owned(owner: &[u8], aces: &[(u8, u8, u32, &[u8])]) -> Vec<u8> {
        let dacl = 20 + owner.len();
        let size = 8 + aces.iter().map(|ace| 8 + ace.3.len()).sum::<usize>();
        let mut bytes = vec![1, 0, 0x04, 0x80];
        for offset in [20, 0, 0, dacl] {
            bytes.extend_from_slice(&u32::try_from(offset).unwrap().to_le_bytes());
        }
        bytes.extend_from_slice(owner);
        bytes.extend_from_slice(&[2, 0]);
        bytes.extend_from_slice(&u16::try_from(size).unwrap().to_le_bytes());
        bytes.extend_from_slice(&u16::try_from(aces.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        for &(kind, flags, mask, trustee) in aces {
            bytes.extend_from_slice(&[kind, flags]);
            bytes.extend_from_slice(&u16::try_from(8 + trustee.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(&mask.to_le_bytes());
            bytes.extend_from_slice(trustee);
        }
        bytes
    }

    /// `C:\Program Files\OpenBlade` as Windows creates it: owner Administrators,
    /// with the inherited Program Files ACL, including the inherit-only
    /// `(A;OICIIOID;GA;;;CO)` and `(A;OICIIOID;GXGR;;;BU)` templates.
    const PROGRAM_FILES: &[u8] = &[
        1, 0, 4, 128, 20, 0, 0, 0, 36, 0, 0, 0, 0, 0, 0, 0, 48, 0, 0, 0, 1, 2, 0, 0, 0, 0, 0, 5,
        32, 0, 0, 0, 32, 2, 0, 0, 1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0, 2, 0, 84, 1, 13, 0, 0, 0, 0,
        16, 40, 0, 255, 1, 31, 0, 1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 181, 137, 251, 56, 25, 132,
        194, 203, 92, 108, 35, 109, 87, 0, 119, 110, 192, 2, 100, 135, 0, 26, 40, 0, 0, 0, 0, 16,
        1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 181, 137, 251, 56, 25, 132, 194, 203, 92, 108, 35,
        109, 87, 0, 119, 110, 192, 2, 100, 135, 0, 16, 20, 0, 255, 1, 31, 0, 1, 1, 0, 0, 0, 0, 0,
        5, 18, 0, 0, 0, 0, 27, 20, 0, 0, 0, 0, 16, 1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0, 0, 16, 24,
        0, 255, 1, 31, 0, 1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0, 0, 27, 24, 0, 0, 0, 0,
        16, 1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0, 0, 16, 24, 0, 169, 0, 18, 0, 1, 2, 0,
        0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0, 0, 27, 24, 0, 0, 0, 0, 160, 1, 2, 0, 0, 0, 0, 0,
        5, 32, 0, 0, 0, 33, 2, 0, 0, 0, 27, 20, 0, 0, 0, 0, 16, 1, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0,
        0, 16, 24, 0, 169, 0, 18, 0, 1, 2, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 1, 0, 0, 0, 0, 27, 24, 0,
        0, 0, 0, 160, 1, 2, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 1, 0, 0, 0, 0, 16, 24, 0, 169, 0, 18, 0,
        1, 2, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 2, 0, 0, 0, 0, 27, 24, 0, 0, 0, 0, 160, 1, 2, 0, 0, 0,
        0, 0, 15, 2, 0, 0, 0, 2, 0, 0, 0,
    ];

    /// The installed image's directory is admitted over the rules that apply
    /// to it, as managed admits it; the store keeps reading every rule.
    #[test]
    fn the_program_files_directory_is_a_trusted_image_directory() {
        assert_eq!(trusted_image(PROGRAM_FILES), Some(true));
        assert_eq!(
            trusted(PROGRAM_FILES),
            Some(false),
            "the store rule refuses the inherit-only CREATOR OWNER template"
        );
        // The same ACL under an untrusted owner (Users) is refused by both.
        let mut users_owner = PROGRAM_FILES.to_vec();
        users_owner[32] = 33;
        assert_eq!(trusted_image(&users_owner), Some(false));
        assert_eq!(trusted(&users_owner), Some(false));
    }

    #[test]
    fn an_effective_untrusted_write_refuses_an_image() {
        let read = 0x0012_00a9;
        for (flags, mask) in [
            (0, GENERIC_WRITE),
            (0, GENERIC_ALL),
            (0x10, 0x0000_0002),
            (0, 0x0001_0000),
            (0, 0x0004_0000),
            (0, 0x0008_0000),
        ] {
            let aces: &[(u8, u8, u32, &[u8])] =
                &[(0, 0, 0x001f_01ff, SYSTEM), (0, flags, mask, USERS)];
            assert_eq!(
                trusted_image(&owned(SYSTEM, aces)),
                Some(false),
                "{flags:#x} {mask:#x}"
            );
        }
        for aces in [
            &[(0, 0, read, USERS)][..],
            &[(0, INHERIT_ONLY, GENERIC_ALL, USERS)],
            &[(1, 0, GENERIC_ALL, USERS)],
            &[(0, 0, GENERIC_ALL, SYSTEM)],
        ] {
            assert_eq!(trusted_image(&owned(SYSTEM, aces)), Some(true), "{aces:?}");
        }
        // The store refuses the inherit-only grant the image admits.
        let template = owned(SYSTEM, &[(0, INHERIT_ONLY, GENERIC_ALL, USERS)]);
        assert_eq!(trusted(&template), Some(false));
        // An untrusted owner, or a descriptor that does not parse, is refused.
        assert_eq!(
            trusted_image(&owned(USERS, &[(0, 0, read, USERS)])),
            Some(false)
        );
        let whole = owned(SYSTEM, &[(0, 0, read, USERS)]);
        assert_eq!(trusted_image(&whole[..whole.len() - 1]), None);
    }

    /// The shell's store and the host's journal store are compared by the
    /// directory they name, not by spelling: two opens of one directory
    /// agree, a sibling never does.
    #[test]
    fn only_handles_to_one_directory_are_the_same_store() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        let root =
            paths::long_temp_dir().join(format!("openblade-guardian-store-{}", std::process::id()));
        let (store, sibling) = (root.join("FanStopGuardian"), root.join("Other"));
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let open = |path: &std::path::Path| {
            File::options()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .unwrap()
        };
        let held = open(&store);
        assert!(same_directory(&held, &open(&store)).unwrap());
        assert!(same_directory(&held, &open(&store.join("..").join("FanStopGuardian"))).unwrap());
        assert!(!same_directory(&held, &open(&sibling)).unwrap());
        drop(held);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
