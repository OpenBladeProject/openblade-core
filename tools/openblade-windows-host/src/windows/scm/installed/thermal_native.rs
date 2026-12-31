//! Real Windows suppliers, compile-only during offline verification.
#![allow(unsafe_code)]
#[cfg(feature = "service-fan-mutation-v2")]
use super::mailbox_read::CleanupScope;
use super::{mailbox_read::ReadCustody, thermal_storage::Files};
use crate::discovery::performance::ReadAdmission;
#[cfg(feature = "service-fan-mutation-v2")]
use crate::loaded_origin::TrustedOrigin;
use crate::{
    loaded_origin::Origin,
    origin_lifetime::{Lifecycle, in_flight::InFlight},
    windows_protected_path::{self as paths, Policy},
};
use openblade_domain::low_power_gate::WriteScope;
#[cfg(feature = "service-fan-mutation-v2")]
use openblade_platform_windows::controller_presence::admission::{Presence, ReadOnlyAdmission};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Seek, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    sync::{Arc, Mutex},
};
use windows_sys::{
    Wdk::Storage::FileSystem::{
        FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT,
    },
    Win32::{
        Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ},
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            RemoteDesktop::WTSQueryUserToken,
        },
    },
};
#[path = "saved_files.rs"]
mod saved_files;
#[path = "user_folder.rs"]
pub(super) mod user_folder;

fn deny() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "fresh installed mutation admission is unavailable",
    )
}

