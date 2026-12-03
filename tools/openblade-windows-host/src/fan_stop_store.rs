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
use openblade_domain::fan_stop::reservation::DIRECTORY;
use std::{ffi::OsStr, fs::File, io};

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

/// Whether the self-relative `descriptor`'s DACL grants no untrusted
/// principal a mutation right (`MUTATION`), as managed's
/// `GetAccessRules(true, true)` reads it: explicit, inherited and
/// inherit-only Allow rules alike. The directory policy leaves an
/// inherit-only grant to the child that inherits it; this refuses it on the
/// directory itself. `None`, which refuses too, for a descriptor it cannot
/// parse.
pub fn grants_no_untrusted_mutation(descriptor: &[u8]) -> Option<bool> {
    fn word(bytes: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
    }
    fn dword(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }
    // SE_SELF_RELATIVE and SE_DACL_PRESENT.
    if word(descriptor, 2)? & 0x8004 != 0x8004 {
        return None;
    }
    let acl = descriptor.get(usize::try_from(dword(descriptor, 16)?).ok()?..)?;
    let acl = acl.get(..usize::from(word(acl, 2)?))?;
    let mut aces = acl.get(8..)?;
    for _ in 0..word(acl, 4)? {
        let length = usize::from(word(aces, 2)?);
        let ace = aces.get(..length)?;
        let trustee = ace.get(8..)?;
        let trustee = trustee.get(..8 + 4 * usize::from(*trustee.get(1)?))?;
        // ACCESS_ALLOWED_ACE_TYPE; the directory policy refuses every other
        // kind but a deny.
        if *ace.first()? == 0 && dword(ace, 4)? & MUTATION != 0 && !TRUSTED.contains(&trustee) {
            return Some(false);
        }
        aces = aces.get(length..)?;
    }
    Some(true)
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

/// `<ProgramData>\OpenBlade`, pinned from its drive down: the root takes
/// the policy every installed record under it takes, its parent the fixed
/// ProgramData policy and every other ancestor the ancestor policy. The
/// ancestors stay held with the root.
pub(crate) struct MachineData {
    root: File,
    _ancestors: Vec<File>,
}

impl MachineData {
    pub(crate) fn pin() -> io::Result<Self> {
        let path = crate::service_install_identity::known_folder(
            &windows_sys::Win32::UI::Shell::FOLDERID_ProgramData,
        )?
        .join("OpenBlade");
        let (root, ancestors, _) = paths::pin_root(&path)?;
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
}
