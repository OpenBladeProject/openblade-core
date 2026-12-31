//! Owned HyperBoost on exact RZ09-0581 (`setHyperBoost`), after managed
//! `ServiceControlRuntime.SetHyperBoostCoreAsync` (`ServiceControlRuntime.cs`
//! 6840-7857) and `ProductionBatteryPort.SetHyperBoostCoreAsync`
//! (`ProductionBatteryPort.cs` 869-940).
//!
//! A request is one performance step under the thermal gate
//! (`Runtime::apply_locked`): the same caller, custody, fresh exact-device and
//! controller admission, durable journal, per-setter power admission, GPU
//! thermal fence (`Permit::thermal_fenced`), independent readback and
//! stop-on-ambiguity as every native thermal write. It stores no intent.
//!
//! - Entry writes the `hyperboost-enable` pair and settles only on an
//!   independent read of HyperBoost with Automatic fans. The cooling pad is
//!   observed read-only before the request, which selects the path, and before
//!   each enable setter, which must find the same path; a failed observation
//!   refuses the entry. Both paths write the same pair, as managed's do.
//!   Without the cooling pad backend (`service-cooling-pad-v1`) only the
//!   pad-less path is admitted: the pad is then matched by its hardware IDs
//!   alone, which does not establish the exact accessory.
//! - Exit writes the saved performance destination at the fresh class directly
//!   (`Plan::Direct`), or through managed's restore pair for a battery preset
//!   (`Plan::RestoreThenBattery`). Managed first writes its owned base and then
//!   restores the saved intent; on RZ09-0581 every saved base is a direct exit
//!   (`CanExitHyperBoostDirectlyTo`), so native writes the destination once.
//!   Managed restores the saved manual fans in the same request. After an
//!   explicit exit native does too, with one step of the fan writer under the
//!   same gate (`Runtime::return_saved_fans`); after a lifecycle exit the
//!   reconciliation that follows it applies them.
//! - With GPU clock tuning composed, an entry is admitted over a saved GPU clock
//!   effect and writes nothing to the GPU: managed's restore intent treats the
//!   tuning as an optional part (`IsSupportedHyperBoostRestoreIntent`), and its
//!   entry writes only HyperBoost. The exit restores the tuning, or drops it
//!   on a GPU whose driver refused clock offsets (`thermal_gpu::prepare`), as
//!   managed's performance step drops `ObservedOnly` tuning.
//! - With GPU clock tuning composed, an exit, explicit or at the battery
//!   boundary of a reconciliation, also restores the saved
//!   tuning (`thermal_gpu`), as managed's restore applies it after the
//!   firmware exit (`SetGpuClockOffsetsAsync`). No GPU call precedes the
//!   rows: the step selects the tuning (`thermal_gpu::Half::Deferred`), and
//!   one call after the firmware readback confirmed the destination, under
//!   the same write admission, reads the managed offsets and then relinquishes,
//!   matches or takes the GPU-only setter (`Lane::complete`). Any GPU failure
//!   after the confirmed exit is managed's not-fully-restored reply (Failed);
//!   an uncertain one fences every thermal writer and is never replayed.
//! - An exit is submitted even when the saved intent cannot be restored, as
//!   managed's is (`restoreIntentSkipped`, 7118-7127): a saved GPU clock
//!   effect without a composed lane, or no saved destination at the class.
//!   It then writes managed's unowned exit,
//!   the Balanced restore pair (`ownedHyperBoostBaseMode ?? Balanced`, 7066;
//!   `hyperboost-restore-balanced` has the Balanced pair's payloads), settles on
//!   Balanced with Automatic fans, leaves the saved intent unchanged and says
//!   what it did not apply (`Skipped`).
//! - Managed's HyperBoost ownership journal is read before the request and
//!   before each setter. Native writes nothing on managed's behalf, so a journal
//!   managed has not relinquished, or one that cannot be read, refuses both.
//! - `recoverHyperBoostRestore` answers from that journal and writes nothing
//!   (`Runtime::recover_hyperboost_restore`): the only pending restore is
//!   managed's own. The status reports the pad, a restore managed left
//!   pending and the blocking controllers from the metadata observation
//!   (`Probes::eligibility`, `Probes::restore_pending`,
//!   `status_source::observe_hyperboost`).
//!
//! Native ownership is the thermal history's (`thermal_history::hyperboost_owned`,
//! `Storage::owns_hyperboost`): a settled HyperBoost entry with no later
//! confirmed exit or HyperBoost retirement. With the lifecycle triggers, an
//! owned session leaves at the battery boundary of a reconciliation (`Exit`),
//! at the coordinated Stop and a confirmed suspend under the Service's
//! cleanup admission (`cleanup`), and under it too at a console display-off
//! where the lighting policy composes the display reading
//! (`cleanup::display_off`); without them no probe is composed, so nothing
//! enters. A Service started after a crash exits nothing: its read lease is
//! recovery-only (see "Owned HyperBoost" in
//! docs/windows-native-thermal-mutation.md).
use super::*;
use openblade_domain::thermal_observation::ObservedPerformance;

#[cfg(feature = "service-profile-triggers-v1")]
#[path = "hyperboost_cleanup.rs"]
pub(super) mod cleanup;
#[cfg(feature = "service-cooling-pad-v1")]
#[path = "hyperboost_pad.rs"]
pub(super) mod pad;

/// The exact model whose HyperBoost requests native serves, the thermal
/// Reader's (`discovery::performance::OBSERVED_IDENTITY`). The status reads
/// the pad and managed's journal only on its host.
pub(in super::super) const MODEL: &str = crate::discovery::performance::OBSERVED_IDENTITY.0;

/// The cooling pad's USB identity (managed `HyperBoostEligibilitySource`,
/// 1532:0F43), as Windows names it in an interface's hardware IDs.
#[cfg(all(
    not(test),
    feature = "service-profile-triggers-v1",
    not(feature = "service-cooling-pad-v1")
))]
pub(super) const PAD_HARDWARE_ID: &str = "VID_1532&PID_0F43";

/// Managed `SetHyperBoostCoreAsync` replies, literally.
pub(super) const ALREADY_ACTIVE: &str = "HyperBoost is already active.";
pub(super) const ALREADY_OFF: &str = "HyperBoost is already off.";
pub(super) const UNAVAILABLE: &str = "HyperBoost control is unavailable right now.";
pub(super) const ENTERED: &str = "HyperBoost is active through the admitted pad-less path; no cooling pad is required for this owned session.";
pub(super) const EXTERNAL_POWER: &str = "HyperBoost requires a confirmed external power source.";
pub(super) const INTENT_NOT_ADMITTED: &str = "The current external-power performance or fan intent is not admitted for this verified device.";
pub(super) const PAD_ABSENCE: &str = "Pad-less HyperBoost requires a fresh observation confirming that no target cooling-pad device is present. Ambiguous or failed enumeration is blocked.";
/// Managed `ProductionBatteryPort.SetHyperBoostCoreAsync`'s entry precondition
/// message for the pad-less base (`PadlessEntryBaseMode`, Balanced), which a
/// battery preset with Automatic fans reaches.
pub(super) const ENTRY_BASE: &str = "HyperBoost requires confirmed Balanced performance with Automatic fans, or admitted direct entry from manual fan control.";
/// Native replies with no managed counterpart.
#[cfg(not(feature = "service-cooling-pad-v1"))]
pub(super) const PAD_PRESENT: &str = "HyperBoost with the cooling pad connected is not available in this build. Disconnect the cooling pad to use pad-less HyperBoost.";
/// Managed's journal refuses every native HyperBoost write until managed has
/// finished with it (`Probes::journal_refusal`). Each text names what ends
/// that state in managed: its restore, a confirmed exit, or nothing a user
/// can do.
pub(super) const JOURNAL_PENDING: &str = "HyperBoost is unavailable because the previous version of OpenBlade did not finish restoring its saved setting. Uninstall OpenBlade but keep saved profiles, install the previous version, connect the charger, open OpenBlade and choose Retry saved setting, then install this version again. If Retry saved setting doesn't work, restart the computer, turn HyperBoost off, and try again.";
pub(super) const JOURNAL_NOT_OFF: &str = "HyperBoost is unavailable because the previous version of OpenBlade could not confirm that HyperBoost was off. Uninstall OpenBlade but keep saved profiles and install the previous version. Close Razer Synapse and other fan or performance software, turn HyperBoost off in OpenBlade, then install this version again. If HyperBoost can't be turned off there, restart the computer and try again.";
pub(super) const JOURNAL_UNREADABLE: &str = "HyperBoost is unavailable because OpenBlade could not read its saved data (hyperboost-ownership.json). Restart the computer. If this happens again, select Export diagnostics in About, then Report a problem and attach the file.";
/// An exit refused while a fan change this Service owns is outstanding. A
/// HyperBoost reading reports Automatic fans, so owned Stop closes that
/// change without a setter, and the exit is admitted after a restart.
pub(super) const FAN_HANDBACK_EXIT: &str = "HyperBoost was not turned off because OpenBlade still owns an earlier fan change. The fans are already on firmware Automatic. Restart OpenBlade to hand them back, then turn HyperBoost off.";
/// Why an explicit exit's fan step wrote nothing or did not finish, as the
/// reason in managed's not-fully-restored reply (`not_restored`).
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) const FANS_CLASS_CHANGED: &str = "The power source changed before the saved fan setting could be applied; no fan setter was submitted.";
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) const FANS_UNFINISHED: &str = "The fan step did not finish within its budget.";
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) const FANS_UNFINISHED_UNSUBMITTED: &str =
    "The fan step did not finish within its budget; no fan setter was submitted.";