/// The exact primary SID, session and logon one request capture starts from,
/// with every Windows supplier check of its admissions (`Identity::admits`).
/// It pins no lifecycle epoch, so it never authorizes a read or write: only a
/// `WindowsGuard`, which always pins one, does.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
struct Identity {
    origin: Arc<Origin>,
    custody: Arc<dyn ReadCustody>,
    sid: String,
    session: u32,
    authentication: (u32, i32),
    /// What this capture admits beyond every capture's checks.
    gates: Gates,
    /// What the last admission of a `beside_controller` identity sampled: a
    /// controller named or detection incomplete (`Fresh::beside_competitor`).
    beside: std::sync::atomic::AtomicBool,
    controllers:
        Mutex<openblade_platform_windows::controller_presence::admission::ReadOnlyAdmission>,
}
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl Identity {
    /// The exact primary SID and logon of `session`. Every request capture
    /// starts here.
    fn new(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
    ) -> io::Result<Self> {
        origin.lifecycle.verify_health().map_err(|_| {
            super::thermal_mutation::fatal_admission("lifecycle state lock poisoned")
        })?;
        origin.mutation_artifact()?;
        let identity = session_identity(session)?;
        if identity.sid != sid || identity.session != session || !identity.primary {
            return Err(deny());
        }
        origin.lifecycle.verify_health().map_err(|_| {
            super::thermal_mutation::fatal_admission("lifecycle state lock poisoned")
        })?;
        Ok(Self {
            origin,
            custody,
            sid,
            session,
            authentication: (
                identity.authentication.LowPart,
                identity.authentication.HighPart,
            ),
            gates: Gates::STRICT,
            beside: std::sync::atomic::AtomicBool::new(false),
            controllers: Mutex::new(
                openblade_platform_windows::controller_presence::admission::ReadOnlyAdmission::native(),
            ),
        })
    }
    /// The ordinary lifecycle epoch a capture of this identity pins, and the
    /// state of the recipe it may admit (`Lifecycle::in_flight`).
    fn pin(&self) -> io::Result<(u64, InFlight)> {
        self.power_generation();
        let lifecycle = &self.origin.lifecycle;
        let in_flight = lifecycle.in_flight().ok_or_else(deny)?;
        Ok((lifecycle.active().ok_or_else(deny)?, in_flight))
    }
    /// The same identity with a fresh competing-controller admission.
    fn renewed(&self) -> Self {
        Self {
            origin: self.origin.clone(),
            custody: self.custody.clone(),
            sid: self.sid.clone(),
            session: self.session,
            authentication: self.authentication,
            gates: self.gates,
            beside: std::sync::atomic::AtomicBool::new(false),
            controllers: Mutex::new(
                openblade_platform_windows::controller_presence::admission::ReadOnlyAdmission::native(),
            ),
        }
    }
    /// Samples the Windows power kind into the loaded origin's lifecycle
    /// and returns its power generation.
    fn power_generation(&self) -> Option<u64> {
        self.origin
            .lifecycle
            .observe_power_kind(crate::origin_lifetime::sample_power_kind())
    }
    fn on_battery(&self) -> Option<bool> {
        windows_on_battery()
    }
    fn verify_health(&self) -> io::Result<()> {
        self.custody.verify_integrity()?;
        self.origin.lifecycle.verify_health().map_err(|_| {
            super::thermal_mutation::fatal_admission("lifecycle state lock poisoned")
        })?;
        self.controllers.lock().map(|_| ()).map_err(|_| {
            super::thermal_mutation::fatal_admission("controller admission lock poisoned")
        })
    }
    /// Whether storing request intent is admitted now: every check of
    /// `WindowsGuard::authorize` (origin and package trust, the exact mailbox
    /// custody and generation, the same console session unlocked, the same
    /// primary SID and logon LUID, a known AC line status and fresh
    /// competing-controller absence) except the lifecycle epoch. It admits no
    /// read or write. It names no device: the HID identity belongs to the
    /// mailbox custody, admitted when the Service opened it, and only a
    /// write's own `authorize` is checked against that custody's reader.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn authorize_storage(&self) -> bool {
        self.admits(false, || true).is_ok() && self.custody.authorize_storage()
    }
    /// The Windows supplier checks of one admission. `epoch` is its
    /// lifecycle check, run before and after the suppliers: a write compares
    /// its pinned epoch, and storage admits any lifecycle state.
    fn admits(&self, stop: bool, epoch: impl Fn() -> bool) -> Result<(), Denial> {
        let verify = || {
            if stop {
                self.origin.verify_owned_stop()
            } else {
                self.origin.verify()
            }
        };
        verify().map_err(|_| Denial::Admission)?;
        if !epoch() {
            return Err(Denial::Admission);
        }
        if !if stop {
            self.origin
                .owned_stop_committed()
                .map_err(|_| Denial::Admission)?
        } else {
            self.origin.committed().map_err(|_| Denial::Admission)?
        } {
            return Err(Denial::Admission);
        }
        self.gates.session(
            self.session,
            crate::console_session::observe(),
            session_unlocked,
        )?;
        let identity = session_identity(self.session).map_err(|_| Denial::Admission)?;
        if !identity.primary
            || identity.session != self.session
            || identity.sid != self.sid
            || (
                identity.authentication.LowPart,
                identity.authentication.HighPart,
            ) != self.authentication
        {
            return Err(Denial::Admission);
        }
        // The AC line status, then the fresh inventory, which a capture
        // beside a controller still reads so the writer knows what it wrote
        // beside (Q2).
        power_known()?;
        let presence = self
            .controllers
            .lock()
            .map_err(|_| Denial::Admission)?
            .fresh_presence();
        let beside = self.gates.controllers(presence)?;
        self.beside
            .store(beside, std::sync::atomic::Ordering::Release);
        // Mutable callback fencing cannot revive an earlier operation. A new
        // request captures a fresh epoch and rechecks every Windows supplier.
        verify().map_err(|_| Denial::Admission)?;
        if epoch() {
            Ok(())
        } else {
            Err(Denial::Admission)
        }
    }
}
/// The fresh Windows power kind: `Some(true)` battery, `Some(false)` AC and
/// `None` unknown, with the same documented ACLineStatus mapping as lifecycle
/// Observation. The read source's Fan Stop supply query reads it too
/// (`mailbox_read::fan_stop_supply::NativePower`).
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) fn windows_on_battery() -> Option<bool> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: writable native output.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    match status.ACLineStatus {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}
/// What the cleanup admission reads from Windows, fresh on every call.
#[cfg(feature = "service-fan-mutation-v2")]
pub(super) trait CleanupSuppliers: Send + Sync {
    /// The Windows power kind, as `windows_on_battery` maps it.
    fn on_battery(&self) -> Option<bool>;
    /// One controller inventory, or `None` when none could be taken.
    fn controllers(&self) -> Option<Presence>;
    /// Fails only on a fatal fault of the suppliers themselves.
    fn verify_health(&self) -> io::Result<()>;
}
#[cfg(feature = "service-fan-mutation-v2")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own suppliers; only the native factory builds these.
struct WindowsSuppliers {
    controllers: Mutex<ReadOnlyAdmission>,
}
#[cfg(feature = "service-fan-mutation-v2")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own suppliers; only the native factory builds these.
impl WindowsSuppliers {
    fn native() -> Self {
        Self {
            controllers: Mutex::new(ReadOnlyAdmission::native()),
        }
    }
}
#[cfg(feature = "service-fan-mutation-v2")]
impl CleanupSuppliers for WindowsSuppliers {
    fn on_battery(&self) -> Option<bool> {
        windows_on_battery()
    }
    fn controllers(&self) -> Option<Presence> {
        Some(self.controllers.lock().ok()?.fresh_presence())
    }
    fn verify_health(&self) -> io::Result<()> {
        self.controllers.lock().map(drop).map_err(|_| {
            super::thermal_mutation::fatal_admission("controller admission lock poisoned")
        })
    }
}
/// The power and controller checks the cleanup admission ends with
/// (`admit_cleanup`), as every capture's do (`Identity::admits`): a known
/// AC line status, then fresh competing-controller absence. Detection that
/// failed or ran too long confirms no absence and is refused the same way,
/// as managed treats a detection warning as a controller.
#[cfg(feature = "service-fan-mutation-v2")]
fn power_and_controllers(suppliers: &dyn CleanupSuppliers) -> Result<(), Denial> {
    suppliers.on_battery().ok_or(Denial::Admission)?;
    let presence = suppliers.controllers().ok_or(Denial::Admission)?;
    Gates::STRICT.controllers(presence).map(drop)
}
/// What a capture admits beyond the checks every capture runs
/// (`Identity::admits`), kept pure so its decisions are tested without
/// Windows: a locked console session (a frame's clean reading, Q7, and the
/// automatic lighting writes, L4b F2) and, with the user's override policy
/// on, a present competing controller (`LightingGuard`, Q2).
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Gates {
    /// Whether the console session must be unlocked.
    unlocked: bool,
    /// Whether a named controller or a detection warning is admitted, and
    /// recorded, rather than refused.
    beside_controller: bool,
}
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl Gates {
    /// Every capture but the lighting ones and a save's beside a controller.
    const STRICT: Self = Self {
        unlocked: true,
        beside_controller: false,
    };
    /// A storage capture: the console session must be unlocked, and a save
    /// that changes nothing on the device is admitted beside a competitor.
    #[cfg(feature = "service-profile-triggers-v1")]
    const fn storage(beside_controller: bool) -> Self {
        Self {
            unlocked: true,
            beside_controller,
        }
    }
    /// A lighting capture: the console session may be locked, and with the
    /// user's policy on a competitor is admitted.
    #[cfg(feature = "service-lighting-v1")]
    const fn lighting(beside_controller: bool) -> Self {
        Self {
            unlocked: false,
            beside_controller,
        }
    }
    /// The console-session check (`console_admits`).
    fn session(
        self,
        session: u32,
        console: Option<u32>,
        is_unlocked: impl FnOnce(u32) -> bool,
    ) -> Result<(), Denial> {
        console_admits(session, console, self.unlocked, is_unlocked)
    }
    /// The controller check of one fresh inventory: whether a competitor was
    /// admitted beside the capture. Without `beside_controller` a named
    /// controller and a detection warning refuse it, as managed treats a
    /// warning as a controller.
    fn controllers(
        self,
        presence: openblade_platform_windows::controller_presence::admission::Presence,
    ) -> Result<bool, Denial> {
        use openblade_platform_windows::controller_presence::admission::Presence;
        match (presence, self.beside_controller) {
            (Presence::Absent, _) => Ok(false),
            (Presence::Controller | Presence::Warning, true) => Ok(true),
            (Presence::Controller, false) => Err(Denial::CompetingController),
            (Presence::Warning, false) => Err(Denial::DetectionWarning),
        }
    }
}
/// A known AC line status. This excludes an unknown coarse source only; typed
/// 07/8C independently decides sufficient versus limited adapter.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
fn power_known() -> Result<(), Denial> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: writable native output.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 || status.ACLineStatus > 1 {
        return Err(Denial::Admission);
    }
    Ok(())
}
/// The console-session part of an admission: the captured session must be
/// the active console session, and, unless the capture admits a locked
/// console (a frame's clean reading, Q7, and the automatic lighting writes,
/// L4b F2), unlocked. Another session, or none, is always refused.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
fn console_admits(
    session: u32,
    console: Option<u32>,
    unlocked: bool,
    is_unlocked: impl FnOnce(u32) -> bool,
) -> Result<(), Denial> {
    if console != Some(session) {
        return Err(Denial::Admission);
    }
    if unlocked && !is_unlocked(session) {
        return Err(Denial::LockedSession);
    }
    Ok(())
}
/// Why `Identity::admits` refused.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Denial {
    /// Any check but the two below: origin trust, the lifecycle epoch, the
    /// console session, the primary identity or the AC line status.
    Admission,
    /// The console session is locked, or its lock state could not be read
    /// (a failed or non-active session query).
    LockedSession,
    /// A competing controller was named.
    CompetingController,
    /// Fresh competing-controller absence was not confirmed, and no
    /// controller was named: detection failed, was incomplete or ran too
    /// long, which managed reads as a controller that may own the device.
    DetectionWarning,
}
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl Denial {
    /// The capture's error: a typed one for a competing controller, which
    /// the lifecycle tick asks for (`is_competing_controller`), and for a
    /// locked session, which the lighting suppression asks for
    /// (`is_locked_session`).
    pub(super) fn error(self) -> io::Error {
        match self {
            Self::Admission => deny(),
            Self::CompetingController => super::thermal_mutation::competing_controller(),
            Self::DetectionWarning => super::thermal_mutation::controller_detection_warning(),
            Self::LockedSession => super::thermal_mutation::locked_session(),
        }
    }
}
/// A request's read and write admission: its identity at the ordinary
/// lifecycle epoch it pins. Every `authorize` compares that epoch again, so
/// the low-power gate, which admits no ordinary epoch, refuses it. Only a
/// thermal recipe in flight passes a later epoch, and never that gate
/// (`InFlight`). A guard without an epoch cannot be built; storage takes a
/// `StorageGuard`.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct WindowsGuard {
    identity: Identity,
    lifecycle: u64,
    in_flight: InFlight,
}
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl WindowsGuard {
    pub(super) fn power_generation(&self) -> Option<u64> {
        self.identity.power_generation()
    }
    pub(super) fn on_battery(&self) -> Option<bool> {
        self.identity.on_battery()
    }
    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
    ) -> io::Result<Arc<Self>> {
        let identity = Identity::new(origin, custody, sid, session)?;
        let (lifecycle, in_flight) = identity.pin()?;
        let guard = Arc::new(Self {
            identity,
            lifecycle,
            in_flight,
        });
        let proof = guard.admit_for(false);
        guard.verify_health()?;
        proof.map_err(Denial::error)?;
        Ok(guard)
    }
    /// A lighting capture (`FrameGuard`, `LightingGuard`): `capture`,
    /// except that the active console session may be locked, and, with
    /// `beside_controller`, a present competing controller is admitted and
    /// recorded. The session must still be the console's, with the same
    /// primary SID and logon; another session is refused.
    #[cfg(feature = "service-lighting-v1")]
    fn capture_lighting(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
        beside_controller: bool,
    ) -> io::Result<Self> {
        let mut identity = Identity::new(origin, custody, sid, session)?;
        identity.gates = Gates::lighting(beside_controller);
        let (lifecycle, in_flight) = identity.pin()?;
        let guard = Self {
            identity,
            lifecycle,
            in_flight,
        };
        let proof = guard.admit_for(false);
        guard.verify_health()?;
        proof.map_err(Denial::error)?;
        Ok(guard)
    }
    /// Whether the last admission of a `beside_controller` capture sampled
    /// a competing controller or a detection warning.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn beside_competitor(&self) -> bool {
        self.identity
            .beside
            .load(std::sync::atomic::Ordering::Acquire)
    }
    /// A capture that admits storing request intent and nothing else: every
    /// check of `capture` but the lifecycle epoch
    /// (`Identity::authorize_storage`), so it succeeds while the low-power
    /// gate is set or the lifecycle is exhausted. Its guard holds no epoch
    /// and authorizes no read or write: a write needs its own `capture` with
    /// the lifecycle active, and each write's `authorize` compares that
    /// epoch again. With `beside_controller` a present competing controller
    /// does not refuse it either, as managed stores a profile or a policy
    /// whatever runs beside it.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn capture_storage(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
        beside_controller: bool,
    ) -> io::Result<Arc<StorageGuard>> {
        let mut identity = Identity::new(origin, custody, sid, session)?;
        identity.gates = Gates::storage(beside_controller);
        let admitted = identity.authorize_storage();
        identity.verify_health()?;
        if !admitted {
            return Err(deny());
        }
        Ok(Arc::new(StorageGuard(identity)))
    }
    pub(super) fn authentication(&self) -> (u32, i32) {
        self.identity.authentication
    }
    pub(super) fn enter_flight(&self) {
        self.in_flight.enter();
    }
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.identity.verify_health()
    }
    pub(super) fn authorize(&self) -> Option<ReadAdmission> {
        self.authorize_for(false)
    }
    pub(super) fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        self.authorize_for(true)
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn authorize_storage(&self) -> bool {
        self.identity.authorize_storage()
    }
    /// A fresh Stop-scoped capture of this owner's exact identity at the
    /// current lifecycle epoch, for the settle-only fan close. Every
    /// SERVICE_CONTROL_POWEREVENT and SESSIONCHANGE advances the epoch, so the
    /// owner's own capture cannot authorize Stop after an unplug, a lock or a
    /// resume. This one pins the new epoch and keeps every other check of
    /// `authorize_for(true)`: owned-stop origin and package trust, the exact
    /// mailbox custody and generation, the same console session unlocked, the
    /// same primary SID and logon LUID, a known AC line status and fresh
    /// competing-controller absence. The low-power gate admits no ordinary epoch,
    /// so nothing is captured while it is set.
    pub(super) fn capture_settle(
        &self,
        sid: &str,
        session: u32,
        authentication: Option<(u32, i32)>,
    ) -> io::Result<Arc<SettleGuard>> {
        let identity = &self.identity;
        if sid != identity.sid
            || session != identity.session
            || authentication != Some(identity.authentication)
        {
            return Err(deny());
        }
        self.verify_health()?;
        identity.origin.verify_owned_stop()?;
        let (lifecycle, in_flight) = identity.pin()?;
        let guard = SettleGuard(Self {
            identity: identity.renewed(),
            lifecycle,
            in_flight,
        });
        let proof = guard.authorize_owned_stop();
        guard.verify_health()?;
        proof.ok_or_else(deny)?;
        Ok(Arc::new(guard))
    }
    fn authorize_for(&self, stop: bool) -> Option<ReadAdmission> {
        self.admit_for(stop).ok()
    }
    /// One animated stream frame (`Runtime::stream_frame`): `admit_frame`
    /// over the pinned lifecycle epoch, the same console session (locked or
    /// not, Q7: `frame_session`), a known AC line status
    /// (`GetSystemPowerStatus`) and the custody's frame admission.
    ///
    /// Deliberately not per frame, but from the origin tick's clean reading,
    /// a frame capture (`FrameGuard`, a full `capture` that tolerates a locked
    /// console) no older than 1 s: the loaded-origin process, package
    /// (ACL and `current.bin`) and SCM verification, the original mapping
    /// (`managed-handoff.bin`), the journal custody, the primary SID and
    /// logon, and the competing-controller inventory. A per-frame pass would
    /// run those file, SCM and inventory queries at frame rate; a change to
    /// any of them is seen at the next tick.
    #[cfg(feature = "service-lighting-v1")]
    pub(super) fn authorize_frame(&self) -> Option<ReadAdmission> {
        let identity = &self.identity;
        admit_frame(
            || identity.origin.lifecycle.epoch_for(WriteScope::Ordinary) == Some(self.lifecycle),
            || frame_session(identity.session, crate::console_session::observe()),
            || power_known().is_ok(),
            identity.custody.as_ref(),
        )
    }
    /// `authorize_for` with the reason for a refusal.
    fn admit_for(&self, stop: bool) -> Result<ReadAdmission, Denial> {
        // The low-power gate refuses every request and owned-Stop write here.
        // Only the Service's low-power cleanup (`CleanupGuard`) may pin
        // `WriteScope::LowPowerCleanup`.
        let identity = &self.identity;
        let lifecycle = &identity.origin.lifecycle;
        identity.admits(stop, || {
            lifecycle.epoch_for(WriteScope::Ordinary) == Some(self.lifecycle)
                || self.in_flight.carries(lifecycle)
        })?;
        if stop {
            identity.custody.authorize_owned_stop()
        } else {
            identity.custody.authorize()
        }
        .map(|admission| in_flight_proof(admission, self.lifecycle, &self.in_flight, lifecycle))
        .ok_or(Denial::Admission)
    }
}
/// Stop-only admission captured by `WindowsGuard::capture_settle`. It exposes
/// only the owned-stop proof, never request admission. Test composition
/// injects its own `Fresh`, so only the native factory constructs it.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct SettleGuard(WindowsGuard);
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl SettleGuard {
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.0.verify_health()
    }
    pub(super) fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        self.0.authorize_for(true)
    }
}
/// The Service's owned-cleanup admission (`thermal_mutation::Cleanup`): the
/// keyboard Normal release, the owned fan Automatic handback and the owned
/// HyperBoost exit at Stop, at shutdown and at a confirmed low-power
/// boundary (the fans at Stop and shutdown only), and the HyperBoost exit
/// alone at a console display-off or once its cooling pad left. It names no
/// console user, SID or logon, because the cleanup is the Service's own and must run with
/// nobody signed in or the session locked (managed
/// `ReleaseDriverModeCoreAsync` and `FreshLightingCleanupAdmission`). Every
/// other check of the console admission stays and runs fresh on each
/// `authorize`: origin and package trust for the scope (owned-stop trust for
/// Stop and shutdown, ordinary trust for the others), the lifecycle fence the
/// scope pinned, whose epoch only an owned Stop in flight outlasts
/// (`InFlight`), a known AC line status, fresh competing-controller absence,
/// and the exact original mailbox custody and generation through
/// `ReadCustody::authorize_cleanup`, which names the admitted device. Tests
/// capture this same guard over their own origin evidence and suppliers.
#[cfg(feature = "service-fan-mutation-v2")]
pub(super) struct CleanupGuard {
    origin: Arc<dyn TrustedOrigin>,
    custody: Arc<dyn ReadCustody>,
    scope: CleanupScope,
    lifecycle: u64,
    in_flight: InFlight,
    suppliers: Box<dyn CleanupSuppliers>,
}
#[cfg(feature = "service-fan-mutation-v2")]
impl CleanupGuard {
    /// Pins the lifecycle fence `scope` is admitted at (`CleanupScope::fence`):
    /// the ordinary epoch for Stop and shutdown, the exact suspend
    /// generation for low power, and the exact clear one for a display-off or a
    /// pad that left.
    /// The gate admits a low-power capture only while suspending and the
    /// others only while clear. Like each `authorize`, the capture checks the
    /// origin in the scope's own trust form (`CleanupScope::trust`): Stop has
    /// revoked live trust before its cleanup is captured.
    ///
    /// A Stop or shutdown cleanup in flight passes the notices a request does
    /// (`InFlight`), such as the logoff of a system shutdown. The generation
    /// scopes have no epoch to pass: every check compares their own fence.
    #[cfg_attr(test, allow(dead_code))] // Test composition injects its own suppliers; only the native factory calls this.
    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        scope: CleanupScope,
    ) -> io::Result<Arc<Self>> {
        Self::capture_over(origin, custody, scope, Box::new(WindowsSuppliers::native()))
    }
    /// `capture` over the origin's evidence and the Windows suppliers. An
    /// exit goes in flight under the guard it already holds
    /// (`authorize_in_flight`), so nothing is captured in that scope.
    pub(super) fn capture_over(
        origin: Arc<dyn TrustedOrigin>,
        custody: Arc<dyn ReadCustody>,
        scope: CleanupScope,
        suppliers: Box<dyn CleanupSuppliers>,
    ) -> io::Result<Arc<Self>> {
        if scope.is_in_flight() {
            return Err(deny());
        }
        origin.lifecycle().verify_health().map_err(|_| {
            super::thermal_mutation::fatal_admission("lifecycle state lock poisoned")
        })?;
        origin.mutation_artifact_as(scope.trust())?;
        // Before the fence, in the order `Identity::pin` keeps.
        let kind = suppliers
            .on_battery()
            .map(|battery| if battery { 1 } else { 2 });
        origin.lifecycle().observe_power_kind(kind);
        let in_flight = origin.lifecycle().in_flight().ok_or_else(deny)?;
        let lifecycle = scope.fence(origin.lifecycle()).ok_or_else(deny)?;
        let guard = Arc::new(Self {
            origin,
            custody,
            scope,
            lifecycle,
            in_flight,
            suppliers,
        });
        let proof = guard.admit(scope);
        guard.verify_health()?;
        proof.map_err(Denial::error)?;
        Ok(guard)
    }
    pub(super) fn scope(&self) -> CleanupScope {
        self.scope
    }
    pub(super) fn enter_flight(&self) {
        self.in_flight.enter();
    }
    pub(super) fn on_battery(&self) -> Option<bool> {
        self.suppliers.on_battery()
    }
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.custody.verify_integrity()?;
        self.origin.lifecycle().verify_health().map_err(|_| {
            super::thermal_mutation::fatal_admission("lifecycle state lock poisoned")
        })?;
        self.suppliers.verify_health()
    }
    pub(super) fn authorize(&self) -> Option<ReadAdmission> {
        self.admit(self.scope).ok()
    }
    /// `authorize` for an exit in flight (`CleanupScope::in_flight`): every
    /// check runs, against the same pinned fence.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn authorize_in_flight(&self) -> Option<ReadAdmission> {
        self.admit(self.scope.in_flight()).ok()
    }
    /// The admission of `scope`, this guard's own or its in-flight form, with
    /// the reason for a refusal.
    fn admit(&self, scope: CleanupScope) -> Result<ReadAdmission, Denial> {
        let trust = scope.trust();
        admit_cleanup(
            || self.origin.verify_as(trust).is_ok(),
            || self.origin.committed_as(trust).ok(),
            || {
                scope.fence(self.origin.lifecycle()) == Some(self.lifecycle)
                    || (scope == CleanupScope::OwnedStop
                        && self.in_flight.carries(self.origin.lifecycle()))
            },
            || power_and_controllers(self.suppliers.as_ref()),
            || self.custody.authorize_cleanup(scope),
        )
        .map(|admission| {
            in_flight_proof(
                admission,
                self.lifecycle,
                &self.in_flight,
                self.origin.lifecycle(),
            )
        })
    }
}
/// A custody admission as the capture's proof names it: the custody reads
/// the current epoch, and a recipe in flight keeps the one it pinned, so its
/// Reader, journal rows and result compare one proof. The custody's
/// generation stays as read. The request's test model (`PinnedFresh`) runs the
/// same function.
pub(super) fn in_flight_proof(
    admission: ReadAdmission,
    pinned: u64,
    in_flight: &InFlight,
    lifecycle: &Lifecycle,
) -> ReadAdmission {
    if !in_flight.carries(lifecycle) {
        return admission;
    }
    ReadAdmission {
        lifecycle: pinned,
        ..admission
    }
}
/// The Service's cleanup admission over its suppliers, in order
/// (`CleanupGuard::admit`): origin trust, the scope's pinned lifecycle fence,
/// or an owned Stop in flight, and origin commitment (`None` when unreadable),
/// a known AC line status and fresh competing-controller absence, origin trust
/// and the fence again, and last the exact original custody's admission of the
/// scope, which names the admitted device. Each refusal stops the checks after
/// it. Only a competing controller is a typed refusal.
#[cfg(feature = "service-fan-mutation-v2")]
pub(super) fn admit_cleanup(
    verify: impl Fn() -> bool,
    committed: impl FnOnce() -> Option<bool>,
    fence: impl Fn() -> bool,
    power_and_controllers: impl FnOnce() -> Result<(), Denial>,
    custody: impl FnOnce() -> Option<ReadAdmission>,
) -> Result<ReadAdmission, Denial> {
    if !verify() || !fence() || committed() != Some(true) {
        return Err(Denial::Admission);
    }
    power_and_controllers()?;
    if !verify() || !fence() {
        return Err(Denial::Admission);
    }
    custody().ok_or(Denial::Admission)
}
/// Whether `console` names `session`: the supplier of a frame's session
/// check. A frame needs the session the clean reading was taken for to still
/// be the console's, and no more: the console session's own Agent keeps
/// drawing while that session is locked, as managed's frames do (Q7). A
/// different console session, or none, refuses it.
#[cfg(feature = "service-lighting-v1")]
const fn frame_session(session: u32, console: Option<u32>) -> bool {
    matches!(console, Some(current) if current == session)
}
/// The clean reading of an animated stream's frames (`Capture::Frame`): the
/// admission of a `WindowsGuard` capture, except that the console session may
/// be locked (Q7). It holds a frame admission only: its `authorize` is never
/// a read or write proof, so no exchange, setter or keepalive job can use it,
/// and the thermal capture keeps its lock refusal.
#[cfg(feature = "service-lighting-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct FrameGuard(WindowsGuard);
#[cfg(feature = "service-lighting-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl FrameGuard {
    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
    ) -> io::Result<Arc<Self>> {
        WindowsGuard::capture_lighting(origin, custody, sid, session, false)
            .map(|guard| Arc::new(Self(guard)))
    }
    /// A clean reading with the user's override policy on: a present
    /// competing controller does not refuse it (Q2).
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn capture_beside(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
    ) -> io::Result<Arc<Self>> {
        WindowsGuard::capture_lighting(origin, custody, sid, session, true)
            .map(|guard| Arc::new(Self(guard)))
    }
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.0.verify_health()
    }
    pub(super) fn on_battery(&self) -> Option<bool> {
        self.0.on_battery()
    }
    pub(super) fn power_generation(&self) -> Option<u64> {
        self.0.power_generation()
    }
    pub(super) fn authorize_frame(&self) -> Option<ReadAdmission> {
        self.0.authorize_frame()
    }
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn beside_competitor(&self) -> bool {
        self.0.beside_competitor()
    }
}
/// An automatic lighting write's admission (`Capture::Lighting`): a
/// `WindowsGuard` whose console session may be locked (L4b F2: managed
/// writes lighting whatever the lock, as Q7 admitted for frames) and, only
/// with the user's saved override policy on, whose competing-controller
/// check admits and records a present controller (Q2). Each `authorize`
/// keeps every other check fresh: origin and package trust, the lifecycle
/// epoch, the console session, the primary SID and logon, a known AC line
/// status and the custody. It exposes no owned-stop or settle admission, so
/// no fan or Stop path can use it, and the thermal capture keeps its lock and
/// controller refusals.
#[cfg(feature = "service-lighting-restore-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct LightingGuard(pub(super) WindowsGuard);
#[cfg(feature = "service-lighting-restore-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl LightingGuard {
    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
        beside_controller: bool,
    ) -> io::Result<Arc<Self>> {
        WindowsGuard::capture_lighting(origin, custody, sid, session, beside_controller)
            .map(|guard| Arc::new(Self(guard)))
    }
}
/// A stream frame's admission over its suppliers, in order
/// (`WindowsGuard::authorize_frame`): the pinned lifecycle epoch, which every
/// suspend, resume, session change and power notice advances; the console
/// session; a known AC line status; the epoch again; and last the custody's
/// frame admission (`ReadCustody::authorize_frame`): its state, its retained
/// failure and the loaded origin's lifetime, which a revocation, a lost
/// trust or Stop ends at once. The full custody authorization, with the
/// origin, package and SCM verification, is the origin tick's. Each refusal
/// stops the checks after it. The test model runs the same function over
/// its own suppliers.
#[cfg(feature = "service-lighting-v1")]
pub(super) fn admit_frame(
    epoch: impl Fn() -> bool,
    session: impl FnOnce() -> bool,
    power: impl FnOnce() -> bool,
    custody: &dyn ReadCustody,
) -> Option<ReadAdmission> {
    if !(epoch() && session() && power() && epoch()) {
        return None;
    }
    custody.authorize_frame()
}
/// The admission of a request that changes the user's saved preferences and
/// nothing on the device (`Capture::Preferences`), and of a status that shows
/// the saved settings (`Capture::View`): the loaded origin's
/// mutation artifact and the exact primary SID and logon of the session
/// (`Identity::new`), with no lifecycle epoch, power or competing-controller
/// check, as managed admits such a request with the active session and an
/// admitted configuration only. It authorizes no read or write. Test
/// composition injects its own `Fresh`, so only the native factory builds it.
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct PreferencesGuard(Identity);
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl PreferencesGuard {
    pub(super) fn capture(
        origin: Arc<Origin>,
        custody: Arc<dyn ReadCustody>,
        sid: String,
        session: u32,
    ) -> io::Result<Arc<Self>> {
        let guard = Self(Identity::new(origin, custody, sid, session)?);
        guard.0.verify_health()?;
        Ok(Arc::new(guard))
    }
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.0.verify_health()
    }
}
/// Storage-only admission captured by `WindowsGuard::capture_storage`: an
/// identity with no lifecycle epoch. It exposes the storage admission and the
/// Windows power reads, and it cannot hold a read or write proof. Test
/// composition injects its own `Fresh`, so only the native factory
/// constructs it.
#[cfg(feature = "service-profile-triggers-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
pub(super) struct StorageGuard(Identity);
#[cfg(feature = "service-profile-triggers-v1")]
#[cfg_attr(test, allow(dead_code))] // Test composition injects its own Fresh; only the native factory builds the guard.
impl StorageGuard {
    pub(super) fn authentication(&self) -> (u32, i32) {
        self.0.authentication
    }
    pub(super) fn verify_health(&self) -> io::Result<()> {
        self.0.verify_health()
    }
    pub(super) fn on_battery(&self) -> Option<bool> {
        self.0.on_battery()
    }
    pub(super) fn power_generation(&self) -> Option<u64> {
        self.0.power_generation()
    }
    pub(super) fn authorize_storage(&self) -> bool {
        self.0.authorize_storage()
    }
}
// Exact current-session read; source/compile-only during offline validation.
#[cfg_attr(test, allow(dead_code))] // Only the native session and path checks call this; tests inject them.
fn session_unlocked(session: u32) -> bool {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
        WTSSessionInfoEx,
    };
    let mut buffer = std::ptr::null_mut();
    let mut bytes = 0;
    // SAFETY: writable returned buffer/length. Windows owns the allocation.
    if unsafe {
        WTSQuerySessionInformationW(
            std::ptr::null_mut(),
            session,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
    } == 0
    {
        return false;
    }
    let valid = if !buffer.is_null() && bytes as usize >= std::mem::size_of::<WTSINFOEXW>() {
        // SAFETY: checked complete structure, then its documented level-one union.
        let info = unsafe { buffer.cast::<WTSINFOEXW>().read_unaligned() };
        if info.Level == 1 {
            let level = unsafe { info.Data.WTSInfoExLevel1 };
            level.SessionId == session
                && level.SessionState == WTSActive
                && level.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32
        } else {
            false
        }
    } else {
        false
    };
    // SAFETY: release only the returned Windows allocation, on every success path.
    if !buffer.is_null() {
        unsafe { WTSFreeMemory(buffer.cast()) };
    }
    valid
}
/// The console session and its primary user's SID, as `Identity::admits`
/// reads them, for the lifecycle tick's pair when no report of that session
/// was admitted and for its activation. The token's logon is classified as a
/// request's caller is (`windows::token_context`), and only an interactive
/// one is named: a token carrying the remote-logon group is refused, as a
/// remote-interactive request is. It names a candidate only: the capture
/// that follows proves the same console session unlocked, the same primary
/// SID and logon LUID, and every other admission, before any read or write.
#[cfg(any(
    feature = "service-profile-triggers-v1",
    feature = "service-keyboard-driver-mode-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
