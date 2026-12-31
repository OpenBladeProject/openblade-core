//! Concrete read-only transfer. No firmware owner history or mutation authority.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
use super::ownership::durable::continuity::hyperboost_disowned;
#[cfg(feature = "service-thermal-mutation-v1")]
use super::ownership::durable::continuity::{CleanEnd, Lasting, Unclean, fold_earlier};
use super::{Observation, Snapshot, subscription::Publication};
#[cfg(feature = "service-thermal-mutation-v1")]
use crate::loaded_origin::{Trust, TrustedOrigin};
use crate::{
    discovery::performance::{ReadAdmission, Worker, native_read_worker},
    held_file::{is_held, while_held},
    loaded_origin::Origin,
    native_package::{create_attempt_record, digest, encode, encode64, lines},
    sealed_files::{START_TIME, record_end},
    service_status::observation::ControlsOff,
    windows_protected_path::{self as paths, Policy},
};
#[cfg(feature = "service-thermal-mutation-v1")]
use crate::{
    sealed_files::{HELD_RETRY, Unpublished},
    service_status::observation::subsystem,
};
#[cfg(feature = "service-keyboard-driver-mode-v1")]
use openblade_domain::driver_mode_history::Record as DriverModeRecord;
use openblade_domain::model::ModelContract;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, rc::Rc};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};
use tokio::sync::watch;
use tokio::time::Instant;
use windows_sys::{
    Wdk::Storage::FileSystem::{FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT},
    Win32::Storage::FileSystem::{FILE_GENERIC_READ, FILE_SHARE_READ},
};

#[cfg(feature = "service-keyboard-driver-mode-read-v1")]
#[path = "driver_mode.rs"]
mod driver_mode;
#[cfg(feature = "service-keyboard-driver-mode-v1")]
pub(super) use driver_mode::{
    INTERVAL as DRIVER_MODE_INTERVAL, REQUERY_LEAD as DRIVER_MODE_REQUERY_LEAD,
};
#[cfg(feature = "service-live-readings-v1")]
#[path = "cpu_temperature.rs"]
mod cpu_temperature;
// The battery and laptop-control getters the read job adds.
#[cfg(any(
    feature = "service-battery-policy-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
#[path = "control_readings.rs"]
pub(super) mod control_readings;
#[path = "device_verification.rs"]
mod device_verification;
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) use device_verification::BUDGET as OWN_READ_BUDGET;
#[cfg(test)]
#[path = "device_verification_tests.rs"]
mod device_verification_tests;
#[cfg(all(test, not(feature = "service-keyboard-driver-mode-read-v1")))]
#[path = "driver_mode_absent_tests.rs"]
mod driver_mode_absent_tests;
#[cfg(test)]
#[path = "driver_mode_rig.rs"]
mod driver_mode_rig;
#[cfg(all(
    test,
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
#[path = "fan_stop_temperatures_tests.rs"]
mod fan_stop_temperatures_tests;
#[cfg(feature = "service-live-readings-v1")]
#[path = "firmware_versions.rs"]
mod firmware_versions;
#[cfg(feature = "service-live-readings-v1")]
#[path = "gpu_temperature.rs"]
mod gpu_temperature;
#[cfg(feature = "service-live-readings-v1")]
#[path = "live_readings.rs"]
mod live_readings;
#[cfg(test)]
#[path = "reviewed_model_tests.rs"]
mod reviewed_model_tests;
// The adapter class the Fan Stop `canStop` projects, read on this source's
// observation job.
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_supply.rs"]
pub(super) mod fan_stop_supply;
// The adapter class managed observes periodically, on a read job of its own.
#[cfg(feature = "service-power-observation-v1")]
#[path = "power_observation.rs"]
pub(super) mod power_observation;
#[path = "query_backoff.rs"]
mod query_backoff;
#[path = "read_run.rs"]
mod read_run;
#[cfg(any(
    feature = "service-fan-curve-v1",
    feature = "service-keyboard-driver-mode-v1",
    feature = "service-lighting-restore-v1",
    all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1")
))]
#[path = "step_spacing.rs"]
pub(super) mod step_spacing;
#[path = "thermal_pause.rs"]
mod thermal_pause;

/// Managed `FanStopThermalPolicy.MaximumSampleAge`, the domain's
/// `thermal::MAXIMUM_SAMPLE_AGE` in 100 ns ticks: how long after its start
/// the automatic Fan Stop sample may answer (`fan_stop_temperatures`).
#[cfg(all(
    feature = "service-live-readings-v1",
    feature = "service-fan-stop-guardian-client-v1"
))]
const FAN_STOP_SAMPLE_AGE: std::time::Duration = {
    use openblade_domain::fan_stop::{TICKS_PER_SECOND, thermal::MAXIMUM_SAMPLE_AGE};
    std::time::Duration::from_nanos(
        (MAXIMUM_SAMPLE_AGE * (1_000_000_000 / TICKS_PER_SECOND)) as u64,
    )
};

struct Resources {
    root: File,
    _ancestors: Vec<File>,
    _exclusion: File,
    _owner: super::ownership::durable::Store,
    _records: Vec<File>,
    _build: File,
}

struct ReadLease {
    origin: Arc<Origin>,
    resources: Mutex<Option<Resources>>,
    proof: ReadAdmission,
    retirement_name: String,
    // The proof that the processes before this one left a clean end, or why
    // this one stays recovery-only and never opens an owner run.
    #[cfg(feature = "service-thermal-mutation-v1")]
    clean_end: Result<CleanEnd, Unclean>,
    /// What `ReadCustody::hyperboost_disowned` says, decided with `clean_end`.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    hyperboost_disowned: bool,
    // What could not be folded as this process began, for the diagnostics.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[cfg_attr(not(feature = "service-diagnostics-export-v1"), allow(dead_code))]
    fold_failures: Vec<String>,
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    segments: super::ownership::durable::SegmentCount,
    // 0 acquired, 1 revoked/quarantined, 2 successfully retired, or
    // `INSTALLATION_LOST`. Only 0 admits anything.
    state: AtomicU8,
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Debug)]
pub(super) enum ActivationFailure {
    /// No owner record is in doubt, so a later try may open the run or go on
    /// opening it.
    KnownUnpublished(io::Error),
    /// An owner record may be in place or not.
    Uncertain(io::Error),
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl From<Unpublished> for ActivationFailure {
    fn from(failure: Unpublished) -> Self {
        if failure.in_doubt {
            Self::Uncertain(failure.cause)
        } else {
            Self::KnownUnpublished(failure.cause)
        }
    }
}
/// How long a request waits for whoever holds a file of the owner run that it
/// opens: as long as for one that holds the journal (`held_file`). The rest of
/// its time is its recipe's.
#[cfg(feature = "service-thermal-mutation-v1")]
const ACTIVATION_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Which owned cleanup an admission serves. Each admits only the cleanup
/// that holds it (`thermal_mutation::Cleanup`), never a request.
#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CleanupScope {
    /// The coordinated Stop: owned-Stop origin trust at the ordinary
    /// lifecycle epoch (`ReadCustody::authorize_owned_stop`).
    OwnedStop,
    /// The low-power preparation for one suspend: live origin trust at the
    /// epoch the gate admits for that generation
    /// (`WriteScope::LowPowerCleanup`), which ends at the next resume,
    /// DisplayOn or suspend.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    LowPower { generation: u64 },
    /// The exit of HyperBoost this process entered at one console
    /// display-off (`hyperboost::display_off`), and nothing else: live origin
    /// trust while the low-power gate stays clear at that even generation
    /// (`Lifecycle::clear_gate_fence`). It is no gate signal and no
    /// `WriteScope`. A suspend ends it until the exit is `InFlight`; a lock or
    /// unlock never does.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-lighting-policy-v1",
        feature = "service-profile-triggers-v1"
    ))]
    DisplayOff { generation: u64 },
    /// The exit of HyperBoost this process entered with the cooling pad, once
    /// the pad left (`hyperboost::pad`), and nothing else: admitted and ended
    /// as `DisplayOff` is.
    #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
    PadLeft { generation: u64 },
    /// The rest of one HyperBoost exit that a `LowPower`, `DisplayOff` or
    /// `PadLeft` scope admitted at `generation`, once its first setter's intent is
    /// journaled (`in_flight`): the boundary that overtakes it, a suspend
    /// within its window (`Lifecycle::in_flight_fence`) or Stop, whose
    /// owned-Stop origin trust it then takes (`Trust::ThroughStop`), waits for
    /// it instead of ending it between its setters. No job starts under it
    /// (`ReadSource::mutate_cleanup_in`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    #[cfg_attr(
        not(any(
            feature = "service-keyboard-driver-mode-v1",
            feature = "service-lighting-policy-v1"
        )),
        allow(dead_code)
    )]
    InFlight { generation: u64 },
}

#[cfg(feature = "service-fan-mutation-v2")]
impl CleanupScope {
    /// This scope once its exit is in flight. Owned Stop's own exit stays
    /// what it is: no later boundary waits for it.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn in_flight(self) -> Self {
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        if let Self::LowPower { generation } = self {
            return Self::InFlight { generation };
        }
        #[cfg(feature = "service-lighting-policy-v1")]
        if let Self::DisplayOff { generation } = self {
            return Self::InFlight { generation };
        }
        #[cfg(feature = "service-cooling-pad-v1")]
        if let Self::PadLeft { generation } = self {
            return Self::InFlight { generation };
        }
        self
    }
    /// Whether this scope admits one exit and nothing else: the fixed restore
    /// (`ReadSource::mutate_cleanup_in`) of the HyperBoost this process itself
    /// entered (`hyperboost::cleanup::admits_entry`).
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) const fn exits_own_entry_only(self) -> bool {
        #[cfg(feature = "service-lighting-policy-v1")]
        if matches!(self, Self::DisplayOff { .. }) {
            return true;
        }
        #[cfg(feature = "service-cooling-pad-v1")]
        if matches!(self, Self::PadLeft { .. }) {
            return true;
        }
        false
    }
    pub(super) const fn is_in_flight(self) -> bool {
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if matches!(self, Self::InFlight { .. }) {
            return true;
        }
        false
    }
    /// The form of the loaded origin's trust this cleanup runs under: at its
    /// capture, which an exit in flight has none of, and at each authorization.
    pub(super) fn trust(self) -> Trust {
        if self == Self::OwnedStop {
            Trust::OwnedStop
        } else if self.is_in_flight() {
            Trust::ThroughStop
        } else {
            Trust::Live
        }
    }
    /// The lifecycle fence this cleanup pins at its capture and compares at
    /// each authorization, or `None` while `lifecycle` refuses the scope.
    pub(super) fn fence(self, lifecycle: &crate::origin_lifetime::Lifecycle) -> Option<u64> {
        use openblade_domain::low_power_gate::WriteScope;
        match self {
            Self::OwnedStop => lifecycle.fence_for(WriteScope::Ordinary),
            #[cfg(feature = "service-keyboard-driver-mode-v1")]
            Self::LowPower { generation } => {
                lifecycle.fence_for(WriteScope::LowPowerCleanup { generation })
            }
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-lighting-policy-v1",
                feature = "service-profile-triggers-v1"
            ))]
            Self::DisplayOff { generation } => lifecycle.clear_gate_fence(generation),
            #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
            Self::PadLeft { generation } => lifecycle.clear_gate_fence(generation),
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            Self::InFlight { generation } => {
                lifecycle.in_flight_fence(generation, super::drain_plan::LOW_POWER_WINDOW)
            }
        }
    }
}

pub(super) trait ReadCustody: Send + Sync {
    fn authorize(&self) -> Option<ReadAdmission>;
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        None
    }
    /// One animated stream frame's custody admission
    /// (`WindowsGuard::authorize_frame`): this custody's own state, the loaded
    /// origin's lifetime and the active lifecycle epoch. The origin, package
    /// and SCM verification, the original mapping and the journal custody
    /// are `authorize`'s, which the origin tick runs for the stream's clean
    /// reading no more than 1 s before the frame. `None`, the default,
    /// admits no frame.
    #[cfg(feature = "service-lighting-v1")]
    fn authorize_frame(&self) -> Option<ReadAdmission> {
        None
    }
    /// The owned cleanup admission of `scope`: the owned-Stop one, and any
    /// other only where a custody admits it itself.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn authorize_cleanup(&self, scope: CleanupScope) -> Option<ReadAdmission> {
        match scope {
            CleanupScope::OwnedStop => self.authorize_owned_stop(),
            #[cfg(feature = "service-keyboard-driver-mode-v1")]
            CleanupScope::LowPower { .. } => None,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-lighting-policy-v1",
                feature = "service-profile-triggers-v1"
            ))]
            CleanupScope::DisplayOff { .. } => None,
            #[cfg(all(feature = "service-hyperboost-v1", feature = "service-cooling-pad-v1"))]
            CleanupScope::PadLeft { .. } => None,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            CleanupScope::InFlight { .. } => None,
        }
    }
    /// The low-power gate's generation (`Lifecycle::resume_generation`). It
    /// advances only at a suspend and a resume, whereas the lifecycle epoch
    /// in `ReadAdmission` advances at every session or power notice, so two
    /// admitted reads see different values only across a resume. None when
    /// the gate is unreadable, or for a custody without one.
    #[cfg(feature = "service-live-readings-v1")]
    fn resume_generation(&self) -> Option<u64> {
        None
    }
    /// Whether this custody admits everything `authorize` checks but the
    /// lifecycle epoch. It admits storing request intent only
    /// (`WindowsGuard::capture_storage`), never a read or a write, so the
    /// low-power gate does not refuse it.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn authorize_storage(&self) -> bool {
        false
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_replace_cleanup(
        &self,
        _scope: CleanupScope,
        _expected: Option<&[u8]>,
        _bytes: &[u8],
    ) -> io::Result<()> {
        Err(deny())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_retire_prepared(&self, _expected: Option<&[u8]>, _bytes: &[u8]) -> io::Result<()> {
        Err(deny())
    }
    /// Appends the settlement of owned HyperBoost
    /// (`thermal_history::settle_hyperboost`) to the journal, which holds
    /// exactly `expected`, under this process's own Active owner, and returns
    /// what the journal holds then. As the retirement of a Prepared row, it
    /// needs intact custody and no pending stage, and no live admission. It is
    /// refused, with nothing written, in a process that activated no lease and
    /// past `limit` bytes.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn journal_settle_hyperboost(
        &self,
        _expected: &[u8],
        _request: &str,
        _limit: usize,
    ) -> io::Result<Vec<u8>> {
        Err(deny())
    }
    fn revoke(&self);
    fn retire(&self) -> io::Result<()>;
    fn confirm_drained(&self) -> io::Result<()>;
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn verify_integrity(&self) -> io::Result<()> {
        Ok(())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn activate_mutation(&self) -> Result<(), ActivationFailure> {
        Err(ActivationFailure::KnownUnpublished(deny()))
    }
    /// Why this custody is recovery-only, `None` when it is not: it found
    /// an unclean end before it (`continuity::clean_end`), only recovers
    /// what earlier owners recorded and refuses mutation activation for its
    /// whole life (`ReadLease`). Every status carries the reason
    /// (`ReadSource::derive_writes_blocked`). It has no default: a custody
    /// that forgot it would refuse every write and report open controls.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn unclean_end(&self) -> Option<Unclean>;
    /// Whether the journal names a HyperBoost entry this process must not
    /// take over (`continuity::hyperboost_disowned`): its tracker then starts
    /// as if a reading had shown firmware out of that entry.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn hyperboost_disowned(&self) -> bool {
        false
    }
    /// Whether this custody lost, while it was held, the installed package it
    /// was admitted by (`INSTALLATION_LOST`). It admits nothing again in this
    /// process. A Stop, a revoked reader and a passing refusal are not a loss.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn installation_lost(&self) -> bool {
        false
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_read(&self, _: bool) -> io::Result<Option<Vec<u8>>> {
        Err(deny())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_read_release(&self, _: bool) -> io::Result<Option<Vec<u8>>> {
        Err(deny())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_reserve(&self, _: Option<&[u8]>, _: usize) -> io::Result<Option<Vec<u8>>> {
        Err(deny())
    }
    /// `journal_reserve` once more after it failed, under a fresh admission
    /// (`Store::journal_reserve_again`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_reserve_again(
        &self,
        _: Option<&[u8]>,
        _: usize,
        _: std::time::Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        Err(deny())
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_replace(&self, _: Option<&[u8]>, _: &[u8]) -> io::Result<()> {
        Err(deny())
    }
    /// The keyboard Driver-mode ownership record in the original owner
    /// custody, `None` while there is none (`Store::driver_mode_record_read`).
    /// Reading it writes nothing, so a recovery-only custody reads it too.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_read(&self) -> io::Result<Option<DriverModeRecord>> {
        Err(deny())
    }
    /// The Active owner nonce a replace of that record names
    /// (`Store::driver_mode_record_owner`): only a custody this process
    /// activated has one, so a recovery-only custody refuses.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_owner(&self) -> io::Result<String> {
        Err(deny())
    }
    /// Replaces that record with `next` while it holds `expected`, under the
    /// ordinary admission (`authorize`): the acquire and its read-only
    /// resolution. A recovery-only custody refuses.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace(
        &self,
        _expected: Option<&DriverModeRecord>,
        _next: &DriverModeRecord,
    ) -> io::Result<()> {
        Err(deny())
    }
    /// `driver_mode_record_replace` under the owned cleanup admission of
    /// `scope` (`authorize_cleanup`): the releases at Stop and at a suspend.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace_cleanup(
        &self,
        _scope: CleanupScope,
        _expected: Option<&DriverModeRecord>,
        _next: &DriverModeRecord,
    ) -> io::Result<()> {
        Err(deny())
    }
    /// The one-shot laptop-control pending record's bytes in the original
    /// owner custody, `None` while there is none
    /// (`Store::laptop_pending_read`). Reading it writes nothing, so a
    /// recovery-only custody reads it too.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_read(&self) -> io::Result<Option<Vec<u8>>> {
        Err(deny())
    }
    /// The Active owner nonce of the run this process opens at its first
    /// change (`activate_mutation`), which a request's entry names.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_owner(&self) -> io::Result<String> {
        Err(deny())
    }
    /// Replaces that record with `next` while it holds `expected`
    /// (`Store::laptop_pending_replace`). It is storage only, as managed's
    /// `LaptopControlPendingStore.TrySaveAsync` is: custody integrity, not a
    /// fresh device admission, which the setter's own checkpoint takes. A
    /// recovery-only custody refuses.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_replace(&self, _expected: Option<&[u8]>, _next: &[u8]) -> io::Result<()> {
        Err(deny())
    }
}

