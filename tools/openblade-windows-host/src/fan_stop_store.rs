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

/// Which Allow rules a check reads.
#[cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(
        dead_code,
        reason = "only the guardian verifies store files and its images"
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
#[cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(
        dead_code,
        reason = "only the guardian verifies store files and its images"
    )
)]
fn owned_by_trusted(descriptor: &[u8], rules: Rules) -> Option<bool> {
    let owner = paths::sid(paths::section(descriptor, 4)?)?;
    if !TRUSTED.contains(&owner) {
        return Some(false);
    }
    no_untrusted_mutation(descriptor, rules)
}

/// Managed's whole `VerifyProtectedPath` rule on a store file: a trusted
/// owner and the store's DACL rule.
#[cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(
        dead_code,
        reason = "only the guardian verifies store files and its images"
    )
)]
fn trusted(descriptor: &[u8]) -> Option<bool> {
    owned_by_trusted(descriptor, Rules::All)
}

/// The same check on an installed image and its directory, over the rules
/// that apply to the object itself. Program Files carries inherit-only
/// templates such as `(A;OICIIOID;GA;;;CO)`, which grant nothing on the
/// directory and which managed accepts; an effective grant, generic rights
/// included, is refused as before. The store never takes this rule.
#[cfg_attr(
    not(feature = "service-fan-stop-guardian-host-v1"),
    allow(
        dead_code,
        reason = "only the guardian verifies store files and its images"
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
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) fn verify_protected_file(file: &File) -> io::Result<()> {
    paths::check_regular_file(file)?;
    paths::verify_descriptor(file, trusted)
}

/// Managed `VerifyProtectedPath` on the guardian's installed image or its
/// directory: a trusted owner and no effective untrusted mutation right.
#[cfg(feature = "service-fan-stop-guardian-host-v1")]
pub(crate) fn verify_trusted_image(file: &File) -> io::Result<()> {
    paths::verify_descriptor(file, trusted_image)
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