#[cfg_attr(test, allow(dead_code))] // Only the native composition reads the console; tests inject it.
pub(super) fn console_user() -> Option<(String, u32)> {
    let session = crate::console_session::observe()?;
    let token = session_token(session).ok()?;
    let identity = crate::windows_token::Identity::read(&token).ok()?;
    let (logon, logon_session) = super::windows::token_context(&token).ok()?;
    (identity.primary
        && identity.session == session
        && logon_session == session
        && logon == super::Logon::Interactive)
        .then_some((identity.sid, session))
}
#[cfg_attr(test, allow(dead_code))] // Only the native session and path checks call this; tests inject them.
fn session_identity(session: u32) -> io::Result<crate::windows_token::Identity> {
    crate::windows_token::Identity::read(&session_token(session)?)
}
/// The primary token of `session`'s user.
#[cfg_attr(test, allow(dead_code))] // Only the native session and path checks call this; tests inject them.
fn session_token(session: u32) -> io::Result<OwnedHandle> {
    if session == 0 {
        return Err(deny());
    }
    let mut token = std::ptr::null_mut();
    // SAFETY: LocalSystem query of the independently authenticated session;
    // successful output is owned until all identity fields have been copied.
    if unsafe { WTSQueryUserToken(session, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

// Existing per-user directories can be SYSTEM-owned and inherit the protected
// machine ACL. They must not grant untrusted mutation or child replacement.
const USER_ROOT: Policy = Policy::Directory { extra_rights: 0 };
/// The longest document either reader accepts.
const MAX_DOCUMENT: u64 = 8 * 1024 * 1024;

/// The folder at `path` and every folder above it, held against rename and
/// checked: `path` against `policy`, and the rest as the ancestors of machine
/// data, where ProgramData is `depth` levels above `path`.
#[cfg_attr(test, allow(dead_code))] // Only the native factory acquires a protected root, which tests replace.
fn pin(path: &Path, policy: Policy, depth: usize) -> io::Result<(File, Vec<File>)> {
    let (root, ancestors, _) = paths::pin_root(path)?;
    paths::require_ntfs(&root)?;
    paths::verify_security(&root, policy)?;
    for (i, parent) in ancestors.iter().enumerate() {
        paths::verify_security(
            parent,
            if i + depth == ancestors.len() {
                Policy::PROGRAM_DATA
            } else {
                Policy::ANCESTOR
            },
        )?;
    }
    Ok((root, ancestors))
}

pub(super) struct ProtectedFiles {
    root: File,
    _ancestors: Vec<File>,
    _writer: File,
    #[cfg(test)]
    verifier: Option<crate::installed::FileVerifier>,
}
impl ProtectedFiles {
    /// No default root, environment resolution or token query occurs here.
    #[cfg_attr(test, allow(dead_code))] // Only the native factory acquires the protected root, which tests replace.
    pub(super) fn open_at(path: &Path) -> io::Result<Self> {
        let (root, ancestors) = pin(path, USER_ROOT, 3)?;
        let writer = paths::open_relative(
            &root,
            OsStr::new("configuration.writer-lock"),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&writer)?;
        paths::verify_security(&writer, Policy::Record)?;
        if writer.metadata()?.len() != 0 {
            return Err(deny());
        }
        Ok(Self {
            root,
            _ancestors: ancestors,
            _writer: writer,
            #[cfg(test)]
            verifier: None,
        })
    }
    fn check(&self, file: &File, policy: Policy) -> io::Result<()> {
        #[cfg(test)]
        if let Some(verify) = &self.verifier {
            return verify(file);
        }
        paths::verify_security(file, policy)
    }
    #[cfg(test)]
    pub(super) fn injected(root: File, verify: crate::installed::FileVerifier) -> io::Result<Self> {
        verify(&root)?;
        let writer = paths::open_relative(
            &root,
            OsStr::new("configuration.writer-lock"),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&writer)?;
        verify(&writer)?;
        if writer.metadata()?.len() != 0 {
            return Err(deny());
        }
        Ok(Self {
            root,
            _ancestors: vec![],
            _writer: writer,
            verifier: Some(verify),
        })
    }
    fn file(&self, name: &str, create: bool) -> io::Result<File> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(deny());
        }
        self.check(&self.root, USER_ROOT)?;
        let file = paths::open_relative(
            &self.root,
            OsStr::new(name),
            FILE_GENERIC_READ
                | if create {
                    FILE_GENERIC_WRITE | DELETE
                } else {
                    0
                },
            if create { 0 } else { FILE_SHARE_READ },
            if create { FILE_CREATE } else { FILE_OPEN },
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&file)?;
        self.check(&file, Policy::Record)?;
        Ok(file)
    }
}
impl Files for ProtectedFiles {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let mut f = match self.file(name, false) {
            Ok(f) => f,
            Err(e) if paths::missing_leaf(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        if f.metadata()?.len() > MAX_DOCUMENT {
            return Err(deny());
        }
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        if self.read(name)?.as_deref() != expected {
            return Err(deny());
        }
        let mut staged = self.file(&format!("{name}.pending"), true)?;
        staged.write_all(bytes)?;
        staged.sync_all()?;
        staged.rewind()?;
        let mut check = Vec::new();
        staged.read_to_end(&mut check)?;
        if check != bytes {
            return Err(deny());
        }
        if self.read(name)?.as_deref() != expected {
            return Err(deny());
        }
        paths::rename_same_directory(&staged, name, true)?;
        staged.sync_all()?;
        drop(staged);
        if self.read(name)?.as_deref() != Some(bytes) {
            return Err(deny());
        }
        Ok(())
    }
    #[cfg(feature = "service-profiles-v1")]
    fn remove(&self, name: &str, expected: &[u8]) -> io::Result<()> {
        self.delete(name, Some(expected))
    }
    #[cfg(feature = "service-profiles-v1")]
    fn discard_stage(&self, name: &str) -> io::Result<()> {
        match self.delete(&format!("{name}.pending"), None) {
            Err(error) if paths::missing_leaf(&error) => Ok(()),
            result => result,
        }
    }
    #[cfg(feature = "service-profiles-v1")]
    fn discard_migration_stage(&self, name: &str, backup: &str, original: &[u8]) -> io::Result<()> {
        for name in [name, backup] {
            if self.read(name)?.as_deref() != Some(original) {
                return Err(deny());
            }
        }
        self.discard_stage(name)
    }
}
#[cfg(feature = "service-profiles-v1")]
impl ProtectedFiles {
    /// Deletes `name`, which must exist, through one exclusive handle: only
    /// while it holds exactly `expected`, or whatever it holds when there is
    /// nothing to match.
    fn delete(&self, name: &str, expected: Option<&[u8]>) -> io::Result<()> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(deny());
        }
        self.check(&self.root, USER_ROOT)?;
        // Exclusive, so the bytes matched are the bytes deleted.
        let file = paths::open_relative(
            &self.root,
            OsStr::new(name),
            FILE_GENERIC_READ | DELETE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&file)?;
        self.check(&file, Policy::Record)?;
        if let Some(expected) = expected {
            // A file of another length is not these bytes, so no more than
            // their length is ever read. A stage is deleted unread.
            if file.metadata()?.len() != expected.len() as u64 {
                return Err(deny());
            }
            let mut bytes = Vec::with_capacity(expected.len());
            (&file)
                .take(expected.len() as u64)
                .read_to_end(&mut bytes)?;
            if bytes != expected {
                return Err(deny());
            }
        }
        paths::mark_for_deletion(&file)?;
        drop(file);
        if self.read(name)?.is_some() {
            return Err(deny());
        }
        Ok(())
    }
}