/// An explicit exit dropped at its bound.
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) const EXIT_UNFINISHED: &str = "The HyperBoost exit did not finish within its budget.";
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) const EXIT_UNFINISHED_UNSUBMITTED: &str =
    "The HyperBoost exit did not finish within its budget; no thermal setter was submitted.";
/// Managed `RecoverHyperBoostRestoreAsync` replies, literally
/// (`ServiceControlRuntime.cs` 4083-4102).
pub(super) const NO_RESTORE: &str = "There is no saved HyperBoost restore to retry.";
pub(super) const NOT_AWAITING_RETRY: &str =
    "The HyperBoost ownership journal is not awaiting a user-authorized restore retry.";
/// Native's refusal of a caller that is not the active interactive user, as
/// the shortcut preview replies it.
pub(super) const ACTIVE_USER: &str = "The active interactive Windows user is required.";

/// A read-only observation of the cooling pad.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
// Observed only by the native probe, which the lifecycle triggers compose.
#[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
pub(in super::super) enum Pad {
    Absent,
    Present,
    ObservationFailed,
}

/// The read-only inputs of owned HyperBoost. The native composition reads
/// Windows; tests inject both.
#[derive(Clone)]
pub(in super::super) struct Probes {
    /// One pad scan, abandoned once the flag is set.
    pad: Arc<dyn Fn(&AtomicBool) -> Pad + Send + Sync>,
    journal: hyperboost_journal::Journal,
}
impl Probes {
    // Without the lifecycle triggers only tests compose probes.
    #[cfg_attr(not(feature = "service-profile-triggers-v1"), allow(dead_code))]
    pub(in super::super) fn new(
        pad: impl Fn(&AtomicBool) -> Pad + Send + Sync + 'static,
        journal: hyperboost_journal::Journal,
    ) -> Self {
        Self {
            pad: Arc::new(pad),
            journal,
        }
    }
    #[cfg(all(not(test), feature = "service-profile-triggers-v1"))]
    pub(in super::super) fn native() -> Self {
        Self::new(observe_pad, Arc::new(hyperboost_journal::read))
    }
    /// Whether managed's journal admits a native HyperBoost write now:
    /// absent, or recognized and Relinquished (`journal_safe`). A read that
    /// fails admits nothing.
    #[cfg(any(
        feature = "service-profile-triggers-v1",
        feature = "service-lighting-v1"
    ))]
    pub(super) fn journal_safe(&self) -> bool {
        (self.journal)().is_ok_and(|bytes| hyperboost_journal::journal_safe(bytes.as_deref()))
    }
    /// The reply for a journal that admits no write (`journal_safe`), by the
    /// state it names. A Relinquished document native does not admit, one
    /// that names no state and a failed read say that it cannot be read.
    fn journal_refusal(&self) -> Option<&'static str> {
        let Ok(bytes) = (self.journal)() else {
            return Some(JOURNAL_UNREADABLE);
        };
        if hyperboost_journal::journal_safe(bytes.as_deref()) {
            return None;
        }
        Some(match bytes.as_deref().and_then(hyperboost_journal::state) {
            Some(hyperboost_journal::RESTORE_PENDING) => JOURNAL_PENDING,
            Some(hyperboost_journal::RELINQUISHED) | None => JOURNAL_UNREADABLE,
            Some(_) => JOURNAL_NOT_OFF,
        })
    }
    /// Managed `CanAdmitUnclassifiedExternalControl`'s journal clauses
    /// (`!hyperBoostJournalSafetyBlock`, `!hyperBoostRestorePending`): the
    /// journal is absent or Relinquished (`journal_safe`), which a pending
    /// restore is not. A read that fails admits nothing.
    #[cfg(feature = "service-lighting-v1")]
    pub(in super::super) fn admits_unclassified_control(&self) -> bool {
        self.journal_safe()
    }
    /// One pad observation, which ends once `cancelled` is set: a request's
    /// gate passes its job's cancellation, and the status its observer's. A
    /// cancelled scan is a failed one, which admits nothing. The scan checks
    /// the flag between its enumeration calls (`discovery::scan_hid`), so a
    /// single call that does not return still holds its thread.
    fn pad(&self, cancelled: &AtomicBool) -> Pad {
        (self.pad)(cancelled)
    }
    /// Managed `PadlessHyperBoostEligibility` from one pad observation
    /// (`ResolvePadlessHyperBoostEligibility`): absent, present, or Unknown
    /// for a scan that failed. Managed reads an ambiguous pad as present on
    /// a pad-less-only model; this probe names no ambiguous pad, since it
    /// matches the hardware ID alone. The status observer's `cancelled`
    /// abandons the scan, so a stalled enumeration ends with the
    /// observation that started it.
    pub(in super::super) fn eligibility(&self, cancelled: &AtomicBool) -> u8 {
        use crate::service_status::HyperBoostStatus;
        match self.pad(cancelled) {
            Pad::Absent => HyperBoostStatus::PAD_ABSENT,
            Pad::Present => HyperBoostStatus::PAD_PRESENT,
            Pad::ObservationFailed => 0,
        }
    }
    /// Managed `HyperBoostRestorePending`: whether managed's journal names
    /// a restore it has not finished (`load.Journal?.State ==
    /// RestorePending`). An absent journal, every other state and a
    /// document managed's store reads as invalid report none, as managed
    /// does (`ServiceControlRuntime.cs` 10505-10518). `None` when the
    /// journal could not be read: that establishes neither answer, and the
    /// status keeps what it last established (`ObservedStatus::publish`).
    /// The second answer is managed's journal safety block: the journal is not
    /// absent or Relinquished (`journal_safe`), which a pending restore never is.
    pub(in super::super) fn journal(&self) -> Option<(bool, bool)> {
        let bytes = (self.journal)().ok()?;
        let pending = bytes.as_deref().is_some_and(|bytes| {
            hyperboost_journal::state(bytes) == Some(hyperboost_journal::RESTORE_PENDING)
        });
        // Managed blocks writes on an invalid document too (`hyperBoostJournalSafetyBlock`,
        // ServiceControlRuntime.cs 4098, 10116), which reports no pending restore.
        Some((pending, !hyperboost_journal::journal_safe(bytes.as_deref())))
    }
}
/// The present HID interfaces' hardware IDs, read without opening any
/// interface (`hid_hardware_id_present`). Managed opens each interface with
/// zero access and matches 1532:0F43 by its attributes; native admits absence
/// only when no hardware ID names the pad and every ID was read.
#[cfg(all(
    not(test),
    feature = "service-profile-triggers-v1",
    not(feature = "service-cooling-pad-v1")
))]
fn observe_pad(cancelled: &AtomicBool) -> Pad {
    match crate::discovery::windows::hid_hardware_id_present(cancelled, PAD_HARDWARE_ID) {
        Ok(false) => Pad::Absent,
        Ok(true) => Pad::Present,
        Err(_) => Pad::ObservationFailed,
    }
}
/// Managed's own observation, which reads the exact accessory.
#[cfg(all(not(test), feature = "service-cooling-pad-v1"))]
fn observe_pad(cancelled: &AtomicBool) -> Pad {
    pad::from(crate::cooling_pad::windows::observe_host(cancelled))
}

