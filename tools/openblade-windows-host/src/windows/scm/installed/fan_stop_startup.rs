//! Managed `WindowsFanStopGuardianClient.StartupDisposition`: the guardian
//! reservation store (`FanStopGuardianStore.InspectStartup`, ported as
//! `openblade_domain::fan_stop::reservation`) read once, read-only, when the
//! Service starts.
//!
//! Clear changes nothing. Unresolved or Unknown makes managed's
//! `FanStopController` start in `RecoveryRequired`, and while it is:
//!
//! - status publishes managed's recovery `FanStopStatus` and `WritesBlocked`
//!   (`Snapshot::with_fan_stop_recovery`);
//! - `setFanStopMode` replies Blocked with that status's message, and
//!   `setFanStopSettings` with managed's recovery reply (`fan_stop_mutation`);
//! - every native writer pauses with the status message, before the one-shot
//!   pending record (`ReadSource::laptop_control_pause`; managed
//!   `BlocksOrdinaryHardware`, checked first). A one-shot request replies
//!   as managed does, with the record's pending message or the unavailable
//!   reply, before it reconciles anything (`one_shot_mutation`);
//! - mailbox observation stops, as managed `ObserveAsync` returns while its
//!   guardian blocks ordinary hardware (`ReadSource::observe_at`), and with
//!   it the origin tick's one-shot reconciliation (`recovery_owed`);
//! - the keyboard maintenance step returns before it neutralizes the
//!   brightness usage or reads the keyboard (`maintain_driver_mode`);
//! - the owned HyperBoost exit at Stop and at a low-power boundary is
//!   refused before it reads, as managed's `SetHyperBoostCoreAsync` is, and
//!   the journal keeps the ownership (`exit_owned_hyperboost_for`); every
//!   other owned cleanup but the fan handback is refused as well
//!   (`ReadSource::mutate_cleanup_in`). The fan handback has no fence in
//!   managed, and no fan is owned while fenced.
//!
//! Nothing here reconciles the store: managed clears the fence only through
//! the guardian, which this composition does not run, so it lasts for the
//! process.
use crate::service_status::fan_stop::RECOVERY;
use openblade_domain::fan_stop::reservation::StartupDisposition;
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

/// The disposition the Service read at start, shared by the status
/// projection and the mailbox reader's writers.
#[derive(Clone, Debug)]
pub(super) struct Startup(Arc<AtomicI32>);

impl Default for Startup {
    fn default() -> Self {
        Self::new(StartupDisposition::Clear)
    }
}

impl Startup {
    pub(super) fn new(disposition: StartupDisposition) -> Self {
        Self(Arc::new(AtomicI32::new(disposition.wire())))
    }

    pub(super) fn disposition(&self) -> StartupDisposition {
        match self.0.load(Ordering::Acquire) {
            1 => StartupDisposition::Clear,
            2 => StartupDisposition::Unresolved,
            _ => StartupDisposition::Unknown,
        }
    }

    pub(super) fn set(&self, disposition: StartupDisposition) {
        self.0.store(disposition.wire(), Ordering::Release);
    }

    /// Managed `RequiresRecovery` from startup.
    pub(super) fn fenced(&self) -> bool {
        self.disposition() != StartupDisposition::Clear
    }

    /// The message every fenced writer and mode request replies with.
    pub(super) fn pause(&self) -> Option<String> {
        self.fenced().then(|| RECOVERY.into())
    }

    /// Reads the installed store into this handle.
    #[cfg(not(test))]
    pub(super) fn load_windows(&self) {
        let store = windows::Store::default();
        self.set(openblade_domain::fan_stop::reservation::inspect_startup(
            &store,
        ));
    }
}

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
    &[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0],
    &[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0],
    &[
        1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 181, 137, 251, 56, 25, 132, 194, 203, 92, 108, 35,
        109, 87, 0, 119, 110, 192, 2, 100, 135,
    ],
];

/// Whether the self-relative `descriptor`'s DACL grants no untrusted
/// principal a mutation right (`MUTATION`), as managed's
/// `GetAccessRules(true, true)` reads it: explicit, inherited and
/// inherit-only Allow rules alike. The directory policy leaves an
/// inherit-only grant to the child that inherits it; this refuses it on the
/// store itself. `None`, which refuses too, for a descriptor it cannot parse.
pub(super) fn grants_no_untrusted_mutation(descriptor: &[u8]) -> Option<bool> {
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

/// `<ProgramData>\OpenBlade\FanStopGuardian` through the protected-path
/// helpers. Managed `VerifyProtectedPath` refuses a reparse point on the
/// path, an untrusted owner and an untrusted principal's mutation right; the
/// root takes the policy every installed record under it takes, and the
/// store the plain directory policy. Every open is relative to the pinned
/// root, so nothing on the way can be replaced between the check and the
/// enumeration.
#[cfg(not(test))]
#[allow(unsafe_code)] // The handle-relative directory enumeration.
mod windows {
    use crate::windows_protected_path::{self as paths, Policy};
    use openblade_domain::fan_stop::reservation::{DIRECTORY, Inspect};
    use std::{cell::RefCell, ffi::OsStr, fs::File, io, os::windows::io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        Storage::FileSystem::{
            FILE_ID_BOTH_DIR_INFO, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
            GetFileInformationByHandleEx,
        },
    };

    #[derive(Default)]
    pub(super) struct Store {
        directory: RefCell<Option<File>>,
    }

    impl Inspect for Store {
        fn verify_store(&self) -> io::Result<bool> {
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
            let directory = match paths::open_directory(&root, OsStr::new(DIRECTORY)) {
                Ok(directory) => directory,
                Err(error) if paths::missing_leaf(&error) => return Ok(false),
                Err(error) => return Err(error),
            };
            paths::directory_info(&directory)?;
            paths::verify_security(&directory, Policy::Directory { extra_rights: 0 })?;
            paths::verify_descriptor(&directory, super::grants_no_untrusted_mutation)?;
            *self.directory.borrow_mut() = Some(directory);
            Ok(true)
        }

        /// Managed enumerates every entry and compares names ignoring case;
        /// opening the name would follow the directory's own case rule. The
        /// name looked up is ASCII, and against an ASCII name
        /// `OrdinalIgnoreCase` is ASCII case folding, since it maps no
        /// character outside ASCII to an ASCII one: `eq_ignore_ascii_case`.
        fn contains(&self, name: &str) -> io::Result<bool> {
            let held = self.directory.borrow();
            let directory = held
                .as_ref()
                .ok_or_else(|| io::Error::other("the store was not verified"))?;
            let mut found = false;
            each_name(directory, |entry| {
                found |=
                    String::from_utf16(entry).is_ok_and(|entry| entry.eq_ignore_ascii_case(name));
            })?;
            Ok(found)
        }
    }

    /// Calls `visit` with each entry name of `directory`.
    fn each_name(directory: &File, mut visit: impl FnMut(&[u16])) -> io::Result<()> {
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
            let bytes = unsafe {
                std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8)
            };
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

    #[test]
    fn only_a_clear_startup_leaves_commands_unfenced() {
        let startup = Startup::default();
        assert_eq!(startup.disposition(), StartupDisposition::Clear);
        assert_eq!(startup.pause(), None);
        let shared = startup.clone();
        for disposition in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
            shared.set(disposition);
            assert_eq!(startup.disposition(), disposition);
            assert_eq!(startup.pause().as_deref(), Some(RECOVERY));
        }
    }
}