// Configuration remains per-user; submission ambiguity is machine-global under
// the SAME durable owner Store. Switching SID cannot bypass another user's fence.
pub(super) struct CustodialFiles {
    pub(super) user: ProtectedFiles,
    pub(super) custody: Arc<dyn ReadCustody>,
}
impl Files for CustodialFiles {
    fn read_release(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match name {
            "thermal-mutation.journal" => self.custody.journal_read_release(false),
            "thermal-mutation.journal.pending" => self.custody.journal_read_release(true),
            _ => Err(deny()),
        }
    }
    fn replace_retired(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        if name != "thermal-mutation.journal" {
            return Err(deny());
        }
        self.custody.journal_retire_prepared(expected, bytes)
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn settle_hyperboost(
        &self,
        expected: &[u8],
        request: &str,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        self.custody
            .journal_settle_hyperboost(expected, request, limit)
    }
    fn replace_cleanup(
        &self,
        name: &str,
        scope: super::mailbox_read::CleanupScope,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> io::Result<()> {
        if name != "thermal-mutation.journal" {
            return Err(deny());
        }
        self.custody.journal_replace_cleanup(scope, expected, bytes)
    }
    fn reserve(&self, expected: Option<&[u8]>, needed: usize) -> io::Result<Option<Vec<u8>>> {
        self.custody.journal_reserve(expected, needed)
    }
    fn reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: std::time::Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        self.custody.journal_reserve_again(expected, needed, until)
    }
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match name {
            "thermal-mutation.journal" => self.custody.journal_read(false),
            "thermal-mutation.journal.pending" => self.custody.journal_read(true),
            _ => self.user.read(name),
        }
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        if name == "thermal-mutation.journal" {
            self.custody.journal_replace(expected, bytes)
        } else {
            self.user.replace(name, expected, bytes)
        }
    }
    #[cfg(feature = "service-profiles-v1")]
    fn remove(&self, name: &str, expected: &[u8]) -> io::Result<()> {
        // The journal is custody's; it is never removed through this store.
        if name.starts_with("thermal-mutation.journal") {
            return Err(deny());
        }
        self.user.remove(name, expected)
    }
    #[cfg(feature = "service-profiles-v1")]
    fn discard_stage(&self, name: &str) -> io::Result<()> {
        // A pending journal or override document is evidence the handback to
        // managed preserves, never a leftover to clean up.
        if name.starts_with("thermal-mutation.journal") || name == "manual-overrides.json" {
            return Err(deny());
        }
        self.user.discard_stage(name)
    }
    #[cfg(feature = "service-profiles-v1")]
    fn discard_migration_stage(&self, name: &str, backup: &str, original: &[u8]) -> io::Result<()> {
        if name != "manual-overrides.json" {
            return Err(deny());
        }
        self.user.discard_migration_stage(name, backup, original)
    }
}

