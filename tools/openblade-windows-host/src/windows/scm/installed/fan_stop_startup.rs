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
//!
//! With the guardian client (`service-fan-stop-guardian-client-v1`) the same
//! handle also carries what an owned Stop adds to that fence (`Hold`):
//!
//! - the hardware delegation, managed `fanStopDelegated`
//!   (`WindowsVerifiedBladeDeviceProvider.cs:3203-3250`): set before the
//!   mailbox reader drains, cleared only by the lease the backend drops on
//!   the owner's released receipt. While it is set every writer pauses with
//!   managed `GuardianHardwareBlockedMessage`, observation stops, and the
//!   mailbox reader refuses every job, a cleanup included;
//! - a fence raised after start (managed `FanStopController.Fence`), which
//!   is never cleared in the process and pauses with its own message;
//! - the controller's status, which the status projection publishes.
use crate::service_status::fan_stop::RECOVERY;
use openblade_domain::fan_stop::reservation::StartupDisposition;
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
pub(super) use hold::{Delegation, GUARDIAN_BLOCKED, Undelegated};

#[derive(Debug)]
struct Shared {
    disposition: AtomicI32,
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    hold: hold::Hold,
}

/// The disposition the Service read at start, shared by the status
/// projection and the mailbox reader's writers.
#[derive(Clone, Debug)]
pub(super) struct Startup(Arc<Shared>);

impl Default for Startup {
    fn default() -> Self {
        Self::new(StartupDisposition::Clear)
    }
}

impl Startup {
    pub(super) fn new(disposition: StartupDisposition) -> Self {
        Self(Arc::new(Shared {
            disposition: AtomicI32::new(disposition.wire()),
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            hold: Default::default(),
        }))
    }

    pub(super) fn disposition(&self) -> StartupDisposition {
        match self.0.disposition.load(Ordering::Acquire) {
            1 => StartupDisposition::Clear,
            2 => StartupDisposition::Unresolved,
            _ => StartupDisposition::Unknown,
        }
    }

    pub(super) fn set(&self, disposition: StartupDisposition) {
        self.0
            .disposition
            .store(disposition.wire(), Ordering::Release);
    }

    /// Managed `RequiresRecovery`: from startup, or from a fence raised
    /// since.
    pub(super) fn fenced(&self) -> bool {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.0.hold.fence().is_some() {
            return true;
        }
        self.disposition() != StartupDisposition::Clear
    }

    /// The message every paused writer and mode request replies with:
    /// managed's `BlocksOrdinaryHardware` reply, the recovery status message
    /// while recovery is required and the delegation's otherwise
    /// (`ServiceControlRuntime.cs:3422-3425`).
    pub(super) fn pause(&self) -> Option<String> {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        {
            if let Some(fence) = self.0.hold.fence() {
                return Some(fence);
            }
            if self.disposition() == StartupDisposition::Clear {
                return self.delegated().then(|| GUARDIAN_BLOCKED.into());
            }
        }
        self.fenced().then(|| RECOVERY.into())
    }