// Every reader factory and repeated native checkpoint receives this same
// original custody. Integrity failures survive the Option-valued read API;
// configuration policy is deliberately not part of this admission.
#[cfg(feature = "service-thermal-mutation-v1")]
struct GuardedReadCustody {
    original: Arc<dyn ReadCustody>,
    fatal: Arc<Mutex<Option<&'static str>>>,
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl ReadCustody for GuardedReadCustody {
    fn verify_integrity(&self) -> io::Result<()> {
        super::thermal_mutation::verify_retained_failure(&self.fatal)?;
        let result = self.original.verify_integrity();
        if let Err(error) = &result {
            super::thermal_mutation::remember_failure(&self.fatal, error);
        }
        super::thermal_mutation::verify_retained_failure(&self.fatal)?;
        result
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        self.verify_integrity().ok()?;
        self.original.authorize()
    }
    // A frame takes only the retained failure; the tick verifies the
    // integrity (`Runtime::confirm_stream_clean`).
    #[cfg(feature = "service-lighting-v1")]
    fn authorize_frame(&self) -> Option<ReadAdmission> {
        super::thermal_mutation::verify_retained_failure(&self.fatal).ok()?;
        self.original.authorize_frame()
    }
    // A gate read admits nothing; the job it sizes authorizes itself.
    #[cfg(feature = "service-live-readings-v1")]
    fn resume_generation(&self) -> Option<u64> {
        self.original.resume_generation()
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    fn authorize_storage(&self) -> bool {
        self.verify_integrity().is_ok() && self.original.authorize_storage()
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        self.verify_integrity().ok()?;
        self.original.authorize_owned_stop()
    }
    fn authorize_cleanup(&self, scope: CleanupScope) -> Option<ReadAdmission> {
        self.verify_integrity().ok()?;
        self.original.authorize_cleanup(scope)
    }
    fn journal_replace_cleanup(
        &self,
        scope: CleanupScope,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.verify_integrity()?;
        self.original
            .journal_replace_cleanup(scope, expected, bytes)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_retire_prepared(&self, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.verify_integrity()?;
        self.original.journal_retire_prepared(expected, bytes)
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn journal_settle_hyperboost(
        &self,
        expected: &[u8],
        request: &str,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        self.verify_integrity()?;
        self.original
            .journal_settle_hyperboost(expected, request, limit)
    }
    fn revoke(&self) {
        self.original.revoke();
    }
    fn retire(&self) -> io::Result<()> {
        self.original.retire()
    }
    fn confirm_drained(&self) -> io::Result<()> {
        self.original.confirm_drained()
    }
    fn activate_mutation(&self) -> Result<(), ActivationFailure> {
        self.verify_integrity()
            .map_err(ActivationFailure::KnownUnpublished)?;
        self.original.activate_mutation()
    }
    fn unclean_end(&self) -> Option<Unclean> {
        self.original.unclean_end()
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn hyperboost_disowned(&self) -> bool {
        self.original.hyperboost_disowned()
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn installation_lost(&self) -> bool {
        self.original.installation_lost()
    }
    fn journal_read(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        self.verify_integrity()?;
        self.original.journal_read(pending)
    }
    fn journal_read_release(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        self.verify_integrity()?;
        self.original.journal_read_release(pending)
    }
    fn journal_reserve(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        self.verify_integrity()?;
        self.original.journal_reserve(expected, needed)
    }
    fn journal_reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: std::time::Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        self.verify_integrity()?;
        self.original.journal_reserve_again(expected, needed, until)
    }
    fn journal_replace(&self, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.verify_integrity()?;
        self.original.journal_replace(expected, bytes)
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_read(&self) -> io::Result<Option<DriverModeRecord>> {
        self.verify_integrity()?;
        self.original.driver_mode_record_read()
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_owner(&self) -> io::Result<String> {
        self.verify_integrity()?;
        self.original.driver_mode_record_owner()
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace(
        &self,
        expected: Option<&DriverModeRecord>,
        next: &DriverModeRecord,
    ) -> io::Result<()> {
        self.verify_integrity()?;
        self.original.driver_mode_record_replace(expected, next)
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace_cleanup(
        &self,
        scope: CleanupScope,
        expected: Option<&DriverModeRecord>,
        next: &DriverModeRecord,
    ) -> io::Result<()> {
        self.verify_integrity()?;
        self.original
            .driver_mode_record_replace_cleanup(scope, expected, next)
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_read(&self) -> io::Result<Option<Vec<u8>>> {
        self.verify_integrity()?;
        self.original.laptop_pending_read()
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_owner(&self) -> io::Result<String> {
        self.verify_integrity()?;
        self.original.laptop_pending_owner()
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_replace(&self, expected: Option<&[u8]>, next: &[u8]) -> io::Result<()> {
        self.verify_integrity()?;
        self.original.laptop_pending_replace(expected, next)
    }
}

// Same canonical cross-language contract used before concrete read acquisition.
fn validate_transfer(
    mapping: &[u8],
    actual_mapping: &[u8],
    request: &[u8],
    receipt: &[u8],
    run: &[u8],
) -> io::Result<()> {
    let version_two = mapping.starts_with(b"OpenBlade.ManagedMailboxEpoch.v2\n");
    let f = lines(
        mapping,
        if version_two {
            "OpenBlade.ManagedMailboxEpoch.v2"
        } else {
            "OpenBlade.ManagedMailboxEpoch.v1"
        },
        if version_two { 8 } else { 6 },
    )?;
    let r = lines(run, "OpenBlade.ManagedMailboxRun.v1", 5)?;
    let hex = |s: &str, n| {
        s.len() == n
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let process: Vec<_> = r[1].split(':').collect();
    let numeric = process.len() == 2
        && process[0]
            .parse::<u32>()
            .ok()
            .is_some_and(|p| p != 0 && p.to_string() == process[0])
        && process[1]
            .parse::<u64>()
            .ok()
            .is_some_and(|t| t != 0 && t <= i64::MAX as u64 && t.to_string() == process[1]);
    if !hex(r[0], 32)
        || r[0].bytes().all(|b| b == b'0')
        || !hex(r[2], 64)
        || !hex(r[3], 64)
        || !hex(r[4], 32)
        || !numeric
        || version_two && (!hex(f[6], 32) || f[6] != r[0] || !hex(f[7], 64))
        || !hex(f[0], 64)
        || !hex(f[1], 64)
        || !hex(f[2], 32)
        || !hex(f[3], 32)
        || !hex(f[4], 32)
        || !hex(f[5], 64)
    {
        return Err(deny());
    }
    if actual_mapping != mapping
        || digest(receipt) != f[0]
        || digest(request) != f[1]
        || request
            != encode(
                "OpenBlade.ManagedMailboxRequest.v1",
                &[&digest(run), f[3], f[4], f[5]],
            )
        || receipt
            != encode(
                "OpenBlade.ManagedMailboxQuiescent.v1",
                &[
                    &digest(request),
                    &encode64(run),
                    "transport-quiescent-no-mutation",
                ],
            )
    {
        return Err(deny());
    }
    Ok(())
}
fn validate_selected_transfer(
    mapping: &[u8],
    actual: &[u8],
    request: &[u8],
    receipt: &[u8],
    run: &[u8],
    selection: &[u8],
    exited: &[u8],
) -> io::Result<()> {
    validate_transfer(mapping, actual, request, receipt, run)?;
    let m = lines(mapping, "OpenBlade.ManagedMailboxEpoch.v2", 8)?;
    let s = lines(selection, "OpenBlade.ManagedMailboxTransfer.v2", 4)?;
    let r = lines(run, "OpenBlade.ManagedMailboxRun.v1", 5)?;
    if s[0]
        .parse::<u64>()
        .ok()
        .is_none_or(|n| n == 0 || n > i64::MAX as u64 || n.to_string() != s[0])
        || s[1].len() != 64
        || !s[1]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || digest(selection) != m[7]
        || s[2] != encode64(run)
        || s[3] != encode64(request)
        || exited
            != encode(
                "OpenBlade.ManagedMailboxOriginalExited.v2",
                &[&digest(selection), r[1], &digest(receipt)],
            )
    {
        return Err(deny());
    }
    Ok(())
}
fn deny() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "original managed mailbox handoff/read custody is unavailable",
    )
}
/// The custody state after a check of the installed package failed while the
/// custody was held: its trust or its original mapping. Like a revoked one it
/// admits nothing more and still has to retire.
pub(super) const INSTALLATION_LOST: u8 = 3;
/// Latches `INSTALLATION_LOST` over a held custody. One a Stop has revoked or
/// retired meanwhile stays as it is.
fn lose_installation(state: &AtomicU8) {
    let _ = state.compare_exchange(0, INSTALLATION_LOST, Ordering::AcqRel, Ordering::Acquire);
}
/// `ReadLease::revoke`: the custody admits nothing more and still has to retire.
fn revoke_original(state: &AtomicU8) {
    let _ = state.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
}
/// `ReadLease::retire`: `retire` ends the runs of the resources `held`, once.
/// Only then is the custody retired and are they released, so whatever keeps
/// a run open also keeps its files and the drain record back.
fn retire_original<R>(
    state: &AtomicU8,
    held: &Mutex<Option<R>>,
    retire: impl FnOnce(&mut R) -> io::Result<()>,
) -> io::Result<()> {
    if state.load(Ordering::Acquire) == 2 {
        return Ok(());
    }
    revoke_original(state);
    let mut held = held.lock().map_err(|_| deny())?;
    retire(held.as_mut().ok_or_else(deny)?)?;
    state.store(2, Ordering::Release);
    held.take();
    Ok(())
}
/// `ReadLease::confirm_drained`: `record` writes that the process drained,
/// over retired custody only.
fn confirm_original(state: &AtomicU8, record: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    if state.load(Ordering::Acquire) != 2 {
        return Err(deny());
    }
    record()
}
pub(super) fn authorize_original(
    state: &AtomicU8,
    committed: io::Result<bool>,
    mapping: impl FnOnce() -> io::Result<()>,
    proof: ReadAdmission,
) -> Option<ReadAdmission> {
    if state.load(Ordering::Acquire) != 0 {
        return None;
    }
    match committed {
        Ok(false) => None,
        Ok(true) => match mapping() {
            Ok(()) => Some(proof),
            Err(e) if crate::origin_lifetime::expected_stop(&e) => None,
            Err(_) => {
                lose_installation(state);
                None
            }
        },
        Err(e) if crate::origin_lifetime::expected_stop(&e) => None,
        _ => {
            lose_installation(state);
            None
        }
    }
}
/// `ReadLease`'s owned-Stop admission (`ReadCustody::authorize_owned_stop`):
/// `authorize_original` on the origin's owned-Stop trust, at the ordinary
/// lifecycle epoch. Without that trust it refuses and latches nothing.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) fn owned_stop_admission(
    state: &AtomicU8,
    origin: &dyn TrustedOrigin,
    proof: ReadAdmission,
) -> Option<ReadAdmission> {
    if state.load(Ordering::Acquire) != 0 {
        return None;
    }
    origin.verify_as(Trust::OwnedStop).ok()?;
    authorize_original(
        state,
        origin.committed_as(Trust::OwnedStop),
        || origin.mapping_as(Trust::OwnedStop).map(drop),
        ReadAdmission {
            lifecycle: origin.lifecycle().active()?,
            ..proof
        },
    )
}
/// `ReadLease`'s cleanup admission (`ReadCustody::authorize_cleanup`). The
/// low-power, display-off and left-pad scopes are `authorize` at their own gate
/// generation's fence (`CleanupScope::fence`, through `low_power_admission`)
/// instead of the ordinary epoch, so a lock or unlock leaves them admitted:
/// the same live origin trust, original custody and generation. An exit in
/// flight keeps them after Stop revoked the origin, on the owned-Stop trust
/// (`Trust::ThroughStop`).
#[cfg(any(
    feature = "service-keyboard-driver-mode-v1",
    all(
        feature = "service-hyperboost-v1",
        feature = "service-lighting-policy-v1",
        feature = "service-profile-triggers-v1"
    )
))]
pub(super) fn cleanup_admission(
    state: &AtomicU8,
    origin: &dyn TrustedOrigin,
    scope: CleanupScope,
    proof: ReadAdmission,
) -> Option<ReadAdmission> {
    if scope == CleanupScope::OwnedStop {
        return owned_stop_admission(state, origin, proof);
    }
    let trust = scope.trust();
    low_power_admission(
        state,
        origin.committed_as(trust),
        || origin.mapping_as(trust).map(drop),
        scope.fence(origin.lifecycle()),
        proof,
    )
}
/// `ReadLease`'s stream-frame admission (`ReadCustody::authorize_frame`):
/// `authorize_original` without the origin commitment and the original
/// mapping, which the origin tick's full authorization reads. The state a
/// revocation or a lost trust latched, the loaded origin's lifetime, which a
/// revocation, a lost trust and Stop end at once, and the active lifecycle
/// epoch. It latches nothing: a refusal here is seen by the next tick.
#[cfg(feature = "service-lighting-v1")]
pub(super) fn authorize_original_frame(
    state: &AtomicU8,
    lifetime: &crate::origin_lifetime::Lifetime,
    lifecycle: Option<u64>,
    proof: ReadAdmission,
) -> Option<ReadAdmission> {
    if state.load(Ordering::Acquire) != 0 {
        return None;
    }
    lifetime.verify().ok()?;
    Some(ReadAdmission {
        lifecycle: lifecycle?,
        ..proof
    })
}
/// `ReadLease`'s low-power and display-off cleanup admission:
/// `authorize_original` at the scope's gate generation (`CleanupScope::fence`)
/// instead of the ordinary epoch, with the same live origin trust, original
/// custody and generation. No fence refuses before origin trust is read, so an
/// ended generation never latches the custody unavailable.
#[cfg(any(
    feature = "service-keyboard-driver-mode-v1",
    all(
        feature = "service-hyperboost-v1",
        feature = "service-lighting-policy-v1",
        feature = "service-profile-triggers-v1"
    )
))]
fn low_power_admission(
    state: &AtomicU8,
    committed: io::Result<bool>,
    mapping: impl FnOnce() -> io::Result<()>,
    fence: Option<u64>,
    proof: ReadAdmission,
) -> Option<ReadAdmission> {
    if state.load(Ordering::Acquire) != 0 {
        return None;
    }
    let lifecycle = fence?;
    authorize_original(
        state,
        committed,
        mapping,
        ReadAdmission { lifecycle, ..proof },
    )
}
fn record(root: &File, name: &str, held: &mut Vec<File>) -> io::Result<Vec<u8>> {
    let mut file = paths::open_relative(
        root,
        OsStr::new(name),
        FILE_GENERIC_READ,
        FILE_SHARE_READ,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::check_regular_file(&file)?;
    paths::verify_security(&file, Policy::Record)?;
    if file.metadata()?.len() > 16384 {
        return Err(deny());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    held.push(file);
    Ok(bytes)
}
/// The managed handoff and the owner history as a read run finds them, held
/// open and authenticated. Opening them changes nothing.
struct Handoff {
    root: File,
    #[cfg(feature = "service-thermal-mutation-v1")]
    path: std::path::PathBuf,
    ancestors: Vec<File>,
    exclusion: File,
    owner: super::ownership::durable::Store,
    records: Vec<File>,
    build: File,
}
impl Handoff {
    fn open(installation: &str, mapping: &[u8]) -> io::Result<Self> {
        let path = crate::service_install_identity::known_folder(
            &windows_sys::Win32::UI::Shell::FOLDERID_ProgramData,
        )?
        .join("OpenBlade")
        .join("ManagedHandoff");
        let (root, ancestors, _) = paths::pin_root(&path)?;
        paths::require_ntfs(&root)?;
        paths::verify_security(&root, Policy::ROOT)?;
        for (i, parent) in ancestors.iter().enumerate() {
            paths::verify_security(
                parent,
                if i + 1 == ancestors.len() {
                    Policy::ROOT
                } else if i + 2 == ancestors.len() {
                    Policy::PROGRAM_DATA
                } else {
                    Policy::ANCESTOR
                },
            )?;
        }
        let exclusion = paths::open_relative(
            &root,
            OsStr::new("exclusion.lock"),
            FILE_GENERIC_READ,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&exclusion)?;
        paths::verify_security(&exclusion, Policy::PrivateCustody)?;
        let owner = super::ownership::durable::acquire_empty_read_history()?;
        let mut held = Vec::new();
        let creation = encode(
            "OpenBlade.ManagedMailboxBootstrap.v2",
            &["protected-installer-anchor", "ManagedHandoff"],
        );
        // The anchor is held attribute-only (pin_root). A relative open needs
        // no access on its parent handle, and the held root below keeps the
        // anchor from being renamed, so its records resolve as checked.
        let anchor = ancestors.last().ok_or_else(deny)?;
        if record(anchor, "managed-handoff-bootstrap-v2.bin", &mut held)? != creation
            || record(anchor, "managed-handoff-complete-v2.bin", &mut held)?
                != encode(
                    "OpenBlade.ManagedMailboxBootstrapComplete.v2",
                    &[&digest(&creation)],
                )
            || record(&root, "handoff-root.bin", &mut held)?
                != encode("OpenBlade.ManagedMailboxRoot.v2", &[&digest(&creation)])
        {
            return Err(deny());
        }
        let m = lines(mapping, "OpenBlade.ManagedMailboxEpoch.v2", 8)?;
        let name = |part: &str| format!("handoff-{}-{}.bin", m[4], part);
        let actual_mapping = record(&root, &name("mapping"), &mut held)?;
        let request = record(&root, &name("request"), &mut held)?;
        let receipt = record(&root, &name("receipt"), &mut held)?;
        let run = record(&root, &name("run"), &mut held)?;
        let selection = record(&root, &name("selection"), &mut held)?;
        let exited = record(&root, &name("original-exit"), &mut held)?;
        validate_selected_transfer(
            mapping,
            &actual_mapping,
            &request,
            &receipt,
            &run,
            &selection,
            &exited,
        )?;
        // A terminal disposition permanently closes this original transfer.
        let terminal = paths::open_relative(
            &root,
            OsStr::new(&name("terminal")),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        );
        match terminal {
            Err(error) if matches!(error.raw_os_error(), Some(2 | 3)) => (),
            _ => return Err(deny()),
        }
        let r = lines(&run, "OpenBlade.ManagedMailboxRun.v1", 5)?;
        if record(&root, &format!("run-{}.bin", r[0]), &mut held)? != run {
            return Err(deny());
        }
        validate_transfer(mapping, &actual_mapping, &request, &receipt, &run)?;
        let binding = record(&root, &format!("run-binding-{}.bin", r[0]), &mut held)?;
        let b = lines(&binding, "OpenBlade.ManagedMailboxBuildBinding.v1", 4)?;
        if b[0] != digest(&run)
            || b[1] != installation
            || b[2].len() != 64
            || b[3].len() != 64
            || !b[2..].iter().all(|v| {
                v.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            })
        {
            return Err(deny());
        }
        let build = paths::open_directory(&root, OsStr::new(&format!("build-{}", b[2])))?;
        paths::verify_security(&build, Policy::Directory { extra_rights: 0 })?;
        let manifest = record(&build, "release.json", &mut held)?;
        let signature = record(&build, "release.sig", &mut held)?;
        let marker = record(&build, "verified.bin", &mut held)?;
        if marker
            != encode(
                "OpenBlade.ManagedMailboxPackage.v1",
                &[b[1], b[2], &digest(&manifest), &digest(&signature), b[3]],
            )
        {
            return Err(deny());
        }
        // Setup independently authenticated this original signed installer before
        // minting the one-use mapping. Retain its exact bytes through native drain.
        let mut original = paths::open_relative(
            &build,
            OsStr::new("package.exe"),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
        )?;
        paths::check_regular_file(&original)?;
        paths::verify_security(&original, Policy::Record)?;
        if original.metadata()?.len() > 1024 * 1024 * 1024 {
            return Err(deny());
        }
        let mut hash = Sha256::new();
        let mut buffer = [0; 65536];
        loop {
            let n = original.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        if format!("{:x}", hash.finalize()) != b[2] {
            return Err(deny());
        }
        held.push(original);
        Ok(Self {
            root,
            #[cfg(feature = "service-thermal-mutation-v1")]
            path,
            ancestors,
            exclusion,
            owner,
            records: held,
            build,
        })
    }
}
impl ReadLease {
    /// The nonce of the one owner run that this process may open.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn owner_nonce(&self) -> String {
        digest(&self.proof.generation)
    }
    /// What `run` does to the owner's journal, under a full authorization of
    /// its own.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn admitted_owner<T>(
        &self,
        run: impl FnOnce(&super::ownership::durable::Store) -> io::Result<T>,
    ) -> io::Result<T> {
        self.authorize().ok_or_else(deny)?;
        let resources = self.resources.lock().map_err(|_| deny())?;
        run(&resources.as_ref().ok_or_else(deny)?._owner)
    }
    /// Nothing is recorded until the handoff and the history are open, and an
    /// error here leaves the process without a reader for good. What somebody
    /// has open for a moment is therefore opened again while the start has
    /// time.
    fn acquire(origin: Arc<Origin>) -> io::Result<Arc<Self>> {
        origin.verify()?;
        let mapping = origin.mailbox_mapping()?;
        let until = std::time::Instant::now() + START_TIME;
        let Handoff {
            root,
            #[cfg(feature = "service-thermal-mutation-v1")]
            path,
            ancestors,
            exclusion,
            owner,
            records: held,
            build,
        } = while_held(until, is_held, || {
            Handoff::open(&origin.installation, &mapping)
        })?;
        // One read run per process, each create-new (`read_run`). The
        // exclusion and owner writer handles are already held, so with
        // mutation the run's beginning also decides, once, whether this
        // process may ever write (`Run::begin`).
        let run = read_run::Run {
            epoch: &origin.epoch,
            pid: origin.pid,
            created: origin.created,
        };
        #[cfg(feature = "service-thermal-mutation-v1")]
        let (mut owner, mut held) = (owner, held);
        #[cfg(feature = "service-thermal-mutation-v1")]
        let undrained = origin.undrained_launches()?;
        #[cfg(feature = "service-thermal-mutation-v1")]
        let read_run::Begun {
            acquisition,
            retired,
            clean_end,
        } = run.begin(
            &mapping,
            &undrained,
            &mut owner,
            |name| while_held(until, is_held, || record(&root, name, &mut held)),
            |name, bytes| create_attempt_record(&root, name, bytes, record_end()),
        )?;
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        let hyperboost_disowned = hyperboost_disowned(
            &clean_end,
            (origin.latest_launch()?.as_deref(), &undrained),
            &origin.epoch,
            &owner,
        );
        #[cfg(feature = "service-thermal-mutation-v1")]
        let fold_failures = fold_earlier(
            &clean_end,
            &owner,
            &[
                ("Sealing drained launches", &|clean| {
                    origin.seal_drained_launches(clean)
                }),
                ("Deleting earlier read runs", &|clean| {
                    run.delete_earlier(clean, &root, &path, &mapping, &|file| {
                        paths::verify_security(file, Policy::Record)
                    })
                }),
            ],
        );
        // An observing composition has one read run per generation: its
        // second process finds the first run's record and is refused here.
        #[cfg(not(feature = "service-thermal-mutation-v1"))]
        let (acquisition, retired) = {
            let (acquisition, names) = (run.acquisition(&mapping), run.first());
            create_attempt_record(&root, &names.acquired, &acquisition, record_end())?;
            (acquisition, names.retired)
        };
        let proof = ReadAdmission {
            lifecycle: 1,
            generation: Sha256::digest(&acquisition).into(),
        };
        origin.verify()?;
        Ok(Arc::new(Self {
            #[cfg(all(
                feature = "service-thermal-mutation-v1",
                feature = "service-diagnostics-export-v1"
            ))]
            segments: owner.segments(),
            origin,
            resources: Mutex::new(Some(Resources {
                root,
                _ancestors: ancestors,
                _exclusion: exclusion,
                _owner: owner,
                _records: held,
                _build: build,
            })),
            proof,
            retirement_name: retired,
            #[cfg(feature = "service-thermal-mutation-v1")]
            clean_end,
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            hyperboost_disowned,
            #[cfg(feature = "service-thermal-mutation-v1")]
            fold_failures,
            state: AtomicU8::new(0),
        }))
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        if self.state.load(Ordering::Acquire) != 0 {
            return None;
        }
        // Provisional health denies temporarily; actual trust loss is sticky.
        authorize_original(
            &self.state,
            self.origin.committed(),
            || self.origin.mailbox_mapping().map(drop),
            ReadAdmission {
                lifecycle: self.origin.lifecycle.active()?,
                ..self.proof
            },
        )
    }
    // `authorize` without its origin and package verification.
    #[cfg(feature = "service-lighting-v1")]
    fn authorize_frame(&self) -> Option<ReadAdmission> {
        authorize_original_frame(
            &self.state,
            self.origin.lifetime(),
            self.origin.lifecycle.active(),
            self.proof,
        )
    }
    // `authorize` without the lifecycle epoch.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn authorize_storage(&self) -> bool {
        authorize_original(
            &self.state,
            self.origin.committed(),
            || self.origin.mailbox_mapping().map(drop),
            self.proof,
        )
        .is_some()
    }
    fn revoke(&self) {
        revoke_original(&self.state);
    }
    // A run whose journal is in doubt is not retired (`owner_retirement`). The
    // lease then keeps its resources and never reports drained.
    fn retire(&self) -> io::Result<()> {
        retire_original(&self.state, &self.resources, |held| {
            let run = read_run::Run {
                epoch: &self.origin.epoch,
                pid: self.origin.pid,
                created: self.origin.created,
            };
            held._owner.retire_runs(self.origin.records_end(), |until| {
                create_attempt_record(&held.root, &self.retirement_name, &run.retirement(), until)
            })
        })
    }
}
impl ReadCustody for ReadLease {
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_retire_prepared(&self, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.verify_integrity()?;
        crate::thermal_history::validate_prepared_retirement(
            expected.ok_or_else(deny)?,
            bytes,
            &self.owner_nonce(),
        )?;
        let held = self.resources.lock().map_err(|_| deny())?;
        let owner = &held.as_ref().ok_or_else(deny)?._owner;
        if owner.journal_read(true)?.is_some() {
            return Err(deny());
        }
        owner.journal_replace(expected, bytes)
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn journal_settle_hyperboost(
        &self,
        expected: &[u8],
        request: &str,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        self.verify_integrity()?;
        let held = self.resources.lock().map_err(|_| deny())?;
        let owner = &held.as_ref().ok_or_else(deny)?._owner;
        owner.journal_settle_hyperboost(expected, request, limit)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn authorize_owned_stop(&self) -> Option<ReadAdmission> {
        owned_stop_admission(&self.state, self.origin.as_ref(), self.proof)
    }
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        all(
            feature = "service-hyperboost-v1",
            feature = "service-lighting-policy-v1",
            feature = "service-profile-triggers-v1"
        )
    ))]
    fn authorize_cleanup(&self, scope: CleanupScope) -> Option<ReadAdmission> {
        cleanup_admission(&self.state, self.origin.as_ref(), scope, self.proof)
    }
    #[cfg(feature = "service-live-readings-v1")]
    fn resume_generation(&self) -> Option<u64> {
        self.origin.lifecycle.resume_generation()
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_replace_cleanup(
        &self,
        scope: CleanupScope,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> io::Result<()> {
        self.authorize_cleanup(scope).ok_or_else(deny)?;
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .journal_replace(expected, bytes)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn verify_integrity(&self) -> io::Result<()> {
        let result = self
            .resources
            .lock()
            .map_err(|_| {
                super::thermal_mutation::fatal_admission("Thermal custody lock poisoned.")
            })?
            .as_ref()
            .ok_or_else(|| {
                super::thermal_mutation::fatal_admission(
                    "Original thermal custody is no longer held.",
                )
            })?
            ._owner
            .verify_journal_custody();
        if result.is_err() {
            self.revoke();
        }
        result
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_read(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .journal_read(pending)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_read_release(&self, pending: bool) -> io::Result<Option<Vec<u8>>> {
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .journal_read_release(pending)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_reserve(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        self.admitted_owner(|owner| owner.journal_reserve(expected, needed))
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_reserve_again(
        &self,
        expected: Option<&[u8]>,
        needed: usize,
        until: std::time::Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        self.admitted_owner(|owner| owner.journal_reserve_again(expected, needed, until))
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn journal_replace(&self, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.admitted_owner(|owner| owner.journal_replace(expected, bytes))
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn unclean_end(&self) -> Option<Unclean> {
        self.clean_end.as_ref().err().copied()
    }
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    fn hyperboost_disowned(&self) -> bool {
        self.hyperboost_disowned
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn installation_lost(&self) -> bool {
        self.state.load(Ordering::Acquire) == INSTALLATION_LOST
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_read(&self) -> io::Result<Option<DriverModeRecord>> {
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .driver_mode_record_read()
    }
    // The owner Store refuses a custody this process never activated as
    // well; the recovery-only check names the reason here.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_owner(&self) -> io::Result<String> {
        if self.clean_end.is_err() {
            return Err(deny());
        }
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .driver_mode_record_owner()
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace(
        &self,
        expected: Option<&DriverModeRecord>,
        next: &DriverModeRecord,
    ) -> io::Result<()> {
        if self.clean_end.is_err() {
            return Err(deny());
        }
        self.authorize().ok_or_else(deny)?;
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .driver_mode_record_replace(expected, next)
    }
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    fn driver_mode_record_replace_cleanup(
        &self,
        scope: CleanupScope,
        expected: Option<&DriverModeRecord>,
        next: &DriverModeRecord,
    ) -> io::Result<()> {
        if self.clean_end.is_err() {
            return Err(deny());
        }
        self.authorize_cleanup(scope).ok_or_else(deny)?;
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .driver_mode_record_replace(expected, next)
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_read(&self) -> io::Result<Option<Vec<u8>>> {
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .laptop_pending_read()
    }
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_owner(&self) -> io::Result<String> {
        Ok(self.owner_nonce())
    }
    // The owner Store refuses a custody this process never activated as
    // well; the recovery-only check names the reason here.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    fn laptop_pending_replace(&self, expected: Option<&[u8]>, next: &[u8]) -> io::Result<()> {
        if self.clean_end.is_err() {
            return Err(deny());
        }
        self.verify_integrity()?;
        self.resources
            .lock()
            .map_err(|_| deny())?
            .as_ref()
            .ok_or_else(deny)?
            ._owner
            .laptop_pending_replace(expected, next)
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn activate_mutation(&self) -> Result<(), ActivationFailure> {
        use ActivationFailure::{KnownUnpublished, Uncertain};
        // Only a process that found a clean end before it opens a run.
        let clean_end = self
            .clean_end
            .as_ref()
            .map_err(|_| KnownUnpublished(deny()))?;
        self.authorize().ok_or_else(|| KnownUnpublished(deny()))?;
        let mut held = self.resources.lock().map_err(|_| Uncertain(deny()))?;
        let resources = held.as_mut().ok_or_else(|| Uncertain(deny()))?;
        resources
            ._owner
            .activate_first(&self.origin, self.owner_nonce(), clean_end)
            .map_err(Into::into)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        ReadLease::authorize(self)
    }
    #[cfg(feature = "service-lighting-v1")]
    fn authorize_frame(&self) -> Option<ReadAdmission> {
        ReadLease::authorize_frame(self)
    }
    #[cfg(feature = "service-profile-triggers-v1")]
    fn authorize_storage(&self) -> bool {
        ReadLease::authorize_storage(self)
    }
    fn revoke(&self) {
        ReadLease::revoke(self);
    }
    fn retire(&self) -> io::Result<()> {
        ReadLease::retire(self)
    }
    fn confirm_drained(&self) -> io::Result<()> {
        confirm_original(&self.state, || self.origin.confirm_transport_drain())
    }
}
impl Drop for ReadLease {
    fn drop(&mut self) {
        if self.state.load(Ordering::Acquire) != 2 {
            // A worker fault, cancellation or dropped source preserves custody.
            std::mem::forget(
                self.resources
                    .get_mut()
                    .unwrap_or_else(|e| e.into_inner())
                    .take(),
            );
            std::mem::forget(self.origin.clone());
        }
    }
}

/// What a status publishes of a composed GPU clock lane
/// (`Runtime::publish_gpu_clock_lane`).
#[cfg(feature = "service-gpu-clock-tuning-v1")]
pub(super) struct GpuClockPublication {
    /// Whether the installed GPU may take tuning: false once its driver
    /// refused clock offsets (`thermal_gpu::Lane::writable`).
    pub(super) writable: bool,
    /// The managed offsets the lane last confirmed, if any.
    pub(super) confirmed: Option<serde_json::Value>,
}

/// The GPU clock lane as a status publishes it: None without a composed
/// lane.
#[cfg(feature = "service-gpu-clock-tuning-v1")]
pub(super) type GpuClockLane = Rc<dyn Fn() -> Option<GpuClockPublication>>;

/// The cooling pad whose status every publication carries, once composed.
#[cfg(feature = "service-cooling-pad-v1")]
type PadCell = Rc<std::cell::OnceCell<Arc<crate::cooling_pad::runtime::Shared>>>;
#[cfg(feature = "service-cooling-pad-v1")]
fn with_cooling_pad(pad: &PadCell, value: Snapshot) -> Snapshot {
    match pad.get() {
        Some(pad) => {
            value.with_cooling_pad(crate::cooling_pad::documents::status_value(&pad.status()))
        }
        None => value,
    }
}

// Cloned for each maintenance pass, monitor run and request, and dropped
// with it. The reader is large only where live readings sit beside the
// widest writer set; boxing it would add an indirection to every read to
// save a copy of a few hundred bytes per operation.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub(super) enum MailboxSource {
    Reader(ReadSource),
    NoReader {
        origin: Arc<dyn super::status_source::StatusOrigin>,
        retired: Arc<std::sync::atomic::AtomicBool>,
        #[cfg(feature = "service-cooling-pad-v1")]
        cooling_pad: PadCell,
    },
}
impl MailboxSource {
    /// The reader's guardian reservation handle, which the status projection
    /// shares; without a reader nothing writes, and status takes its own.
    #[cfg(feature = "service-fan-stop-v1")]
    pub(super) fn fan_stop_startup(&self) -> super::fan_stop_startup::Startup {
        match self {
            Self::Reader(reader) => reader.fan_stop_startup().clone(),
            Self::NoReader { .. } => Default::default(),
        }
    }
    /// Whether the last thermal observation confirmed manual fans
    /// (`ReadSource::confirmed_manual_fans`); without a reader, none did.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn confirmed_manual_fans(&self) -> bool {
        matches!(self, Self::Reader(reader) if reader.confirmed_manual_fans())
    }
    /// Publishes `lane` in every status the reader projects
    /// (`ReadSource::project_beside_thermal`); without a reader there is no
    /// confirmed state to publish it in.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    pub(super) fn publish_gpu_clock_lane(&self, lane: GpuClockLane) {
        if let Self::Reader(reader) = self {
            *reader.gpu_clock_lane.borrow_mut() = Some(lane);
        }
    }
    /// Publishes `pad`'s status in every status from now on, whether or not
    /// the laptop has a reader.
    #[cfg(feature = "service-cooling-pad-v1")]
    pub(super) fn publish_cooling_pad(&self, pad: &Arc<crate::cooling_pad::runtime::Shared>) {
        let cell = match self {
            Self::Reader(reader) => &reader.cooling_pad,
            Self::NoReader { cooling_pad, .. } => cooling_pad,
        };
        let _ = cell.set(pad.clone());
    }
    /// `value`, the latest publication, with the pad's status and the other
    /// facts a publication is given now.
    #[cfg(feature = "service-cooling-pad-v1")]
    pub(super) fn project_cooling_pad(&self, value: Snapshot) -> Snapshot {
        match self {
            Self::Reader(reader) => reader.project_device(reader.project_public(value)),
            Self::NoReader { cooling_pad, .. } => with_cooling_pad(cooling_pad, value),
        }
    }
    /// `ReadSource::curve_temperatures`; without a reader there is no sample.
    #[cfg(feature = "service-cooling-pad-v1")]
    pub(super) fn curve_temperatures(
        &self,
        cpu: bool,
        gpu: bool,
        until: Instant,
    ) -> Option<impl Future<Output = Option<openblade_domain::fan_curve::Temperatures>> + use<>>
    {
        match self {
            Self::Reader(reader) => reader.curve_temperatures(cpu, gpu, until),
            Self::NoReader { .. } => None,
        }
    }
    /// The reader's confirmed thermal drift (`thermal_drift`); without a
    /// reader, a tracker nothing observes.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn drift(&self) -> Arc<Mutex<super::thermal_drift::Tracker>> {
        match self {
            Self::Reader(reader) => reader.drift.clone(),
            Self::NoReader { .. } => Arc::default(),
        }
    }
    /// What the reader's process could not fold as it began
    /// (`continuity::fold_earlier`).
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    pub(super) fn fold_failures(&self) -> &[String] {
        match self {
            Self::Reader(reader) => &reader.fold_failures,
            Self::NoReader { .. } => &[],
        }
    }
    /// The sealed segments of the thermal history, once it was read.
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    pub(super) fn sealed_segments(&self) -> Option<u64> {
        match self {
            Self::Reader(reader) => reader.segments.get(),
            Self::NoReader { .. } => None,
        }
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn fatal_evidence(&self) -> Arc<Mutex<Option<&'static str>>> {
        match self {
            Self::Reader(reader) => reader.fatal.clone(),
            Self::NoReader { .. } => Arc::default(),
        }
    }
    pub(super) fn acquire(origin: Arc<Origin>) -> io::Result<Self> {
        let actual = origin.clone();
        Self::compose(origin, || ReadSource::acquire(actual))
    }
    pub(super) fn compose(
        origin: Arc<dyn super::status_source::StatusOrigin>,
        acquire_before_worker: impl FnOnce() -> io::Result<ReadSource>,
    ) -> io::Result<Self> {
        origin.verify()?;
        let result = acquire_before_worker();
        // Invalid startup custody or genuine origin loss remains fatal. Every
        // error before ReadSource construction proves only this attempt had no
        // firmware worker; it says nothing about earlier acquisition markers.
        origin.verify()?;
        Ok(match result {
            Ok(reader) => Self::Reader(reader),
            Err(_) => Self::NoReader {
                origin,
                retired: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                #[cfg(feature = "service-cooling-pad-v1")]
                cooling_pad: Rc::default(),
            },
        })
    }
    pub(super) fn decorate(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
        metadata: Arc<Publication>,
    ) -> io::Result<()> {
        match self {
            Self::Reader(reader) => reader.decorate(publisher, Some(metadata)),
            #[cfg_attr(not(feature = "service-cooling-pad-v1"), allow(unused_variables))]
            source @ Self::NoReader { .. } => {
                let current = publisher.borrow().clone();
                // Every cause before the first device read ends here, an owner
                // record that cannot be read included.
                let reason = " OpenBlade could not start reading this laptop, so its settings and controls are unavailable. Restart the laptop. If this message stays, report it to the OpenBlade project.";
                let unread = |base: &Snapshot| {
                    base.unavailable_mailbox(current.active.revision(), reason, false)
                        .with_controls_off(Some(ControlsOff::LaptopReadUnavailable))
                };
                let mut next = Publication {
                    active: unread(&metadata.active),
                    inactive: unread(&metadata.inactive),
                };
                #[cfg(feature = "service-cooling-pad-v1")]
                {
                    next.active = source.project_cooling_pad(next.active);
                    next.inactive = source.project_cooling_pad(next.inactive);
                }
                if !next.publishes_as(&current)? {
                    let revision = current.active.revision().checked_add(1).ok_or_else(deny)?;
                    next.active.set_observation_revision(revision);
                    next.inactive.set_observation_revision(revision);
                    publisher.send_replace(Arc::new(next));
                }
                Ok(())
            }
        }
    }
    /// `ReadSource::rebase_mutation`; without a reader no later reading exists.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn rebase_mutation(&self, status: &Snapshot, latest: &Snapshot) -> Snapshot {
        match self {
            Self::Reader(reader) => reader.rebase_mutation(status, latest),
            Self::NoReader { .. } => status.rebase_thermal_mutation(latest),
        }
    }
    pub(super) fn next_refresh(&self) -> Option<Instant> {
        match self {
            Self::Reader(reader) => reader.next_refresh(),
            Self::NoReader { .. } => None,
        }
    }
    pub(super) fn observe(
        &self,
        snapshot: Snapshot,
        deadline: Instant,
        publisher: watch::Sender<Arc<Publication>>,
    ) -> Observation {
        match self {
            Self::Reader(reader) => reader.observe(snapshot, deadline, publisher),
            Self::NoReader { .. } => Box::pin(async { Ok(None) }),
        }
    }
    /// One presence probe outcome (`ReadSource::probed`); nothing without a
    /// reader.
    pub(super) fn probed(&self, present: bool) {
        if let Self::Reader(reader) = self {
            reader.probed(present);
        }
    }
    /// The read the source owes (`ReadSource::verification_read`); none
    /// without a reader.
    pub(super) fn verification_read(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
    ) -> Option<(Instant, Observation)> {
        match self {
            Self::Reader(reader) => reader.verification_read(publisher),
            Self::NoReader { .. } => None,
        }
    }
    pub(super) async fn stop(&self) -> io::Result<()> {
        match self {
            Self::Reader(reader) => reader.stop().await,
            Self::NoReader { retired, .. } => {
                retired.store(true, Ordering::Release);
                Ok(())
            }
        }
    }
    pub(super) fn confirm_drained(&self) -> io::Result<()> {
        match self {
            Self::Reader(reader) => reader.confirm_drained(),
            Self::NoReader {
                origin, retired, ..
            } if retired.load(Ordering::Acquire) => origin.confirm_transport_drain(),
            _ => Err(deny()),
        }
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Debug)]
struct UnresolvedSettlement(io::Error);
#[cfg(feature = "service-thermal-mutation-v1")]
impl std::fmt::Display for UnresolvedSettlement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl std::error::Error for UnresolvedSettlement {}

// Last getter completion owns this monotonic age; status refresh never renews it.
pub(super) const RETENTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a read that completed at `completed` is still retained at `now`.
fn retained(completed: Instant, now: Instant) -> bool {
    now.checked_duration_since(completed).unwrap_or_default() < RETENTION_WINDOW
}

#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum MutationPhase {
    #[default]
    Idle,
    ReaderDrain,
    Active,
    Fenced,
}

#[cfg(feature = "service-thermal-mutation-v1")]
type PermitRef = Arc<dyn crate::discovery::performance::mutation::Permit>;
#[cfg(feature = "service-thermal-mutation-v1")]
type IntentFn = Rc<dyn Fn(Snapshot) -> io::Result<Snapshot>>;
#[cfg(feature = "service-thermal-mutation-v1")]
type ExpiryFn = Rc<dyn Fn() -> Option<Instant>>;
/// What the saved store holds that refuses every write: an unsettled journal
/// row, and whether native owns HyperBoost (`ReadSource::write_fence`).
#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Clone, Copy, Default)]
pub(super) struct WriteFence {
    pub(super) pending: bool,
    pub(super) owns_hyperboost: bool,
    /// The subsystems (`observation::subsystem`) of a journaled write that may
    /// have been submitted and is not settled: a row, not a write in flight.
    pub(super) unconfirmed: u8,
    /// The same for a write no journal row records: the lighting doubt
    /// and an uncertain GPU clock submission.
    pub(super) in_doubt: u8,
    /// The journal's last row is not settled (`Storage::row_unsettled`), as it
    /// is not while its own write job runs (`ReadSource::runs_its_row`).
    pub(super) row_unsettled: bool,
    /// The same, and nothing in this process will settle it
    /// (`Storage::row_left_open`).
    pub(super) row_open: bool,
    /// The saved settings hold every write through this store
    /// (`Storage::configuration_held`).
    pub(super) settings_held: bool,
    /// So does the journal (`Storage::journal_held`).
    pub(super) journal_held: bool,
}
/// The subsystem of the write `entry` leaves unconfirmed, or none: a settled
/// row, and a Prepared one, which reached no submission (managed
/// `SeedNativeHandback` holds neither).
#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) fn entry_subsystem(entry: &crate::thermal_history::Entry) -> u8 {
    if entry.progress == 0 || openblade_domain::thermal_mutation::settled(entry.progress) {
        0
    } else if entry.battery.is_some() || entry.tfc.is_some() {
        subsystem::BATTERY
    } else if entry.fan.is_some() {
        subsystem::FANS
    } else {
        subsystem::PERFORMANCE
    }
}
/// The runtime's cached store as a fence, or `None` before it has captured one.
#[cfg(feature = "service-thermal-mutation-v1")]
type FenceFn = Rc<dyn Fn() -> Option<WriteFence>>;
/// The public machine facts the runtime decides at each status (`retain_public`).
#[cfg(feature = "service-lighting-policy-v1")]
type PublicFn = Rc<dyn Fn(Snapshot) -> Snapshot>;
/// The Windows Dynamic Lighting advisory for the model a status verifies
/// (`retain_advisory`).
#[cfg(feature = "service-dynamic-lighting-v1")]
type AdvisoryFn = Rc<dyn Fn(Option<&str>) -> Option<openblade_domain::dynamic_lighting::Advisory>>;
#[cfg(feature = "service-thermal-mutation-v1")]
type MutationLane = (Worker<ReadAdmission>, PermitRef);

#[derive(Clone)]
pub(super) struct ReadSource {
    // One first-cause record spans reader admission and canceled mutation completion.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fatal: Arc<Mutex<Option<&'static str>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    factories: Option<Rc<MutationFactories>>,
    lease: Arc<dyn ReadCustody>,
    // `ReadLease::fold_failures`, for the diagnostic history.
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    fold_failures: Rc<[String]>,
    #[cfg(all(
        feature = "service-thermal-mutation-v1",
        feature = "service-diagnostics-export-v1"
    ))]
    pub(super) segments: super::ownership::durable::SegmentCount,
    worker: Rc<RefCell<Worker<ReadAdmission>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    mutation: Rc<RefCell<Option<MutationLane>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    activated: Rc<std::cell::Cell<bool>>,
    // A read job ended in an error, and its custody was revoked for it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    reader_lost: Rc<std::cell::Cell<bool>>,
    // The owner run's record, which the first change opens, may not have been
    // stored: this process never writes.
    #[cfg(feature = "service-thermal-mutation-v1")]
    run_unrecorded: Rc<std::cell::Cell<bool>>,
    // Whether the journal ended in an unsettled row before the running write
    // job (`job_started`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    row_unsettled_before: Rc<std::cell::Cell<bool>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    phase: Rc<std::cell::Cell<MutationPhase>>,
    // Retain original request/owner proof after uncertain settlement; never retry.
    #[cfg(feature = "service-thermal-mutation-v1")]
    unsettled: Rc<RefCell<Option<PermitRef>>>,
    // The read lane: one observation or mutation job at a time
    // (`enter_observation`).
    operation: Rc<tokio::sync::Mutex<()>>,
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    registration_pause: Rc<std::cell::Cell<u8>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    intent: Rc<RefCell<Option<IntentFn>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    saved_view: Rc<std::cell::OnceCell<IntentFn>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    battery_intent: Rc<RefCell<Option<IntentFn>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    battery_expiry: Rc<RefCell<Option<ExpiryFn>>>,
    #[cfg(feature = "service-thermal-mutation-v1")]
    write_fence: Rc<std::cell::OnceCell<FenceFn>>,
    // The fence of the durable journal before any capture, read once at
    // composition and kept: nothing in this process writes the journal before
    // the first capture. A failed read is not kept and is read again.
    #[cfg(feature = "service-thermal-mutation-v1")]
    journal_verdict: Rc<RefCell<Option<WriteFence>>>,
    // The public facts every view carries whichever user's policy is
    // retained (`project_public`): the lighting renderer ownership.
    #[cfg(feature = "service-lighting-policy-v1")]
    public: Rc<std::cell::OnceCell<PublicFn>>,
    // The cooling pad's status, which is the laptop's in no way
    // (`project_device`).
    #[cfg(feature = "service-cooling-pad-v1")]
    cooling_pad: PadCell,
    // The Agent's Dynamic Lighting observation (`with_advisory`).
    #[cfg(feature = "service-dynamic-lighting-v1")]
    advisory: Rc<std::cell::OnceCell<AdvisoryFn>>,
    // Managed `PerformanceShortcutPreview`, published with every active
    // status (`current_policy`).
    #[cfg(feature = "service-performance-shortcut-v1")]
    shortcut_preview: Rc<RefCell<Option<crate::service_status::ShortcutPreview>>>,
    // What one-shot laptop-control requests confirmed (`with_one_shot`).
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    one_shot: Rc<RefCell<crate::service_status::OneShotStatus>>,
    // Why the pending record pauses control writes (`laptop_control_pause`):
    // `None` until the record was read, and again once a one-shot job drained.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    one_shot_pause: Rc<RefCell<Option<Option<String>>>>,
    // The guardian reservation read at start (`laptop_control_pause`,
    // `observe_at`), shared with the status projection.
    #[cfg(feature = "service-fan-stop-v1")]
    fan_stop_startup: super::fan_stop_startup::Startup,
    // When each battery and laptop-control getter is read again.
    #[cfg(any(
        feature = "service-battery-policy-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    controls: Rc<control_readings::Cadence>,
    // The runtime's battery observation (`accept_controls`,
    // `with_battery_reading`).
    #[cfg(feature = "service-battery-policy-v1")]
    battery_sink: control_readings::SinkCell,
    last: Rc<RefCell<Option<(Snapshot, Instant)>>>,
    /// The device verification: the last confirmed read's admission, the
    /// presence probe's misses and the read owed (`device_verification`).
    verification: Rc<device_verification::Cadence>,
    /// The pause after an unanswered thermal read, reported by the read and
    /// mutation workers.
    thermal_pause: thermal_pause::ThermalPause,
    /// The source-reviewed laptop the last stored reading is of, or none when
    /// it is the exact RZ09-0581's (`project_device`).
    reviewed: Rc<std::cell::Cell<Option<&'static ModelContract>>>,
    // Confirmed thermal drift (`thermal_drift`), shared with the runtime's
    // permits, which decide on the worker thread.
    #[cfg(feature = "service-profile-triggers-v1")]
    drift: Arc<Mutex<super::thermal_drift::Tracker>>,
    // The GPU clock lane's publication, set by the runtime that composes it
    // (`Runtime::publish_gpu_clock_lane`); unset publishes no lane.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    gpu_clock_lane: Rc<RefCell<Option<GpuClockLane>>>,
    #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
    driver_mode: Rc<driver_mode::Cadence>,
    #[cfg(feature = "service-live-readings-v1")]
    live: Rc<live_readings::Host>,
    #[cfg(feature = "service-live-readings-v1")]
    firmware: Rc<firmware_versions::Host>,
    #[cfg(feature = "service-live-readings-v1")]
    gpu: Rc<gpu_temperature::Host>,
    #[cfg(feature = "service-live-readings-v1")]
    cpu: Rc<cpu_temperature::Host>,
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    fan_stop_supply: Rc<fan_stop_supply::Supply>,
    #[cfg(feature = "service-power-observation-v1")]
    power_observer: Rc<power_observation::Observer>,
    metadata: Rc<RefCell<Option<Arc<Publication>>>>,
}
impl ReadSource {
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(super) fn registration_pause_for_tests(&self) -> Rc<std::cell::Cell<u8>> {
        self.registration_pause.clone()
    }
    pub(super) fn acquire(origin: Arc<Origin>) -> io::Result<Self> {
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let power = fan_stop_supply::NativePower(origin.clone());
        let lease = ReadLease::acquire(origin)?;
        #[cfg(all(
            feature = "service-thermal-mutation-v1",
            feature = "service-diagnostics-export-v1"
        ))]
        let (fold_failures, segments) = (
            lease.fold_failures.iter().cloned().collect(),
            lease.segments.clone(),
        );
        let source = Self::compose(lease, |custody| {
            native_read_worker(move || custody.authorize())
        });
        #[cfg(all(
            feature = "service-thermal-mutation-v1",
            feature = "service-diagnostics-export-v1"
        ))]
        let source = Self {
            fold_failures,
            segments,
            ..source
        };
        // The Fan Stop supply query reads Windows power as a request
        // capture does.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let source = {
            let power: Arc<dyn fan_stop_supply::Power> = Arc::new(power);
            Self {
                fan_stop_supply: Rc::new(fan_stop_supply::Supply::with_power(power.clone())),
                #[cfg(feature = "service-power-observation-v1")]
                power_observer: Rc::new(power_observation::Observer::with_power(power)),
                ..source
            }
        };
        #[cfg(feature = "service-thermal-mutation-v1")]
        let source = source.with_mutation(MutationFactories::native());
        // Only the acquired production source reads Windows battery state,
        // firmware versions and the GPU and CPU temperatures.
        #[cfg(feature = "service-live-readings-v1")]
        let source = Self {
            live: Rc::new(live_readings::Host::new(Rc::new(live_readings::Windows))),
            firmware: Rc::new(firmware_versions::Host::new(Arc::new(
                firmware_versions::Windows,
            ))),
            // No test build has the Windows GPU probes or the installed
            // helper's reader: a test that got here would sample neither.
            #[cfg(not(test))]
            gpu: Rc::new(gpu_temperature::Host::new(
                gpu_temperature::windows_sampler(),
            )),
            #[cfg(not(test))]
            cpu: Rc::new(cpu_temperature::Host::installed()),
            ..source
        };
        Ok(source)
    }
    #[cfg(all(test, feature = "service-live-readings-v1"))]
    fn with_cpu_for_tests(self, cpu: cpu_temperature::Host) -> Self {
        Self {
            cpu: Rc::new(cpu),
            ..self
        }
    }
    #[cfg(all(test, feature = "service-live-readings-v1"))]
    fn with_firmware_capture_for_tests(self, capture: Arc<dyn firmware_versions::Capture>) -> Self {
        Self {
            firmware: Rc::new(firmware_versions::Host::new(capture)),
            ..self
        }
    }
    /// Names the laptop `model` in the firmware versions, as the capture does.
    #[cfg(all(test, feature = "service-dynamic-lighting-v1"))]
    pub(super) fn identify_laptop_for_tests(&self, model: &str) {
        self.firmware.identify_for_tests(model);
    }
    #[cfg(all(test, feature = "service-live-readings-v1"))]
    fn with_gpu_for_tests(self, factory: gpu_temperature::Factory) -> Self {
        Self {
            gpu: Rc::new(gpu_temperature::Host::new(factory)),
            ..self
        }
    }
    #[cfg(all(test, feature = "service-live-readings-v1"))]
    fn with_live_capture_for_tests(self, capture: Rc<dyn live_readings::Capture>) -> Self {
        Self {
            live: Rc::new(live_readings::Host::new(capture)),
            ..self
        }
    }
    pub(super) fn compose(
        lease: Arc<dyn ReadCustody>,
        factory: impl FnOnce(Arc<dyn ReadCustody>) -> Worker<ReadAdmission>,
    ) -> Self {
        #[cfg(feature = "service-thermal-mutation-v1")]
        let fatal = Arc::default();
        #[cfg(feature = "service-thermal-mutation-v1")]
        let lease: Arc<dyn ReadCustody> = Arc::new(GuardedReadCustody {
            original: lease,
            fatal: Arc::clone(&fatal),
        });
        let worker = factory(lease.clone());
        #[cfg(feature = "service-profile-triggers-v1")]
        #[cfg_attr(not(feature = "service-hyperboost-v1"), allow(unused_mut))]
        let mut drift = super::thermal_drift::Tracker::default();
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if lease.hyperboost_disowned() {
            drift.leave_hyperboost();
        }
        Self {
            #[cfg(feature = "service-thermal-mutation-v1")]
            fatal,
            lease,
            #[cfg(all(
                feature = "service-thermal-mutation-v1",
                feature = "service-diagnostics-export-v1"
            ))]
            fold_failures: Rc::default(),
            #[cfg(all(
                feature = "service-thermal-mutation-v1",
                feature = "service-diagnostics-export-v1"
            ))]
            segments: Default::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            factories: None,
            worker: Rc::new(RefCell::new(worker)),
            #[cfg(feature = "service-thermal-mutation-v1")]
            mutation: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            activated: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            reader_lost: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            run_unrecorded: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            row_unsettled_before: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            phase: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            unsettled: Rc::default(),
            operation: Rc::default(),
            #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
            registration_pause: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            intent: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            saved_view: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            battery_intent: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            battery_expiry: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            write_fence: Rc::default(),
            #[cfg(feature = "service-thermal-mutation-v1")]
            journal_verdict: Rc::default(),
            #[cfg(feature = "service-lighting-policy-v1")]
            public: Rc::default(),
            #[cfg(feature = "service-cooling-pad-v1")]
            cooling_pad: Rc::default(),
            #[cfg(feature = "service-dynamic-lighting-v1")]
            advisory: Rc::default(),
            #[cfg(feature = "service-performance-shortcut-v1")]
            shortcut_preview: Rc::default(),
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            one_shot: Rc::default(),
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            one_shot_pause: Rc::default(),
            #[cfg(feature = "service-fan-stop-v1")]
            fan_stop_startup: Default::default(),
            #[cfg(any(
                feature = "service-battery-policy-v1",
                feature = "service-one-shot-laptop-controls-v1"
            ))]
            controls: Rc::default(),
            #[cfg(feature = "service-battery-policy-v1")]
            battery_sink: Rc::default(),
            last: Rc::default(),
            verification: Rc::default(),
            thermal_pause: Default::default(),
            reviewed: Rc::default(),
            #[cfg(feature = "service-profile-triggers-v1")]
            drift: Arc::new(Mutex::new(drift)),
            #[cfg(feature = "service-gpu-clock-tuning-v1")]
            gpu_clock_lane: Rc::default(),
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            driver_mode: Rc::default(),
            #[cfg(feature = "service-live-readings-v1")]
            live: Rc::new(live_readings::Host::new(Rc::new(
                live_readings::Unavailable,
            ))),
            #[cfg(feature = "service-live-readings-v1")]
            firmware: Rc::new(firmware_versions::Host::none()),
            #[cfg(feature = "service-live-readings-v1")]
            gpu: Rc::new(gpu_temperature::Host::none()),
            #[cfg(feature = "service-live-readings-v1")]
            cpu: Rc::new(cpu_temperature::Host::none()),
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            fan_stop_supply: Rc::default(),
            #[cfg(feature = "service-power-observation-v1")]
            power_observer: Rc::default(),
            metadata: Rc::default(),
        }
    }
    /// Managed `ReadForFanStopAsync` for the automatic Fan Stop monitor
    /// started at `started`: one CPU sample and one `Reader::FAN_STOP` GPU
    /// sample on this source's own temperature workers, which live readings
    /// share, side by side and both bounded by `FAN_STOP_SAMPLE_AGE` from
    /// `started`, managed's linked `CancelAfter(MaximumSampleAge)`. It sends
    /// no HID traffic and never stops the reader.
    ///
    /// None, with nothing queued on either worker, when a worker has a
    /// sample running and another waiting, has no source or has stopped,
    /// or when the bound has passed. Managed's source queues on its
    /// semaphore instead; a refused sample is an invalid one.
    ///
    /// The future yields a reading only when both samples answered and it
    /// completes before the bound, as managed's sample counts as cancelled
    /// once its linked token has fired, however late the pass resumes. The
    /// caller still stamps the sample's age for the domain's
    /// `thermal::is_valid_sample`, which judges the values; nothing is
    /// judged here.
    #[cfg(all(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-client-v1"
    ))]
    // The automatic monitor is its only caller, so a build without it has
    // none.
    #[cfg_attr(
        not(any(test, feature = "service-fan-stop-automatic-v1")),
        allow(dead_code)
    )]
    pub(super) fn fan_stop_temperatures(
        &self,
        started: Instant,
    ) -> Option<impl Future<Output = Option<openblade_domain::fan_stop::sampler::Reading>> + use<>>
    {
        let until = started + FAN_STOP_SAMPLE_AGE;
        // The GPU worker's queue cannot be reserved, so the CPU reader's
        // place is held while the GPU is asked: a refusal by either queues
        // nothing, and no abandoned request keeps a waiting place.
        let cpu = self.cpu.reserve_until(until)?;
        let gpu = self
            .gpu
            .request_for(crate::gpu_sampler::Reader::FAN_STOP, until)?;
        let cpu = cpu.request();
        Some(async move {
            let (cpu, gpu) = tokio::join!(cpu.answer(), gpu.answer());
            let (cpu, gpu) = (cpu?, gpu?);
            if Instant::now() >= until {
                return None;
            }
            Some(openblade_domain::fan_stop::sampler::Reading {
                cpu,
                gpu: gpu.celsius,
                gpu_inactive: gpu.inactive,
                gpu_powered_down: gpu.powered_down,
            })
        })
    }
    /// Managed `ReadForFanCurveAsync` for the manual fan curve loop: one CPU
    /// sample and one `Reader::FAN_CURVE` GPU sample on this source's own
    /// temperature workers, side by side and both bounded by `until`. It
    /// sends no HID traffic and never stops the reader.
    ///
    /// None, with nothing queued on either worker, when a worker is busy,
    /// has no source or has stopped, or when the bound has passed; the loop
    /// then has no sample this tick. A sample that answered carries what
    /// each worker read, a missing value included, which the curve's safety
    /// rules judge (`fan_curve::targets`).
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn fan_curve_temperatures(
        &self,
        until: Instant,
    ) -> Option<impl Future<Output = Option<openblade_domain::fan_curve::Temperatures>> + use<>>
    {
        self.curve_temperatures(true, true, until)
    }
    /// That sample of the sources a curve uses. The cooling pad's curve may
    /// use one alone, and then the other worker is not asked, so an idle GPU
    /// is not woken for it.
    #[cfg(any(feature = "service-fan-curve-v1", feature = "service-cooling-pad-v1"))]
    pub(super) fn curve_temperatures(
        &self,
        cpu: bool,
        gpu: bool,
        until: Instant,
    ) -> Option<impl Future<Output = Option<openblade_domain::fan_curve::Temperatures>> + use<>>
    {
        let cpu = match cpu {
            true => Some(self.cpu.reserve_until(until)?),
            false => None,
        };
        let gpu = match gpu {
            true => Some(
                self.gpu
                    .request_for(crate::gpu_sampler::Reader::FAN_CURVE, until)?,
            ),
            false => None,
        };
        let cpu = cpu.map(|cpu| cpu.request());
        Some(async move {
            let (cpu, gpu) = tokio::join!(
                async {
                    match cpu {
                        Some(cpu) => cpu.answer().await,
                        None => Some(None),
                    }
                },
                async {
                    match gpu {
                        Some(gpu) => gpu.answer().await,
                        None => Some(Default::default()),
                    }
                }
            );
            let (cpu, gpu) = (cpu?, gpu?);
            if Instant::now() >= until {
                return None;
            }
            Some(openblade_domain::fan_curve::Temperatures {
                cpu,
                gpu: gpu.celsius,
                gpu_inactive: gpu.inactive,
                gpu_powered_down: gpu.powered_down,
            })
        })
    }
    /// A request's confirmed lighting members, retained for the read cadence
    /// and projected on the status it publishes.
    #[cfg(feature = "service-lighting-policy-v1")]
    pub(super) fn project_lighting(
        &self,
        status: Snapshot,
        reading: (Option<Option<u8>>, Option<Option<i32>>),
    ) -> Snapshot {
        self.record_lighting(reading.0, reading.1);
        status.with_lighting_reading(reading.0, reading.1)
    }
    /// Joins what a lighting request left the confirmed lighting members
    /// (`Snapshot::with_lighting_reading`) to the retained thermal read, so
    /// each later projection of that read (`decorate`) carries them until the
    /// next thermal read replaces it. That read does not read lighting (slice
    /// L2), so it confirms no lighting.
    #[cfg(feature = "service-lighting-v1")]
    pub(super) fn record_lighting(
        &self,
        brightness: Option<Option<u8>>,
        logo: Option<Option<i32>>,
    ) {
        if let Some((thermal, _)) = self.last.borrow_mut().as_mut() {
            *thermal = thermal.clone().with_lighting_reading(brightness, logo);
        }
    }
    pub(super) fn decorate(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
        metadata: Option<Arc<Publication>>,
    ) -> io::Result<()> {
        self.decorate_at(publisher, metadata, Instant::now())
    }
    fn decorate_at(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
        metadata: Option<Arc<Publication>>,
        now: Instant,
    ) -> io::Result<()> {
        if let Some(metadata) = metadata {
            *self.metadata.borrow_mut() = Some(metadata);
        }
        let current = publisher.borrow().clone();
        let metadata = self
            .metadata
            .borrow()
            .clone()
            .unwrap_or_else(|| current.clone());
        // Authorization loss is sticky in the custody object, independent of
        // metadata origin. Never turn its failure into a metadata endpoint error.
        let authorized = self.lease.authorize().is_some();
        #[cfg(feature = "service-thermal-mutation-v1")]
        self.lease.verify_integrity()?;
        let last = self.last.borrow();
        let thermal = last
            .as_ref()
            .filter(|(_, completed)| retained(*completed, now));
        // Past the confirmed state's retention, the capability record stays
        // identified while the device is verified, as managed's verified
        // status keeps its record between observations.
        let identified = self.retained_verified();
        let project = |base: &Snapshot| match thermal {
            Some((thermal, _)) => {
                let retained = base.retained_mailbox(thermal, current.active.revision());
                if authorized {
                    retained
                } else {
                    retained.read_revoked()
                }
            }
            None => base.unavailable_mailbox(
                current.active.revision(),
                if last.is_some() {
                    " Last thermal observation expired; current settings are unavailable."
                } else if !authorized {
                    " Thermal reader is revoked or unavailable; no fresh read is confirmed."
                } else {
                    " No fresh thermal read is confirmed."
                },
                identified,
            ),
        };
        #[cfg(feature = "service-thermal-mutation-v1")]
        let project = |base: &Snapshot| self.current_policy(project(base));
        // A composition without a writer has no policy projection, so its
        // final step is the device projection alone.
        #[cfg(not(feature = "service-thermal-mutation-v1"))]
        let project = |base: &Snapshot| Ok::<_, io::Error>(self.project_device(project(base)));
        let mut next = Publication {
            active: project(&metadata.active)?,
            inactive: project(&metadata.inactive)?,
        };
        // Managed battery health is device-independent status: the first
        // status captures it, and a power-source change retries it while null.
        #[cfg(feature = "service-live-readings-v1")]
        {
            self.live
                .power_source(metadata.active.active_power_source());
            let health = self.live.battery_health();
            next.active = next.active.with_battery_health(health);
            next.inactive = next.inactive.with_battery_health(health);
            // Managed captures firmware versions once, at start. The worker
            // reads them off this path, so a status before it finishes has none.
            let firmware = self.firmware.poll(now);
            next.active = next.active.with_firmware_versions(firmware.clone());
            next.inactive = next.inactive.with_firmware_versions(firmware);
            // The advisory is for the model those versions name.
            #[cfg(feature = "service-dynamic-lighting-v1")]
            {
                next.active = self.with_advisory(next.active);
                next.inactive = self.with_advisory(next.inactive);
            }
        }
        if next.publishes_as(&current)? {
            return Ok(());
        }
        let revision = current.active.revision().checked_add(1).ok_or_else(deny)?;
        next.active.set_observation_revision(revision);
        next.inactive.set_observation_revision(revision);
        publisher.send_replace(Arc::new(next));
        Ok(())
    }
    /// The final step of every publication, whatever base it was built from
    /// (a subscription refresh, `getStatus`, a read or mutation reply, a
    /// battery update or a maintenance message): the device facts this
    /// source decides now.
    ///
    /// - `deviceVerified` (`Snapshot::with_device_verification`): the
    ///   status's own fresh verified read, or the source's verification
    ///   (`holds_verification`). A metadata base never read the device, so
    ///   only this step can verify it, and a status that was verified when
    ///   another publisher copied it is withdrawn once the source's is not.
    /// - `keyboardDriverModeActive` (`Snapshot::with_keyboard_driver_mode`),
    ///   the mode held now (`driver_mode_confirmed`): managed keeps the last
    ///   confirmed mode on every status of a verified device, whether or not
    ///   that status read anything itself. Each cause that makes the held mode
    ///   unknown makes it unknown here, whatever the status brought with it.
    /// - The confirmed state's battery (`with_battery_reading`), the reading
    ///   held now whichever read or request took it, unless that
    ///   state is a source-reviewed laptop's.
    /// - The laptop-control members (`with_laptop_controls`), which a device
    ///   that is not verified has none of.
    /// - The special-key capability, which follows that verification and the
    ///   Service's confirmed Driver mode (`Snapshot::with_special_keys`).
    /// - The cooling pad's own status, once composed.
    /// - The Windows Dynamic Lighting advisory of the verified model
    ///   (`with_advisory`).
    /// - A source-reviewed laptop's own capability record and support basis
    ///   (`Snapshot::with_reviewed_model`), over every member another step
    ///   took from the exact RZ09-0581.
    ///
    /// A publication that derives `writesBlocked` derives it before this
    /// step, which can only add a block.
    pub(super) fn project_device(&self, value: Snapshot) -> Snapshot {
        let value = value
            .with_device_verification(self.holds_verification())
            .with_observation(self.verification.transient());
        // One sample for both: a second could lapse or lose its admission
        // between them.
        #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
        let driver_mode = self.driver_mode_confirmed();
        #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
        let value = value.with_keyboard_driver_mode(driver_mode);
        #[cfg(feature = "service-battery-policy-v1")]
        let value = self.with_battery_reading(value);
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        let value = self.with_laptop_controls(value);
        #[cfg(feature = "service-special-key-bindings-v1")]
        let value = value.with_special_keys(driver_mode == Some(true));
        #[cfg(feature = "service-cooling-pad-v1")]
        let value = with_cooling_pad(&self.cooling_pad, value);
        #[cfg(feature = "service-dynamic-lighting-v1")]
        let value = self.with_advisory(value);
        value.with_reviewed_model(self.reviewed.get())
    }
    /// `value` with the advisory its verified model has now, Unknown without
    /// one or for an unverified laptop.
    #[cfg(feature = "service-dynamic-lighting-v1")]
    fn with_advisory(&self, value: Snapshot) -> Snapshot {
        let advisory = self
            .advisory
            .get()
            .and_then(|advisory| advisory(value.verified_model_number()));
        value.with_dynamic_lighting_advisory(advisory)
    }
    /// Whether the exact RZ09-0581 is verified now (`holds_verification`).
    /// Every consumer but the published `deviceVerified` asks this: a
    /// source-reviewed laptop has no native writer, owner or loop, so for them
    /// it stays unverified.
    fn retained_verified(&self) -> bool {
        self.reviewed.get().is_none() && self.holds_verification()
    }
    /// Whether this source's confirmed read verifies the device it read now
    /// (`device_verification`): reads are admitted, under the device proof
    /// that read was confirmed under (fixed for the process in production),
    /// and the presence probe has not withdrawn it. Low power and lost
    /// custody admit no read; a session, power or suspend notice alone
    /// carries it over. It does not age, and a failed read changes nothing.
    fn holds_verification(&self) -> bool {
        self.lease
            .authorize()
            .is_some_and(|current| self.verification.holds(current))
    }
    /// One completed enumeration of the status metadata's presence probe
    /// (`ObservedStatus::publish`): whether it found the matched host with
    /// one candidate control HID. Uncounted while reads are not admitted (low
    /// power, lost custody).
    pub(super) fn probed(&self, present: bool) {
        if self.lease.authorize().is_some() {
            self.verification.probed(present);
            #[cfg(any(
                feature = "service-battery-policy-v1",
                feature = "service-one-shot-laptop-controls-v1"
            ))]
            if !present {
                self.forget_withdrawn_controls();
            }
        }
    }
    /// The read this source owes the origin tick (`device_verification`),
    /// with its deadline: one under each new read admission, and while the
    /// device is unverified and the presence probe finds it, one every
    /// `device_verification::RETRY` at most. None in low power or without
    /// read custody (no admission), or while the Fan Stop guardian blocks
    /// ordinary hardware. It is an ordinary observation
    /// job outside any ObserveState, so it asks for no live reading and no
    /// Fan Stop supply class.
    pub(super) fn verification_read(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
    ) -> Option<(Instant, Observation)> {
        let now = Instant::now();
        let admission = self.lease.authorize()?;
        #[cfg(feature = "service-fan-stop-v1")]
        if self.fan_stop_startup.blocks() {
            return None;
        }
        if !self.verification.due(admission, now) || self.read_paused(admission, now) {
            return None;
        }
        Some(self.own_read(publisher, now))
    }
    /// Whether an ordinary read under `admission` waits at `now` for the pause
    /// after an unanswered one (`thermal_pause`).
    fn read_paused(&self, admission: ReadAdmission, now: Instant) -> bool {
        self.thermal_pause.holds(now) && !self.verification.unread(admission)
    }
    /// One read job the Service makes for itself at `now`, with its deadline.
    /// An ObserveState that finds it on the read lane waits for it
    /// (`enter_observation`).
    fn own_read(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
        now: Instant,
    ) -> (Instant, Observation) {
        let deadline = now + device_verification::BUDGET;
        let current = publisher.borrow().active.clone();
        (deadline, self.observe(current, deadline, publisher.clone()))
    }
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn power_observer(&self) -> Rc<power_observation::Observer> {
        self.power_observer.clone()
    }
    /// The Windows power generation an adapter sample is owed under at `now`:
    /// only for a verified device whose reads are admitted, and not while the
    /// Fan Stop guardian blocks them or while thermal reads pause, as
    /// `verification_read`.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn power_class_due(&self, now: Instant) -> Option<u64> {
        if self.fan_stop_startup.blocks() || !self.retained_verified() {
            return None;
        }
        if self.read_paused(self.lease.authorize()?, now) {
            return None;
        }
        self.power_observer.due(now)
    }
    /// One read job carrying one adapter sample. It serves no ObserveState, so
    /// it asks for no live reading.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn power_class_read(
        &self,
        publisher: &watch::Sender<Arc<Publication>>,
        generation: u64,
    ) -> (Instant, Observation) {
        self.power_observer.ask(generation);
        self.own_read(publisher, Instant::now())
    }
    /// Publishes the retained status again after what it projects changed.
    #[cfg(feature = "service-power-observation-v1")]
    pub(super) fn republish(&self, publisher: &watch::Sender<Arc<Publication>>) -> io::Result<()> {
        self.decorate(publisher, None)
    }
    #[cfg(all(test, feature = "service-thermal-mutation-v1"))]
    pub(super) fn idle_for_tests(&self) -> bool {
        self.phase.get() == MutationPhase::Idle
    }
    /// Whether the last thermal observation confirmed manual fans, the
    /// confirmed fans managed `DeviceSubsystemOrder.ForTransition` orders by.
    /// Managed retains its confirmed state between observations, so an
    /// observation past the retention window still counts. It chooses a
    /// reconciliation's order only: each step reads firmware again.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn confirmed_manual_fans(&self) -> bool {
        self.last
            .borrow()
            .as_ref()
            .is_some_and(|(thermal, _)| thermal.confirmed_manual_fans())
    }
    /// The last thermal observation's confirmed HyperBoost state, retained
    /// past the publication's window as `confirmed_manual_fans` is: the
    /// ManualCurve loop admits a step only while it reads inactive.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn confirmed_hyper_boost(&self) -> Option<bool> {
        self.last
            .borrow()
            .as_ref()
            .and_then(|(thermal, _)| thermal.confirmed_thermal().hyper_boost)
    }
    /// Moves the last read job's start `by` into the past.
    #[cfg(test)]
    pub(super) fn age_verification_for_tests(&self, by: std::time::Duration) {
        self.verification.age(by);
    }
    #[cfg(test)]
    pub(super) fn last_completed_for_tests(&self) -> Option<Instant> {
        self.last.borrow().as_ref().map(|(_, at)| *at)
    }
    /// Moves the retained thermal read `by` into the past.
    #[cfg(test)]
    pub(super) fn age_retained_for_tests(&self, by: std::time::Duration) {
        if let Some((_, at)) = self.last.borrow_mut().as_mut() {
            *at -= by;
        }
    }
    #[cfg(test)]
    pub(super) fn expire_for_tests(&self) {
        if let Some((_, at)) = self.last.borrow_mut().as_mut() {
            *at = Instant::now() - RETENTION_WINDOW;
        }
    }
    pub(super) fn next_refresh(&self) -> Option<Instant> {
        let thermal = self
            .last
            .borrow()
            .as_ref()
            .map(|(_, at)| *at + RETENTION_WINDOW)
            .filter(|due| *due > Instant::now());
        #[cfg(feature = "service-thermal-mutation-v1")]
        let battery = self
            .battery_expiry
            .borrow()
            .as_ref()
            .and_then(|expiry| expiry());
        #[cfg(not(feature = "service-thermal-mutation-v1"))]
        let battery: Option<Instant> = None;
        thermal.into_iter().chain(battery).min()
    }
    #[cfg(not(feature = "service-keyboard-driver-mode-read-v1"))]
    pub(super) fn observe(
        &self,
        snapshot: Snapshot,
        deadline: Instant,
        publisher: watch::Sender<Arc<Publication>>,
    ) -> Observation {
        self.observe_at(snapshot, deadline, publisher)
    }
    #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
    pub(super) fn observe(
        &self,
        snapshot: Snapshot,
        deadline: Instant,
        publisher: watch::Sender<Arc<Publication>>,
    ) -> Observation {
        self.observe_at(snapshot, deadline, publisher, Instant::now())
    }
    /// Whether an observation may read now: reads are admitted, and no Fan
    /// Stop guardian blocks ordinary hardware (`fan_stop_startup`), where
    /// managed `ObserveAsync` returns without observing: while recovery is
    /// required, and while the hardware is delegated.
    fn admits_observation(&self) -> bool {
        if self.lease.authorize().is_none() {
            return false;
        }
        #[cfg(feature = "service-fan-stop-v1")]
        if self.fan_stop_startup.blocks() {
            return false;
        }
        true
    }
    /// The read lane for one observation job, or `None` when the job may not
    /// read.
    ///
    /// An ObserveState (`observe_state`) takes its turn behind whichever job
    /// holds the lane, as managed's observation waits for its operation gate:
    /// the Service's own reads and steps hold it from its start and after each
    /// lifecycle notice, and a held lane is no reason to refuse a client. The
    /// holder never waits for an observation, and the request's deadline
    /// bounds the wait (`serve_observation`). A boundary or a delegation may
    /// pass meanwhile, so a wait ends with a fresh admission check.
    ///
    /// Every other observation is one of the Service's own reads. It never
    /// queues: one that finds the lane held is refused, and its loop asks
    /// again.
    async fn enter_observation(
        &self,
        observe_state: bool,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if let Ok(lane) = self.operation.try_lock() {
            return Some(lane);
        }
        if !observe_state {
            return None;
        }
        let lane = self.operation.lock().await;
        self.admits_observation().then_some(lane)
    }
    /// One read job. With the Driver-mode read, `job` is the instant the job
    /// was asked for: it decides the 00/84 query, dates its result and selects
    /// the published value.
    pub(super) fn observe_at(
        &self,
        _: Snapshot,
        deadline: Instant,
        publisher: watch::Sender<Arc<Publication>>,
        #[cfg(feature = "service-keyboard-driver-mode-read-v1")] job: Instant,
    ) -> Observation {
        let source = self.clone();
        if self.metadata.borrow().is_none() {
            *self.metadata.borrow_mut() = Some(publisher.borrow().clone());
        }
        // The ObserveState being served sets this while the observation is
        // created (`StatusRequest::scope_observe_state`); any other read asks
        // for none.
        #[cfg(feature = "service-live-readings-v1")]
        let live = live_readings::requested();
        // Only an ObserveState waits for the read lane (`enter_observation`),
        // and only its observation carries the `canStop` supply query: the
        // projection it refreshes is what the tray reads. So does the Fan
        // Stop maintenance pass's read for it, which asks for no live
        // reading. The convergence loop's own read carries none.
        let observe_state = crate::service_status::serving_observe_state();
        // An explicit check reads through the pause (`thermal_pause`).
        let explicit = crate::service_status::serving_explicit_check();
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let refreshing = fan_stop_supply::refreshing();
        // Set by `power_class_read` for the one job it creates.
        #[cfg(feature = "service-power-observation-v1")]
        let sampling = self.power_observer.take();
        Box::pin(async move {
            if !source.admits_observation() {
                source.decorate(&publisher, None)?;
                return Ok(None);
            }
            let Some(_lane) = source.enter_observation(observe_state).await else {
                return Ok(None);
            };
            // The maintenance read bounds the next one from here, whatever
            // this job then does: one that a fenced reader refuses is not
            // tried again at every pass.
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            let refresh_due =
                refreshing.then(|| source.fan_stop_supply.start_refresh(Instant::now()));
            // Decided on the lane, so a read that just ended counts. A paused
            // poll is answered as one whose read failed; a read of the
            // Service's own is not made.
            let paused = !explicit
                && source
                    .lease
                    .authorize()
                    .is_some_and(|admission| source.read_paused(admission, Instant::now()));
            if paused && !observe_state {
                return Ok(None);
            }
            #[cfg(feature = "service-thermal-mutation-v1")]
            source.drain_mutation(true).await?;
            let worker = source.worker.borrow().clone();
            // Managed captures battery power before its device read.
            #[cfg(feature = "service-live-readings-v1")]
            let battery_power = (live & crate::service_status::live_sensors::BATTERY_POWER != 0)
                .then(|| source.live.battery_power_flow())
                .flatten();
            // Managed reads GPU temperature after its device read. Its worker
            // samples it beside the job here, so the 150 ms activity window
            // and an NVML start lengthen neither the job nor the reply, and
            // a sample whose reading is not accepted is dropped unpublished.
            #[cfg(feature = "service-live-readings-v1")]
            let gpu = (live & crate::service_status::live_sensors::GPU_TEMPERATURE != 0)
                .then(|| source.gpu.request(deadline))
                .flatten();
            // Managed reads CPU temperature after its device read, too. The
            // helper sends no HID traffic, so its sample also runs beside
            // the job, on the CPU reader's own task.
            #[cfg(feature = "service-live-readings-v1")]
            let cpu = (live & crate::service_status::live_sensors::CPU_TEMPERATURE != 0)
                .then(|| source.cpu.request(deadline))
                .flatten();
            // The 0D/88 pair rides this serialized job only for an
            // ObserveState that asked for fan speeds, after the thermal read,
            // and not while an unconfirmed pair's back-off lasts.
            #[cfg(feature = "service-live-readings-v1")]
            let fan_speeds = live & crate::service_status::live_sensors::FAN_SPEEDS != 0;
            #[cfg(feature = "service-live-readings-v1")]
            let fan_query = fan_speeds
                .then(|| source.live.fan_query(Instant::now()))
                .flatten();
            #[cfg(feature = "service-live-readings-v1")]
            let send_fans = fan_query.is_some();
            // The 00/87 MCU version query rides this job, after the thermal
            // read and every other query, while the firmware record lacks it
            // and its budget since the last resume lasts. The gate is read
            // only while the query may still be sent.
            #[cfg(feature = "service-live-readings-v1")]
            let mcu_query = source
                .firmware
                .mcu_query(|| source.lease.resume_generation());
            // The 07/8C adapter query for the Fan Stop `canStop` rides this
            // job for an ObserveState or the Fan Stop maintenance read, after
            // the thermal read, only while a Stop could be admitted on Windows
            // AC, at most once per interval and not while a failure's
            // back-off lasts (`fan_stop_supply`).
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            let supply = match refresh_due {
                Some(due) => source.fan_stop_supply.refresh_query(due),
                None if observe_state => source.fan_stop_supply.query(Instant::now()),
                None => None,
            };
            #[cfg(feature = "service-power-observation-v1")]
            let sample = sampling.then(|| source.power_observer.query()).flatten();
            // The worker runs one job at a time, so this orders the readings.
            let started = Instant::now();
            // Any caller's job under this admission settles the read the source
            // owes under it.
            let admitted = source.lease.authorize();
            if let Some(admission) = admitted.filter(|_| !paused) {
                source.verification.started(admission, started);
            }
            // The battery and laptop-control getters that are due ride this job
            // after every other query, so none of those waits for them.
            #[cfg(any(
                feature = "service-battery-policy-v1",
                feature = "service-one-shot-laptop-controls-v1"
            ))]
            let controls = admitted
                .and_then(|admission| source.controls.query(admission, started, observe_state));
            // The 00/84 query rides this serialized job at the managed
            // observation cadence; it adds no HID traffic between those reads.
            // The job instant decides the query, records its result and
            // selects the published value.
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            let asked = source
                .lease
                .authorize()
                .filter(|admission| !paused && source.driver_mode.due(*admission, job));
            let reviewed = crate::discovery::performance::ReviewedQuery::new(windows_on_battery);
            let result = if paused {
                Ok(None)
            } else {
                worker
                    .observe_with_queries(
                        deadline,
                        crate::discovery::performance::Queries {
                            reviewed: Some(reviewed.clone()),
                            at_once: explicit,
                            thermal_reads: Some(source.thermal_pause.reads(source.lease.clone())),
                            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
                            device_mode: asked.is_some(),
                            #[cfg(feature = "service-live-readings-v1")]
                            fan_rpm: fan_query,
                            #[cfg(feature = "service-live-readings-v1")]
                            mcu_version: mcu_query,
                            #[cfg(all(
                                feature = "service-fan-stop-guardian-client-v1",
                                not(feature = "service-power-observation-v1")
                            ))]
                            fan_stop_supply: supply.as_ref().map(fan_stop_supply::Asked::query),
                            // A classification's job serves no ObserveState and is
                            // no maintenance read, so it carries no `supply`.
                            #[cfg(feature = "service-power-observation-v1")]
                            fan_stop_supply: supply
                                .as_ref()
                                .map(fan_stop_supply::Asked::query)
                                .or(sample),
                            #[cfg(any(
                                feature = "service-battery-policy-v1",
                                feature = "service-one-shot-laptop-controls-v1"
                            ))]
                            controls,
                        },
                    )
                    .await
            };
            #[cfg(any(
                feature = "service-battery-policy-v1",
                feature = "service-one-shot-laptop-controls-v1"
            ))]
            source.controls.settle(
                match &result {
                    Ok(Some(reading)) => Some(&reading.controls),
                    _ => None,
                },
                Instant::now(),
            );
            // Settled before any admission check, as the fan pair is: a sent
            // query that read nothing backs off and clears the kept class
            // even when this job publishes nothing.
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            if let Some(asked) = supply {
                let read = match &result {
                    Ok(Some(reading)) => reading.fan_stop_supply,
                    _ => crate::discovery::performance::SupplyRead::NotRequested,
                };
                source.fan_stop_supply.settle(asked, read, Instant::now());
            }
            #[cfg(feature = "service-power-observation-v1")]
            if sampling {
                let read = match &result {
                    Ok(Some(reading)) => Some(reading.fan_stop_supply),
                    _ => None,
                };
                source.power_observer.settle(read, Instant::now());
            }
            // Any job that read a pair out of the Stop's scope drops the kept
            // class, whether or not it carried the query.
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            if let Ok(Some(reading)) = &result {
                source.fan_stop_supply.observed(reading.performance);
            }
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            if let Some(asked) = asked {
                // A query that was asked for and brought back no result, or a
                // job that brought back nothing, is unknown until the next
                // interval: it is never retried in between. One skipped for
                // lack of job time sent nothing and stays due. The worker's
                // `Ok(None)` also covers a job it refused to start (stopped,
                // unconfirmed, busy or out of time), which sent nothing; that
                // too publishes null over a cached mode until the next
                // interval. It fails closed, so the two are not told apart.
                let read = match &result {
                    Ok(Some(reading)) if reading.admission == asked => reading.device_mode,
                    _ => crate::discovery::performance::DeviceModeRead::Unconfirmed,
                };
                source.driver_mode.record(asked, read, job);
            }
            // A job allowed to send the pair settles it before any admission
            // check, so a sent, unconfirmed pair backs off even when this job
            // publishes nothing. Whether a SET went out is the worker's count,
            // not this result: a job that brought back no reading backs off
            // only if it sent one. A dropped observation never gets here; the
            // next `fan_query` accounts for its pair.
            #[cfg(feature = "service-live-readings-v1")]
            if send_fans {
                let read = match &result {
                    Ok(Some(reading)) => reading.fan_rpm,
                    _ => crate::discovery::performance::FanRpmRead::NotRequested,
                };
                source.live.settle(read, Instant::now());
            }
            #[cfg(feature = "service-live-readings-v1")]
            let retained_fans = (fan_speeds && !matches!(result, Ok(Some(_))))
                .then(|| source.live.missed(admitted, Instant::now()))
                .flatten();
            #[cfg(feature = "service-thermal-mutation-v1")]
            source.lease.verify_integrity()?;
            let reading = match result {
                Ok(reading) => reading,
                Err(_) => {
                    source.lease.revoke();
                    #[cfg(feature = "service-thermal-mutation-v1")]
                    source.reader_lost.set(true);
                    source.decorate(&publisher, None)?;
                    return Ok(None);
                }
            };
            // The job of a source-reviewed laptop brings back its own reading
            // instead, under the admission this job started with.
            let reviewed = match (&reading, admitted) {
                (None, Some(_)) => reviewed.take(),
                _ => None,
            };
            let proof = match (&reading, admitted) {
                (Some(reading), _) => Some(reading.admission),
                (None, admitted) => admitted.filter(|_| reviewed.is_some()),
            };
            // The samples are waited for together, each at most
            // `gpu_temperature::AFTER_READING` and never past `RESERVE`
            // before the deadline, ahead of the admission and deadline
            // checks below.
            #[cfg(feature = "service-live-readings-v1")]
            let samples = async {
                tokio::join!(
                    async {
                        match cpu {
                            Some(pending) => pending.temperature().await,
                            None => None,
                        }
                    },
                    async {
                        match gpu {
                            Some(pending) => pending.temperature().await,
                            None => None,
                        }
                    },
                )
            };
            let Some(proof) = proof else {
                // Managed `PublishObservationReadFailure`: a started job that
                // brought back nothing is a read failure. One whose admission
                // is gone is not, as managed's canceled observation is none.
                if source.lease.authorize() != admitted || admitted.is_none() {
                    return Ok(None);
                }
                if !paused {
                    source.verification.failed();
                }
                source.decorate(&publisher, None)?;
                // Managed keeps a partial read's reply and still reads its
                // live sensors (`ReadObservedStateWithPartialAsync`, then
                // `ReadOptionalLiveSensorsAsync`), so what did succeed is
                // answered over the published status.
                #[cfg(feature = "service-live-readings-v1")]
                {
                    let (cpu, gpu) = samples.await;
                    let any = battery_power.is_some()
                        || retained_fans.is_some()
                        || cpu.is_some()
                        || gpu.is_some();
                    if any
                        && source.lease.authorize() == admitted
                        && Instant::now() < deadline
                        && !source.superseded(started)
                    {
                        let observed = publisher.borrow().active.clone();
                        return Ok(Some(
                            observed
                                .with_live_readings(live, battery_power, retained_fans, cpu, gpu)
                                .with_battery_health(source.live.battery_health()),
                        ));
                    }
                }
                return Ok(None);
            };
            #[cfg(feature = "service-live-readings-v1")]
            let (cpu, gpu) = samples.await;
            let admission = source.lease.authorize();
            #[cfg(feature = "service-thermal-mutation-v1")]
            source.lease.verify_integrity()?;
            if admission != Some(proof) || Instant::now() >= deadline {
                return Ok(None);
            }
            // A reading taken after this one is never replaced by it.
            if source.superseded(started) {
                return Ok(None);
            }
            #[cfg(feature = "service-live-readings-v1")]
            let fans = fan_speeds
                .then_some(reading.as_ref())
                .flatten()
                .and_then(|reading| source.live.fans(proof, reading.fan_rpm, Instant::now()));
            #[cfg(any(
                feature = "service-battery-policy-v1",
                feature = "service-one-shot-laptop-controls-v1"
            ))]
            if let Some(reading) = &reading {
                source.accept_controls(proof, &reading.controls);
            }
            let lease = source.lease.clone();
            // Metadata may refresh while the native worker runs outside the
            // source mutex. Never assign its newer revision to an old snapshot.
            let current = publisher.borrow().active.clone();
            // A fresh exact-device reading is drift evidence, and may settle
            // a resume hold (managed periodic `ObserveAutomaticState`, then
            // `ReconcileResumePerformanceDrift`).
            #[cfg(feature = "service-profile-triggers-v1")]
            if let Some(reading) = &reading
                && let Ok(mut drift) = source.drift.lock()
            {
                drift.observe_published(reading.performance);
                drift.settle(reading.performance, Instant::now());
            }
            let confirmation =
                crate::service_status::ReadConfirmation::new(started, deadline, move || {
                    lease.authorize() == Some(proof)
                });
            let mut observed = match (&reading, &reviewed) {
                (Some(reading), _) => {
                    // The status's capability record is exact-model data and
                    // this reading carries no model; its Reader is the one
                    // producer.
                    debug_assert_eq!(
                        crate::discovery::performance::OBSERVED_IDENTITY,
                        crate::service_status::OBSERVED_CAPABILITIES_MODEL
                    );
                    current.with_mailbox_read(reading.performance, confirmation)
                }
                (None, Some(reviewed)) => current.with_reviewed_read(reviewed, confirmation),
                (None, None) => return Ok(None),
            };
            #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
            {
                observed =
                    observed.with_keyboard_driver_mode(source.driver_mode.active(proof, job));
            }
            #[cfg(feature = "service-live-readings-v1")]
            {
                source.live.verified();
                // Only an accepted reading's version is kept; the next
                // publication carries it.
                if let Some(reading) = &reading {
                    source.firmware.mcu_read(reading.mcu_version);
                }
                observed = observed
                    .with_live_readings(live, battery_power, fans, cpu, gpu)
                    .with_battery_health(source.live.battery_health());
            }
            source.retain(&observed);
            source.decorate(&publisher, None)?;
            // The reply carries the firmware versions publication N carries.
            #[cfg(feature = "service-live-readings-v1")]
            {
                observed =
                    observed.with_firmware_versions(publisher.borrow().active.firmware_versions());
            }
            #[cfg(feature = "service-thermal-mutation-v1")]
            {
                observed = source.current_policy(observed)?;
            }
            #[cfg(not(feature = "service-thermal-mutation-v1"))]
            {
                observed = source.project_device(observed);
            }
            observed.set_observation_revision(publisher.borrow().active.revision());
            if !observed.has_fresh_mailbox_read() {
                return Ok(None);
            }
            Ok(Some(observed))
        })
    }
    pub(super) async fn stop(&self) -> io::Result<()> {
        self.lease.revoke();
        // A firmware capture still running ends after the read it is in, the
        // GPU worker makes no call after the one it is in and then ends its
        // NVML session, and the CPU reader drops its sample, which closes its
        // helper's job; none is waited for.
        #[cfg(feature = "service-live-readings-v1")]
        {
            self.firmware.stop();
            self.gpu.stop();
            self.cpu.stop();
        }
        #[cfg(feature = "service-thermal-mutation-v1")]
        let settlement = self.drain_mutation(false).await;
        #[cfg(feature = "service-thermal-mutation-v1")]
        if settlement.as_ref().is_err_and(|error| {
            !error
                .get_ref()
                .is_some_and(|cause| cause.is::<UnresolvedSettlement>())
        }) {
            return settlement;
        }
        // Positive callback retirement remains independently publishable when
        // terminal bookkeeping is unresolved. Never retry the retained permit.
        let worker = self.worker.borrow().clone();
        worker.stop().await?;
        let retired = self.lease.retire();
        // A lease that stays unretired is what an unresolved settlement
        // leaves, so the settlement is the error to report.
        #[cfg(feature = "service-thermal-mutation-v1")]
        settlement?;
        retired
    }
    pub(super) fn confirm_drained(&self) -> io::Result<()> {
        self.lease.confirm_drained()
    }
    /// Stores the reading `snapshot` carries as the last one.
    fn retain(&self, snapshot: &Snapshot) {
        self.reviewed.set(snapshot.reviewed_model());
        *self.last.borrow_mut() = Some((snapshot.clone(), Instant::now()));
        // Every caller checked that the reading's admission is current.
        if let Some(admission) = self.lease.authorize() {
            self.verification.confirmed(admission);
        }
    }
    /// Whether the last stored reading was taken after `taken`. The read lane
    /// orders the readings, and each is dated while or as its job leaves it
    /// (`ReadConfirmation`), not when its request stores it.
    fn superseded(&self, taken: Instant) -> bool {
        self.last
            .borrow()
            .as_ref()
            .and_then(|(last, _)| last.mailbox_read_taken())
            .is_some_and(|last| last > taken)
    }
}