/// Why an exit wrote managed's Balanced restore and left the saved intent
/// unapplied (managed `restoreIntentSkipped`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Skipped {
    /// The saved intent carries a GPU clock effect and no GPU lane is
    /// composed to restore it (`Cause::Gpu`).
    Gpu,
    /// No saved destination at this class (`Cause::NoEligiblePolicy`).
    NoPolicy,
    /// The saved configuration is one managed quarantines, at a lifecycle
    /// exit (`RequestPermit::resolve_hyperboost`).
    Refused,
}
impl Skipped {
    /// The saved-intent cause `select` blocked the destination with, when
    /// the exit skips the restore for it. None for every other cause, which
    /// still refuses the exit. An outstanding owned fan change never gets
    /// here: the exit refuses it before `select` (`resolve_hyperboost`).
    /// `Cause::ManualDeferred` never reaches an exit either: HyperBoost reads
    /// with Automatic fans (`defer_manual_performance`).
    fn from_cause(cause: &Cause) -> Option<Self> {
        match cause {
            Cause::Gpu => Some(Self::Gpu),
            Cause::NoEligiblePolicy => Some(Self::NoPolicy),
            _ => None,
        }
    }
    /// The reply, after managed's skipped-restore reply (7833-7835): the
    /// laptop stays in Balanced, and the saved intent was not applied, with
    /// native's own reason. The reason is the one found at the class the exit
    /// resolved: a classified class change between its setters keeps the exit
    /// (`Permit::restores_only`) and its reason, as managed resolves its
    /// restore intent and reply once.
    fn reply(self, saved: Option<Destination>) -> String {
        let saved = saved.map_or_else(|| "saved".to_owned(), |d| format!("saved {}", label(d)));
        let reason = match self {
            Self::Gpu => format!(
                "The {saved} setting includes GPU clock tuning that this exit can't restore, so it was not applied."
            ),
            Self::NoPolicy => {
                "No saved performance setting applies to this power source, so none was applied."
                    .to_owned()
            }
            Self::Refused => {
                return "HyperBoost is off and the laptop stays in Balanced. The saved profiles can't be read, so no saved setting was applied.".to_owned();
            }
        };
        format!(
            "HyperBoost is off and the laptop stays in Balanced until the power source changes. {reason}"
        )
    }
}
/// Managed's unowned exit destination (`ownedHyperBoostBaseMode ?? Balanced`).
const RESTORE_BASE: Destination =
    Destination::Preset(openblade_domain::thermal_mutation::Preset::Balanced);

/// One HyperBoost request, carried by its permit.
pub(super) struct Step {
    pub(super) enable: bool,
    /// The Service's own exit at the battery boundary, which a refused saved
    /// configuration does not refuse (managed `ownedLifecycleRestore`).
    pub(super) lifecycle: bool,
    probes: Probes,
    /// The saved destination at the fresh reading's class, which the status
    /// projects as desired: neither an entry nor a restore-only exit
    /// changes the saved intent.
    saved: Mutex<Option<Destination>>,
    /// Set when the exit writes managed's Balanced restore only.
    skipped: Mutex<Option<Skipped>>,
    /// The fresh reading an exit found already out of HyperBoost, from which
    /// a lifecycle exit settles ownership read-only (`Exited`).
    exited: Exited,
    /// The pad an entry was admitted with: Absent or Present.
    path: Path,
    /// Where an explicit exit leaves the saved intent it restores; `None` for
    /// an entry and for a lifecycle exit, whose fans the reconciliation after
    /// it applies.
    #[cfg(feature = "service-profile-triggers-v1")]
    restored: Option<RestoredSlot>,
}
/// The saved intent an explicit exit restores, as its fresh reading resolved
/// it (managed `ResolveHyperBoostExitIntent`).
#[cfg(feature = "service-profile-triggers-v1")]
#[derive(Clone, Copy)]
struct Restored {
    /// The classified class the intent was resolved at.
    class: i32,
    destination: Destination,
    /// The saved fans are manual, so the exit owes them a fan step. The exit's
    /// own readback confirms saved Automatic fans.
    manual_fans: bool,
}
#[cfg(feature = "service-profile-triggers-v1")]
type RestoredSlot = Arc<Mutex<Option<Restored>>>;
/// Where an entry leaves the pad path it was admitted on (managed
/// `journalRequiresCoolingPad`).
type Path = Arc<Mutex<Option<Pad>>>;
/// Where an exit leaves the fresh reading that found firmware already out of
/// HyperBoost (managed `RestoreFirmwareExitedHyperBoostForPowerSourceTransitionAsync`):
/// nothing is written to firmware, and the lifecycle exit that kept this slot
/// marks the reading OpenBlade's own and settles ownership in the journal.
pub(super) type Exited = Arc<Mutex<Option<ObservedPerformance>>>;
impl Step {
    pub(super) fn new(enable: bool, probes: Probes) -> Self {
        Self {
            enable,
            lifecycle: false,
            probes,
            saved: Mutex::new(None),
            skipped: Mutex::new(None),
            exited: Exited::default(),
            path: Path::default(),
            #[cfg(feature = "service-profile-triggers-v1")]
            restored: None,
        }
    }
    /// An explicit request's step. An exit keeps the slot from which the
    /// request returns the saved fans.
    #[cfg(feature = "service-profile-triggers-v1")]
    fn explicit(enable: bool, probes: Probes) -> Self {
        Self {
            restored: (!enable).then(RestoredSlot::default),
            ..Self::new(enable, probes)
        }
    }
    #[cfg(not(feature = "service-profile-triggers-v1"))]
    fn explicit(enable: bool, probes: Probes) -> Self {
        Self::new(enable, probes)
    }
    /// Whether the exit's own readback, which shows Automatic fans, confirms
    /// the saved fans as well.
    fn fans_restored(&self) -> io::Result<bool> {
        #[cfg(feature = "service-profile-triggers-v1")]
        if let Some(slot) = &self.restored {
            return Ok(slot
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .is_some_and(|restored| !restored.manual_fans));
        }
        Ok(false)
    }
    /// The pad the entry was admitted with.
    fn path(&self) -> Option<Pad> {
        self.path.lock().ok().and_then(|path| *path)
    }
    /// A lifecycle exit, with the `Exited` slot its caller keeps.
    #[cfg(feature = "service-profile-triggers-v1")]
    pub(super) fn lifecycle(probes: Probes) -> (Self, Exited) {
        let step = Self {
            lifecycle: true,
            ..Self::new(false, probes)
        };
        let exited = step.exited.clone();
        (step, exited)
    }
    pub(super) fn saved(&self) -> io::Result<Option<Destination>> {
        self.saved
            .lock()
            .map(|saved| *saved)
            .map_err(|_| io::ErrorKind::Other.into())
    }
    fn skipped(&self) -> io::Result<Option<Skipped>> {
        self.skipped
            .lock()
            .map(|skipped| *skipped)
            .map_err(|_| io::ErrorKind::Other.into())
    }
    /// Whether this exit writes managed's Balanced restore without the saved
    /// intent (`Permit::restores_only`). A poisoned lock reads as false, so
    /// the ordinary class rule applies.
    pub(super) fn restores_only(&self) -> bool {
        self.skipped().ok().flatten().is_some()
    }
}