    /// Managed `BlocksOrdinaryHardware`: recovery is required or the
    /// hardware is delegated to a guardian.
    pub(super) fn blocks(&self) -> bool {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.delegated() {
            return true;
        }
        self.fenced()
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

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
mod hold {
    use super::Startup;
    use crate::service_status::fan_stop::Guardian;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    /// Managed `ServiceControlRuntime.GuardianHardwareBlockedMessage`.
    pub(in super::super) const GUARDIAN_BLOCKED: &str =
        "Ordinary hardware cleanup is blocked by the active fan guardian delegation.";

    #[derive(Debug, Default)]
    pub(super) struct Hold {
        delegated: AtomicBool,
        evident: AtomicBool,
        fence: Mutex<Option<String>>,
        status: Mutex<Option<Guardian>>,
    }

    impl Hold {
        pub(super) fn fence(&self) -> Option<String> {
            self.fence.lock().ok()?.clone()
        }
    }

    /// Why the hardware was not delegated (`ReadSource::delegate_fan_stop`).
    #[derive(Debug)]
    pub(in super::super) enum Undelegated {
        /// Nothing is in doubt: the Stop is refused before dispatch.
        Clean,
        /// An operation in flight could not be drained, or its submission
        /// is unresolved.
        InDoubt(std::io::Error),
    }

    /// The hardware delegation of one guardian operation (managed's lease,
    /// `AcquireFanStopHardwareLeaseAsync`): the flag is set while this
    /// lives, and dropping it is the release.
    #[derive(Debug)]
    pub(in super::super) struct Delegation(Startup);

    impl Drop for Delegation {
        fn drop(&mut self) {
            self.0.0.hold.delegated.store(false, Ordering::Release);
        }
    }

    impl Startup {
        /// Managed `fanStopDelegated`.
        pub(in super::super) fn delegated(&self) -> bool {
            self.0.hold.delegated.load(Ordering::Acquire)
        }

        /// Sets the delegation flag, which refuses every later hardware
        /// operation at once; the caller then drains the one in flight.
        /// `None` while another delegation lives.
        pub(in super::super) fn delegate(&self) -> Option<Delegation> {
            self.0
                .hold
                .delegated
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .ok()
                .map(|_| Delegation(self.clone()))
        }

        /// Managed `FanStopController.Fence`: recovery is required from now
        /// on, with `message` as the status message. A poisoned lock keeps
        /// the fence: `fenced` then reads the disposition it forces here.
        pub(in super::super) fn fence(&self, message: &str) {
            match self.0.hold.fence.lock() {
                Ok(mut fence) => *fence = Some(message.into()),
                Err(_) => self.set(super::StartupDisposition::Unknown),
            }
        }

        /// Whether the host matched the model with reviewed Fan Stop
        /// evidence (`status_source::has_fan_stop_evidence`).
        pub(in super::super) fn evident(&self) -> bool {
            self.0.hold.evident.load(Ordering::Acquire)
        }

        pub(in super::super) fn set_evident(&self, evident: bool) {
            self.0.hold.evident.store(evident, Ordering::Release);
        }

        /// The controller's status as it last published it.
        pub(in super::super) fn status(&self) -> Option<Guardian> {
            self.0.hold.status.lock().ok()?.clone()
        }

        /// `value` with the controller's status as managed `GetStatus`
        /// publishes it (`Snapshot::with_fan_stop_guardian`). A startup
        /// that was not Clear keeps the recovery status the base carries.
        pub(in super::super) fn project(
            &self,
            value: crate::service_status::Snapshot,
        ) -> crate::service_status::Snapshot {
            match self.status() {
                Some(guardian) if self.disposition() == super::StartupDisposition::Clear => {
                    value.with_fan_stop_guardian(&guardian, self.evident())
                }
                _ => value,
            }
        }

        /// Publishes the controller's status; true when it changed.
        pub(in super::super) fn publish(&self, status: Guardian) -> bool {
            let Ok(mut held) = self.0.hold.status.lock() else {
                return false;
            };
            let changed = held.as_ref() != Some(&status);
            *held = Some(status);
            changed
        }
    }
}

/// `<ProgramData>\OpenBlade\FanStopGuardian`, pinned and verified as
/// managed `VerifyProtectedPath` verifies it, by the shared guardian store
/// (`openblade_windows_host::fan_stop_store::open_store`, which the
/// guardian's run roots use too). The held store handle then serves the
/// enumeration, so nothing on the way can be replaced between the check
/// and the enumeration.
#[cfg(not(test))]
#[allow(unsafe_code)] // The handle-relative directory enumeration.
mod windows {
    use openblade_domain::fan_stop::reservation::Inspect;
    use std::{cell::RefCell, fs::File, io, os::windows::io::AsRawHandle};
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
            let Some(directory) = openblade_windows_host::fan_stop_store::open_store()? else {
                return Ok(false);
            };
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