#[cfg(not(test))]
use super::status_source::windows_on_battery;
// Test builds exclude the native power observation. Their scripted workers
// never ask for it.
#[cfg(test)]
fn windows_on_battery() -> bool {
    false
}

#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) struct MutationFactories {
    pub(super) read: Box<dyn Fn(Arc<dyn ReadCustody>) -> Worker<ReadAdmission>>,
    pub(super) write: Box<
        dyn Fn(Arc<dyn crate::discovery::performance::mutation::Permit>) -> Worker<ReadAdmission>,
    >,
    /// Quarantines IDs in the transaction pool the workers above share.
    pub(super) quarantine: Box<super::transaction_seed::Quarantine<'static>>,
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl MutationFactories {
    /// The native workers and the one process pool they share.
    fn native() -> Self {
        Self {
            read: Box::new(|custody| native_read_worker(move || custody.authorize())),
            write: Box::new(crate::discovery::performance::mutation::native_mutation_worker),
            quarantine: Box::new(crate::discovery::performance::mutation::quarantine_native),
        }
    }
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl ReadSource {
    /// Adds the mutation lanes. Before any worker job runs, it quarantines
    /// the IDs whose replies, by the journal, an earlier process may have
    /// left in the mailbox (`transaction_seed`). It reads the journal as
    /// release does, authenticating it without recovery, and the keyboard
    /// Driver-mode record, which a recovery-only custody reads too, so
    /// composing a source writes nothing.
    fn with_mutation(mut self, factories: MutationFactories) -> Self {
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        let driver_mode = || {
            let record = self.lease.driver_mode_record_read()?;
            Ok(record.map(|record| record.ids()))
        };
        #[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
        let driver_mode = || Ok(None);
        super::transaction_seed::quarantine_unanswered(
            &|| self.lease.journal_read_release(false),
            &driver_mode,
            &self.fatal,
            &*factories.quarantine,
        );
        // The pre-capture verdict, beside the journal read above.
        self.journal_fence();
        self.factories = Some(Rc::new(factories));
        self
    }
}

#[cfg(feature = "service-keyboard-driver-mode-read-v1")]
impl ReadSource {
    /// The mode a read job confirmed under the current read admission within
    /// the interval, `None` when unknown or stale (`driver_mode::Cadence`).
    pub(super) fn driver_mode_confirmed(&self) -> Option<bool> {
        let admission = self.lease.authorize()?;
        self.driver_mode.active(admission, Instant::now())
    }
}

/// The keyboard Driver-mode owner's confirmed result, recorded as the read
/// job's own 00/84 result is (`driver_mode::Cadence`), so a read job under
/// the same admission publishes it for the interval instead of querying again.
#[cfg(feature = "service-keyboard-driver-mode-v1")]
impl ReadSource {
    pub(super) fn record_driver_mode(
        &self,
        admission: ReadAdmission,
        read: crate::discovery::performance::DeviceModeRead,
        at: Instant,
    ) {
        self.driver_mode.record(admission, read, at);
    }
    /// Whether the held Driver-mode result should be requeried now: none held
    /// under the current admission, or one in its last `REQUERY_LEAD`.
    pub(super) fn driver_mode_requery_due(&self) -> bool {
        self.lease
            .authorize()
            .is_none_or(|admission| self.driver_mode.due(admission, Instant::now()))
    }
    /// `driver_mode_confirmed` for a job that started after `since`.
    pub(super) fn driver_mode_confirmed_since(&self, since: Instant) -> Option<bool> {
        let admission = self.lease.authorize()?;
        self.driver_mode
            .active_since(admission, Instant::now(), since)
    }
    #[cfg(test)]
    pub(super) fn driver_mode_recorded_for_tests(&self) -> bool {
        self.driver_mode.recorded()
    }
    #[cfg(test)]
    pub(super) fn driver_mode_age_for_tests(&self, by: std::time::Duration) {
        self.driver_mode.age(by);
    }
    /// The published verification (`retained_verified`): managed
    /// `TryGetVerifiedDevice` for the Driver-mode owner. Each owner job
    /// still captures a fresh exact-device admission of its own, and its
    /// acquire reads the mode back before it writes.
    pub(super) fn driver_mode_verified(&self) -> bool {
        self.retained_verified()
    }
}

/// Whether a write may change the thermal pair, its fans or its profile, so
/// neither a retained fan speed pair nor the Fan Stop supply class, kept as
/// evidence of a Balanced pair, may outlive it. A 00/04 keyboard write
/// cannot, and neither can a keyboard lighting job, whose only setters are
/// 03/03, 03/00 and 03/02 (its keepalive runs every 5 s), nor the Fan Stop
/// entry reading and the look at an interrupted fan change, which send none.
#[cfg(all(
    any(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-client-v1"
    ),
    feature = "service-thermal-mutation-v1"
))]
fn changes_pair(permit: &dyn crate::discovery::performance::mutation::Permit) -> bool {
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    if permit.device_mode().is_some() {
        return false;
    }
    #[cfg(feature = "service-lighting-v1")]
    if permit.lighting().is_some() {
        return false;
    }
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    if permit.fan_stop_entry().is_some() {
        return false;
    }
    !permit.settles_fans()
}