/// Whether managed admits a direct pad-less entry from this confirmed state on
/// exact RZ09-0581 (`SetHyperBoostCoreAsync` 7044-7084 with
/// `SupportsDirectManualFanTransitions`, and the port's entry precondition,
/// `ProductionBatteryPort.cs` 914-922): Silent, Balanced, Performance and
/// Custom with Automatic fans enter from themselves (all four are ReadWrite
/// bases, `HyperBoostBaseModeAdmissionSource`), and a manual-fan state enters
/// directly (`directManualEntry && Fans == Maximum`; this getter projects every
/// manual state as Maximum, 3). A battery preset with Automatic fans falls back
/// to the Balanced base, which the confirmed state does not match.
pub(super) fn entry_base_admitted(baseline: ObservedPerformance) -> bool {
    use ObservedPerformance as O;
    match baseline {
        O::SilentAutomatic | O::BalancedAutomatic | O::PerformanceAutomatic => true,
        O::Custom { manual: false, .. } => true,
        O::BatterySaverAutomatic | O::BatteryBalancedAutomatic | O::HyperBoostObserved => false,
        manual => manual.projection().1 == 3,
    }
}

/// Managed `PerformanceLabel` (`ServiceControlRuntime.cs` 22976-22988) for
/// a destination an exit restores.
fn label(destination: Destination) -> &'static str {
    use openblade_domain::thermal_mutation::Preset;
    match destination {
        Destination::Preset(Preset::Silent) => "Quiet",
        Destination::Preset(Preset::Balanced) => "Balanced",
        Destination::Preset(Preset::Performance) => "Performance",
        Destination::Preset(Preset::BatterySaver) => "Battery Saver",
        Destination::Preset(Preset::BatteryBalanced) => "Battery Balanced",
        Destination::Custom(_) => "Custom",
        Destination::HyperBoost => "HyperBoost",
    }
}

/// Managed's reply for a restored exit (`ServiceControlRuntime.cs` 7882),
/// naming the fan intent only once it is confirmed too.
fn restored_reply(destination: Destination, fans: bool) -> String {
    let intent = if fans {
        "performance and fan intent"
    } else {
        "performance"
    };
    format!(
        "HyperBoost is off and the prior {} {intent} is restored.",
        label(destination)
    )
}
/// Managed's reply for an exit that confirmed while part of the saved intent
/// did not (7760).
fn not_restored(reason: &str) -> Outcome {
    Outcome {
        status: 3,
        message: format!(
            "HyperBoost is off, but the prior performance or fan intent was not fully restored. {reason} OpenBlade will not retry an indeterminate write."
        ),
    }
}