#[cfg_attr(test, allow(dead_code))] // Only the native session and path checks call this; tests inject them.
pub(super) fn same_path(left: &str, right: &str) -> bool {
    let left: Vec<u16> = left.encode_utf16().collect();
    let right: Vec<u16> = right.encode_utf16().collect();
    // SAFETY: bounded immutable Unicode buffers. This is the managed ordinal
    // case-insensitive contract, not path normalization or a filesystem lookup.
    unsafe {
        windows_sys::Win32::Globalization::CompareStringOrdinal(
            left.as_ptr(),
            left.len() as i32,
            right.as_ptr(),
            right.len() as i32,
            1,
        ) == 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn descriptor(sddl: &str) -> Vec<u8> {
        let input: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut output = std::ptr::null_mut();
        let mut length = 0;
        // SAFETY: Pure conversion of the literal test descriptor into owned memory.
        assert_ne!(
            unsafe {
                windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW(input.as_ptr(),1,&mut output,&mut length)
            },
            0
        );
        let descriptor = paths::LocalDescriptor(output);
        unsafe { std::slice::from_raw_parts(descriptor.0.cast::<u8>(), length as usize) }.to_vec()
    }
    #[test]
    fn existing_managed_user_root_allows_system_inheritance_without_untrusted_mutation() {
        for sddl in [
            "O:SYD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIID;FR;;;BU)",
            "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
        ] {
            assert_eq!(
                paths::accepts_descriptor(&descriptor(sddl), USER_ROOT),
                Some(true)
            );
        }
        for sddl in [
            "O:BUD:P(A;OICI;FA;;;BU)",
            "O:SYD:AI(A;OICIID;FA;;;SY)(A;OICIID;FW;;;BU)",
            "O:SYD:P(A;OICI;FA;;;SY)(A;;0x4;;;BU)",
        ] {
            assert_ne!(
                paths::accepts_descriptor(&descriptor(sddl), USER_ROOT),
                Some(true)
            );
        }
    }

    /// The lighting captures admit the console session while it is locked
    /// and every other capture refuses it; every capture refuses another
    /// session or none.
    #[cfg(feature = "service-lighting-v1")]
    #[test]
    fn each_capture_admits_its_console_session() {
        let locked = |_| false;
        for beside_controller in [false, true] {
            let lighting = Gates::lighting(beside_controller);
            assert_eq!(lighting.session(2, Some(2), locked), Ok(()));
            assert_eq!(lighting.session(2, Some(3), locked), Err(Denial::Admission));
        }
        assert_eq!(
            Gates::STRICT.session(2, Some(2), locked),
            Err(Denial::LockedSession)
        );
        assert_eq!(Gates::STRICT.session(2, Some(2), |_| true), Ok(()));
        assert_eq!(
            Gates::STRICT.session(2, None, |_| true),
            Err(Denial::Admission)
        );
    }

    /// A save's capture beside a controller admits a named one and a
    /// detection warning, and keeps the lock refusal of every storage capture.
    #[cfg(feature = "service-profile-triggers-v1")]
    #[test]
    fn a_save_beside_a_controller_still_needs_the_unlocked_console_session() {
        use openblade_platform_windows::controller_presence::admission::Presence;
        assert_eq!(Gates::storage(false), Gates::STRICT);
        let beside = Gates::storage(true);
        for present in [Presence::Controller, Presence::Warning] {
            assert_eq!(beside.controllers(present), Ok(true));
        }
        assert_eq!(beside.session(2, Some(2), |_| true), Ok(()));
        assert_eq!(
            beside.session(2, Some(2), |_| false),
            Err(Denial::LockedSession)
        );
        assert_eq!(beside.session(2, Some(3), |_| true), Err(Denial::Admission));
    }

    /// Only a lighting capture with the user's override policy on admits a
    /// named controller or a detection warning, and it records that it did;
    /// every other capture but a save's refuses each with its typed denial.
    #[cfg(feature = "service-lighting-v1")]
    #[test]
    fn only_a_policy_on_lighting_capture_admits_a_competitor() {
        use openblade_platform_windows::controller_presence::admission::Presence;
        for gates in [Gates::STRICT, Gates::lighting(false)] {
            assert_eq!(gates.controllers(Presence::Absent), Ok(false));
            assert_eq!(
                gates.controllers(Presence::Controller),
                Err(Denial::CompetingController)
            );
            assert_eq!(
                gates.controllers(Presence::Warning),
                Err(Denial::DetectionWarning)
            );
        }
        let beside = Gates::lighting(true);
        assert_eq!(beside.controllers(Presence::Absent), Ok(false));
        assert_eq!(beside.controllers(Presence::Controller), Ok(true));
        assert_eq!(beside.controllers(Presence::Warning), Ok(true));
    }

    /// The automatic lighting writes and a frame's clean reading admit the
    /// console session while it is locked; every capture refuses another
    /// session or none, and the thermal capture keeps its lock refusal.
    #[test]
    fn only_the_console_session_is_admitted_and_only_lighting_while_locked() {
        let locked = |_| false;
        let open = |_| true;
        // A lighting capture (`unlocked` false).
        assert_eq!(console_admits(2, Some(2), false, locked), Ok(()));
        assert_eq!(
            console_admits(2, Some(3), false, open),
            Err(Denial::Admission)
        );
        assert_eq!(console_admits(2, None, false, open), Err(Denial::Admission));
        // Every other capture.
        assert_eq!(
            console_admits(2, Some(2), true, locked),
            Err(Denial::LockedSession)
        );
        assert_eq!(console_admits(2, Some(2), true, open), Ok(()));
        assert_eq!(
            console_admits(2, Some(3), true, open),
            Err(Denial::Admission)
        );
    }

    /// Q7: a frame needs the console session the reading was taken for, locked
    /// or not; another session, or none, never draws.
    #[cfg(feature = "service-lighting-v1")]
    #[test]
    fn a_frame_needs_the_console_session_and_no_more() {
        assert!(frame_session(2, Some(2)));
        assert!(!frame_session(2, Some(3)));
        assert!(!frame_session(2, None));
        assert!(!frame_session(0, Some(2)));
    }
}