#[cfg(feature = "service-thermal-mutation-v1")]
pub(super) fn project_private_policy(
    value: Snapshot,
    family: crate::service_status::PrivatePolicyFamily,
    policy: impl FnOnce(Snapshot) -> io::Result<Snapshot>,
) -> io::Result<Snapshot> {
    let value = value.private_policy_reconciling(family);
    match policy(value.clone()) {
        Ok(value) => Ok(value),
        Err(error) if super::thermal_mutation::is_fatal_admission(&error) => Err(error),
        // The thermal family names a refused saved configuration, for every
        // family.
        Err(error)
            if super::thermal_storage::is_configuration_refused(&error)
                && value.configuration_refused() =>
        {
            Ok(value)
        }
        Err(_) => Ok(value.private_policy_unavailable(family)),
    }
}

#[cfg(all(test, feature = "service-thermal-mutation-v1"))]
impl ReadSource {
    pub(super) fn injected_mutation(
        lease: Arc<dyn ReadCustody>,
        factories: MutationFactories,
    ) -> Self {
        Self::compose(lease, |custody| (factories.read)(custody)).with_mutation(factories)
    }
}

#[cfg(all(test, feature = "service-fan-mutation-v2"))]
#[test]
fn fan_v2_expected_stop_denies_ordinary_read_without_revoking_original_custody() {
    let live = crate::origin_lifetime::Lifetime::default();
    live.stop();
    let state = AtomicU8::new(0);
    let p = ReadAdmission {
        lifecycle: 1,
        generation: [7; 32],
    };
    assert!(authorize_original(&state, live.verify().map(|_| true), || Ok(()), p).is_none());
    assert_eq!(state.load(Ordering::Acquire), 0);
    assert!(authorize_original(&state, Ok(true), || live.verify(), p).is_none());
    assert_eq!(state.load(Ordering::Acquire), 0);
    live.lose_trust();
    assert!(authorize_original(&state, live.verify().map(|_| true), || Ok(()), p).is_none());
    assert_eq!(state.load(Ordering::Acquire), INSTALLATION_LOST);
}