impl RequestPermit {
    /// `resolve` for a HyperBoost step, after the shared power checks. Each
    /// gate cites the managed line it ports; a refusal sets its cause and
    /// stores and writes nothing.
    /// `cancelled` is the job's cancellation, which ends the pad scan when
    /// the request is dropped or the Service stops (`Permit::resolve`).
    pub(super) fn resolve_hyperboost(
        &self,
        step: &Step,
        power: i32,
        baseline: ObservedPerformance,
        cancelled: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        let refuse = |message: &'static str, status: u8| {
            self.set_cause(Cause::HyperBoost { message, status });
            Ok(None)
        };
        // Native only: managed owns the recovery of its own journal
        // (`ReconcileUnexpectedExitAsync`, 11456-11648), and native makes no
        // write on its behalf, so a journal managed has not relinquished
        // refuses entry and exit alike.
        if let Some(message) = step.probes.journal_refusal() {
            return refuse(message, 2);
        }
        let active = baseline == ObservedPerformance::HyperBoostObserved;
        // 6965-7002: already in the requested state. Nothing is read from the
        // saved intent and nothing is written. Native deviation in order:
        // managed's WritesBlocked refusal (6943-6952), which includes an
        // unconfirmed write, comes first; native replies here before its GPU
        // fence, so a pending GPU confirmation does not turn this reply into
        // a refusal. Neither side writes.
        if active == step.enable {
            if !active {
                *step.exited.lock().map_err(|_| io::ErrorKind::Other)? = Some(baseline);
            }
            return refuse(if active { ALREADY_ACTIVE } else { ALREADY_OFF }, 1);
        }
        let layer = self
            .storage
            .admitted(|storage| storage.profile_layer(&self.application));
        // The Service's own exit leaves HyperBoost over a refused saved
        // configuration too, without its settings: managed restores the
        // entry's journaled intent, or `BalancedAutomatic` where it holds
        // none (7147-7149), and native's journal holds no such intent.
        if step.lifecycle && layer.as_ref().is_err_and(is_configuration_refused) {
            if self.storage.outstanding_fan() {
                return refuse(FAN_HANDBACK_EXIT, 2);
            }
            *step.skipped.lock().map_err(|_| io::ErrorKind::Other)? = Some(Skipped::Refused);
            self.accept(power, step, baseline, RESTORE_BASE, None)?;
            return Ok(Some(RESTORE_BASE));
        }
        let layer = layer?;
        let profile = layer.at(power)?;
        if !step.enable {
            // Exit: the saved destination at this fresh class, as managed's
            // exit restores the saved intent (`ResolveHyperBoostExitIntent`).
            // Unclassified power already refused (managed's exit needs a
            // classified source). A battery class is a battery preset's restore
            // sequence (`Plan::RestoreThenBattery`).
            //
            // Native only, before any saved intent is resolved: the durable
            // thermal journal admits no performance row while a fan change this
            // Service owns is outstanding (`thermal_history` refuses it on
            // read), so an exit row, restore or skipped, would leave the journal
            // unreadable and owned Stop unable to hand the fans back. Checked
            // here rather than through `select`, whose saved-intent causes come
            // first. Managed has no such journal.
            if self.storage.outstanding_fan() {
                return refuse(FAN_HANDBACK_EXIT, 2);
            }
            // With the GPU clock lane a saved GPU clock effect blocks nothing:
            // the step restores it.
            let selection = select(
                &self.storage,
                power,
                profile.as_ref(),
                baseline,
                self.gpu_composed(),
                // The exit writes its restore whatever the saved fans are.
                PerformanceStep::Explicit,
            )?;
            let Some(cause) = selection.blocked else {
                let Some(desired) = selection.desired else {
                    // `select` names its cause whenever it selects nothing.
                    return Ok(None);
                };
                // Managed writes its firmware exit first and restores the
                // tuning after it, so the GPU half makes no call before the
                // rows: it is decided and submitted after the confirmed
                // readback (`defer_gpu_half`), and any failure there is the
                // not-fully-restored reply. An uncertain or outstanding GPU
                // submission still refuses the exit at the rows' fence.
                #[cfg(feature = "service-gpu-clock-tuning-v1")]
                self.defer_gpu_half(power, profile.as_ref())?;
                // Managed resolves the fans with the preset, before its exit.
                #[cfg(feature = "service-profile-triggers-v1")]
                if let Some(slot) = &step.restored {
                    *slot.lock().map_err(|_| io::ErrorKind::Other)? = Some(Restored {
                        class: power,
                        destination: desired.0,
                        manual_fans: self.storage.desired_manual_fans(power, profile.as_ref())?,
                    });
                }
                self.accept(power, step, baseline, desired.0, Some(desired))?;
                return Ok(Some(desired.0));
            };
            // 7118-7127: only an entry needs an admitted intent. An exit the
            // saved intent cannot complete still leaves HyperBoost through
            // managed's unowned exit, the Balanced restore, and stores nothing.
            // Every admission but the saved intent's still applies: journal,
            // GPU fence, custody, device, power class and readback
            // (`Skipped::from_cause`).
            let Some(skipped) = Skipped::from_cause(&cause) else {
                self.set_cause(cause);
                return Ok(None);
            };
            let saved = self.storage.desired(power, profile.as_ref())?;
            *step.skipped.lock().map_err(|_| io::ErrorKind::Other)? = Some(skipped);
            self.accept(power, step, baseline, RESTORE_BASE, saved)?;
            return Ok(Some(RESTORE_BASE));
        }
        // 7004-7023: a fresh pad observation selects the path; a failed one
        // selects pad-less, whose absence check (7142-7159) refuses below.
        // Without the pad backend a pad refuses here.
        let pad = step.probes.pad(cancelled);
        #[cfg(not(feature = "service-cooling-pad-v1"))]
        if pad == Pad::Present {
            return refuse(PAD_PRESENT, 2);
        }
        // 7024-7032 (a fresh confirmed state) holds for every reading the
        // Reader decodes. 7044-7084 select the base; its refusal is the
        // port's, checked last below.
        // Managed resolves an unclassified external source's restore intent
        // and then refuses the source at 7134-7140. Native's saved layer has
        // no destination for that class, so the same refusal comes first.
        if power == openblade_domain::automation::UNCLASSIFIED_EXTERNAL {
            return refuse(EXTERNAL_POWER, 2);
        }
        // 7121-7132: the saved intent this class restores must be admitted.
        // An owned fan change without its handback is not. Managed admits a
        // GPU clock effect whatever its capability, as an optional part its
        // exit drops where tuning is not writable (`IsSupportedHyperBoostRestoreIntent`).
        // Native keeps refusing it in a build without the GPU lane: there every
        // thermal writer treats saved tuning as incomplete (`Cause::Gpu`), so
        // the exit could restore it only as `Skipped`. With the lane the entry
        // writes nothing to the GPU, and the exit restores or drops the tuning.
        if self.storage.outstanding_fan() {
            self.set_cause(Cause::FanHandbackPending);
            return Ok(None);
        }
        let Some(saved) = self.storage.desired(power, profile.as_ref())? else {
            return refuse(INTENT_NOT_ADMITTED, 2);
        };
        if !self.gpu_composed() && self.storage.gpu_incomplete(power, profile.as_ref())? {
            return refuse(INTENT_NOT_ADMITTED, 2);
        }
        // 7134-7140: `PowerSourcePolicy.IsExternal`, a classified external
        // adapter with fresh Windows AC presence. Each enable setter is
        // admitted again on its own reading (`admits_class`).
        if !openblade_domain::thermal_mutation::admits_class(
            Destination::HyperBoost,
            power,
            Permit::windows_on_battery(self),
        ) {
            return refuse(EXTERNAL_POWER, 2);
        }
        // 7142-7159: fresh pad absence, or the exact pad. Managed observes a
        // second time here; nothing ran since the observation above, and each
        // setter observes again.
        if pad == Pad::ObservationFailed {
            return refuse(PAD_ABSENCE, 2);
        }
        *step.path.lock().map_err(|_| io::ErrorKind::Other)? = Some(pad);
        // The port's entry precondition (`ProductionBatteryPort.cs` 914-922),
        // which managed reaches only after every runtime gate above: a battery
        // preset with Automatic fans is refused here on external power, and
        // reports external power on battery.
        if !entry_base_admitted(baseline) {
            return refuse(ENTRY_BASE, 2);
        }
        self.accept(power, step, baseline, Destination::HyperBoost, Some(saved))?;
        Ok(Some(Destination::HyperBoost))
    }
    /// The step is admitted toward `destination`: its rows may be written,
    /// and a Prepared-only retirement settles them (`retired`). `saved` is
    /// the saved destination at this class with its provenance, which the
    /// status projects as desired.
    fn accept(
        &self,
        power: i32,
        step: &Step,
        baseline: ObservedPerformance,
        destination: Destination,
        saved: Option<(Destination, i32)>,
    ) -> io::Result<()> {
        // The override document the saved intent resolves over is checked as
        // a reconciliation checks it: nothing is stored.
        self.storage
            .verify_overrides()
            .inspect_err(|e| self.set_cause(Cause::Storage(e.to_string())))?;
        *step.saved.lock().map_err(|_| io::ErrorKind::Other)? = saved.map(|(d, _)| d);
        *self.destination.lock().map_err(|_| io::ErrorKind::Other)? = Some(destination);
        *self
            .selected_source
            .lock()
            .map_err(|_| io::ErrorKind::Other)? = saved.map(|(_, source)| source);
        // The drift ledger's starting point for a stopped setter (`record`).
        #[cfg(feature = "service-profile-triggers-v1")]
        {
            *self.baseline.lock().map_err(|_| io::ErrorKind::Other)? = Some(baseline);
        }
        #[cfg(not(feature = "service-profile-triggers-v1"))]
        let _ = baseline;
        self.accepted.store(true, Ordering::Release);
        *self.power.lock().map_err(|_| io::ErrorKind::Other)? = Some(power);
        Ok(())
    }
    /// Managed's per-command revalidation of the enable pair
    /// (`revalidateEligibilityPerCommand`, `ApplyHyperBoostCommandOnceAsync`
    /// 6806-6812): the pad must still be on the path the entry was admitted
    /// on (`requiredPadStatePerCommand`). Managed's journal is read
    /// again before every setter of either direction.
    pub(super) fn hyperboost_admits_setter(&self, step: &Step, cancelled: &AtomicBool) -> bool {
        if let Some(message) = step.probes.journal_refusal() {
            self.set_cause(Cause::HyperBoost { message, status: 2 });
            return false;
        }
        let path = step.path();
        if step.enable && (path.is_none() || Some(step.probes.pad(cancelled)) != path) {
            self.set_cause(Cause::HyperBoost {
                #[cfg(feature = "service-cooling-pad-v1")]
                message: pad::refusal(path),
                #[cfg(not(feature = "service-cooling-pad-v1"))]
                message: PAD_ABSENCE,
                status: 2,
            });
            return false;
        }
        true
    }
    /// The reply of a HyperBoost step. `confirmed` is the independent read
    /// of the step's destination; `gpu_failed` is the reply of an exit's GPU
    /// half that did not apply after it (`thermal_gpu::Completed`).
    pub(super) fn hyperboost_outcome(
        &self,
        step: &Step,
        confirmed: bool,
        destination: Option<Destination>,
        gpu_failed: Option<&str>,
    ) -> io::Result<Outcome> {
        if confirmed {
            // Managed's not-fully-restored exit (7736-7739): HyperBoost is
            // off, and the GPU half's reason follows. No fan step runs after
            // it, as managed's restore returns before its fan half (8830-9035).
            // Managed also
            // sets its journal safety block, which fences later writes;
            // native fences only an uncertain GPU submission
            // (`thermal_gpu::Lane::fenced`).
            if let (false, Some(reason)) = (step.enable, gpu_failed) {
                return Ok(not_restored(reason));
            }
            let skipped = step.skipped()?;
            let message = match (step.enable, destination, skipped) {
                #[cfg(feature = "service-cooling-pad-v1")]
                (true, _, _) if step.path() == Some(Pad::Present) => pad::ENTERED.into(),
                (true, _, _) => ENTERED.into(),
                (false, Some(_), Some(skipped)) => skipped.reply(step.saved()?),
                // Managed's reply names the restored performance and fan
                // intent. A lifecycle exit restores the performance only, and
                // an explicit one names the fans once they are confirmed:
                // here by this readback when the saved ones are Automatic,
                // and otherwise by its fan step (`return_saved_fans`).
                (false, Some(destination), None) => {
                    restored_reply(destination, step.fans_restored()?)
                }
                (false, None, _) => return Err(io::ErrorKind::Other.into()),
            };
            return Ok(Outcome { status: 1, message });
        }
        // A setter may have been submitted: its row stays unsettled and
        // fences writes until a read-only reconciliation, and nothing is
        // retried.
        if self.storage.pending() {
            return Ok(Outcome::blocked(self.storage.pending_reason()?));
        }
        let cause = self.cause.lock().map_err(|_| io::ErrorKind::Other)?;
        Ok(match &*cause {
            Cause::HyperBoost { message, status } => Outcome {
                status: *status,
                message: (*message).into(),
            },
            Cause::UnclassifiedBlocked => Outcome::blocked(UNCLASSIFIED_BLOCKED),
            cause => Outcome::blocked(cause.message()),
        })
    }
}

