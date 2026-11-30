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
//!   `BlocksOrdinaryHardware`, checked first);
//! - mailbox observation stops, as managed `ObserveAsync` returns while its
//!   guardian blocks ordinary hardware (`ReadSource::observe_at`).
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
            *self.directory.borrow_mut() = Some(directory);
            Ok(true)
        }

        /// Managed enumerates every entry and compares names ignoring case;
        /// opening the name would follow the directory's own case rule. For an
        /// ASCII name, `OrdinalIgnoreCase` is ASCII case folding: it maps no
        /// character outside ASCII to an ASCII one (`text::same_ordinal_ignoring_case`).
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