#[cfg(feature = "service-thermal-mutation-v1")]
impl ReadSource {
    pub(super) fn retain_battery_expiry(&self, expiry: Rc<dyn Fn() -> Option<Instant>>) {
        // A single replaceable callback owns only the fixed public history.
        // Due/expired entries are excluded by the history to avoid a spin loop.
        *self.battery_expiry.borrow_mut() = Some(expiry);
    }
    pub(super) fn retain_battery_policy(
        &self,
        policy: Rc<dyn Fn(Snapshot) -> io::Result<Snapshot>>,
    ) {
        *self.battery_intent.borrow_mut() = Some(policy);
    }
    /// The console user's saved settings, for a status before any request has
    /// retained a policy (`Runtime::retain_saved_view`). Installed once, as
    /// the runtime is composed; a retained policy takes its place.
    pub(super) fn retain_saved_view(&self, view: Rc<dyn Fn(Snapshot) -> io::Result<Snapshot>>) {
        assert!(
            self.saved_view.set(view).is_ok(),
            "the saved view is installed once"
        );
    }
    pub(super) fn retain_policy(&self, policy: Rc<dyn Fn(Snapshot) -> io::Result<Snapshot>>) {
        *self.intent.borrow_mut() = Some(policy);
    }
    /// The runtime's public projection, installed once as it is composed
    /// (`Runtime::retain_public_status`); it may be set once. Unlike a
    /// retained user policy, no later request replaces it, so every status
    /// carries its facts.
    #[cfg(feature = "service-lighting-policy-v1")]
    pub(super) fn retain_public(&self, public: PublicFn) {
        assert!(
            self.public.set(public).is_ok(),
            "the public projection is installed once"
        );
    }
    /// The runtime's Windows Dynamic Lighting advisory, installed once as it is
    /// composed (`Runtime::retain_public_status`).
    #[cfg(feature = "service-dynamic-lighting-v1")]
    pub(super) fn retain_advisory(&self, advisory: AdvisoryFn) {
        assert!(
            self.advisory.set(advisory).is_ok(),
            "the advisory is installed once"
        );
    }
    /// `value` with the public machine facts the runtime decides now. Every
    /// status `current_policy` or `project_beside_thermal` projects carries
    /// them, as does a publication that rebases another family's result on
    /// the latest status without projecting it again: the battery update and
    /// the Fan Stop maintenance message. Each of those publishers then ends
    /// with the device projection (`project_device`).
    pub(super) fn project_public(&self, value: Snapshot) -> Snapshot {
        #[cfg(feature = "service-lighting-policy-v1")]
        if let Some(public) = self.public.get() {
            return public(value);
        }
        value
    }
    /// Publishes the confirmed drift as managed `ExternalChanges`. Every
    /// published status is projected here or through `current_policy`.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn with_drift(&self, value: Snapshot) -> io::Result<Snapshot> {
        let external = self
            .drift
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .external();
        Ok(value.with_external_changes(external))
    }
    /// Stores a write's fresh reading, unless a later job's is stored already.
    pub(super) fn retain_mutation(&self, snapshot: &Snapshot) {
        if snapshot.has_fresh_mailbox_read() && !self.reading_superseded(snapshot) {
            self.retain(snapshot);
        }
    }
    fn reading_superseded(&self, snapshot: &Snapshot) -> bool {
        snapshot
            .mailbox_read_taken()
            .is_some_and(|taken| self.superseded(taken))
    }
    /// A write's `status` on the `latest` publication. An observation queued
    /// behind the write's job may finish before the write does, which still
    /// awaits its GPU clocks or another step: the later reading then stays
    /// published, and the write adds only its saved intent.
    fn rebase_mutation(&self, status: &Snapshot, latest: &Snapshot) -> Snapshot {
        if self.reading_superseded(status) {
            return status
                .clone()
                .without_thermal_observation()
                .rebase_thermal_mutation(latest);
        }
        let rebased = status.rebase_thermal_mutation(latest);
        // The latest status and the retained reading both predate the exit.
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if status.ends_earlier_readings() && rebased.mailbox_read_taken().is_none() {
            self.last.borrow_mut().take();
            return status.rebase_thermal_mutation(&latest.unavailable_mailbox(
                latest.revision(),
                " HyperBoost is off; no thermal read since is confirmed.",
                self.retained_verified(),
            ));
        }
        rebased
    }
    pub(super) fn custody(&self) -> Arc<dyn ReadCustody> {
        self.lease.clone()
    }
    /// Why every native writer pauses: managed `BlocksOrdinaryHardware`
    /// while the guardian reservation read at start is not Clear, with the
    /// published recovery message (`fan_stop_startup`), and then the one-shot
    /// pending record (`one_shot_control_pause`), in managed's order.
    pub(super) fn laptop_control_pause(&self) -> Option<String> {
        #[cfg(feature = "service-fan-stop-v1")]
        if let Some(pause) = self.fan_stop_startup.pause() {
            return Some(pause);
        }
        self.one_shot_control_pause()
    }
    /// Managed `RequiresRecovery` from the guardian reservation read at
    /// start; false in a composition without the guardian store.
    pub(super) fn fan_stop_fenced(&self) -> bool {
        #[cfg(feature = "service-fan-stop-v1")]
        if self.fan_stop_startup.fenced() {
            return true;
        }
        false
    }
    /// Managed `BlocksOrdinaryHardware`: recovery is required, or the
    /// hardware is delegated to a Fan Stop guardian; false in a composition
    /// without the guardian store.
    #[cfg_attr(not(feature = "service-keyboard-driver-mode-v1"), allow(dead_code))]
    pub(super) fn fan_stop_blocks(&self) -> bool {
        #[cfg(feature = "service-fan-stop-v1")]
        if self.fan_stop_startup.blocks() {
            return true;
        }
        false
    }
    /// The guardian reservation read at start.
    #[cfg(feature = "service-fan-stop-v1")]
    pub(super) fn fan_stop_startup(&self) -> &super::fan_stop_startup::Startup {
        &self.fan_stop_startup
    }
    /// The adapter class the Fan Stop `canStop` projects, which this
    /// source's observation job reads.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn fan_stop_supply(&self) -> Rc<fan_stop_supply::Supply> {
        self.fan_stop_supply.clone()
    }
    /// When the status's retained thermal read expires
    /// (`RETENTION_WINDOW`), passed or not; `None` before any read.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn retained_until(&self) -> Option<Instant> {
        self.last
            .borrow()
            .as_ref()
            .map(|(_, completed)| *completed + RETENTION_WINDOW)
    }
    /// The read lane, for a test to hold.
    #[cfg(test)]
    pub(super) fn read_lane_for_tests(&self) -> Rc<tokio::sync::Mutex<()>> {
        self.operation.clone()
    }
    /// The read worker observations run on now.
    #[cfg(test)]
    pub(super) fn read_worker_for_tests(&self) -> Worker<ReadAdmission> {
        self.worker.borrow().clone()
    }
    /// Whether no mutation's settlement is retained unresolved and no
    /// activation is in doubt: part of managed `TransactionResolved` for a
    /// Fan Stop admission.
    pub(super) fn settled(&self) -> bool {
        self.phase.get() != MutationPhase::Fenced && self.unsettled.borrow().is_none()
    }
    /// Managed `AcquireFanStopHardwareLeaseAsync`
    /// (`WindowsVerifiedBladeDeviceProvider.cs:3203-3225`): delegates the
    /// control hardware to one guardian operation.
    ///
    /// The flag is set first, so every later observation, writer and job is
    /// refused at once (`Startup::blocks`, `laptop_control_pause`, `mutate`,
    /// `mutate_cleanup_in`). Then the operation in flight drains: this waits
    /// for the serialization every read and job holds, joins a mutation a
    /// canceled caller left running and stops the reader. The reader is not
    /// rebuilt until the delegation drops (`drain_mutation`), after which the
    /// next observation restarts it with fresh custody.
    ///
    /// `Undelegated::InDoubt` is ambiguity: a job that could not be joined,
    /// a settlement left unresolved or a reader that did not confirm its
    /// stop may still exchange with the device, or may have submitted.
    /// Nothing is retried; the caller fences. `Undelegated::Clean` refuses
    /// with nothing in doubt. Either way, and when this future is dropped
    /// while it waits, the flag is cleared again.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) async fn delegate_fan_stop(
        &self,
    ) -> Result<super::fan_stop_startup::Delegation, super::fan_stop_startup::Undelegated> {
        use super::fan_stop_startup::Undelegated::{Clean, InDoubt};
        let delegation = self.fan_stop_startup.delegate().ok_or(Clean)?;
        let _serial = self.operation.lock().await;
        // The owner may change the pair and the supply before it hands back.
        // Cleared once the lane is held, so an observation in flight when
        // the flag was set cannot keep a class after it.
        self.fan_stop_supply.clear();
        // A failed integrity check is retained by the custody; the next
        // request raises it.
        self.lease.verify_integrity().map_err(|_| Clean)?;
        if !self.settled() {
            return Err(InDoubt(deny()));
        }
        self.drain_mutation(false).await.map_err(InDoubt)?;
        self.stop_reader().await.map_err(InDoubt)?;
        Ok(delegation)
    }
    /// Managed `LaptopControlExecutor.RequiresReconciliation` and its
    /// `PendingMessage`: why every control write pauses while the one-shot
    /// pending record requires reconciliation. Each native writer consults it
    /// after the guardian fence (`laptop_control_pause`). The record is read
    /// once, again after each one-shot job (`drain_mutation`), and again at
    /// the next check while it cannot be read, which pauses, until a
    /// reconciliation publishes its verdict (`update_one_shot`), as managed
    /// refreshes its load at each reconciliation. The reread is a local file
    /// read with no device I/O, and the origin tick's reconciliation reads
    /// the record only at its pace (`Runtime::reconcile_paused`). A one-shot
    /// job whose worker has not stopped may still save its claim, so it
    /// pauses too. Without the feature no native writer keeps the record, and
    /// nothing pauses.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(super) fn one_shot_control_pause(&self) -> Option<String> {
        if self.one_shot_in_flight() {
            return Some(super::thermal_mutation::ONE_SHOT_PENDING.into());
        }
        let mut held = self.one_shot_pause.borrow_mut();
        if let Some(pause) = held.as_ref() {
            return pause.clone();
        }
        let read = self.lease.laptop_pending_read();
        let loaded = read.is_ok();
        let pause = super::thermal_mutation::one_shot_pause(read);
        if loaded {
            *held = Some(pause.clone());
        }
        pause
    }
    #[cfg(not(feature = "service-one-shot-laptop-controls-v1"))]
    pub(super) fn one_shot_control_pause(&self) -> Option<String> {
        None
    }
    /// Whether a one-shot job's worker has not been confirmed stopped
    /// (`drain_mutation`), so its step may still advance.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(super) fn one_shot_in_flight(&self) -> bool {
        self.mutation
            .borrow()
            .as_ref()
            .is_some_and(|(_, permit)| permit.one_shot().is_some())
    }
    /// Retires a one-shot job whose request is gone, so its step is final
    /// and the record is read again (`drain_mutation`). Without such a job
    /// it drains nothing.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(super) async fn settle_one_shot(&self) -> io::Result<()> {
        if !self.one_shot_in_flight() {
            return Ok(());
        }
        let _serial = self.operation.lock().await;
        self.lease.verify_integrity()?;
        self.drain_mutation(true).await
    }
    /// Retains what a one-shot request read and the record's pause as it
    /// left it, for every later status and writer (`laptop_control_pause`).
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(super) fn update_one_shot(
        &self,
        readings: &[openblade_protocol::laptop_control::Setting],
        pause: Option<String>,
    ) {
        let mut status = self.one_shot.borrow_mut();
        for reading in readings {
            status.confirm(*reading);
        }
        *self.one_shot_pause.borrow_mut() = Some(pause);
    }
    /// The one derivation of `writesBlocked` (`Snapshot::with_derived_writes_blocked`)
    /// over this source's mutation record. Every publication that can follow a
    /// write applies it after its last projection. A recovery-only custody
    /// blocks every write and says why. `controlsOffReason` names whatever
    /// keeps the controls off until this process ends.
    pub(super) fn derive_writes_blocked(&self, value: Snapshot) -> Snapshot {
        use openblade_domain::model::served::serves_any;
        let fence = self.write_fence();
        let running = self.runs_its_row(fence);
        let unclean = self.lease.unclean_end();
        let lasting = Lasting {
            installation_lost: self.lease.installation_lost(),
            reader_lost: self.reader_lost.get(),
            unclean,
            row_open: fence.row_open && !running,
            settings_held: fence.settings_held && !running,
            record_unstored: (fence.journal_held && !running)
                || self.run_unrecorded.get()
                || self.unsettled.borrow().is_some(),
            // The last reading is of a source-reviewed model that serves no
            // write area. `project_device` blocks its writes.
            no_writer: self.reviewed.get().is_some_and(|model| !serves_any(model)),
        };
        value
            .with_recovery_only(unclean.map(Unclean::message))
            .with_controls_off(lasting.reason())
            .with_write_fence(fence.pending, fence.owns_hyperboost)
            .with_unconfirmed_writes(self.unconfirmed(fence))
            .with_derived_writes_blocked(!self.settled())
    }
    /// Registers the write job that is about to run.
    fn job_started(&self) {
        self.row_unsettled_before
            .set(self.write_fence().row_unsettled);
        self.phase.set(MutationPhase::Active);
    }
    /// Whether the running write job owns the journal's unsettled row, so what
    /// it leaves is not known yet. A row left before the job is another's: no
    /// job adds a row over it, and a lighting or keyboard job may still run.
    fn runs_its_row(&self, fence: WriteFence) -> bool {
        self.phase.get() == MutationPhase::Active
            && fence.row_unsettled
            && !self.row_unsettled_before.get()
    }
    /// Managed `UnconfirmedWrites` (`observation::subsystem` bits): the
    /// journal's row, which names nothing while its own write job is still
    /// running, and the doubts no row records.
    fn unconfirmed(&self, fence: WriteFence) -> u8 {
        if self.runs_its_row(fence) {
            fence.in_doubt
        } else {
            fence.unconfirmed | fence.in_doubt
        }
    }
    /// The runtime's fence, installed once as it is composed
    /// (`Runtime::retain_write_fence`), like the public projection: no request
    /// replaces it, so every status carries it, including the first after a
    /// restart.
    pub(super) fn retain_write_fence(&self, fence: FenceFn) {
        assert!(
            self.write_fence.set(fence).is_ok(),
            "the write fence is installed once"
        );
    }
    /// The fence of the cached store; before the first capture, of the durable
    /// journal composition already reads (`with_mutation`), so a restarted
    /// Service blocks from its first status. An unreadable journal blocks.
    fn write_fence(&self) -> WriteFence {
        self.write_fence
            .get()
            .and_then(|fence| fence())
            .unwrap_or_else(|| self.journal_fence())
    }
    /// Whether native owns HyperBoost by the durable journal, for a Stop before
    /// any capture. `None` when the journal cannot be read.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) fn journal_owns_hyperboost(&self) -> Option<bool> {
        let fence = self.journal_fence();
        // No row leaves every journaled subsystem in doubt.
        (fence.unconfirmed != subsystem::JOURNALED).then_some(fence.owns_hyperboost)
    }
    fn journal_fence(&self) -> WriteFence {
        if let Some(kept) = *self.journal_verdict.borrow() {
            return kept;
        }
        let (fence, read) = self.read_journal_fence();
        if read {
            *self.journal_verdict.borrow_mut() = Some(fence);
        }
        fence
    }
    /// The durable journal's fence, and whether every read succeeded. A row it
    /// ends in is an earlier process's, which `ReadCustody::unclean_end` names. A
    /// replace stage left behind (`thermal-mutation.journal.pending`) makes
    /// every store open refuse, so it blocks as pending, as does a read that
    /// fails. The per-user markers (manual overrides, battery recovery) cannot
    /// be read before a user is known.
    fn read_journal_fence(&self) -> (WriteFence, bool) {
        const BLOCKED: WriteFence = WriteFence {
            pending: true,
            owns_hyperboost: false,
            unconfirmed: subsystem::JOURNALED,
            in_doubt: 0,
            row_unsettled: false,
            row_open: false,
            settings_held: false,
            journal_held: false,
        };
        match self.lease.journal_read_release(true) {
            Ok(None) => {}
            Ok(Some(_)) => return (BLOCKED, true),
            Err(_) => return (BLOCKED, false),
        }
        let Ok(journal) = self.lease.journal_read_release(false) else {
            return (BLOCKED, false);
        };
        let journal = journal.unwrap_or_default();
        let (pending, unconfirmed) =
            crate::thermal_history::rows_with_owners(&journal, |_, _| Ok(())).map_or(
                (true, subsystem::JOURNALED),
                |(_, last, _)| {
                    last.map_or((false, 0), |entry| {
                        (
                            !openblade_domain::thermal_mutation::settled(entry.progress),
                            entry_subsystem(&entry),
                        )
                    })
                },
            );
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        let owns_hyperboost = crate::thermal_history::hyperboost_owned(&journal).unwrap_or(false);
        #[cfg(not(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        )))]
        let owns_hyperboost = false;
        (
            WriteFence {
                pending,
                owns_hyperboost,
                unconfirmed,
                in_doubt: 0,
                row_unsettled: false,
                row_open: false,
                settings_held: false,
                journal_held: false,
            },
            true,
        )
    }
    pub(super) fn current_policy(&self, value: Snapshot) -> io::Result<Snapshot> {
        self.lease.verify_integrity()?;
        // The guardian controller's status, before the private projection
        // reads the held Stop from it (`with_fan_stop_automation`).
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let value = self.fan_stop_startup.project(value);
        let value = project_private_policy(
            value,
            crate::service_status::PrivatePolicyFamily::Thermal,
            |base| {
                let retained = self.intent.borrow();
                match retained.as_ref().or(self.saved_view.get()) {
                    Some(policy) => policy(base),
                    None => Ok(base),
                }
            },
        )?;
        self.project_beside_thermal(value)
    }
    /// Every projection `current_policy` applies after the thermal one: the
    /// public facts, the saved Battery family, the drift, the shortcut
    /// preview, the laptop-control status, the GPU clock lane, Fan Stop's
    /// write fence and the device facts (`project_device`). A publisher that
    /// rebases a step's snapshot onto the latest status and has projected the
    /// thermal family itself (the fan request) applies this one, so no family
    /// can be dropped from its publication.
    pub(super) fn project_beside_thermal(&self, value: Snapshot) -> io::Result<Snapshot> {
        // After the thermal family, so neither a retained policy nor its
        // recoverable failure decides a public fact.
        let value = self.project_public(value);
        let value = project_private_policy(
            value,
            crate::service_status::PrivatePolicyFamily::Battery,
            |base| {
                self.battery_intent
                    .borrow()
                    .as_ref()
                    .map_or(Ok(base.clone()), |policy| policy(base))
            },
        )?;
        // The one fold of every block native derives, before the later
        // projections that add their own (one-shot, Fan Stop).
        let value = self.derive_writes_blocked(value);
        #[cfg(feature = "service-profile-triggers-v1")]
        let value = self.with_drift(value)?;
        #[cfg(feature = "service-performance-shortcut-v1")]
        let value = value.with_shortcut_preview(self.shortcut_preview.borrow().as_ref());
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        let value = value.with_one_shot_pause(self.one_shot_control_pause().is_some());
        #[cfg(feature = "service-gpu-clock-tuning-v1")]
        let value = {
            let lane = self
                .gpu_clock_lane
                .borrow()
                .as_ref()
                .and_then(|lane| lane());
            match lane {
                Some(lane) => value.with_gpu_clock_lane(true, lane.writable, lane.confirmed),
                None => value.with_gpu_clock_lane(false, false, None),
            }
        };
        // Managed `ProjectFanStopStatus` ORs `RequiresRecovery` into
        // `WritesBlocked` over every other projection.
        #[cfg(feature = "service-fan-stop-v1")]
        let value = value.with_fan_stop_writes_blocked(self.fan_stop_startup.fenced());
        // The device facts last, after every `writesBlocked` owner: the
        // verification and the special-key capability this read source
        // decides now, whatever base the status was built from
        // (`project_device`).
        Ok(self.project_device(value))
    }
    /// Managed `SetPerformanceShortcutPreviewAsync` over the held preview:
    /// a clear removes only the session's own generation, and a preview
    /// replaces any but a newer one of the same session. Returns managed's
    /// reply and whether the preview changed. It takes no operation gate
    /// and reads or writes no firmware.
    #[cfg(feature = "service-performance-shortcut-v1")]
    pub(super) fn set_shortcut_preview(
        &self,
        session_id: &str,
        generation: i64,
        preset: Option<i32>,
    ) -> (&'static str, bool) {
        const NEWER: &str = "A newer performance shortcut preview is already active.";
        // Managed compares GUID values, so the spelling's case is not part
        // of the session.
        let session_id = session_id.to_ascii_lowercase();
        let mut held = self.shortcut_preview.borrow_mut();
        let Some(preset) = preset else {
            if held
                .as_ref()
                .is_some_and(|held| held.session_id == session_id && held.generation == generation)
            {
                *held = None;
                return ("Performance shortcut preview was cleared.", true);
            }
            return (NEWER, false);
        };
        if held
            .as_ref()
            .is_some_and(|held| held.session_id == session_id && held.generation > generation)
        {
            return (NEWER, false);
        }
        let next = crate::service_status::ShortcutPreview {
            session_id,
            generation,
            preset,
        };
        let changed = held.as_ref() != Some(&next);
        *held = Some(next);
        ("Performance shortcut preview was published.", changed)
    }
    async fn drain_mutation(&self, reconstruct: bool) -> io::Result<()> {
        // A delegated reader stays stopped: only the guardian owner sends
        // HID traffic until its lease drops (`delegate_fan_stop`).
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        let reconstruct = reconstruct && !self.fan_stop_startup.delegated();
        let active = self.mutation.borrow().clone();
        let mut settlement_error = None;
        if let Some((worker, permit)) = active {
            // Only positive callback/worker retirement clears active I/O.
            if let Err(error) = worker.stop().await {
                permit.failed(&error);
                return Err(error);
            }
            self.mutation.borrow_mut().take();
            // The job may have saved its claim: the record is read again.
            #[cfg(feature = "service-one-shot-laptop-controls-v1")]
            if permit.one_shot().is_some() {
                self.one_shot_pause.borrow_mut().take();
            }
            self.phase.set(MutationPhase::ReaderDrain);
            let settlement = self.lease.verify_integrity().and_then(|_| permit.retired());
            match settlement {
                Ok(crate::discovery::performance::mutation::Settlement::Complete) => {}
                Ok(crate::discovery::performance::mutation::Settlement::Unresolved(error)) => {
                    *self.unsettled.borrow_mut() = Some(permit);
                    settlement_error = Some(error);
                }
                Err(error) => {
                    *self.unsettled.borrow_mut() = Some(permit);
                    self.phase.set(MutationPhase::Fenced);
                    return Err(error);
                }
            }
        }
        if reconstruct && self.phase.get() == MutationPhase::Fenced {
            return Err(deny());
        }
        if self.phase.get() == MutationPhase::ReaderDrain {
            let reader = self.worker.borrow().clone();
            reader.stop().await?;
            if reconstruct {
                if let Err(error) = self.lease.verify_integrity() {
                    self.phase.set(MutationPhase::Fenced);
                    return Err(error);
                }
                self.lease.authorize().ok_or_else(deny)?;
                let factory = self.factories.as_ref().ok_or_else(deny)?;
                *self.worker.borrow_mut() = (factory.read)(self.lease.clone());
                self.phase.set(MutationPhase::Idle);
            }
        }
        settlement_error.map_or(Ok(()), |error| {
            Err(io::Error::other(UnresolvedSettlement(error)))
        })
    }
    /// Stops the reader so a mutation or its caller can own the HID exchange.
    /// Every stop other than the terminal `ReadSource::stop` goes through here.
    ///
    /// The retained `ReaderDrain` phase is the single restart point: the next
    /// observation or mutation reconstructs the reader in `drain_mutation`
    /// after the stop is confirmed and integrity and read custody are freshly
    /// admitted. A caller that then refuses or fails before submitting anything
    /// therefore never leaves reads stopped. The phase is set before the await,
    /// so a canceled stop is still resumed by the next read. A fenced source
    /// stays fenced: its activation may have been published.
    async fn stop_reader(&self) -> io::Result<()> {
        if self.phase.get() != MutationPhase::Fenced {
            self.phase.set(MutationPhase::ReaderDrain);
        }
        let reader = self.worker.borrow().clone();
        reader.stop().await
    }
    pub(super) async fn mutate_cleanup(
        &self,
        permit: Arc<dyn crate::discovery::performance::mutation::Permit>,
        deadline: Instant,
    ) -> io::Result<Option<crate::discovery::performance::ObservedPerformance>> {
        self.mutate_cleanup_in(permit, CleanupScope::OwnedStop, deadline)
            .await
    }
    /// One owned cleanup job under `scope`: the permit's admission must be
    /// the custody's cleanup admission of that scope, so a low-power job
    /// runs only while its suspend generation is current. The display-off
    /// and left-pad scopes admit only the HyperBoost exit, which writes
    /// managed's Balanced restore and nothing else (`Permit::restores_only`).
    pub(super) async fn mutate_cleanup_in(
        &self,
        permit: Arc<dyn crate::discovery::performance::mutation::Permit>,
        scope: CleanupScope,
        deadline: Instant,
    ) -> io::Result<Option<crate::discovery::performance::ObservedPerformance>> {
        let _serial = self.operation.lock().await;
        // Managed refuses every hardware operation while its guardian holds
        // the delegation (`EnterHardwareOperationAsync`), the owned fan
        // handback included: only the owner returns its fans to Auto.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_startup.delegated() {
            return Err(deny());
        }
        // Managed blocks the HyperBoost exit (`SetHyperBoostCoreAsync`,
        // ServiceControlRuntime.cs 6909) and the driver-mode release (13854)
        // while the guardian startup requires recovery; their callers refuse
        // first, and this refuses any other non-fan cleanup before it reads.
        // The owned fan handback (`RestoreOwnedAutomaticFansCoreAsync`,
        // 14002) has no such check, and it cannot arise while fenced: only a
        // fan write in this process makes the fans owned, and the fence
        // refuses that write.
        if self.fan_stop_fenced() && !permit.is_fan() {
            return Err(deny());
        }
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if scope.exits_own_entry_only() && !permit.restores_only() {
            return Err(deny());
        }
        // An exit in flight is the rest of a job already running: it admits
        // no job of its own.
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        if scope.is_in_flight() {
            return Err(deny());
        }
        #[cfg(any(
            feature = "service-live-readings-v1",
            feature = "service-fan-stop-guardian-client-v1"
        ))]
        self.mutating(&*permit);
        self.lease.verify_integrity()?;
        self.drain_mutation(false).await?;
        self.stop_reader().await?;
        if !self.activated.get()
            || !permit.cleanup()
            || permit.authorize().is_none()
            || permit.authorize() != self.lease.authorize_cleanup(scope)
        {
            return Err(deny());
        }
        let factory = self.factories.as_ref().ok_or_else(deny)?;
        permit.mutation_registered();
        let worker = (factory.write)(permit.clone());
        *self.mutation.borrow_mut() = Some((worker.clone(), permit.clone()));
        self.job_started();
        let budget = permit
            .is_battery()
            .then_some(std::time::Duration::from_secs(6));
        let result = worker
            .mutate(
                deadline,
                budget,
                self.thermal_pause.reads(self.lease.clone()),
            )
            .await;
        if let Err(error) = &result {
            permit.failed(error);
        }
        // As in `mutate`.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Ok(Some(reading)) = &result {
            self.fan_stop_supply.observed(reading.performance);
        }
        let drained = self.drain_mutation(false).await;
        // As in `mutate`: the unconfirmed stop that follows a failed job must
        // not erase the job's own fatal admission evidence.
        match result {
            Err(error) if super::thermal_mutation::is_fatal_admission(&error) => Err(error),
            result => {
                drained?;
                result.map(|r| r.map(|r| r.performance))
            }
        }
    }
    /// Drops what a write that may change the thermal pair (`changes_pair`)
    /// leaves stale, before it can submit: the retained fan speed pair and
    /// the Fan Stop supply class kept as evidence of a Balanced pair.
    #[cfg(any(
        feature = "service-live-readings-v1",
        feature = "service-fan-stop-guardian-client-v1"
    ))]
    fn mutating(&self, permit: &dyn crate::discovery::performance::mutation::Permit) {
        if !changes_pair(permit) {
            return;
        }
        #[cfg(feature = "service-live-readings-v1")]
        self.live.mutating();
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        self.fan_stop_supply.clear();
    }
    /// Joins an owned HyperBoost exit that Stop overtook, for at most
    /// `share`, and then ends it (`Permit::in_flight`), whatever ended the
    /// join. An exit not in flight is cancelled as any other job is. Returns
    /// at once when the last registered job is not such an exit.
    #[cfg(all(
        feature = "service-hyperboost-v1",
        feature = "service-profile-triggers-v1"
    ))]
    pub(super) async fn join_owned_exit(&self, share: std::time::Duration) -> io::Result<()> {
        use crate::discovery::performance::mutation::Permit;
        struct End(Arc<dyn Permit>);
        impl Drop for End {
            fn drop(&mut self) {
                if let Some(ended) = self.0.in_flight() {
                    ended.store(true, Ordering::Release);
                }
            }
        }
        let exit = self
            .mutation
            .borrow()
            .as_ref()
            .map(|(_, exit)| exit.clone());
        let Some(exit) = exit.filter(|exit| exit.cleanup() && exit.restores_only()) else {
            return Ok(());
        };
        let _end = End(exit);
        tokio::time::timeout(share, self.drain_active())
            .await
            .unwrap_or(Ok(()))
    }
    /// Keeps `drain_active` waiting, as a job that does not end does.
    #[cfg(all(
        test,
        feature = "service-hyperboost-v1",
        feature = "service-cooling-pad-v1"
    ))]
    pub(super) fn hold_operations(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.operation.try_lock().unwrap()
    }
    /// Joins active mutation work and stops the reader. The next read restarts
    /// it (`stop_reader`), so the caller may return without a mutation.
    pub(super) async fn drain_active(&self) -> io::Result<()> {
        let _serial = self.operation.lock().await;
        self.drain_mutation(false).await?;
        self.stop_reader().await
    }
    /// Whether this source has activated its write lease. Until it has, the
    /// owner custody writes no Driver-mode record (`Store::driver_mode_record_owner`).
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        )
    ))]
    pub(super) fn mutation_activated(&self) -> bool {
        self.activated.get()
    }
    /// Whether this source can never activate a mutation: a recovery-only
    /// lease, whose every write would only stop and rebuild the reader.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(super) fn recovery_only(&self) -> bool {
        !self.activated.get() && self.lease.unclean_end().is_some()
    }
    /// Activates the write lease with no job, under `fresh`, the ordinary
    /// admission, for a handback an earlier process left (`Runtime::take_owed_lease`).
    /// `mutate_cleanup_in` needs an activated lease and cannot activate one at
    /// a Stop or a suspend, where that admission has ended. Nothing is read
    /// from firmware or sent, and the next observation restarts the reader. A
    /// recovery-only lease refuses, as it refuses every activation.
    #[cfg(all(
        feature = "service-profile-triggers-v1",
        any(
            feature = "service-hyperboost-v1",
            feature = "service-keyboard-driver-mode-v1"
        )
    ))]
    pub(super) async fn activate_for_cleanup(
        &self,
        fresh: &dyn super::thermal_mutation::Fresh,
    ) -> io::Result<()> {
        let _serial = self.operation.lock().await;
        if self.activated.get() {
            return Ok(());
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_startup.delegated() {
            return Err(deny());
        }
        self.lease.verify_integrity()?;
        self.drain_mutation(false).await?;
        self.stop_reader().await?;
        self.activate(|| fresh.authorize(), Instant::now() + ACTIVATION_WAIT)
            .await?;
        self.phase.set(MutationPhase::ReaderDrain);
        Ok(())
    }
    /// Admits a writer under `admission`. The first one opens this process's
    /// owner run, whose records somebody may hold for a moment. The wait for them
    /// leaves the runtime thread free but keeps the operation lane, so every
    /// other operation of this source waits as well. Each try needs the
    /// admission afresh, so a Stop or a suspend, which take no lane, end it.
    async fn activate(
        &self,
        admission: impl Fn() -> Option<ReadAdmission>,
        deadline: Instant,
    ) -> io::Result<()> {
        let until = deadline.min(Instant::now() + ACTIVATION_WAIT);
        loop {
            if admission() != self.lease.authorize() || admission().is_none() {
                return Err(deny());
            }
            if self.activated.get() {
                return Ok(());
            }
            self.phase.set(MutationPhase::Fenced);
            match self.lease.activate_mutation() {
                Ok(()) => {
                    self.activated.set(true);
                    return Ok(());
                }
                Err(ActivationFailure::Uncertain(error)) => {
                    self.run_unrecorded.set(true);
                    return Err(error);
                }
                Err(ActivationFailure::KnownUnpublished(error)) => {
                    self.phase.set(MutationPhase::ReaderDrain);
                    if !is_held(&error) || Instant::now() >= until {
                        return Err(error);
                    }
                }
            }
            tokio::time::sleep(HELD_RETRY).await;
        }
    }
    pub(super) async fn mutate(
        &self,
        permit: Arc<dyn crate::discovery::performance::mutation::Permit>,
        deadline: Instant,
    ) -> io::Result<Option<crate::discovery::performance::ObservedPerformance>> {
        let factory = self.factories.as_ref().ok_or_else(deny)?;
        let _serial = self.operation.lock().await;
        // Every writer pauses on the delegation before it gets here
        // (`laptop_control_pause`); this refuses whatever did not.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_startup.delegated() {
            return Err(deny());
        }
        #[cfg(any(
            feature = "service-live-readings-v1",
            feature = "service-fan-stop-guardian-client-v1"
        ))]
        self.mutating(&*permit);
        #[cfg(test)]
        if self.registration_pause.get() != 0 {
            self.registration_pause.set(2);
            while self.registration_pause.get() != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        }
        self.lease.verify_integrity()?;
        self.drain_mutation(true).await?;
        // `stop_reader` retains its phase before the await. Cancellation or
        // suspend cannot lose the proof that no owner publication was attempted.
        self.stop_reader().await?;
        self.activate(|| permit.authorize(), deadline).await?;
        permit.mutation_registered();
        let worker = (factory.write)(permit.clone());
        *self.mutation.borrow_mut() = Some((worker.clone(), permit.clone()));
        self.job_started();
        // Every job here, temporary charge included, runs under the recipe
        // budget, so its own deadline is the bound: 6 s for battery, temporary
        // charge, performance and fan requests (`readiness::mutation_budget`)
        // and 4 s for the automatic temporary-charge release. Owned-Stop
        // cleanup runs through `mutate_cleanup` with its own deadline. A keyboard
        // Driver-mode job has its own shorter budget, counted from its start.
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        let budget = permit.budget().unwrap_or(super::RECIPE_BUDGET);
        #[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
        let budget = super::RECIPE_BUDGET;
        let result = worker
            .mutate(
                deadline,
                Some(budget),
                self.thermal_pause.reads(self.lease.clone()),
            )
            .await;
        if let Err(error) = &result {
            permit.failed(error);
        }
        // The pair this job read decides the kept supply class as an
        // observation's does: the Stop entry reading sends no setter, so
        // `mutating` left that class to it.
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if let Ok(Some(reading)) = &result {
            self.fan_stop_supply.observed(reading.performance);
        }
        let drained = self.drain_mutation(true).await;
        // A generic unconfirmed-stop error must not erase the original typed
        // trust failure. Drain still runs and retains its worker/ownership fence.
        match result {
            Err(error) if super::thermal_mutation::is_fatal_admission(&error) => Err(error),
            result => {
                drained?;
                result.map(|reading| reading.map(|reading| reading.performance))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::performance::worker_tests::{
        BlockAt, HANG_GUARD, Held, blocking_worker_with_authority,
    };
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize},
        time::Duration,
    };
    use tokio::time::timeout;

    /// Only a record in doubt fences the process that was opening its run.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn only_a_record_in_doubt_makes_an_activation_uncertain() {
        let held = || io::Error::from_raw_os_error(32);
        assert!(matches!(
            Unpublished::certainly(held()).into(),
            ActivationFailure::KnownUnpublished(error) if is_held(&error)
        ));
        assert!(matches!(
            Unpublished::perhaps(held()).into(),
            ActivationFailure::Uncertain(_)
        ));
    }

    /// The acquired source seeds the pool its native workers reserve from.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn native_factories_quarantine_the_native_workers_pool() {
        assert!(
            crate::discovery::performance::mutation::quarantines_native_pool(
                &*MutationFactories::native().quarantine
            )
        );
    }

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(
            "../../../../../../tests/Fixtures/Parity/managed-mailbox-handoff-v1.json"
        ))
        .unwrap()
    }
    struct InjectedCustody {
        proof: ReadAdmission,
        live: AtomicBool,
        retired: AtomicBool,
        releases: AtomicUsize,
    }
    impl ReadCustody for InjectedCustody {
        #[cfg(feature = "service-thermal-mutation-v1")]
        fn unclean_end(&self) -> Option<Unclean> {
            None
        }
        #[cfg(feature = "service-thermal-mutation-v1")]
        fn journal_read_release(&self, _: bool) -> io::Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn authorize(&self) -> Option<ReadAdmission> {
            self.live.load(Ordering::Acquire).then_some(self.proof)
        }
        fn revoke(&self) {
            self.live.store(false, Ordering::Release);
        }
        fn retire(&self) -> io::Result<()> {
            self.retired.store(true, Ordering::Release);
            self.releases.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
        fn confirm_drained(&self) -> io::Result<()> {
            if self.retired.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(deny())
            }
        }
    }
    fn compose(at: BlockAt) -> (ReadSource, Arc<InjectedCustody>, Held) {
        let fixture = fixture();
        let bytes = |name: &str| fixture[name].as_str().unwrap().as_bytes();
        validate_transfer(
            bytes("mapping"),
            bytes("mapping"),
            bytes("request"),
            bytes("receipt"),
            bytes("run"),
        )
        .unwrap();
        let lease = Arc::new(InjectedCustody {
            proof: ReadAdmission {
                lifecycle: 1,
                generation: Sha256::digest(bytes("mapping")).into(),
            },
            live: AtomicBool::new(true),
            retired: AtomicBool::new(false),
            releases: AtomicUsize::new(0),
        });
        let mut held = None;
        let source = ReadSource::compose(lease.clone(), |custody| {
            let (worker, control) =
                blocking_worker_with_authority(at, None, move || custody.authorize());
            held = Some(control);
            worker
        });
        (source, lease, held.unwrap())
    }
    fn status(access: i32) -> Snapshot {
        Snapshot::observed_read_only(
            0,
            access,
            true,
            false,
            vec!["Razer Synapse".into()],
            Some("controller state is advisory for this read"),
            "Awaiting explicit thermal observation.".into(),
        )
    }
    fn publisher() -> watch::Sender<Arc<Publication>> {
        watch::channel(Arc::new(Publication {
            active: status(0),
            inactive: status(1),
        }))
        .0
    }

    /// The order in which a Stop's records may appear: the owner run retires,
    /// then the read run, and the process drained only after both. What keeps
    /// one back keeps the later ones back and the custody with its files.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_drain_is_recorded_only_over_an_ended_owner_and_read_run() {
        use super::super::ownership::durable::fixture::OwnerRoot;
        let root = OwnerRoot::new("custody-order");
        let state = AtomicU8::new(0);
        let held = Mutex::new(Some(root.active('4')));
        let owner_retired = || root.path("owner-00000000000000000004.bin").exists();
        let records = RefCell::new(vec![]);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let stop = |read_run: bool| {
            let retired = retire_original(&state, &held, |owner| {
                owner.retire_runs(end, |_| {
                    assert!(owner_retired());
                    records.borrow_mut().push("read run");
                    read_run.then_some(()).ok_or_else(deny)
                })
            });
            let drained = confirm_original(&state, || {
                records.borrow_mut().push("drain");
                Ok(())
            });
            (retired.is_ok(), drained.is_ok(), records.take())
        };
        // A journal stage is doubt, so the owner run stays open.
        let stage = root.path("thermal-mutation.journal.pending");
        std::fs::write(&stage, b"").unwrap();
        assert_eq!(stop(true), (false, false, vec![]));
        assert!(!owner_retired());
        assert_eq!(state.load(Ordering::Acquire), 1);
        std::fs::remove_file(stage).unwrap();
        assert_eq!(stop(false), (false, false, vec!["read run"]));
        assert!(held.lock().unwrap().is_some());
        assert_eq!(stop(true), (true, true, vec!["read run", "drain"]));
        assert!(held.lock().unwrap().is_none());
        // Retired once: nothing is ended again.
        assert_eq!(stop(true), (true, true, vec!["drain"]));
    }

    /// The end that a Stop gives its origin is the end of the lease's records.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_lease_ends_its_runs_within_the_end_its_origin_was_given() {
        use super::super::{ownership::durable::fixture::OwnerRoot, status_source::StatusOrigin};
        use std::{os::windows::fs::OpenOptionsExt, time::Instant};
        let root = OwnerRoot::new("lease-end");
        let directory = || {
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
                .open(root.path(""))
                .unwrap()
        };
        let package = crate::native_package::InstalledPackage::unproven(directory());
        let origin = Origin::unproven(package).unwrap();
        let lease = ReadLease {
            origin: origin.clone(),
            resources: Mutex::new(Some(Resources {
                root: directory(),
                _ancestors: vec![],
                _exclusion: directory(),
                _owner: root.active('4'),
                _records: vec![],
                _build: directory(),
            })),
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [0; 32],
            },
            retirement_name: "read-retired-test.bin".into(),
            clean_end: Err(Unclean::ThermalHistory),
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            hyperboost_disowned: false,
            fold_failures: vec![],
            #[cfg(feature = "service-diagnostics-export-v1")]
            segments: Default::default(),
            state: AtomicU8::new(0),
        };
        let recorded = |sequence| root.path(&format!("owner-{sequence:020}.bin")).exists();
        let stop: &dyn StatusOrigin = &*origin;
        stop.end_records_by(Instant::now());
        let late = lease.retire().unwrap_err();
        assert!(crate::held_file::outlasted(&late), "{late:?}");
        assert!(!recorded(3));
        // The read run's own record needs a protected directory.
        stop.end_records_by(Instant::now() + Duration::from_secs(60));
        let _ = lease.retire();
        assert!(recorded(4));
    }

    /// An ObserveState that finds one of the Service's own reads on the lane
    /// waits, is released when that read ends, and then holds the lane itself.
    /// An own read that finds the lane held is refused at once.
    #[tokio::test]
    async fn an_observe_state_waits_until_the_services_own_read_ends() {
        let (source, _custody, _held) = compose(BlockAt::Verify);
        let own = source.enter_observation(false).await.expect("a free lane");
        assert!(source.enter_observation(false).await.is_none());
        let entry = source.enter_observation(true);
        tokio::pin!(entry);
        std::future::poll_fn(|cx| {
            assert!(entry.as_mut().poll(cx).is_pending(), "held");
            std::task::Poll::Ready(())
        })
        .await;
        drop(own);
        let lane = entry.await.expect("released");
        assert!(source.enter_observation(false).await.is_none());
        drop(lane);
        assert!(source.enter_observation(false).await.is_some());
    }

    /// The wait for the read lane may outlive the read admission. The lane
    /// itself refuses then, so the observation asks for no sample and starts
    /// no job.
    #[tokio::test]
    async fn an_observe_state_whose_admission_ended_in_the_wait_gets_no_lane() {
        for ended in [false, true] {
            let (source, custody, _held) = compose(BlockAt::Verify);
            let lane = source.operation.clone();
            let holder = lane.lock().await;
            let entry = source.enter_observation(true);
            tokio::pin!(entry);
            std::future::poll_fn(|cx| {
                assert!(entry.as_mut().poll(cx).is_pending(), "waits");
                std::task::Poll::Ready(())
            })
            .await;
            custody.live.store(!ended, Ordering::Release);
            drop(holder);
            assert_eq!(entry.await.is_none(), ended);
        }
    }

    #[tokio::test]
    async fn actual_composed_read_factory_observes_battery_without_full_power_or_mutation_authority()
     {
        let (source, custody, held) = compose(BlockAt::Verify);
        held.release.send(()).unwrap();
        let publisher = publisher();
        let observed = source
            .observe(status(0), Instant::now() + HANG_GUARD, publisher.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(observed.has_fresh_mailbox_read());
        let json = serde_json::to_value(&observed).unwrap();
        // The Agent's stronger meaning also needs unblocked writes and the
        // Fan Stop status, which only a composition with Fan Stop publishes.
        assert_eq!(
            observed.confirmed_performance().is_some(),
            json["writesBlocked"] == false && !json["fanStopStatus"].is_null()
        );
        assert_eq!(json["confirmedState"]["performance"], 2);
        assert_eq!(json["confirmedState"]["fans"], 0);
        assert_eq!(json["activePowerSource"], 1);
        // A healthy battery read blocks nothing, except that a composition with
        // one-shot controls and no pending-record store pauses them
        // (`with_one_shot`), and one without a writer has nothing to authorise.
        assert_eq!(
            json["writesBlocked"],
            cfg!(feature = "service-one-shot-laptop-controls-v1")
                || !cfg!(feature = "service-thermal-mutation-v1")
        );
        assert_eq!(
            json["capabilities"],
            serde_json::Value::from(
                crate::service_status::capability_record::without_gpu_clock_lane(true)
            )
        );
        assert!(json["liveReadings"].is_null());
        assert_eq!(held.submitted.load(Ordering::Acquire), 4); // Two getter envelopes and replies, one port.
        let retained = publisher.borrow().active.clone();
        assert!(!retained.has_fresh_mailbox_read());
        assert_eq!(
            serde_json::to_value(retained).unwrap()["confirmedState"],
            json["confirmedState"]
        );
        // Serialization cannot carry the in-process fresh-read witness.
        let decoded: Snapshot = serde_json::from_value(json).unwrap();
        assert!(!decoded.has_fresh_mailbox_read());
        source.stop().await.unwrap();
        source.confirm_drained().unwrap();
        assert_eq!(custody.releases.load(Ordering::Acquire), 1);
    }

    /// A row whose write is still running is not in doubt; a doubt no row
    /// records stays named beside it. Once that write has ended, the row keeps
    /// the controls off, and a later job without a row changes nothing. A row
    /// whose reading is still due stays named without a reason.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[tokio::test]
    async fn a_write_in_flight_names_no_unconfirmed_subsystem() {
        for (left, reason) in [(true, ControlsOff::ChangeUnconfirmed as i32), (false, 0)] {
            a_running_row_is_not_in_doubt(left, reason).await;
        }
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    async fn a_running_row_is_not_in_doubt(left: bool, unconfirmed: i32) {
        let (source, ..) = compose(BlockAt::Verify);
        let row = Rc::new(std::cell::Cell::new(false));
        let open = row.clone();
        source.retain_write_fence(Rc::new(move || {
            Some(WriteFence {
                pending: true,
                unconfirmed: if open.get() { subsystem::BATTERY } else { 0 },
                in_doubt: subsystem::LIGHTING,
                row_unsettled: open.get(),
                row_open: open.get() && left,
                // A row its job could not store gave the store up as well.
                settings_held: open.get() && left,
                journal_held: open.get() && left,
                ..WriteFence::default()
            })
        }));
        let expect = |unconfirmed: serde_json::Value, reason: i32| {
            let value = serde_json::to_value(source.derive_writes_blocked(status(0))).unwrap();
            assert_eq!(value["unconfirmedWrites"], unconfirmed);
            assert_eq!(value["controlsOffReason"], reason);
            assert_eq!(value["writesBlocked"], true);
        };
        source.job_started();
        row.set(true);
        expect(serde_json::json!([3]), 0);
        for phase in [
            MutationPhase::ReaderDrain,
            MutationPhase::Idle,
            MutationPhase::Fenced,
        ] {
            source.phase.set(phase);
            expect(serde_json::json!([2, 3]), unconfirmed);
        }
        source.job_started();
        expect(serde_json::json!([2, 3]), unconfirmed);
        source.phase.set(MutationPhase::Idle);
    }

    #[tokio::test]
    async fn canceled_caller_and_worker_exit_cannot_release_custody_before_native_retirement() {
        let (source, custody, held) = compose(BlockAt::Retire);
        let publisher = publisher();
        {
            let observed =
                source.observe(status(0), Instant::now() + HANG_GUARD, publisher.clone());
            tokio::pin!(observed);
            tokio::select! {
                reached = held.entered => reached.unwrap(),
                _ = &mut observed => panic!("caller completed before the held native retirement"),
            }
        }
        assert!(
            timeout(Duration::from_millis(20), source.stop())
                .await
                .is_err()
        );
        assert_eq!(custody.releases.load(Ordering::Acquire), 0);
        assert!(source.confirm_drained().is_err());
        held.release.send(()).unwrap();
        timeout(HANG_GUARD, source.stop()).await.unwrap().unwrap();
        assert_eq!(custody.releases.load(Ordering::Acquire), 1);
        assert!(!publisher.borrow().active.has_fresh_mailbox_read());
        assert!(
            serde_json::to_value(publisher.borrow().active.clone()).unwrap()["confirmedState"]
                .is_null()
        );
    }

    #[tokio::test]
    async fn owner_loss_before_publication_discards_late_success_without_replay() {
        let (source, custody, held) = compose(BlockAt::Retire);
        let publisher = publisher();
        let observed = source.observe(status(0), Instant::now() + HANG_GUARD, publisher.clone());
        tokio::pin!(observed);
        tokio::select! {
            reached = held.entered => reached.unwrap(),
            _ = &mut observed => panic!("read escaped retirement barrier"),
        }
        custody.revoke();
        held.release.send(()).unwrap();
        assert!(observed.await.unwrap().is_none());
        assert!(
            source
                .observe(status(0), Instant::now() + HANG_GUARD, publisher.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(held.submitted.load(Ordering::Acquire), 4);
        assert!(
            serde_json::to_value(publisher.borrow().active.clone()).unwrap()["confirmedState"]
                .is_null()
        );
        source.stop().await.unwrap();
    }

    #[test]
    fn handoff_receipt_request_original_build_and_epoch_mapping_are_byte_exact() {
        let f = fixture();
        let mapping = f["mapping"].as_str().unwrap().as_bytes();
        let request = f["request"].as_str().unwrap().as_bytes();
        let receipt = f["receipt"].as_str().unwrap().as_bytes();
        let run = f["run"].as_str().unwrap().as_bytes();
        validate_transfer(mapping, mapping, request, receipt, run).unwrap();
        for selected in 0..5 {
            let mut values: Vec<Vec<u8>> = [mapping, mapping, request, receipt, run]
                .iter()
                .map(|v| v.to_vec())
                .collect();
            let index = values[selected].len() / 2;
            values[selected][index] ^= 1;
            assert!(
                validate_transfer(&values[0], &values[1], &values[2], &values[3], &values[4])
                    .is_err()
            );
        }
    }

    #[test]
    fn provisional_startup_denies_temporarily_but_actual_origin_loss_is_sticky() {
        let state = AtomicU8::new(0);
        let proof = ReadAdmission {
            lifecycle: 1,
            generation: [1; 32],
        };
        assert!(
            authorize_original(
                &state,
                Ok(false),
                || panic!("no mapping/read during provisional health"),
                proof
            )
            .is_none()
        );
        assert_eq!(state.load(Ordering::Acquire), 0);
        assert_eq!(
            authorize_original(&state, Ok(true), || Ok(()), proof),
            Some(proof)
        );
        assert!(authorize_original(&state, Err(deny()), || Ok(()), proof).is_none());
        assert!(authorize_original(&state, Ok(true), || Ok(()), proof).is_none());
    }

    /// The package a held custody was admitted by is lost once its trust or
    /// its mapping fails, and stays lost through the revocation that follows.
    /// A failure after a Stop or a failed read has revoked the custody, or
    /// after its retirement, says nothing about the package.
    #[test]
    fn only_a_held_custody_loses_its_installation() {
        let proof = ReadAdmission {
            lifecycle: 1,
            generation: [1; 32],
        };
        type Check = fn(&AtomicU8, ReadAdmission) -> Option<ReadAdmission>;
        let trust: Check = |state, p| authorize_original(state, Err(deny()), || Ok(()), p);
        let mapping: Check = |state, p| authorize_original(state, Ok(true), || Err(deny()), p);
        for check in [trust, mapping] {
            let held = AtomicU8::new(0);
            assert!(check(&held, proof).is_none());
            assert_eq!(held.load(Ordering::Acquire), INSTALLATION_LOST);
            revoke_original(&held);
            assert_eq!(held.load(Ordering::Acquire), INSTALLATION_LOST);
            assert!(authorize_original(&held, Ok(true), || Ok(()), proof).is_none());
            // The check itself runs while a Stop revokes or retires.
            for ended in [1, 2] {
                let state = AtomicU8::new(0);
                let raced = authorize_original(
                    &state,
                    Ok(true),
                    || {
                        state.store(ended, Ordering::Release);
                        Err(deny())
                    },
                    proof,
                );
                assert!(raced.is_none());
                assert_eq!(state.load(Ordering::Acquire), ended);
            }
        }
    }

    /// The guarded custody reports what its original lost.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_guarded_custody_reports_its_originals_lost_installation() {
        struct Original(AtomicBool);
        impl ReadCustody for Original {
            fn unclean_end(&self) -> Option<Unclean> {
                None
            }
            fn installation_lost(&self) -> bool {
                self.0.load(Ordering::Acquire)
            }
            fn journal_read_release(&self, _: bool) -> io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn authorize(&self) -> Option<ReadAdmission> {
                None
            }
            fn revoke(&self) {}
            fn retire(&self) -> io::Result<()> {
                Ok(())
            }
            fn confirm_drained(&self) -> io::Result<()> {
                Ok(())
            }
        }
        let original = Arc::new(Original(AtomicBool::new(false)));
        let guarded = GuardedReadCustody {
            original: original.clone(),
            fatal: Arc::default(),
        };
        assert!(!guarded.installation_lost());
        original.0.store(true, Ordering::Release);
        assert!(guarded.installation_lost());
    }

    /// A generation cleanup's admission carries its own fence, not the
    /// proof's epoch; without a fence it refuses before origin trust, so a
    /// lost origin is not latched; with one it is `authorize_original`.
    #[cfg(any(
        feature = "service-keyboard-driver-mode-v1",
        all(
            feature = "service-hyperboost-v1",
            feature = "service-lighting-policy-v1",
            feature = "service-profile-triggers-v1"
        )
    ))]
    #[test]
    fn the_low_power_admission_carries_the_generation_fence() {
        let state = AtomicU8::new(0);
        let proof = ReadAdmission {
            lifecycle: 1,
            generation: [1; 32],
        };
        let fenced = ReadAdmission {
            lifecycle: 9,
            ..proof
        };
        assert_eq!(
            low_power_admission(&state, Ok(true), || Ok(()), Some(9), proof),
            Some(fenced)
        );
        assert!(
            low_power_admission(
                &state,
                Err(deny()),
                || panic!("no mapping without a fence"),
                None,
                proof
            )
            .is_none()
        );
        assert_eq!(state.load(Ordering::Acquire), 0);
        assert!(low_power_admission(&state, Ok(false), || Ok(()), Some(9), proof).is_none());
        assert_eq!(state.load(Ordering::Acquire), 0);
        assert!(low_power_admission(&state, Err(deny()), || Ok(()), Some(9), proof).is_none());
        assert_eq!(state.load(Ordering::Acquire), INSTALLATION_LOST);
        assert!(low_power_admission(&state, Ok(true), || Ok(()), Some(9), proof).is_none());
    }

    #[tokio::test]
    async fn native_completion_merges_current_metadata_before_assigning_its_publication_revision() {
        let (source, _, held) = compose(BlockAt::Retire);
        let publisher = publisher();
        let observed = source.observe(status(0), Instant::now() + HANG_GUARD, publisher.clone());
        tokio::pin!(observed);
        tokio::select! {
            reached = held.entered => reached.unwrap(),
            _ = &mut observed => panic!("read escaped retirement barrier"),
        }
        let metadata = |access| {
            Snapshot::observed_read_only(
                7,
                access,
                false,
                false,
                vec!["new-controller".into()],
                None,
                "New metadata".into(),
            )
        };
        publisher.send_replace(Arc::new(Publication {
            active: metadata(0),
            inactive: metadata(1),
        }));
        let clean_metadata = publisher.borrow().clone();
        source.decorate(&publisher, Some(clean_metadata)).unwrap();
        held.release.send(()).unwrap();
        let fresh = observed.await.unwrap().unwrap();
        let json = serde_json::to_value(&fresh).unwrap();
        let retained = serde_json::to_value(publisher.borrow().active.clone()).unwrap();
        assert_eq!(json["activePowerSource"], 3);
        assert_eq!(
            json["potentialControllers"],
            serde_json::json!(["new-controller"])
        );
        assert_eq!(json["revision"], retained["revision"]);
        assert_eq!(json["activePowerSource"], retained["activePowerSource"]);
        source.stop().await.unwrap();
    }
    #[test]
    fn canonical_v2_selected_transfer_and_terminal_records_match_csharp_and_reject_substitution() {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../../tests/Fixtures/Parity/managed-mailbox-handoff-v2.json"
        ))
        .unwrap();
        let b = |key: &str| f[key].as_str().unwrap().as_bytes();
        let values = [
            b("mapping"),
            b("mapping"),
            b("request"),
            b("receipt"),
            b("run"),
            b("selection"),
            b("originalExit"),
        ];
        validate_selected_transfer(
            values[0], values[1], values[2], values[3], values[4], values[5], values[6],
        )
        .unwrap();
        for selected in 0..values.len() {
            let mut changed = values.map(|v| v.to_vec());
            let index = changed[selected].len() / 2;
            changed[selected][index] ^= 1;
            assert!(
                validate_selected_transfer(
                    &changed[0],
                    &changed[1],
                    &changed[2],
                    &changed[3],
                    &changed[4],
                    &changed[5],
                    &changed[6]
                )
                .is_err()
            );
        }
        for bad in f["rejectedTransfers"].as_array().unwrap() {
            let b = |key: &str| bad[key].as_str().unwrap().as_bytes();
            assert!(
                validate_selected_transfer(
                    b("mapping"),
                    b("mapping"),
                    b("request"),
                    b("receipt"),
                    b("run"),
                    b("selection"),
                    b("originalExit")
                )
                .is_err()
            );
        }
        let terminal = lines(b("terminal"), "OpenBlade.ManagedMailboxTerminal.v2", 6).unwrap();
        assert_eq!(terminal[0], digest(b("selection")));
        assert_eq!(terminal[1], digest(b("receipt")));
        assert_eq!(terminal[2], digest(b("originalExit")));
        assert_eq!(terminal[3], "consumed-and-retired");
        assert_eq!(terminal[4], digest(b("mapping")));
        assert_eq!(terminal[5], digest(b("nativeProof")));
    }

    #[tokio::test]
    async fn worker_error_revokes_read_projection_without_retiring_or_releasing_custody() {
        let custody = Arc::new(InjectedCustody {
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [7; 32],
            },
            live: true.into(),
            retired: false.into(),
            releases: 0.into(),
        });
        let source = ReadSource::compose(custody.clone(), |_| {
            crate::discovery::performance::worker_tests::failing_worker()
        });
        let publisher = publisher();
        assert!(
            source
                .observe(status(0), Instant::now() + HANG_GUARD, publisher.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(custody.authorize().is_none());
        source.decorate(&publisher, None).unwrap();
        let value = serde_json::to_value(&publisher.borrow().active).unwrap();
        assert!(value["message"].as_str().unwrap().contains("revoked"));
        assert!(value["confirmedState"].is_null());
        assert!(source.stop().await.is_err());
        assert!(source.confirm_drained().is_err());
        assert_eq!(custody.releases.load(Ordering::Acquire), 0);
    }
    #[tokio::test]
    async fn installed_custom_reads_outlast_the_old_budget_then_expire_without_timestamp_renewal() {
        use crate::discovery::performance::worker_tests::{CustomIo, custom_io_worker};
        let io = CustomIo::new();
        let custody = Arc::new(InjectedCustody {
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [7; 32],
            },
            live: AtomicBool::new(true),
            retired: AtomicBool::new(false),
            releases: AtomicUsize::new(0),
        });
        let source = ReadSource::compose(custody.clone(), |lease| {
            custom_io_worker(io.clone(), move || lease.authorize())
        });
        let publisher = publisher();
        // Four IDs a read: the unreclaimed pool refused the 64th read's levels.
        for _ in 0..70 {
            let observed = source
                .observe(status(0), Instant::now() + HANG_GUARD, publisher.clone())
                .await
                .unwrap()
                .unwrap();
            let json = serde_json::to_value(observed).unwrap();
            assert_eq!(
                json["confirmedState"]["customPerformance"],
                serde_json::json!({"cpu":1,"gpu":2,"maximumFans":false})
            );
            assert_eq!(json["confirmedState"]["performance"], 5);
        }
        assert_eq!(io.getters.load(Ordering::Acquire), 280);
        let completed = source.last.borrow().as_ref().unwrap().1;
        // Unanswered exchanges can still quarantine every ID; then no read
        // sends anything or renews the result.
        io.quarantine_free_ids();
        for _ in 0..2 {
            assert!(
                source
                    .observe(status(0), Instant::now() + HANG_GUARD, publisher.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(io.getters.load(Ordering::Acquire), 280);
            assert_eq!(source.last.borrow().as_ref().unwrap().1, completed);
        }
        source
            .decorate_at(
                &publisher,
                None,
                completed + RETENTION_WINDOW - Duration::from_millis(1),
            )
            .unwrap();
        assert!(!publisher.borrow().active.metadata_only());
        source
            .decorate_at(&publisher, None, completed + RETENTION_WINDOW)
            .unwrap();
        assert!(publisher.borrow().active.metadata_only());
        assert_eq!(io.retirements.load(Ordering::Acquire), 72);
        source.stop().await.unwrap();
        source.confirm_drained().unwrap();
        assert_eq!(custody.releases.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn installed_custom_unoffered_pairs_replace_old_levels_under_manual_and_automatic_fans() {
        use crate::discovery::performance::worker_tests::{CustomIo, custom_io_worker};
        let io = CustomIo::new();
        let custody = Arc::new(InjectedCustody {
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [7; 32],
            },
            live: AtomicBool::new(true),
            retired: AtomicBool::new(false),
            releases: AtomicUsize::new(0),
        });
        let source = ReadSource::compose(custody.clone(), |lease| {
            custom_io_worker(io.clone(), move || lease.authorize())
        });
        let publisher = publisher();
        let deadline = || Instant::now() + HANG_GUARD;
        assert!(
            source
                .observe(status(0), deadline(), publisher.clone())
                .await
                .unwrap()
                .is_some()
        );
        io.cpu.store(2, Ordering::Release);
        io.fan.store(1, Ordering::Release);
        let observed = source
            .observe(status(0), deadline(), publisher.clone())
            .await
            .unwrap()
            .unwrap();
        let json = serde_json::to_value(observed).unwrap();
        assert_eq!(json["confirmedState"]["performance"], 5);
        assert_eq!(json["confirmedState"]["fans"], 3);
        assert!(json["confirmedState"]["customPerformance"].is_null());
        assert!(serde_json::to_value(publisher.borrow().active.clone()).unwrap()["confirmedState"]["customPerformance"].is_null());
        // With Automatic fans, and at a level Synapse alone sets, the reading
        // stays confirmed: only its levels are unknown.
        io.fan.store(0, Ordering::Release);
        for cpu in [2, 4] {
            io.cpu.store(cpu, Ordering::Release);
            let observed = source
                .observe(status(0), deadline(), publisher.clone())
                .await
                .unwrap()
                .unwrap();
            // The convergence rule still tells it from levels not read, also
            // in a status that only retains this one's confirmed state.
            #[cfg(feature = "service-profile-triggers-v1")]
            for status in [&observed, &status(0).retained_mailbox(&observed, 9)] {
                assert!(status.confirmed_thermal().unoffered_custom);
            }
            let json = serde_json::to_value(observed).unwrap();
            assert_eq!(json["confirmedState"]["performance"], 5);
            assert_eq!(json["confirmedState"]["fans"], 0);
            assert!(json["confirmedState"]["customPerformance"].is_null());
        }
        let completed = source.last.borrow().as_ref().unwrap().1;
        source
            .decorate_at(&publisher, None, completed + RETENTION_WINDOW)
            .unwrap();
        assert!(publisher.borrow().active.metadata_only());
        source.stop().await.unwrap();
    }
    #[tokio::test]
    async fn installed_custom_gpu_possible_submission_keeps_custody_until_native_retirement() {
        use crate::discovery::performance::worker_tests::blocking_custom_worker_with_authority;
        let custody = Arc::new(InjectedCustody {
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [7; 32],
            },
            live: AtomicBool::new(true),
            retired: AtomicBool::new(false),
            releases: AtomicUsize::new(0),
        });
        let mut held = None;
        let source = ReadSource::compose(custody.clone(), |lease| {
            let (worker, control) =
                blocking_custom_worker_with_authority(BlockAt::GpuSubmit, move || {
                    lease.authorize()
                });
            held = Some(control);
            worker
        });
        let held = held.unwrap();
        let publisher = publisher();
        {
            let observed =
                source.observe(status(0), Instant::now() + HANG_GUARD, publisher.clone());
            tokio::pin!(observed);
            tokio::select! {entered=held.entered=>entered.unwrap(),_=&mut observed=>panic!("escaped pending GPU submit")}
            assert_eq!(held.submitted.load(Ordering::Acquire), 7); // CPU succeeded; GPU SET may have submitted.
            // A second queued whole-observation cannot claim the occupied Reader.
            assert!(
                timeout(
                    Duration::from_secs(2),
                    source.observe(
                        status(0),
                        Instant::now() + Duration::from_secs(2),
                        publisher.clone()
                    )
                )
                .await
                .expect("overlapping observation must refuse without waiting for native retirement")
                .unwrap()
                .is_none()
            );
            assert_eq!(held.submitted.load(Ordering::Acquire), 7);
        }
        assert!(
            timeout(Duration::from_millis(20), source.stop())
                .await
                .is_err()
        );
        assert_eq!(custody.releases.load(Ordering::Acquire), 0);
        assert!(source.confirm_drained().is_err());
        assert!(publisher.borrow().active.metadata_only());
        assert!(source.last.borrow().is_none());
        held.release.send(()).unwrap();
        timeout(HANG_GUARD, source.stop()).await.unwrap().unwrap();
        assert!(held.cancelled.load(Ordering::Acquire));
        assert_eq!(held.submitted.load(Ordering::Acquire), 7);
        assert_eq!(custody.releases.load(Ordering::Acquire), 1);
        source.confirm_drained().unwrap();
        assert!(publisher.borrow().active.metadata_only());
    }

    /// The second try of a reservation proves the original custody once more:
    /// one that was lost since the first try refuses it and is retained.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_second_try_of_a_reservation_proves_the_custody_again() {
        struct Again(AtomicBool);
        impl ReadCustody for Again {
            fn unclean_end(&self) -> Option<Unclean> {
                None
            }
            fn verify_integrity(&self) -> io::Result<()> {
                if self.0.load(Ordering::Acquire) {
                    return Err(super::super::thermal_mutation::fatal_admission("lost"));
                }
                Ok(())
            }
            fn journal_reserve_again(
                &self,
                expected: Option<&[u8]>,
                needed: usize,
                _: std::time::Instant,
            ) -> io::Result<Option<Vec<u8>>> {
                Ok(expected.map(|rows| rows.repeat(needed)))
            }
            fn authorize(&self) -> Option<ReadAdmission> {
                None
            }
            fn revoke(&self) {}
            fn retire(&self) -> io::Result<()> {
                Ok(())
            }
            fn confirm_drained(&self) -> io::Result<()> {
                Ok(())
            }
        }
        let original = Arc::new(Again(AtomicBool::new(false)));
        let fatal = Arc::new(Mutex::new(None));
        let guarded = GuardedReadCustody {
            original: original.clone(),
            fatal: fatal.clone(),
        };
        let again = || guarded.journal_reserve_again(Some(b"rows"), 2, std::time::Instant::now());
        assert_eq!(again().unwrap(), Some(b"rowsrows".to_vec()));
        original.0.store(true, Ordering::Release);
        assert!(again().is_err());
        assert!(fatal.lock().unwrap().is_some());
        original.0.store(false, Ordering::Release);
        assert!(again().is_err());
    }

    /// A program that opens the owner record does not end the custody, since
    /// the process holds that record itself. What became of the record does,
    /// in either try of a reservation and for good.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_changed_owner_record_ends_the_custody_and_a_holder_does_not() {
        use super::super::ownership::durable::fixture::OwnerRoot;
        use super::super::thermal_mutation::is_fatal_admission;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
        let root = OwnerRoot::new("lease-owner-held");
        let directory = || {
            let mut open = std::fs::OpenOptions::new();
            open.read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            open.open(root.path("")).unwrap()
        };
        let package = crate::native_package::InstalledPackage::unproven(directory());
        let lease = Arc::new(ReadLease {
            origin: Origin::unproven(package).unwrap(),
            resources: Mutex::new(Some(Resources {
                root: directory(),
                _ancestors: vec![],
                _exclusion: directory(),
                _owner: root.active('4'),
                _records: vec![],
                _build: directory(),
            })),
            proof: ReadAdmission {
                lifecycle: 1,
                generation: [0; 32],
            },
            retirement_name: "read-retired-test.bin".into(),
            clean_end: Err(Unclean::ThermalHistory),
            #[cfg(all(
                feature = "service-hyperboost-v1",
                feature = "service-profile-triggers-v1"
            ))]
            hyperboost_disowned: false,
            fold_failures: vec![],
            #[cfg(feature = "service-diagnostics-export-v1")]
            segments: Default::default(),
            state: AtomicU8::new(0),
        });
        let guard = GuardedReadCustody {
            original: lease.clone(),
            fatal: Arc::default(),
        };
        let kept = || {
            let latched = guard.fatal.lock().unwrap().is_some();
            !latched && lease.state.load(Ordering::Acquire) == 0
        };
        let record = root.path("owner-00000000000000000002.bin");
        let reader = File::open(&record).unwrap();
        guard.verify_integrity().unwrap();
        assert!(kept());
        drop(reader);

        std::fs::hard_link(&record, root.path("second name")).unwrap();
        assert!(is_fatal_admission(
            &guard.journal_reserve(None, 1).unwrap_err()
        ));
        assert!(!kept());
        let until = std::time::Instant::now() + HANG_GUARD;
        assert!(guard.journal_reserve_again(None, 1, until).is_err());
        assert!(guard.verify_integrity().is_err());
    }

    /// A stream frame's custody admission runs none of the origin tick's
    /// verification: neither the original's integrity check nor its full
    /// authorization, whose loaded-origin, package and SCM checks run once
    /// per tick. A retained failure still refuses it.
    #[cfg(feature = "service-lighting-v1")]
    #[test]
    fn a_frame_admission_skips_the_origin_verification_a_tick_runs() {
        #[derive(Default)]
        struct Counting {
            integrity: AtomicUsize,
            full: AtomicUsize,
            frames: AtomicUsize,
        }
        const PROOF: ReadAdmission = ReadAdmission {
            lifecycle: 1,
            generation: [7; 32],
        };
        impl ReadCustody for Counting {
            #[cfg(feature = "service-thermal-mutation-v1")]
            fn unclean_end(&self) -> Option<Unclean> {
                None
            }
            fn authorize(&self) -> Option<ReadAdmission> {
                self.full.fetch_add(1, Ordering::AcqRel);
                Some(PROOF)
            }
            fn authorize_frame(&self) -> Option<ReadAdmission> {
                self.frames.fetch_add(1, Ordering::AcqRel);
                Some(PROOF)
            }
            fn verify_integrity(&self) -> io::Result<()> {
                self.integrity.fetch_add(1, Ordering::AcqRel);
                Ok(())
            }
            fn revoke(&self) {}
            fn retire(&self) -> io::Result<()> {
                Ok(())
            }
            fn confirm_drained(&self) -> io::Result<()> {
                Ok(())
            }
        }
        let original = Arc::new(Counting::default());
        let fatal = Arc::new(Mutex::new(None));
        let guarded = GuardedReadCustody {
            original: original.clone(),
            fatal: fatal.clone(),
        };
        let counts = || {
            (
                original.integrity.load(Ordering::Acquire),
                original.full.load(Ordering::Acquire),
                original.frames.load(Ordering::Acquire),
            )
        };
        for _ in 0..3 {
            assert_eq!(guarded.authorize_frame(), Some(PROOF));
        }
        assert_eq!(counts(), (0, 0, 3), "no verification per frame");
        assert_eq!(guarded.authorize(), Some(PROOF));
        assert_eq!(counts(), (1, 1, 3), "one per tick");
        *fatal.lock().unwrap() = Some("retained");
        assert_eq!(guarded.authorize_frame(), None);
        assert_eq!(counts(), (1, 1, 3));
    }

    /// `ReadLease`'s frame admission ends with the loaded origin's lifetime,
    /// whether Stop or a lost trust ends it, refuses once a revocation
    /// latched the custody, and refuses in low power.
    #[cfg(feature = "service-lighting-v1")]
    #[test]
    fn a_frame_admission_ends_with_the_origin_lifetime() {
        use crate::origin_lifetime::Lifetime;
        const PROOF: ReadAdmission = ReadAdmission {
            lifecycle: 0,
            generation: [7; 32],
        };
        let admitted = ReadAdmission {
            lifecycle: 4,
            ..PROOF
        };
        let live = AtomicU8::new(0);
        let lifetime = Lifetime::default();
        assert_eq!(
            authorize_original_frame(&live, &lifetime, Some(4), PROOF),
            Some(admitted)
        );
        assert_eq!(
            authorize_original_frame(&live, &lifetime, None, PROOF),
            None
        );
        let latched = AtomicU8::new(1);
        assert_eq!(
            authorize_original_frame(&latched, &lifetime, Some(4), PROOF),
            None
        );
        for end in [Lifetime::stop as fn(&Lifetime), Lifetime::lose_trust] {
            let lifetime = Lifetime::default();
            end(&lifetime);
            assert_eq!(
                authorize_original_frame(&live, &lifetime, Some(4), PROOF),
                None
            );
        }
        assert_eq!(live.load(Ordering::Acquire), 0, "nothing latched");
    }
}