/// One lifecycle exit of owned HyperBoost (`Runtime::exit_owned_hyperboost_locked`):
/// the trigger and the user whose saved intent the exit restores.
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) struct Exit<'a> {
    pub(super) caller: Caller,
    pub(super) sid: &'a str,
    /// The trigger's id, from which the exit's journal id is derived
    /// (`triggers::step_id`).
    pub(super) request: &'a str,
    pub(super) storage: &'a Storage,
    pub(super) deadline: Instant,
    /// The exit is dropped here, as a reconciliation step is at its bound.
    pub(super) bound: Instant,
    pub(super) status: Snapshot,
}
/// What one lifecycle exit did.
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) struct LifecycleExit {
    pub(super) stepped: Stepped,
    /// A setter of it may have been submitted (`triggers::submission_possible`).
    pub(super) possible: bool,
    /// HyperBoost is off by the exit's own readback, or firmware had already
    /// left it and ownership settled read-only (`Stepped::unchanged`).
    pub(super) settled: bool,
    /// It had not finished at its bound and was dropped.
    pub(super) unfinished: bool,
}
/// The journal step name of a lifecycle exit (`triggers::step_id`).
#[cfg(feature = "service-profile-triggers-v1")]
const EXIT_STEP: &str = "hyperboost";
/// A fresh request for the rows that end an ownership without a setter
/// (`thermal_history::settle_hyperboost`).
#[cfg(feature = "service-profile-triggers-v1")]
pub(super) fn settlement_request() -> String {
    triggers::step_id(&triggers::lifecycle::lifecycle_request(), EXIT_STEP)
}

#[cfg(feature = "service-profile-triggers-v1")]
impl Runtime {
    /// Managed's exit of owned HyperBoost at the battery boundary of a
    /// reconciliation (`ExitOwnedHyperBoostForPowerSourceTransitionAsync`),
    /// under the held gate. `None`
    /// when there is nothing to exit: no HyperBoost probes, or native does
    /// not own HyperBoost (`Runtime::owns_hyperboost`), so a HyperBoost
    /// reading stays external and is excluded as before.
    ///
    /// Otherwise one H2 exit step (`Step::lifecycle`) with every admission of
    /// an explicit exit: fresh exact-device, controller, custody, journal,
    /// managed's ownership journal, GPU fence, power class and readback, and
    /// the saved destination at the fresh class (`Plan::RestoreThenBattery`
    /// on battery, or managed's Balanced restore when the saved intent cannot
    /// be restored or read). Nothing is retried: a step that may have submitted
    /// leaves its row unsettled, which fences the store.
    ///
    /// When the exit's fresh reading shows firmware already out of
    /// HyperBoost, nothing is written to firmware. As managed
    /// `RestoreFirmwareExitedHyperBoostForPowerSourceTransitionAsync` does,
    /// the reading becomes OpenBlade's own (`ConfirmIntentional` for
    /// Performance and Fans), so the transition after it applies the saved
    /// intent instead of pausing on drift, and ownership settles in the
    /// journal (`settle_exited`).
    pub(super) async fn exit_owned_hyperboost_locked(
        &self,
        mailbox: &MailboxSource,
        exit: Exit<'_>,
    ) -> io::Result<Option<LifecycleExit>> {
        let Exit {
            caller,
            sid,
            request,
            storage,
            deadline,
            bound,
            status,
        } = exit;
        let Some(probes) = self.hyperboost.get().cloned() else {
            return Ok(None);
        };
        let Some(entry) = storage.hyperboost_entry() else {
            return Ok(None);
        };
        let id = triggers::step_id(request, EXIT_STEP);
        // An observation since the entry showed firmware out of HyperBoost,
        // so nothing here is OpenBlade's: whatever firmware shows now stays
        // external and is neither exited nor adopted. Only the journal is
        // settled.
        if self.left_entry(&entry) {
            self.settle_ownership(mailbox)?;
            return Ok(None);
        }
        let (step, exited) = Step::lifecycle(probes);
        let run = self.apply_locked(
            mailbox.clone(),
            ThermalStep {
                caller,
                sid: sid.to_owned(),
                request: id.clone(),
                value: None,
                reconcile: None,
                transition: None,
                #[cfg(feature = "service-performance-shortcut-v1")]
                shortcut: None,
                hyperboost: Some(step),
                #[cfg(feature = "service-gpu-clock-tuning-v1")]
                gpu_clock: None,
                deadline,
                status,
            },
        );
        let stepped = tokio::time::timeout_at(bound, run).await;
        let possible = triggers::submission_possible(storage, &id);
        let Ok(stepped) = stepped else {
            // Dropped at its bound: the Reader keeps the worker, and a row
            // past its intent stays unsettled, as for any reconciliation step.
            let outcome = if possible {
                Outcome {
                    status: 3,
                    message: triggers::UNFINISHED.into(),
                }
            } else {
                Outcome::blocked(triggers::UNFINISHED_UNSUBMITTED)
            };
            return Ok(Some(LifecycleExit {
                stepped: Stepped {
                    transient: !possible,
                    ..Stepped::new(outcome, None)
                },
                possible,
                settled: false,
                unfinished: true,
            }));
        };
        let mut stepped = stepped?;
        let reading = *exited.lock().map_err(|_| io::ErrorKind::Other)?;
        let settled = match (stepped.outcome.status, reading) {
            // Firmware had left: the reading ends the ownership whether or
            // not the journal can record it now, so the transition goes on
            // and its own steps name whatever refuses them.
            (1, Some(reading)) => {
                stepped.unchanged = true;
                self.settle_exited(mailbox, reading)?;
                true
            }
            (status, _) => status == 1,
        };
        Ok(Some(LifecycleExit {
            stepped,
            possible,
            settled,
            unfinished: false,
        }))
    }

    /// The read-only settlement of an exit whose fresh reading found
    /// firmware already out of HyperBoost, with no earlier observation
    /// against the entry: the reading is OpenBlade's own (managed
    /// `driftTracker.Observe` then `ConfirmIntentional` for Performance and
    /// Fans), which also ends the ownership in memory
    /// (`Tracker::left_hyperboost`), and the journal records it
    /// (`settle_ownership`).
    fn settle_exited(
        &self,
        mailbox: &MailboxSource,
        reading: ObservedPerformance,
    ) -> io::Result<bool> {
        self.drift
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .own_reading(reading);
        self.settle_ownership(mailbox)
    }

    /// Whether a reading since the current entry showed firmware out of
    /// HyperBoost (`Tracker::left_hyperboost`). A poisoned tracker reads
    /// as left: a missed exit is recoverable, and exiting a HyperBoost that
    /// is not OpenBlade's is not.
    pub(super) fn left_hyperboost(&self) -> bool {
        self.drift
            .lock()
            .map_or(true, |drift| drift.left_hyperboost())
    }
    /// The same for the `entry` a journal names (`Tracker::left_entry`).
    pub(super) fn left_entry(&self, entry: &str) -> bool {
        self.drift
            .lock()
            .map_or(true, |drift| drift.left_entry(entry))
    }

    /// Whether native owns the HyperBoost a lifecycle exit may leave: the
    /// history says so (`Storage::owns_hyperboost`) and no reading since
    /// the entry contradicted it.
    pub(super) fn owns_hyperboost(&self, storage: &Storage) -> bool {
        storage
            .hyperboost_entry()
            .is_some_and(|entry| !self.left_entry(&entry))
    }

    /// Settles an ownership the journal still shows after a reading found
    /// firmware out of HyperBoost, in the latest capture's store, a refused
    /// one's included (`Storage::settle_hyperboost`). Managed retires its
    /// journal at that observation (`ServiceControlRuntime.cs` 18394-18405);
    /// native does it at the first pass after it. Says whether it was recorded.
    ///
    /// The rows name this process as their owner, and the owner custody refuses
    /// the row of an owner it never activated as fatal evidence
    /// (`Store::validate_journal_owners`), so without the activated lease the
    /// journal keeps the entry. The tracker keeps the ownership ended for this
    /// process then, and no later one takes it over
    /// (`continuity::hyperboost_disowned`). A failed append fences the store as
    /// every append does.
    pub(super) fn settle_ownership(&self, mailbox: &MailboxSource) -> io::Result<bool> {
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(false);
        };
        let captured = self.captured.borrow().clone();
        let Some(storage) = captured.filter(|_| reader.mutation_activated()) else {
            return Ok(false);
        };
        let Some(entry) = storage.hyperboost_entry() else {
            return Ok(false);
        };
        if !self.left_entry(&entry) {
            return Ok(false);
        }
        let id = settlement_request();
        match storage.settle_hyperboost(&entry, &id) {
            Err(error) if !is_fatal_admission(&error) => Ok(false),
            result => result,
        }
    }
}

impl Runtime {
    /// Managed `SetHyperBoostAsync`: one owned entry or exit, a performance
    /// step under the same gate, admission, journal, readback and
    /// stop-on-ambiguity as `apply`. Without its probes nothing is read or
    /// written (managed 6943-6952).
    ///
    /// An exit that confirmed then returns saved manual fans
    /// (`return_saved_fans`), so its runtime bounds the request itself
    /// (`readiness::reconciles`): a fan step that runs late must not lose the
    /// confirmed exit's reply with the connection.
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) async fn set_hyperboost(
        &self,
        mailbox: MailboxSource,
        caller: Caller,
        sid: String,
        request: String,
        enabled: bool,
        deadline: Instant,
        status: Snapshot,
    ) -> io::Result<(Outcome, Option<Snapshot>)> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        let Some(probes) = self.hyperboost.get().cloned() else {
            return Ok((Outcome::blocked(UNAVAILABLE), None));
        };
        let _serial = self.gate.lock().await;
        #[cfg(feature = "service-profile-triggers-v1")]
        if !enabled && Instant::now() >= deadline {
            return Ok((Outcome::blocked(triggers::DEADLINE_PASSED), None));
        }
        let step = Step::explicit(enabled, probes);
        #[cfg(feature = "service-profile-triggers-v1")]
        let restored = step.restored.clone();
        #[cfg(feature = "service-cooling-pad-v1")]
        let path = step.path.clone();
        #[cfg(feature = "service-profile-triggers-v1")]
        let (exited, settle) = (
            step.exited.clone(),
            (mailbox.clone(), sid.clone(), request.clone()),
        );
        #[cfg(feature = "service-profile-triggers-v1")]
        let (published, mark) = (status.clone(), self.gate_mark());
        let run = self.apply_locked(
            mailbox,
            ThermalStep {
                caller,
                sid,
                request,
                value: None,
                reconcile: None,
                #[cfg(feature = "service-profile-triggers-v1")]
                transition: None,
                #[cfg(feature = "service-performance-shortcut-v1")]
                shortcut: None,
                hyperboost: Some(step),
                #[cfg(feature = "service-gpu-clock-tuning-v1")]
                gpu_clock: None,
                deadline,
                status,
            },
        );
        #[cfg(not(feature = "service-profile-triggers-v1"))]
        let stepped = run.await?;
        // The bound a reconciliation step has. The connection's own deadline
        // still bounds an entry (`readiness::reconciles`).
        #[cfg(feature = "service-profile-triggers-v1")]
        let bound = deadline + crate::service_frame::RECONCILE_MARGIN;
        #[cfg(feature = "service-profile-triggers-v1")]
        let stepped = if enabled {
            run.await?
        } else {
            match tokio::time::timeout_at(bound, run).await {
                Ok(stepped) => stepped?,
                Err(_) => return Ok((self.unfinished_exit(&settle.2)?, None)),
            }
        };
        #[cfg(feature = "service-cooling-pad-v1")]
        self.entered_with_pad(stepped.outcome.status, &path);
        // An explicit exit that found HyperBoost already off ends native
        // ownership, as managed's clears `ownsHyperBoost` and retires its
        // journal there (6965-6994): a HyperBoost entered outside OpenBlade
        // afterwards is not left by a lifecycle exit. The journal records it.
        #[cfg(feature = "service-profile-triggers-v1")]
        if exited.lock().map_err(|_| io::ErrorKind::Other)?.is_some() {
            self.drift
                .lock()
                .map_err(|_| io::ErrorKind::Other)?
                .leave_hyperboost();
            self.settle_ownership(&settle.0)?;
            return Ok(stepped.reply());
        }
        // Copied out, so the slot is not locked through the fan step.
        #[cfg(feature = "service-profile-triggers-v1")]
        let restored = match &restored {
            Some(slot) => *slot.lock().map_err(|_| io::ErrorKind::Other)?,
            None => None,
        };
        #[cfg(feature = "service-profile-triggers-v1")]
        if stepped.outcome.status == 2
            && let Some(restored) = restored
            && self.exit_confirmed(&settle.2)
        {
            // The exit's rows confirmed, and its reply then lost its admission.
            // A suspend that took it leaves the saved fans owed, as one that
            // stops the fan step does.
            if restored.manual_fans && self.gate_moved(mark) {
                self.owe_stored_intent((&settle.1, caller.session));
            }
            let status = published
                .without_thermal_observation()
                .end_earlier_readings();
            return Ok((stepped.outcome, Some(status)));
        }
        #[cfg(feature = "service-profile-triggers-v1")]
        if stepped.outcome.status == 1
            && let Some(restored) = restored
            && restored.manual_fans
        {
            let (mailbox, sid, request) = settle;
            return self
                .return_saved_fans(
                    mailbox,
                    stepped,
                    FanReturn {
                        caller,
                        sid,
                        request,
                        restored,
                        deadline,
                        bound,
                        status: published,
                    },
                )
                .await;
        }
        Ok(stepped.reply())
    }
}

/// The fan step an explicit exit owes the saved manual fans.
#[cfg(feature = "service-profile-triggers-v1")]
struct FanReturn {
    caller: Caller,
    sid: String,
    request: String,
    restored: Restored,
    deadline: Instant,
    bound: Instant,
    status: Snapshot,
}
/// The journal step name of an explicit exit's fan step (`triggers::step_id`),
/// a reconciliation's own.
#[cfg(feature = "service-profile-triggers-v1")]
const FAN_STEP: &str = "fans";

#[cfg(feature = "service-profile-triggers-v1")]
impl Runtime {
    /// Managed `RestoreHyperBoostIntentAsync`'s fan half
    /// (`ServiceControlRuntime.cs` 8830-9035) after an explicit exit whose own
    /// readback confirmed the saved preset with Automatic fans: the saved
    /// manual fans, entered from there under the same held gate.
    ///
    /// It is one reconciliation step of the fan writer (`FanStep::Reconcile`)
    /// with every admission of one: its own capture, fresh exact-device,
    /// controller and power readings, reviewed entry recipe, journal rows
    /// under an id of its own, ownership and independent readback. It stores
    /// nothing and applies only at the class whose intent the exit restored.
    /// The rows of the exit are settled before it, since the history admits
    /// no performance row over an owned fan change.
    ///
    /// Whatever stops the fan step, the exit stays confirmed: the reply is
    /// managed's not-fully-restored one with the fan step's own reason, a row
    /// it left unsettled fences the store as any does, and no reading from
    /// before the exit stays published. A saved mode without a reviewed
    /// recipe, such as manual fans under Custom, is one such reason.
    ///
    /// Nothing is retried, except that a step the low-power gate stopped
    /// before its first setter leaves the saved intent owed
    /// (`owe_stored_intent`), as every other path the gate stops does: the
    /// reconciliation after the resume returns the fans. Managed instead
    /// blocks writes and keeps its journal for one user-authorized retry.
    async fn return_saved_fans(
        &self,
        mailbox: MailboxSource,
        exit: Stepped,
        fans: FanReturn,
    ) -> io::Result<(Outcome, Option<Snapshot>)> {
        let FanReturn {
            caller,
            sid,
            request,
            restored,
            deadline,
            bound,
            status,
        } = fans;
        let id = triggers::step_id(&request, FAN_STEP);
        let owner = sid.clone();
        let low_power = || {
            self.owe_stored_intent((&owner, caller.session));
            Some(triggers::LOW_POWER_STEP.to_owned())
        };
        // The exit's own store, which every later capture of the pair shares.
        let storage = self.captured.borrow().clone().ok_or(io::ErrorKind::Other)?;
        let mark = self.gate_mark();
        // `None` once the fans are confirmed, else why they are not.
        let (reason, applied) = if self.in_low_power() {
            (low_power(), None)
        } else {
            let run = self.apply_fan_locked(
                mailbox,
                FanRequest {
                    caller,
                    sid,
                    request: id.clone(),
                    value: None,
                    settings: None,
                    deadline,
                    status,
                    #[cfg(feature = "service-fan-curve-v1")]
                    curve: None,
                    // The exit just confirmed what the step starts from, so
                    // there is no drift to decide.
                    transition: None,
                },
                super::fan::FanStep::Reconcile(Classes::of([restored.class])),
            );
            match tokio::time::timeout_at(bound, run).await {
                Ok(stepped) => {
                    let stepped = stepped?;
                    let reason = if stepped.unchanged {
                        Some(FANS_CLASS_CHANGED.to_owned())
                    } else if stepped.outcome.status == 1 {
                        None
                    } else if self.overtaken_by_gate(mark, &storage, &id) {
                        low_power()
                    } else {
                        Some(stepped.outcome.message)
                    };
                    (reason, stepped.snapshot)
                }
                // Dropped at its bound: the Reader keeps the worker, and a row
                // past its intent stays unsettled, as for any reconciliation
                // step.
                Err(_) => (
                    Some(self.unfinished(
                        &storage,
                        &id,
                        FANS_UNFINISHED,
                        FANS_UNFINISHED_UNSUBMITTED,
                    )?),
                    None,
                ),
            }
        };
        // The exit's reading stands while the fan step submitted nothing. Once
        // it may have, only a reading of the fan step's own tells the fans.
        let snapshot = if reason.is_none() || triggers::submission_possible(&storage, &id) {
            applied.or_else(|| exit.snapshot.map(Snapshot::without_thermal_observation))
        } else {
            exit.snapshot
        }
        .map(Snapshot::end_earlier_readings);
        let outcome = match reason {
            None => Outcome {
                status: 1,
                message: restored_reply(restored.destination, true),
            },
            Some(reason) => not_restored(&reason),
        };
        Ok((outcome, snapshot))
    }

    /// Whether the exit `request` reached its Confirmed row, whatever became
    /// of its reply.
    fn exit_confirmed(&self, request: &str) -> bool {
        self.captured.borrow().as_ref().is_some_and(|storage| {
            storage.last_request().as_deref() == Some(request)
                && storage.progress() == Some(Progress::Confirmed as u8)
        })
    }

    /// The reply of an explicit exit dropped at its bound.
    fn unfinished_exit(&self, request: &str) -> io::Result<Outcome> {
        let Some(storage) = self.captured.borrow().clone() else {
            return Ok(Outcome::blocked(EXIT_UNFINISHED_UNSUBMITTED));
        };
        let message = self.unfinished(
            &storage,
            request,
            EXIT_UNFINISHED,
            EXIT_UNFINISHED_UNSUBMITTED,
        )?;
        Ok(if triggers::submission_possible(&storage, request) {
            Outcome { status: 3, message }
        } else {
            Outcome::blocked(message)
        })
    }

    /// Why the step `id` that was dropped at its bound left nothing confirmed:
    /// `possible` with the store's reconciliation reason when it may have
    /// submitted, and `unsubmitted` when it cannot have.
    fn unfinished(
        &self,
        storage: &Storage,
        id: &str,
        possible: &str,
        unsubmitted: &str,
    ) -> io::Result<String> {
        if !triggers::submission_possible(storage, id) {
            return Ok(unsubmitted.to_owned());
        }
        Ok(if storage.pending() {
            format!("{possible} {}", storage.pending_reason()?)
        } else {
            possible.to_owned()
        })
    }
}

impl Runtime {
    /// Managed `RecoverHyperBoostRestoreAsync` (`ServiceControlRuntime.cs`
    /// 4040-4555): the user's one retry of a restore managed's ownership
    /// journal left pending. Native reads that journal and answers; it
    /// writes nothing to firmware, to its own journal or to managed's.
    ///
    /// Managed's retry re-applies the performance and fan intent its journal
    /// saved, against the recovery baseline that journal recorded, and then
    /// retires the journal. Native has no such state of its own: a native
    /// exit is one journaled performance step, whose refusal leaves
    /// HyperBoost on and owned and whose possible submission leaves an
    /// unsettled row, which fences the store and is never replayed
    /// (`hyperboost_outcome`); the handback gives managed that row as a
    /// pending confirmation, not as a restore. The only pending restore is
    /// therefore managed's own, and its recovery stays managed's: native
    /// never writes that journal (see "Journal decision" under "Owned
    /// HyperBoost" in docs/windows-native-thermal-mutation.md).
    ///
    /// The gates, in managed's order:
    ///
    /// | Managed | Journal | Native reply |
    /// |---|---|---|
    /// | 6943-6952 | No probes composed | Blocked, `UNAVAILABLE` |
    /// | native only | Not the active interactive user | Blocked, `ACTIVE_USER` |
    /// | 4082-4091 | Absent | Stored, `NO_RESTORE` |
    /// | 4093-4104 | EnablePending, OwnedConfirmed or Relinquished | Blocked, `NOT_AWAITING_RETRY` |
    /// | 4053-4080, 4108-4555 | RestorePending | Blocked, `JOURNAL_PENDING`: managed retries or preserves its own journal |
    /// | 4053-4080 | Unreadable, or a document that names no state | Blocked, `JOURNAL_UNREADABLE` |
    ///
    /// The state is the one the document names (`hyperboost_journal::state`).
    /// Managed also answers `NOT_AWAITING_RETRY` for a RestorePending journal
    /// without a restore intent, and its own invalid-journal text for a
    /// document `IsWellFormed` rejects; native tells neither apart, and
    /// every reply here is a refusal that writes nothing.
    pub(in super::super) async fn recover_hyperboost_restore(
        &self,
        caller: Caller,
    ) -> io::Result<Outcome> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        let Some(probes) = self.hyperboost.get().cloned() else {
            return Ok(Outcome::blocked(UNAVAILABLE));
        };
        // One operation at a time, as managed's operation gate allows: the
        // answer never describes a journal an entry or exit is still using.
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok(Outcome::blocked(ACTIVE_USER));
        }
        let state = match (probes.journal)() {
            Ok(None) => {
                return Ok(Outcome {
                    status: 0,
                    message: NO_RESTORE.into(),
                });
            }
            Ok(Some(bytes)) => hyperboost_journal::state(&bytes),
            Err(_) => None,
        };
        Ok(Outcome::blocked(match state {
            // The journal is managed's to finish.
            Some(hyperboost_journal::RESTORE_PENDING) => JOURNAL_PENDING,
            None => JOURNAL_UNREADABLE,
            Some(_) => NOT_AWAITING_RETRY,
        }))
    }
}
