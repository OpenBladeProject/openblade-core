//! Confirmed thermal drift, held in memory (managed
//! `ConfirmedStateDriftTracker` and the automatic-transition resolver,
//! `ServiceControlRuntime.ApplyDesiredTransitionWithRetryAsync`).
//!
//! The tracker compares each fresh exact-device thermal reading with the
//! last one: a known value that changed is an external change of its
//! subsystem, and a reading that leaves a value unknown is no evidence. The
//! first reading after the Service starts only sets the baseline, so a
//! restart forgets every latch.
//!
//! Per subsystem, only what a reading confirmed is OpenBlade's own (`Own`,
//! managed's prior desired state): a write's confirming readback
//! (`own_performance`, `own_fans`), or a reconciliation's fresh reading that
//! already shows the intent it applies, or the preset an overwrite whose
//! intent has no destination leaves in place. A setter with no readback of its
//! own, such as one a step dropped at its bound or deadline submitted, is
//! settled by the next reading that reports its subsystem (`submitted`).
//! Saved intent that native did not apply is never OpenBlade's own.
//!
//! An automatic reconciliation (`Transition`) compares its own fresh reading
//! with that intent before any write. A subsystem that shows neither the new
//! intent nor OpenBlade's own confirmed state is an external change; with
//! nothing of its own confirmed, only the new intent is compared. Either
//! thermal subsystem changed outside OpenBlade excludes both from that
//! reconciliation (managed `PendingWriteConfirmationTracker.GetWriteExclusions`),
//! as an observed HyperBoost does. Exclusion only removes writes; every write
//! that remains keeps its own admission, readback and stop-on-ambiguity path.
//!
//! Native reads the selector pair and the manual-fan bit only, so fans
//! compare as manual or Automatic (managed compares the exact mode). A
//! reading carries no GPU clock offsets, so a reconciliation that preserves
//! drift compares the driver's offsets, which its lane observes read-only
//! (`Transition::decide`), with the offsets OpenBlade last confirmed (`Own`)
//! and the new intent's, as managed's `PerformanceMatchesDesired` compares
//! them with the prior and the new desired tuning: offsets that match neither
//! are an external change of Performance, kept as a flag of its own that only
//! this comparison and a settled GPU half set and clear. No read, resume or
//! abandoned call changes what they are compared with, so the change pauses
//! every such reconciliation until the offsets match again, an overwrite or an
//! explicit tuning applies over them, or the management is relinquished. A
//! GPU half a step dropped at its bound may have landed: its target settles
//! like a preset's (`submitted`).
//!
//! The battery policy and the temporary full charge are compared with their
//! last readings (`observe_battery`), and a value that already differed when
//! the Service started is only the baseline there. The battery step of a
//! reconciliation compares its own fresh reading of the policy with the saved
//! intent and with what OpenBlade last confirmed (`battery::step::decide`).
//! It adopts a policy that shows the intent (`own_battery`) and reports one it
//! keeps (`keep_battery`).
use super::thermal_mutation::PENDING_OTHER;
use openblade_domain::{
    fan_recipe::Plan,
    profile_set::{FanMode, model::GpuClockOffsets},
    thermal_mutation::{CUSTOM, Destination, Preset},
    thermal_observation::{ObservedPerformance, ReadCustomLevels},
};
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

/// Managed `DeviceSubsystem.Performance` and `DeviceSubsystem.Fans`.
pub(super) const PERFORMANCE: i32 = 0;
pub(super) const FANS: i32 = 1;
/// Managed `DeviceSubsystem.Battery`.
pub(super) const BATTERY: i32 = 2;
/// Managed `DeviceSubsystem.Lighting`.
#[cfg(feature = "service-lighting-restore-v1")]
pub(super) const LIGHTING: i32 = 3;
/// Managed `ResumeStateValidationTracker.ObservationWindow`: how long a
/// resume hold lasts, and how long after a gate boundary a power change is
/// applied as the resume's.
pub(super) const RESUME_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

/// Saved fan intent as native can compare it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fans {
    Automatic,
    /// Manual fans native has a recipe for.
    Manual,
    /// Manual fans without a native recipe: ManualCurve without
    /// `service-fan-curve-v1` or on battery, Stop, or a destination whose
    /// selector enters no manual fans on this class
    /// (`fan_recipe::Plan::enters`). Managed
    /// `ResolveExperimentalFanHardwareDesired` projects unsupported fan intent
    /// onto a confirmed Automatic reading, so it is no change there; a manual
    /// reading is not projected and still blocks.
    Unplanned,
}
impl Fans {
    /// The intent of saved fan `mode` at power class `power` toward the
    /// saved `destination`.
    pub(super) fn of(mode: FanMode, power: i32, destination: Option<Destination>) -> Self {
        if mode == FanMode::AUTOMATIC {
            Self::Automatic
        } else if (mode == FanMode::FIXED
            || mode == FanMode::MAXIMUM
            || cfg!(feature = "service-fan-curve-v1") && mode == FanMode::MANUAL_CURVE)
            && destination.is_some_and(|destination| {
                Plan::enters(destination.selector(), power, mode == FanMode::MANUAL_CURVE)
            })
        {
            Self::Manual
        } else {
            Self::Unplanned
        }
    }
    /// Whether a reading of `manual` fans shows this intent.
    fn shown_by(self, manual: bool) -> bool {
        match self {
            Self::Manual => manual,
            Self::Automatic | Self::Unplanned => !manual,
        }
    }
}

/// The thermal intent one reconciliation applies: managed
/// `DesiredDeviceState.Performance` and `Fans`. A performance intent native
/// cannot resolve, such as an incomplete GPU clock policy, is `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Desired {
    pub(super) performance: Option<Destination>,
    pub(super) fans: Fans,
    /// The GPU clock offsets the intent applies, `None` with no tuning.
    pub(super) gpu: Option<GpuClockOffsets>,
}

/// What a reconciliation's GPU lane observed (`thermal_gpu::Lane::observe`):
/// nothing it could judge, no offsets, or the driver's offsets.
pub(super) use super::thermal_mutation::GpuObserved as Observed;

/// How a reconciliation treats confirmed drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Mode {
    /// Managed `preserveObservedExternalChanges: true`: a power change, a
    /// request trigger, a save, the lease expiry and a deferred debt replayed
    /// at a gate boundary. A reading that shows the new intent or
    /// OpenBlade's own confirmed state is OpenBlade's own.
    WithPrior,
    /// Managed `preserveObservedExternalChanges: false`: a user's startup
    /// reconciliation and a user's activation apply over any drift.
    Overwrite,
}

/// Why a reconciliation writes nothing of either thermal subsystem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Exclusion {
    /// Managed `ExternalChangePreserved`.
    External,
    /// Managed `PreservedForHyperBoost`.
    HyperBoost,
    /// The GPU lane could not look at offsets the reconciliation compares
    /// (`Observed::Blind`): a verdict from nothing would let one step write
    /// beside the other's refusal, so both wait behind the thermal fence, as
    /// a pending GPU call refuses every thermal writer.
    Unobserved,
}
impl Exclusion {
    /// Managed `ControlCoordinator` per-subsystem reply for `name`
    /// (`Performance` or `Fans`).
    pub(super) fn message(self, name: &str) -> String {
        let name = name.to_lowercase();
        match self {
            Self::External => format!(
                "Automatic {name} profile application is paused because the setting changed outside OpenBlade."
            ),
            Self::HyperBoost => format!(
                "Automatic {name} profile application was deferred because HyperBoost remains active; performance and fan changes are deferred until it exits."
            ),
            Self::Unobserved => PENDING_OTHER.into(),
        }
    }
}

/// A performance change that firmware may still settle into after a resume
/// (managed `PendingResumePerformanceDrift`).
#[derive(Clone, Copy, Debug)]
struct Hold {
    desired: Option<Destination>,
    expires: Instant,
}

/// What a reading confirmed as OpenBlade's own, per subsystem.
#[derive(Clone, Copy, Debug, Default)]
struct Own {
    performance: Option<Destination>,
    manual: Option<bool>,
    /// The GPU clock offsets OpenBlade last confirmed or found already
    /// applied, none once it relinquished them (managed's prior desired
    /// tuning). Only OpenBlade's own settled halves change it
    /// (`own_gpu`): not a read of the driver, a resume or an abandoned call.
    /// In `submitted`: the target of a GPU half that may have landed.
    gpu: Option<GpuClockOffsets>,
}

/// Managed `ConfirmedStateDriftTracker`'s battery baseline. Each getter is
/// compared on its own, so a reading that lacks one is no evidence of it.
#[derive(Debug, Default)]
struct Battery {
    external: bool,
    policy: Option<u8>,
    temporary: Option<bool>,
    /// The raw policy OpenBlade last confirmed as its own: the readback of its
    /// own write, or a reading that already showed its saved intent. It has no
    /// age and never admits a write by itself.
    own_policy: Option<u8>,
    /// What a setter may have left without a readback of its own
    /// (`Tracker::submitted`).
    submitted_policy: Option<u8>,
    submitted_temporary: Option<bool>,
}

#[derive(Debug, Default)]
pub(super) struct Tracker {
    battery: Battery,
    performance: bool,
    fans: bool,
    preset: Option<i32>,
    /// The levels last read under Custom, an unoffered pair included.
    custom: ReadCustomLevels,
    manual: Option<bool>,
    own: Own,
    /// The offsets OpenBlade manages differ from the driver's and the new
    /// intent's (`judge_gpu`): Performance changed outside OpenBlade without
    /// a preset to show it. Its own flag, so a preset reading, a settled
    /// preset write or a resume hold never clears it.
    gpu_external: bool,
    hold: Option<Hold>,
    /// What OpenBlade may have written without a readback of its own: a
    /// step dropped at its bound or deadline, or failed after an intent.
    /// The next reading that reports the subsystem settles it; for the GPU
    /// offsets that reading is the lane's observation (`judge_gpu`).
    submitted: Own,
    /// The battery preset a reconciliation left for the return to Automatic
    /// (`leave_waiting`), until a preset is OpenBlade's own again.
    waiting: Option<Destination>,
    /// The HyperBoost entry the journal names, by its request: `None` is the
    /// one this process found at its start, if any, and `confirm_entry` names
    /// each one it confirms.
    #[cfg(feature = "service-hyperboost-v1")]
    entry: Option<String>,
    /// The `entry` of the last reading that showed firmware out of
    /// HyperBoost, so no HyperBoost seen from then on is that entry's
    /// (`Tracker::left_hyperboost`). It says nothing about a later entry.
    #[cfg(feature = "service-hyperboost-v1")]
    left: Option<Option<String>>,
    /// The entry whose first setter was submitted last, by its request, and
    /// whether a reading since showed firmware out of HyperBoost
    /// (`Tracker::submit_entry`).
    #[cfg(feature = "service-hyperboost-v1")]
    entering: Option<(String, bool)>,
    /// Lighting changed outside OpenBlade (`lighting_drift`): its own flag,
    /// which only the lighting job's evidence sets and only the lighting
    /// ownership's three events clear, so no thermal reading touches it.
    #[cfg(feature = "service-lighting-restore-v1")]
    lighting: bool,
    /// How many published readings it has observed
    /// (`Tracker::observe_published`).
    #[cfg(feature = "service-thermal-convergence-v1")]
    published: u64,
    /// The published reading the status still carries, by its number:
    /// `None` once a step reads the device after it, since a
    /// reconciliation publishes only its last step's snapshot, which need
    /// not carry an earlier step's reading. The convergence loop evaluates
    /// each such reading once (`convergence_loop`).
    #[cfg(feature = "service-thermal-convergence-v1")]
    evidence: Option<u64>,
}

/// The reading's preset and Custom levels, `None` when unknown: a HyperBoost
/// or maximum-fan reading has no preset.
fn preset(reading: ObservedPerformance) -> Option<i32> {
    reading.projection().0
}
/// The reading's manual-fan bit; a HyperBoost reading reports no fan mode.
fn manual(reading: ObservedPerformance) -> Option<bool> {
    (reading != ObservedPerformance::HyperBoostObserved).then(|| reading.projection().1 != 0)
}
/// Managed `PerformanceMatchesDesired` without GPU offsets, which a reading
/// does not carry (`Tracker::gpu_changed` compares them): the preset, and for
/// Custom its levels.
fn matches(reading: ObservedPerformance, desired: Destination) -> bool {
    preset(reading) == Some(desired.wire())
        && desired
            .custom_levels()
            .is_none_or(|levels| reading.custom_levels() == Some(levels))
}
/// The destination a reading shows: its preset, or Custom with its levels.
/// `None` without a preset, or for Custom at levels that were not read or that
/// this model does not offer.
fn destination(reading: ObservedPerformance) -> Option<Destination> {
    match preset(reading)? {
        CUSTOM => reading.custom_levels().map(Destination::Custom),
        wire => Preset::from_wire(wire).map(Destination::Preset),
    }
}
/// Whether a subsystem is an external change, from whether the reading shows
/// the new intent and OpenBlade's own confirmed state, each `None` when
/// there is none to compare. With neither, the reading is no evidence and
/// the latch stays as observed.
fn changed(latched: bool, next: Option<bool>, own: Option<bool>) -> bool {
    match (next, own) {
        (Some(true), _) | (_, Some(true)) => false,
        (None, None) => latched,
        _ => true,
    }
}

/// Whether `read` differs from `baseline`, which it replaces. A value that a
/// submitted setter of OpenBlade's would leave is OpenBlade's own; the first
/// reading after that setter settles it either way.
fn battery_changed<T: Copy + PartialEq>(
    read: Option<T>,
    baseline: &mut Option<T>,
    submitted: &mut Option<T>,
) -> bool {
    let Some(read) = read else {
        return false;
    };
    let own = submitted.take() == Some(read);
    baseline.replace(read).is_some_and(|last| last != read) && !own
}

impl Tracker {
    /// Managed `ConfirmedStateDriftTracker.Observe`.
    pub(super) fn observe(&mut self, reading: ObservedPerformance) {
        #[cfg(feature = "service-thermal-convergence-v1")]
        {
            self.evidence = None;
        }
        #[cfg(feature = "service-hyperboost-v1")]
        self.contradict_hyperboost(reading);
        // The first reading after a possible submission shows whether it
        // landed: OpenBlade's own write if it shows what was written, else
        // nothing of OpenBlade's.
        let landed = match self.submitted.performance {
            Some(destination) if preset(reading).is_some() => {
                self.submitted.performance = None;
                matches(reading, destination).then_some(destination)
            }
            _ => None,
        };
        let landed_fans = match (self.submitted.manual, manual(reading)) {
            (Some(written), Some(read)) => {
                self.submitted.manual = None;
                (written == read).then_some(read)
            }
            _ => None,
        };
        if let Some(preset) = preset(reading) {
            if self.preset.is_some_and(|baseline| baseline != preset) {
                self.performance = true;
            }
            self.preset = Some(preset);
            if preset != CUSTOM {
                self.custom = ReadCustomLevels::Unread;
            } else if let ObservedPerformance::Custom { levels, .. } = reading
                && levels != ReadCustomLevels::Unread
            {
                // Moving to, from or between unoffered pairs is a change too.
                self.performance |= self.custom.differ(levels);
                self.custom = levels;
            }
        }
        if let Some(manual) = manual(reading) {
            if self.manual.is_some_and(|baseline| baseline != manual) {
                self.fans = true;
            }
            self.manual = Some(manual);
        }
        if let Some(destination) = landed {
            self.own_performance(destination);
        }
        if let Some(manual) = landed_fans {
            self.own_fans(manual);
        }
    }

    /// A setter of `destination` may be submitted: its intent is journaled.
    /// Until the next reading confirms or refutes it, a reading that shows
    /// it is OpenBlade's own write, not a change outside OpenBlade.
    pub(super) fn submitted(&mut self, destination: Destination) {
        self.submitted.performance = Some(destination);
    }

    /// A performance setter of `destination` may be submitted from the
    /// reading `from`. Each of its 0D/02 setters writes the fan mode with the
    /// selector, so from manual fans the pair also returns them to Automatic:
    /// a coupled fan write, which the readback that confirms the destination
    /// confirms as OpenBlade's own too (managed `ConfirmedCoupledWrites`).
    pub(super) fn submitted_from(
        &mut self,
        destination: Destination,
        from: Option<ObservedPerformance>,
    ) {
        if from.and_then(manual) == Some(true) {
            self.submitted_fans(false, Some(destination));
        } else {
            self.submitted(destination);
        }
    }

    /// A fan setter toward `manual` fans may be submitted, with the
    /// destination a return to Automatic carries: as `submitted`.
    pub(super) fn submitted_fans(&mut self, manual: bool, carried: Option<Destination>) {
        self.submitted.manual = Some(manual);
        if let Some(destination) = carried {
            self.submitted(destination);
        }
    }

    /// Managed `ConfirmIntentional(Performance, matched: true)`: a reading
    /// confirmed `destination` as OpenBlade's own. It becomes the baseline,
    /// clears the subsystem and ends any resume hold (managed clears it once
    /// a transition attempts Performance).
    pub(super) fn own_performance(&mut self, destination: Destination) {
        self.preset = Some(destination.wire());
        self.custom = destination
            .custom_levels()
            .map_or(ReadCustomLevels::Unread, ReadCustomLevels::Offered);
        self.performance = false;
        self.own.performance = Some(destination);
        self.waiting = None;
        self.hold = None;
        self.submitted.performance = None;
    }

    /// A readback that confirmed `destination`, whoever read it: the step that
    /// wrote it, or a look at the row the step left open. Observed, and
    /// OpenBlade's own (managed `Observe` and then `ConfirmIntentional`).
    pub(super) fn own_performance_read(
        &mut self,
        readback: ObservedPerformance,
        destination: Destination,
    ) {
        self.observe(readback);
        self.own_performance(destination);
    }

    /// The first setter of the entry of `request` may now be submitted. The
    /// readings before it say nothing about the HyperBoost it may turn on, and
    /// each one after it does, though the journal does not name the entry yet.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn submit_entry(&mut self, request: &str) {
        self.entering = Some((request.to_owned(), false));
    }

    /// Whether a reading since the first setter of the entry of `request`
    /// showed firmware out of HyperBoost.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn left_since_submission(&self, request: &str) -> bool {
        matches!(&self.entering, Some((entry, true)) if entry == request)
    }

    /// The journal is about to name the entry of `request` as the owner of
    /// HyperBoost: its job confirmed it, or a look at its open row did
    /// (`fan::settlement`). The job says so itself, on its worker and before
    /// the row: its caller may be gone by then, and whoever finds the row must
    /// find no reading from before the entry held against it, the entry's own
    /// baseline included. One since its first setter stays held against it. An
    /// earlier entry may have had the same `request`, and its end is not this
    /// one's.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn confirm_entry(&mut self, request: &str) {
        let left = self.left_since_submission(request);
        self.entry = Some(request.to_owned());
        self.left = None;
        if left {
            self.leave_hyperboost();
        }
    }

    /// A reconciliation left `destination` for the return to Automatic at
    /// `reading`. Managed compares its next transition with that saved
    /// preset, not with the one firmware keeps
    /// (`ResolveAutomaticWriteExclusions`, the prior desired state). So
    /// firmware that shows the destination with the Automatic fans its own
    /// pair leaves is no change outside OpenBlade (`decide`).
    ///
    /// The preset kept under manual fans is the one those fans run under, and
    /// stays OpenBlade's own beside it. Under Automatic fans no intent of
    /// OpenBlade's names the kept preset any more, nor the Automatic fans,
    /// since a preset waits only for saved manual ones. Unless the fan step
    /// then enters them, the next reconciliation counts both as changes, and
    /// a reapply then writes the destination and enters the fans under it.
    pub(super) fn leave_waiting(&mut self, reading: ObservedPerformance, destination: Destination) {
        self.waiting = Some(destination);
        if manual(reading) == Some(false) {
            self.own.performance = None;
            self.own.manual = None;
        }
    }

    /// Whether a reading taken while the journal named its current entry, or
    /// since that entry's first setter, showed firmware out of HyperBoost.
    /// Managed clears `ownsHyperBoost` at any
    /// published observation with HyperBoost inactive
    /// (`ServiceControlRuntime.cs` 18394-18405), so the history's ownership
    /// (`Storage::owns_hyperboost`) counts only while this is false: a
    /// HyperBoost that appears after such a reading was entered outside
    /// OpenBlade. Every reading this process takes passes `observe`. A new
    /// process starts unset, so the first reading after a start decides:
    /// HyperBoost keeps the journal's ownership, anything else ends it. One
    /// that follows a process without the write lease starts with this true
    /// (`continuity::hyperboost_disowned`): what that process read may never
    /// have reached the journal.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn left_hyperboost(&self) -> bool {
        self.left.as_ref() == Some(&self.entry)
    }

    /// `reading` counts against the entry when it shows firmware out of
    /// HyperBoost. A step's final read that confirms nothing is passed here
    /// alone (`Permit::unconfirmed`), since the next reading settles the rest.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn contradict_hyperboost(&mut self, reading: ObservedPerformance) {
        if reading != ObservedPerformance::HyperBoostObserved {
            self.leave_hyperboost();
        }
    }

    /// Whether that reading was held against the entry of `request`, which the
    /// caller read from the journal before it asks.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn left_entry(&self, request: &str) -> bool {
        self.left_hyperboost() && self.entry.as_deref().is_none_or(|entry| entry == request)
    }

    /// Firmware left HyperBoost by evidence no `observe` carried: an explicit
    /// exit's reading that found it already off, or a start that must not
    /// take the journal's entry over (`ReadCustody::hyperboost_disowned`).
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn leave_hyperboost(&mut self) {
        self.left = Some(self.entry.clone());
        if let Some((_, left)) = &mut self.entering {
            *left = true;
        }
    }

    /// Managed `ConfirmIntentional(Fans, matched: true)`: a reading confirmed
    /// `manual` fans as OpenBlade's own.
    pub(super) fn own_fans(&mut self, manual: bool) {
        self.manual = Some(manual);
        self.fans = false;
        self.own.manual = Some(manual);
        self.submitted.manual = None;
    }

    /// Managed `Observe` and then `ConfirmIntentional` for Performance and
    /// Fans on `reading` (`RestoreFirmwareExitedHyperBoostForPowerSourceTransitionAsync`):
    /// an exit found firmware already out of owned HyperBoost, so what it
    /// shows is OpenBlade's own and the transition after it compares from it.
    #[cfg(feature = "service-hyperboost-v1")]
    pub(super) fn own_reading(&mut self, reading: ObservedPerformance) {
        self.observe(reading);
        if let Some(destination) = destination(reading) {
            self.own_performance(destination);
        }
        if let Some(manual) = manual(reading) {
            self.own_fans(manual);
        }
    }

    /// A fan readback that confirmed OpenBlade's fan intent: observed, and
    /// its fans OpenBlade's own. A HyperBoost reading reports no fan mode.
    pub(super) fn own_fans_read(&mut self, readback: ObservedPerformance) {
        self.observe(readback);
        if let Some(manual) = manual(readback) {
            self.own_fans(manual);
        }
    }

    /// Ends a resume hold: a new gate boundary, a power change or low power
    /// (managed clears it there, or drops it at its next observation).
    pub(super) fn drop_hold(&mut self) {
        self.hold = None;
    }

    /// Managed `ReconcileResumePerformanceDrift` at a fresh status reading:
    /// within the window, a reading that shows the held destination clears
    /// the performance change as OpenBlade's own. A performance change no
    /// longer recorded drops the hold, and a new intent drops it at its
    /// reconciliation (`decide`). Managed also drops it while a competing
    /// controller is reported. Native's published status always carries a
    /// detection warning, so that term would drop every hold; settling only
    /// clears a latch for a reading of OpenBlade's own destination, and each
    /// later write keeps its own fresh competing-controller admission.
    pub(super) fn settle(&mut self, reading: ObservedPerformance, now: Instant) {
        let Some(hold) = self.hold else {
            return;
        };
        if now >= hold.expires || !self.performance {
            self.hold = None;
            return;
        }
        if let Some(desired) = hold.desired.filter(|desired| matches(reading, *desired)) {
            self.own_performance(desired);
        }
    }

    /// `observe` for a reading the status publishes as it is
    /// (`MailboxSource::observe`): the evidence a convergence evaluation
    /// reads.
    pub(super) fn observe_published(&mut self, reading: ObservedPerformance) {
        self.observe(reading);
        #[cfg(feature = "service-thermal-convergence-v1")]
        {
            self.published = self.published.wrapping_add(1);
            self.evidence = Some(self.published);
        }
    }
    /// The published reading the status still carries, by its number
    /// (`Tracker::observe_published`); `None` after a later step's read.
    #[cfg(feature = "service-thermal-convergence-v1")]
    pub(super) fn evidence(&self) -> Option<u64> {
        self.evidence
    }
    /// The GPU clock offsets OpenBlade manages after its GPU half settled:
    /// confirmed by readback or already applied (`Some`), or relinquished
    /// (`None`). It also settles what an earlier half may have left
    /// (`submitted_gpu`) and ends a change outside OpenBlade seen in the
    /// offsets, as managed's confirmed explicit tuning does
    /// (`PublishScopedIntentOutcome`).
    #[cfg_attr(not(feature = "service-gpu-clock-tuning-v1"), allow(dead_code))]
    pub(super) fn own_gpu(&mut self, offsets: Option<GpuClockOffsets>) {
        self.own.gpu = offsets;
        self.submitted.gpu = None;
        self.gpu_external = false;
    }
    /// A GPU half toward `target` may have been submitted and did not settle:
    /// a step dropped it at its bound or deadline, or it failed after the
    /// driver took it. Until the next settled half or relinquish, offsets
    /// that show it are OpenBlade's own write, not a change outside OpenBlade.
    #[cfg_attr(not(feature = "service-gpu-clock-tuning-v1"), allow(dead_code))]
    pub(super) fn submitted_gpu(&mut self, target: GpuClockOffsets) {
        self.submitted.gpu = Some(target);
    }
    /// Whether a reconciliation to `next` has offsets to compare: OpenBlade
    /// manages some, or may have written some, and the intent applies some.
    fn watches_gpu(&self, next: Option<GpuClockOffsets>) -> bool {
        (self.own.gpu.is_some() || self.submitted.gpu.is_some()) && next.is_some()
    }
    /// Managed `PerformanceMatchesDesired`'s GPU term, over the prior and the
    /// new desired tuning, for the driver's `seen` offsets: whether they match
    /// neither what OpenBlade manages (or may have written) nor `next`. It
    /// sets and clears the GPU flag, and adopts offsets that show a possibly
    /// submitted half as OpenBlade's own. Offsets the lane showed none of
    /// match, as managed treats unreadable confirmed offsets.
    fn judge_gpu(&mut self, seen: Observed, next: Option<GpuClockOffsets>) -> bool {
        let Observed::Offsets(seen) = seen else {
            self.gpu_external = false;
            return false;
        };
        if self.submitted.gpu == Some(seen) {
            self.own_gpu(Some(seen));
            return false;
        }
        self.gpu_external = Some(seen) != next
            && Some(seen) != self.own.gpu
            && (self.own.gpu.is_some() || self.submitted.gpu.is_some());
        self.gpu_external
    }
    /// Whether a reading confirmed manual fans as OpenBlade's own and no
    /// fan change outside OpenBlade has been seen since: the tracker's part
    /// of managed `IsExactFanIntentOwned` (`Runtime::owns_exact_fans`).
    pub(super) fn owns_manual_fans(&self) -> bool {
        self.own.manual == Some(true) && !self.fans
    }

    /// The changed subsystems as managed publishes `ExternalChanges`: sorted
    /// by `DeviceSubsystem`.
    pub(super) fn external(&self) -> Vec<i32> {
        [
            (self.performance || self.gpu_external, PERFORMANCE),
            (self.fans, FANS),
            (self.battery.external, BATTERY),
            #[cfg(feature = "service-lighting-restore-v1")]
            (self.lighting, LIGHTING),
        ]
        .into_iter()
        .filter_map(|(changed, subsystem)| changed.then_some(subsystem))
        .collect()
    }

    /// Managed `ObserveBattery` of a reading of the raw policy and the
    /// temporary charge, each `None` when it was not read. The first reading
    /// of each only sets its baseline, as for the thermal pair.
    pub(super) fn observe_battery(&mut self, policy: Option<u8>, temporary: Option<bool>) {
        let battery = &mut self.battery;
        battery.external |=
            battery_changed(policy, &mut battery.policy, &mut battery.submitted_policy);
        battery.external |= battery_changed(
            temporary,
            &mut battery.temporary,
            &mut battery.submitted_temporary,
        );
    }

    /// A battery setter toward these values may be submitted, as `submitted`.
    pub(super) fn submitted_battery(&mut self, policy: Option<u8>, temporary: Option<bool>) {
        self.battery.submitted_policy = policy.or(self.battery.submitted_policy);
        self.battery.submitted_temporary = temporary.or(self.battery.submitted_temporary);
    }

    /// Managed `ConfirmIntentional(Battery, matched: true)`: a readback
    /// confirmed these values as OpenBlade's own.
    pub(super) fn own_battery(&mut self, policy: Option<u8>, temporary: Option<bool>) {
        let battery = &mut self.battery;
        battery.external = false;
        if policy.is_some() {
            battery.policy = policy;
            battery.own_policy = policy;
            battery.submitted_policy = None;
        }
        if temporary.is_some() {
            battery.temporary = temporary;
            battery.submitted_temporary = None;
        }
    }

    /// The policy an automatic battery step may follow without asking whether
    /// something else set it.
    pub(super) fn own_battery_policy(&self) -> Option<u8> {
        self.battery.own_policy
    }

    /// A battery step kept `policy`, which is neither the saved one nor
    /// OpenBlade's own (managed `ExternalChangePreserved`).
    pub(super) fn keep_battery(&mut self, policy: u8) {
        self.battery.external = true;
        self.battery.policy = Some(policy);
    }

    /// The temporary charge OpenBlade wanted ended (managed
    /// `RetireCompletedTemporaryFullCharge`), so reading it off is no change.
    pub(super) fn end_temporary_charge(&mut self) {
        self.battery.temporary = Some(false);
    }

    /// Whether lighting changed outside OpenBlade (`lighting_drift`).
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn lighting_external(&self) -> bool {
        self.lighting
    }

    /// Sets or clears the lighting latch (`lighting_drift`); whether it
    /// changed.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) fn set_lighting_external(&mut self, changed: bool) -> bool {
        std::mem::replace(&mut self.lighting, changed) != changed
    }

    /// One reconciliation's decision from its fresh `reading` before any
    /// write: managed `ResolveAutomaticWriteExclusions`. A subsystem the
    /// reading shows at `next` is OpenBlade's own from then on.
    fn decide(
        &mut self,
        reading: ObservedPerformance,
        next: Desired,
        mode: Mode,
        resume: bool,
        now: Instant,
    ) -> Option<Exclusion> {
        let was = self.performance;
        self.observe(reading);
        // Managed excludes both while HyperBoost is active or unknown,
        // whichever mode the transition runs in.
        if reading == ObservedPerformance::HyperBoostObserved {
            return Some(Exclusion::HyperBoost);
        }
        // A new intent ends a hold for another destination.
        if self
            .hold
            .is_some_and(|hold| hold.desired != next.performance)
        {
            self.hold = None;
        }
        if preset(reading).is_some() {
            let shown = next.performance.map(|desired| matches(reading, desired));
            if let (Some(true), Some(desired)) = (shown, next.performance) {
                self.own_performance(desired);
            } else if mode == Mode::WithPrior {
                let returned = manual(reading) == Some(false);
                let own = self.own.performance.map(|own| matches(reading, own));
                let waiting = self.waiting.map(|own| returned && matches(reading, own));
                let own = own.into_iter().chain(waiting).reduce(|a, b| a || b);
                self.performance = changed(self.performance, shown, own);
            } else if next.performance.is_none()
                && let Some(left) = destination(reading)
            {
                // An overwrite whose intent has no destination, such as a GPU
                // clock effect native cannot apply, writes no preset and
                // leaves the reading's in place. That preset is OpenBlade's
                // own from then on, so a later intent compares with it
                // instead of pausing over state the overwrite accepted.
                self.own_performance(left);
            }
        }
        if let Some(manual) = manual(reading) {
            if next.fans.shown_by(manual) {
                self.own_fans(manual);
            } else if mode == Mode::WithPrior {
                let own = self.own.manual.map(|own| own == manual);
                self.fans = changed(self.fans, Some(false), own);
            }
        }
        // The startup reconciliation and an activation apply over drift;
        // their own readbacks, or the preset adopted above, then clear it.
        if mode == Mode::Overwrite {
            return None;
        }
        // Firmware can settle into the destination after the first read on
        // resume: keep writes paused until a fresh reading within the window
        // proves it (managed `pendingResumePerformanceDrift`, which needs a
        // prior intent the reading does not show).
        let prior = self.own.performance.or(self.waiting);
        if resume && !was && self.performance && prior.is_some() {
            self.hold = Some(Hold {
                desired: next.performance,
                expires: now + RESUME_WINDOW,
            });
        }
        (self.performance || self.fans).then_some(Exclusion::External)
    }

    #[cfg(test)]
    pub(super) fn age_hold(&mut self, by: std::time::Duration) {
        if let Some(hold) = self.hold.as_mut() {
            hold.expires -= by;
        }
    }
}

/// A convergence attempt's write scope (`convergence_loop::Guard`): which
/// subsystems it declared and whether its reservation still admits a write.
/// A reconciliation without one is unscoped.
#[cfg(any(
    feature = "service-thermal-convergence-v1",
    feature = "service-fan-curve-v1"
))]
pub(super) trait Scope: Send + Sync {
    /// Whether the subsystem's step runs at all.
    fn declares(&self, fans: bool) -> bool;
    /// Whether the battery step runs too. A thermal attempt never runs it.
    fn declares_battery(&self) -> bool {
        false
    }
    /// Checked at every authorization: nothing has stopped the attempt.
    fn open(&self) -> bool;
    /// Checked before each setter's journaled intent: the reservation, the
    /// HyperBoost journal and the policy still admit this write.
    fn admits(&self, fans: bool) -> bool;
    /// Whether the attempt reapplies each changed setting on its own, as a
    /// user's reapply does, instead of a reconciliation of all saved intent.
    fn reapplies(&self) -> bool {
        false
    }
}

/// One reconciliation's drift decision, shared by its steps: the first step
/// to read firmware decides for both subsystems, and a later step reuses it.
/// `now` is the reconciliation's start on the runtime's clock, which stamps
/// any resume hold that a status reading later compares; a step's worker
/// keeps its own clock.
pub(super) struct Transition {
    tracker: Arc<Mutex<Tracker>>,
    mode: Mode,
    resume: bool,
    now: Instant,
    decided: Mutex<Option<Option<Exclusion>>>,
    /// Whether the tracker owned the manual fans before this decision read
    /// them (`owned_manual_fans`).
    #[cfg(feature = "service-fan-curve-v1")]
    owned_fans: std::sync::atomic::AtomicBool,
    #[cfg(any(
        feature = "service-thermal-convergence-v1",
        feature = "service-fan-curve-v1"
    ))]
    scope: Option<Arc<dyn Scope>>,
}
impl Transition {
    pub(super) fn new(
        tracker: Arc<Mutex<Tracker>>,
        mode: Mode,
        resume: bool,
        now: Instant,
    ) -> Self {
        Self {
            tracker,
            mode,
            resume,
            now,
            decided: Mutex::new(None),
            #[cfg(feature = "service-fan-curve-v1")]
            owned_fans: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(
                feature = "service-thermal-convergence-v1",
                feature = "service-fan-curve-v1"
            ))]
            scope: None,
        }
    }
    /// The same reconciliation, limited to a convergence attempt's scope.
    #[cfg(any(
        feature = "service-thermal-convergence-v1",
        feature = "service-fan-curve-v1"
    ))]
    pub(super) fn scoped(mut self, scope: Option<Arc<dyn Scope>>) -> Self {
        self.scope = scope;
        self
    }
    /// Whether the performance (or, with `fans`, the fan) step runs.
    pub(super) fn declares(&self, fans: bool) -> bool {
        #[cfg(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-fan-curve-v1"
        ))]
        if let Some(scope) = &self.scope {
            return scope.declares(fans);
        }
        let _ = fans;
        true
    }
    /// Whether the battery step runs (`Scope::declares_battery`).
    pub(super) fn declares_battery(&self) -> bool {
        #[cfg(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-fan-curve-v1"
        ))]
        if let Some(scope) = &self.scope {
            return scope.declares_battery();
        }
        true
    }
    /// Whether this is a user's reapply of changed settings
    /// (`Scope::reapplies`).
    pub(super) fn reapplies(&self) -> bool {
        #[cfg(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-fan-curve-v1"
        ))]
        if let Some(scope) = &self.scope {
            return scope.reapplies();
        }
        false
    }
    /// Whether a step's authorization is still open (`Scope::open`).
    pub(super) fn open(&self) -> bool {
        #[cfg(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-fan-curve-v1"
        ))]
        if let Some(scope) = &self.scope {
            return scope.open();
        }
        true
    }
    /// Whether a setter's journaled intent is admitted (`Scope::admits`).
    pub(super) fn admits(&self, fans: bool) -> bool {
        #[cfg(any(
            feature = "service-thermal-convergence-v1",
            feature = "service-fan-curve-v1"
        ))]
        if let Some(scope) = &self.scope {
            return scope.admits(fans);
        }
        let _ = fans;
        true
    }
    /// The exclusion for this reconciliation, decided once from the first
    /// step's fresh `reading` and its saved intent `next`. `observe` looks
    /// at the GPU lane, only when the reading compared nothing external, the
    /// reconciliation preserves drift and OpenBlade manages (or may have
    /// written) offsets the intent also applies: offsets another tool changed
    /// (`Tracker::judge_gpu`) mark Performance external and pause both steps,
    /// as a preset changed outside OpenBlade does, and a lane that could not
    /// look pauses both behind the thermal fence. Every such reconciliation
    /// looks afresh, so the pause lasts as long as the offsets match neither
    /// tuning.
    pub(super) fn decide(
        &self,
        reading: ObservedPerformance,
        next: Desired,
        observe: &dyn Fn() -> std::io::Result<Observed>,
    ) -> std::io::Result<Option<Exclusion>> {
        let mut decided = self.decided.lock().map_err(|_| std::io::ErrorKind::Other)?;
        if let Some(decision) = *decided {
            return Ok(decision);
        }
        let mut decision = {
            let mut tracker = self.tracker.lock().map_err(|_| std::io::ErrorKind::Other)?;
            // Taken before the reading is judged: `Tracker::decide` makes
            // fans that show the saved mode OpenBlade's own again, which
            // clears a change seen outside OpenBlade.
            #[cfg(feature = "service-fan-curve-v1")]
            self.owned_fans.store(
                tracker.owns_manual_fans(),
                std::sync::atomic::Ordering::Release,
            );
            tracker.decide(reading, next, self.mode, self.resume, self.now)
        };
        // The observation takes no tracker lock, but this decision's own
        // guard is held across it on purpose: a second step of the
        // reconciliation then waits for this verdict, as it would wait for
        // the first step's, instead of observing again.
        if decision.is_none()
            && self.mode == Mode::WithPrior
            && self
                .tracker
                .lock()
                .map_err(|_| std::io::ErrorKind::Other)?
                .watches_gpu(next.gpu)
        {
            let seen = observe()?;
            let mut tracker = self.tracker.lock().map_err(|_| std::io::ErrorKind::Other)?;
            // A lane that could not look judges nothing, and no step may write
            // on a verdict that is not there: the one decision refuses both.
            if seen == Observed::Blind {
                decision = Some(Exclusion::Unobserved);
            } else if tracker.judge_gpu(seen, next.gpu) {
                decision = Some(Exclusion::External);
            }
        }
        *decided = Some(decision);
        Ok(decision)
    }
    /// Whether the tracker owned the manual fans, with no fan change seen
    /// outside OpenBlade, before this reconciliation's decision: managed
    /// `ExactFanControlOwnership` as it stood when the reconciliation read
    /// the fans. False before any step decided.
    #[cfg(feature = "service-fan-curve-v1")]
    pub(super) fn owned_manual_fans(&self) -> bool {
        self.owned_fans.load(std::sync::atomic::Ordering::Acquire)
    }
    /// The performance step left `destination` for the return to Automatic
    /// (`Tracker::leave_waiting`).
    pub(super) fn left_waiting(
        &self,
        reading: ObservedPerformance,
        destination: Destination,
    ) -> std::io::Result<()> {
        self.tracker
            .lock()
            .map_err(|_| std::io::ErrorKind::Other)?
            .leave_waiting(reading, destination);
        Ok(())
    }
    /// The exclusion a step decided, `None` before any step decided.
    pub(super) fn exclusion(&self) -> Option<Exclusion> {
        self.decided
            .lock()
            .ok()
            .and_then(|decided| decided.flatten())
    }
    /// Whether a step's fresh reading was compared with the intent: it
    /// decided, and not for an observed HyperBoost, which compares nothing.
    pub(super) fn compared(&self) -> bool {
        self.decided
            .lock()
            .is_ok_and(|decided| matches!(*decided, Some(None | Some(Exclusion::External))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ObservedPerformance as O;
    use openblade_domain::automation::UNCLASSIFIED_EXTERNAL;
    use openblade_domain::thermal_observation::{
        CustomPerformanceLevel::{Low, Medium},
        CustomPerformanceLevels, StoredCustomLevel,
    };

    fn desired(preset: Preset, fans: Fans) -> Desired {
        Desired {
            performance: Some(Destination::Preset(preset)),
            fans,
            gpu: None,
        }
    }
    fn baselined(reading: ObservedPerformance) -> Tracker {
        let mut tracker = Tracker::default();
        tracker.observe(reading);
        tracker
    }
    /// A tracker whose own confirmed state is `reading`, as a confirmed
    /// write of `preset` leaves it.
    fn owned(reading: ObservedPerformance, preset: Preset) -> Tracker {
        let mut tracker = baselined(reading);
        tracker.own_performance(Destination::Preset(preset));
        tracker.own_fans(manual(reading).unwrap());
        tracker
    }

    #[test]
    fn the_first_reading_only_sets_the_baseline_and_a_change_marks_its_subsystem() {
        let mut tracker = baselined(O::PerformanceManual);
        assert!(tracker.external().is_empty());
        tracker.observe(O::SilentManual);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        tracker.observe(O::SilentAutomatic);
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
        // A latch stays until OpenBlade's own readback clears it.
        tracker.observe(O::SilentAutomatic);
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
    }

    /// Each battery getter is compared with its own last value, and one that
    /// was not read is no evidence.
    #[test]
    fn a_battery_value_that_changed_is_external_until_openblade_confirms_its_own() {
        let mut tracker = Tracker::default();
        tracker.observe_battery(Some(0xc1), None);
        tracker.observe_battery(None, Some(false));
        tracker.observe_battery(Some(0xc1), Some(false));
        assert!(tracker.external().is_empty());
        tracker.observe_battery(None, Some(true));
        assert_eq!(tracker.external(), [BATTERY]);
        tracker.observe_battery(Some(0xc1), Some(true));
        assert_eq!(tracker.external(), [BATTERY]);
        tracker.own_battery(Some(0x50), None);
        assert!(tracker.external().is_empty());
        tracker.observe_battery(Some(0x50), Some(true));
        assert!(tracker.external().is_empty());
        tracker.observe_battery(Some(0xc1), None);
        assert_eq!(tracker.external(), [BATTERY]);
    }

    /// A policy a battery step keeps is reported, and stays apart from the one
    /// OpenBlade confirmed, until OpenBlade confirms its own again. A confirmed
    /// temporary charge names no policy.
    #[test]
    fn a_kept_battery_policy_is_external_and_not_openblades_own() {
        let mut tracker = Tracker::default();
        tracker.observe_battery(Some(0xc1), Some(false));
        assert_eq!(tracker.own_battery_policy(), None);
        tracker.keep_battery(0xc1);
        assert_eq!(tracker.external(), [BATTERY]);
        tracker.own_battery(Some(0xc6), Some(false));
        assert!(tracker.external().is_empty());
        tracker.keep_battery(0x50);
        tracker.observe_battery(Some(0x50), None);
        assert_eq!(tracker.external(), [BATTERY]);
        assert_eq!(tracker.own_battery_policy(), Some(0xc6));
        tracker.own_battery(None, Some(true));
        assert_eq!(tracker.own_battery_policy(), Some(0xc6));
    }

    /// A setter left without a readback may have landed, so the first reading
    /// after it is OpenBlade's own if it shows the target, and settles it.
    #[test]
    fn a_submitted_battery_setter_is_settled_by_the_next_reading() {
        let submitted = || {
            let mut tracker = Tracker::default();
            tracker.observe_battery(Some(0xc1), Some(false));
            tracker.submitted_battery(Some(0xc6), None);
            tracker.submitted_battery(None, Some(true));
            tracker
        };
        let mut landed = submitted();
        landed.observe_battery(Some(0xc6), Some(true));
        assert!(landed.external().is_empty());
        let mut lost = submitted();
        lost.observe_battery(Some(0xc1), Some(false));
        assert!(lost.external().is_empty());
        lost.observe_battery(Some(0xc6), None);
        assert_eq!(lost.external(), [BATTERY]);
        let mut other = submitted();
        other.observe_battery(Some(0x50), None);
        assert_eq!(other.external(), [BATTERY]);
        // Its own readback settles it at once.
        let mut confirmed = submitted();
        confirmed.own_battery(Some(0xc6), Some(true));
        confirmed.observe_battery(Some(0xc1), None);
        confirmed.observe_battery(Some(0xc6), None);
        assert_eq!(confirmed.external(), [BATTERY]);
    }

    /// The end of a charge OpenBlade wanted is no change; a later start is.
    #[test]
    fn the_end_of_a_wanted_charge_is_not_external() {
        let mut tracker = Tracker::default();
        tracker.own_battery(None, Some(true));
        tracker.end_temporary_charge();
        tracker.observe_battery(None, Some(false));
        assert!(tracker.external().is_empty());
        tracker.observe_battery(None, Some(true));
        assert_eq!(tracker.external(), [BATTERY]);
    }

    /// The preset a battery reconciliation leaves waiting is what the next one
    /// compares with: in place of the preset firmware keeps under Automatic
    /// fans, and beside it under manual ones until a preset is confirmed.
    #[test]
    fn a_waiting_preset_is_compared_as_openblades_own() {
        const WAITING: Destination = Destination::Preset(Preset::BatterySaver);
        let next = desired(Preset::Balanced, Fans::Automatic);
        let decide = |tracker: &mut Tracker, reading| {
            tracker.decide(reading, next, Mode::WithPrior, false, Instant::now())
        };
        let left = |reading, preset| {
            let mut tracker = owned(reading, preset);
            tracker.leave_waiting(reading, WAITING);
            assert!(tracker.external().is_empty());
            tracker
        };
        let mut tracker = left(O::PerformanceAutomatic, Preset::Performance);
        assert_eq!(
            decide(&mut tracker, O::PerformanceAutomatic),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [PERFORMANCE]);
        assert_eq!(decide(&mut tracker, O::BatterySaverAutomatic), None);
        // The saved fans are manual, so the kept Automatic ones are a change
        // unless they are the next intent.
        let mut tracker = left(O::PerformanceAutomatic, Preset::Performance);
        let entered = desired(Preset::BatterySaver, Fans::Manual);
        let now = Instant::now();
        tracker.decide(
            O::PerformanceAutomatic,
            entered,
            Mode::WithPrior,
            false,
            now,
        );
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
        // Manual fans under Balanced report no preset to compare.
        let mut tracker = left(O::BalancedAutomatic, Preset::Balanced);
        tracker.own_fans_read(O::FixedMaximum);
        decide(&mut tracker, O::FixedMaximum);
        assert!(tracker.external().is_empty());
        // A resume over the kept preset is held like any other drift.
        let mut tracker = left(O::PerformanceAutomatic, Preset::Performance);
        let now = Instant::now();
        tracker.decide(O::PerformanceAutomatic, next, Mode::WithPrior, true, now);
        assert!(tracker.hold.is_some());

        let mut tracker = left(O::PerformanceManual, Preset::Performance);
        assert_eq!(decide(&mut tracker, O::PerformanceManual), None);
        assert_eq!(decide(&mut tracker, O::BatterySaverAutomatic), None);
        // Manual fans under that preset are another program's.
        assert_eq!(
            decide(&mut tracker, O::BatterySaverManual),
            Some(Exclusion::External)
        );
        let mut tracker = left(O::PerformanceManual, Preset::Performance);
        tracker.own_performance(Destination::Preset(Preset::Silent));
        tracker.own_fans(false);
        assert_eq!(
            decide(&mut tracker, O::BatterySaverAutomatic),
            Some(Exclusion::External)
        );
    }

    /// The readings before an entry's first setter say nothing about its
    /// HyperBoost. One after it that shows another mode is held against it,
    /// also when the entry is confirmed later, and against no later entry.
    #[cfg(feature = "service-hyperboost-v1")]
    #[test]
    fn a_reading_since_the_entrys_setter_is_held_against_it() {
        let mut tracker = baselined(O::BalancedAutomatic);
        for entry in ["first", "second"] {
            tracker.observe(O::PerformanceAutomatic);
            tracker.submit_entry(entry);
            assert!(!tracker.left_since_submission(entry), "{entry}");
            tracker.contradict_hyperboost(O::HyperBoostObserved);
            assert!(!tracker.left_since_submission(entry), "{entry}");
            tracker.confirm_entry(entry);
            assert!(!tracker.left_entry(entry), "{entry}");
        }
        tracker.submit_entry("third");
        tracker.contradict_hyperboost(O::BalancedAutomatic);
        assert!(tracker.left_since_submission("third"));
        assert!(!tracker.left_since_submission("second"));
        // The entry the journal still names is over too.
        assert!(tracker.left_entry("second"));
        tracker.confirm_entry("third");
        tracker.own_performance_read(O::HyperBoostObserved, Destination::HyperBoost);
        assert!(tracker.left_entry("third") && tracker.left_hyperboost());
        // Its request once more is another entry.
        for contradicted in [false, true] {
            tracker.submit_entry("third");
            assert!(!tracker.left_since_submission("third"));
            if contradicted {
                tracker.contradict_hyperboost(O::BalancedAutomatic);
            }
            tracker.confirm_entry("third");
            assert_eq!(tracker.left_entry("third"), contradicted);
        }
    }

    /// An exit that finds firmware on a Custom pair RZ09-0581 does not offer
    /// does not take it as OpenBlade's own, so the change stays external.
    #[cfg(feature = "service-hyperboost-v1")]
    #[test]
    fn an_exit_reading_of_an_unoffered_custom_pair_is_not_owned() {
        for (cpu, gpu) in [
            (StoredCustomLevel::High, StoredCustomLevel::High),
            (StoredCustomLevel::Boost, StoredCustomLevel::Low),
            (
                StoredCustomLevel::SynapseCpuOverclock,
                StoredCustomLevel::High,
            ),
        ] {
            let mut tracker = baselined(O::BalancedAutomatic);
            tracker.own_performance(Destination::HyperBoost);
            tracker.observe(O::HyperBoostObserved);
            tracker.own_reading(O::Custom {
                manual: false,
                levels: ReadCustomLevels::rz09_0581(cpu, gpu),
            });
            assert_eq!(tracker.external(), [PERFORMANCE], "{cpu:?} {gpu:?}");
            assert!(tracker.left_hyperboost());
        }
    }

    /// A reading ends the entry the journal named when it was taken, and no
    /// other: neither one confirmed later, its baseline included, nor one the
    /// journal names while a later one is being confirmed.
    #[cfg(feature = "service-hyperboost-v1")]
    #[test]
    fn a_reading_ends_only_the_entry_it_was_taken_under() {
        let mut tracker = Tracker::default();
        assert!(!tracker.left_hyperboost() && !tracker.left_entry("found"));
        // The entry found at the start, whichever it is.
        tracker.observe(O::BalancedAutomatic);
        assert!(tracker.left_hyperboost() && tracker.left_entry("found"));
        for (entry, earlier) in [("first", "found"), ("second", "first")] {
            tracker.confirm_entry(entry);
            assert!(!tracker.left_hyperboost(), "{entry}");
            assert!(!tracker.left_entry(entry) && !tracker.left_entry(earlier));
            tracker.observe(O::HyperBoostObserved);
            assert!(!tracker.left_entry(entry), "{entry}");
            tracker.observe(O::PerformanceAutomatic);
            assert!(tracker.left_hyperboost() && tracker.left_entry(entry));
            assert!(!tracker.left_entry(earlier), "{entry}");
            // Its own caller hears of the entry later, and it stays ended.
            tracker.own_performance(Destination::HyperBoost);
            assert!(tracker.left_entry(entry), "{entry}");
        }
    }

    #[test]
    fn an_unknown_reading_is_no_evidence() {
        let mut tracker = baselined(O::BalancedAutomatic);
        // Maximum fans report no preset; HyperBoost reports neither.
        tracker.observe(O::FixedMaximum);
        assert_eq!(tracker.external(), [FANS]);
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.observe(O::HyperBoostObserved);
        tracker.observe(O::BalancedAutomatic);
        assert!(tracker.external().is_empty());
    }

    #[test]
    fn custom_levels_are_compared_while_custom_is_read() {
        let custom = |gpu| O::Custom {
            manual: false,
            levels: ReadCustomLevels::Offered(CustomPerformanceLevels { cpu: Low, gpu }),
        };
        let mut tracker = baselined(custom(Low));
        tracker.observe(custom(Medium));
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // Levels that were not read are no performance evidence.
        let mut tracker = baselined(custom(Low));
        tracker.observe(O::Custom {
            manual: true,
            levels: ReadCustomLevels::Unread,
        });
        tracker.observe(custom(Low));
        assert_eq!(tracker.external(), [FANS]);
        // Moving to, between or from pairs the model does not offer is a
        // change (managed `CustomLevelsDiffer`); reading one again is not.
        let stored = |cpu, gpu| O::Custom {
            manual: false,
            levels: ReadCustomLevels::rz09_0581(cpu, gpu),
        };
        let high = stored(StoredCustomLevel::High, StoredCustomLevel::High);
        let boost = stored(StoredCustomLevel::Boost, StoredCustomLevel::High);
        for (from, to) in [(custom(Low), high), (high, boost), (boost, custom(Low))] {
            let mut tracker = baselined(from);
            tracker.observe(from);
            assert!(tracker.external().is_empty(), "{from:?}");
            tracker.observe(to);
            assert_eq!(tracker.external(), [PERFORMANCE], "{from:?} {to:?}");
        }
        // It is no destination, so OpenBlade never takes it as its own.
        assert!(!matches(high, Destination::custom(1, 0, false).unwrap()));
        assert_eq!(destination(high), None);
        let medium = Destination::Custom(CustomPerformanceLevels {
            cpu: Low,
            gpu: Medium,
        });
        assert!(matches(custom(Medium), medium));
        assert!(!matches(custom(Low), medium));
        assert!(!matches(O::BalancedAutomatic, medium));
        // An own Custom write is the baseline with its levels.
        let mut tracker = baselined(custom(Low));
        tracker.own_performance(medium);
        tracker.observe(custom(Medium));
        assert!(tracker.external().is_empty());
        tracker.observe(custom(Low));
        assert_eq!(tracker.external(), [PERFORMANCE]);
    }

    #[test]
    fn an_own_confirmation_is_the_baseline_and_clears_its_subsystem_only() {
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.observe(O::SilentManual);
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
        tracker.own_performance(Destination::Preset(Preset::Performance));
        assert_eq!(tracker.external(), [FANS]);
        // Its readback is no change.
        tracker.observe(O::PerformanceManual);
        assert_eq!(tracker.external(), [FANS]);
        tracker.own_fans(false);
        assert!(tracker.external().is_empty());
        tracker.observe(O::PerformanceAutomatic);
        assert!(tracker.external().is_empty());
        tracker.observe(O::PerformanceManual);
        assert_eq!(tracker.external(), [FANS]);
        // A fan readback is observed and its fans are OpenBlade's own.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.own_fans_read(O::PerformanceManual);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        assert_eq!(tracker.own.manual, Some(true));
        tracker.own_fans_read(O::HyperBoostObserved);
        assert_eq!(tracker.own.manual, Some(true));
        assert_eq!(tracker.manual, Some(true));
    }

    #[test]
    fn the_next_reading_settles_a_possible_submission() {
        let performance = Destination::Preset(Preset::Performance);
        // It landed: OpenBlade's own write, not drift, even over a latch.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.observe(O::SilentAutomatic);
        tracker.submitted(performance);
        tracker.observe(O::PerformanceAutomatic);
        assert!(tracker.external().is_empty());
        assert_eq!(tracker.own.performance, Some(performance));
        // It did not land: the reading is compared as usual and settles it,
        // so a later change to that destination is drift.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.submitted(performance);
        tracker.observe(O::SilentAutomatic);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        assert_eq!(tracker.own.performance, None);
        tracker.observe(O::PerformanceAutomatic);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // A reading without a preset or a fan mode leaves it pending.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.submitted(performance);
        tracker.observe(O::HyperBoostObserved);
        tracker.observe(O::PerformanceAutomatic);
        assert!(tracker.external().is_empty());
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.submitted_fans(true, None);
        tracker.observe(O::HyperBoostObserved);
        tracker.observe(O::SilentManual);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        assert_eq!(tracker.own.manual, Some(true));
        // A fan write that did not land settles nothing of OpenBlade's: the
        // manual fans read instead are no own state, so a reconciliation
        // toward Automatic fans compares them as a change.
        let mut tracker = baselined(O::PerformanceAutomatic);
        tracker.submitted_fans(false, None);
        tracker.observe(O::PerformanceManual);
        assert_eq!(tracker.own.manual, None);
        assert_eq!(tracker.submitted.manual, None);
        assert_eq!(
            tracker.decide(
                O::PerformanceManual,
                desired(Preset::Performance, Fans::Automatic),
                Mode::WithPrior,
                false,
                Instant::now()
            ),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [FANS]);
        // A fan write and the destination its return to Automatic carries.
        let mut tracker = baselined(O::PerformanceManual);
        tracker.submitted_fans(false, Some(Destination::Preset(Preset::Balanced)));
        tracker.observe(O::BalancedAutomatic);
        assert!(tracker.external().is_empty());
        let mut tracker = baselined(O::PerformanceManual);
        tracker.submitted_fans(false, Some(Destination::Preset(Preset::Balanced)));
        tracker.observe(O::SilentManual);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        tracker.observe(O::BalancedAutomatic);
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
        // A performance pair written from manual fans returns them to
        // Automatic: its readback is OpenBlade's own for both subsystems.
        // From Automatic fans it expects the destination alone.
        let mut tracker = baselined(O::SilentManual);
        tracker.submitted_from(performance, Some(O::SilentManual));
        tracker.observe(O::PerformanceAutomatic);
        assert!(tracker.external().is_empty());
        assert_eq!(tracker.own.manual, Some(false));
        let mut tracker = baselined(O::SilentAutomatic);
        tracker.submitted_from(performance, Some(O::SilentAutomatic));
        assert_eq!(tracker.submitted.manual, None);
        let mut tracker = baselined(O::SilentAutomatic);
        tracker.submitted_from(performance, None);
        assert_eq!(tracker.submitted.manual, None);
        assert_eq!(tracker.submitted.performance, Some(performance));
        // An own confirmation settles it.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.submitted_fans(true, Some(performance));
        tracker.own_performance(Destination::Preset(Preset::Silent));
        tracker.own_fans(false);
        tracker.observe(O::PerformanceManual);
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
    }

    #[test]
    fn fan_intent_without_a_native_recipe_is_unplanned() {
        let balanced = Some(Destination::Preset(Preset::Balanced));
        let performance = Some(Destination::Preset(Preset::Performance));
        assert_eq!(Fans::of(FanMode::AUTOMATIC, 1, None), Fans::Automatic);
        assert_eq!(Fans::of(FanMode::FIXED, 0, balanced), Fans::Manual);
        assert_eq!(Fans::of(FanMode::MAXIMUM, 2, performance), Fans::Manual);
        assert_eq!(
            Fans::of(FanMode::FIXED, UNCLASSIFIED_EXTERNAL, performance),
            Fans::Manual
        );
        let silent = Some(Destination::Preset(Preset::Silent));
        for power in [0, 2, UNCLASSIFIED_EXTERNAL] {
            assert_eq!(Fans::of(FanMode::FIXED, power, silent), Fans::Manual);
            assert_eq!(Fans::of(FanMode::MAXIMUM, power, silent), Fans::Manual);
        }
        // The battery selectors are kept on battery and classified external
        // power.
        let battery_saver = Some(Destination::Preset(Preset::BatterySaver));
        let battery_balanced = Some(Destination::Preset(Preset::BatteryBalanced));
        for (mode, power) in [
            (FanMode::FIXED, 1),
            (FanMode::MAXIMUM, 1),
            (FanMode::FIXED, 0),
        ] {
            assert_eq!(Fans::of(mode, power, battery_saver), Fans::Manual);
            assert_eq!(Fans::of(mode, power, battery_balanced), Fans::Manual);
        }
        // ManualCurve has a native recipe with the curve loop (`service-fan-curve-v1`),
        // on the same external classes and destinations as Fixed.
        let curve = if cfg!(feature = "service-fan-curve-v1") {
            Fans::Manual
        } else {
            Fans::Unplanned
        };
        assert_eq!(Fans::of(FanMode::MANUAL_CURVE, 0, balanced), curve);
        assert_eq!(Fans::of(FanMode::MANUAL_CURVE, 2, performance), curve);
        assert_eq!(Fans::of(FanMode::MANUAL_CURVE, 0, silent), curve);
        assert_eq!(
            Fans::of(FanMode::MANUAL_CURVE, UNCLASSIFIED_EXTERNAL, balanced),
            curve
        );
        let custom = Some(Destination::Custom(CustomPerformanceLevels {
            cpu: Low,
            gpu: Low,
        }));
        for (mode, power, destination) in [
            (FanMode::MANUAL_CURVE, 1, balanced),
            (FanMode::STOP, 0, balanced),
            (FanMode::FIXED, 1, performance),
            (FanMode::FIXED, UNCLASSIFIED_EXTERNAL, battery_saver),
            (FanMode::MANUAL_CURVE, 1, battery_saver),
            (FanMode::FIXED, 1, silent),
            (FanMode::MANUAL_CURVE, 1, silent),
            (FanMode::FIXED, 0, custom),
            (FanMode::MANUAL_CURVE, 0, custom),
            (FanMode::FIXED, 0, None),
        ] {
            assert_eq!(
                Fans::of(mode, power, destination),
                Fans::Unplanned,
                "{mode:?} {power} {destination:?}"
            );
        }
        // Projected onto Automatic fans only.
        assert!(Fans::Unplanned.shown_by(false));
        assert!(!Fans::Unplanned.shown_by(true));
        assert!(Fans::Manual.shown_by(true));
        assert!(!Fans::Manual.shown_by(false));
        assert!(Fans::Automatic.shown_by(false));
        assert!(!Fans::Automatic.shown_by(true));
    }

    #[test]
    fn a_reconciliation_compares_the_new_intent_and_own_confirmed_state() {
        let now = Instant::now();
        let next = desired(Preset::BatterySaver, Fans::Automatic);
        // OpenBlade's own confirmed preset is not drift.
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        assert_eq!(
            tracker.decide(O::PerformanceAutomatic, next, Mode::WithPrior, false, now),
            None
        );
        // A reading of neither excludes both.
        assert_eq!(
            tracker.decide(O::SilentAutomatic, next, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // Showing the new intent clears it and makes it OpenBlade's own.
        assert_eq!(
            tracker.decide(O::BatterySaverAutomatic, next, Mode::WithPrior, false, now),
            None
        );
        assert_eq!(tracker.own.performance, next.performance);
        // Fans alone exclude both.
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        assert_eq!(
            tracker.decide(O::PerformanceManual, next, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [FANS]);
        // Own manual fans are OpenBlade's own too.
        let mut tracker = owned(O::PerformanceManual, Preset::Performance);
        assert_eq!(
            tracker.decide(O::PerformanceManual, next, Mode::WithPrior, false, now),
            None
        );
    }

    #[test]
    fn without_own_state_only_the_new_intent_is_compared() {
        let now = Instant::now();
        let next = desired(Preset::Performance, Fans::Automatic);
        let mut tracker = baselined(O::BalancedAutomatic);
        assert_eq!(
            tracker.decide(O::BalancedAutomatic, next, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [PERFORMANCE]);
        let mut tracker = baselined(O::PerformanceAutomatic);
        assert_eq!(
            tracker.decide(O::PerformanceAutomatic, next, Mode::WithPrior, false, now),
            None
        );
        assert_eq!(tracker.own.performance, next.performance);
        assert_eq!(tracker.own.manual, Some(false));
        // An intent native cannot resolve compares nothing: the latch stays
        // as observed, and OpenBlade's own state still counts.
        let unresolved = Desired {
            performance: None,
            fans: Fans::Automatic,
            gpu: None,
        };
        let mut tracker = baselined(O::BalancedAutomatic);
        assert_eq!(
            tracker.decide(
                O::BalancedAutomatic,
                unresolved,
                Mode::WithPrior,
                false,
                now
            ),
            None
        );
        tracker.observe(O::SilentAutomatic);
        assert_eq!(
            tracker.decide(O::SilentAutomatic, unresolved, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        let mut tracker = owned(O::BalancedAutomatic, Preset::Balanced);
        assert_eq!(
            tracker.decide(O::SilentAutomatic, unresolved, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        assert_eq!(
            tracker.decide(
                O::BalancedAutomatic,
                unresolved,
                Mode::WithPrior,
                false,
                now
            ),
            None
        );
    }

    #[test]
    fn an_unplanned_fan_intent_is_no_change_on_automatic_fans_and_blocks_on_manual_ones() {
        let now = Instant::now();
        let silent = desired(Preset::Silent, Fans::Unplanned);
        // Automatic firmware fans under a saved fan intent native cannot apply
        // are projected, so they are OpenBlade's own Automatic fans.
        let mut tracker = baselined(O::SilentAutomatic);
        assert_eq!(
            tracker.decide(O::SilentAutomatic, silent, Mode::Overwrite, false, now),
            None
        );
        assert_eq!(tracker.own.manual, Some(false));
        // The next intent, which native can apply, compares with them.
        let game = desired(Preset::Performance, Fans::Manual);
        assert_eq!(
            tracker.decide(O::SilentAutomatic, game, Mode::WithPrior, false, now),
            None
        );
        // Manual fans set outside OpenBlade are not projected and are not
        // OpenBlade's own Automatic fans.
        let mut tracker = owned(O::SilentAutomatic, Preset::Silent);
        tracker.observe(O::SilentManual);
        assert_eq!(
            tracker.decide(O::SilentManual, silent, Mode::WithPrior, false, now),
            Some(Exclusion::External)
        );
        assert_eq!(tracker.external(), [FANS]);
        assert_eq!(
            tracker.decide(
                O::SilentManual,
                desired(Preset::Silent, Fans::Automatic),
                Mode::WithPrior,
                false,
                now
            ),
            Some(Exclusion::External)
        );
    }

    #[test]
    fn hyperboost_excludes_both_and_activation_overwrites_drift() {
        let now = Instant::now();
        let next = desired(Preset::Balanced, Fans::Automatic);
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        for mode in [Mode::WithPrior, Mode::Overwrite] {
            assert_eq!(
                tracker.decide(O::HyperBoostObserved, next, mode, false, now),
                Some(Exclusion::HyperBoost)
            );
        }
        // The overwrite keeps the latches its reading does not show, until
        // its own readbacks clear them, and sets none.
        let mut tracker = baselined(O::PerformanceAutomatic);
        tracker.observe(O::SilentManual);
        assert_eq!(
            tracker.decide(O::SilentManual, next, Mode::Overwrite, false, now),
            None
        );
        assert_eq!(tracker.external(), [PERFORMANCE, FANS]);
        tracker.own_performance(Destination::Preset(Preset::Balanced));
        tracker.own_fans(false);
        assert!(tracker.external().is_empty());
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        assert_eq!(
            tracker.decide(O::SilentAutomatic, next, Mode::Overwrite, false, now),
            None
        );
        // Observed, not compared: the latch is the reading's own change.
        assert_eq!(tracker.external(), [PERFORMANCE]);
        let mut tracker = Tracker::default();
        assert_eq!(
            tracker.decide(O::SilentManual, next, Mode::Overwrite, false, now),
            None
        );
        assert!(tracker.external().is_empty());
        // A reading that shows the intent clears its latch.
        let mut tracker = baselined(O::PerformanceAutomatic);
        assert_eq!(
            tracker.decide(O::BalancedAutomatic, next, Mode::Overwrite, false, now),
            None
        );
        assert!(tracker.external().is_empty());
        assert_eq!(tracker.own.performance, next.performance);
    }

    #[test]
    fn an_overwrite_without_a_destination_owns_the_preset_it_leaves() {
        let now = Instant::now();
        let unresolved = Desired {
            performance: None,
            fans: Fans::Automatic,
            gpu: None,
        };
        let battery = desired(Preset::BatterySaver, Fans::Automatic);
        // A latch the overwrite accepted is cleared with the preset it left,
        // which a later intent then compares as OpenBlade's own.
        let mut tracker = baselined(O::BalancedAutomatic);
        tracker.observe(O::PerformanceAutomatic);
        assert_eq!(
            tracker.decide(
                O::PerformanceAutomatic,
                unresolved,
                Mode::Overwrite,
                false,
                now
            ),
            None
        );
        assert!(tracker.external().is_empty());
        assert_eq!(
            tracker.own.performance,
            Some(Destination::Preset(Preset::Performance))
        );
        assert_eq!(
            tracker.decide(
                O::PerformanceAutomatic,
                battery,
                Mode::WithPrior,
                false,
                now
            ),
            None
        );
        // Custom is owned with the levels it read; Custom without readable
        // levels, or a reading without a preset, owns nothing.
        let levels = CustomPerformanceLevels {
            cpu: Low,
            gpu: Medium,
        };
        let custom = O::Custom {
            manual: false,
            levels: ReadCustomLevels::Offered(levels),
        };
        let mut tracker = Tracker::default();
        tracker.decide(custom, unresolved, Mode::Overwrite, false, now);
        assert_eq!(tracker.own.performance, Some(Destination::Custom(levels)));
        for reading in [
            O::Custom {
                manual: true,
                levels: ReadCustomLevels::Unread,
            },
            O::FixedMaximum,
        ] {
            let mut tracker = Tracker::default();
            tracker.decide(reading, unresolved, Mode::Overwrite, false, now);
            assert_eq!(tracker.own.performance, None, "{reading:?}");
        }
        // A comparison with prior state adopts nothing: the reading is no
        // evidence there.
        let mut tracker = baselined(O::PerformanceAutomatic);
        tracker.decide(
            O::PerformanceAutomatic,
            unresolved,
            Mode::WithPrior,
            false,
            now,
        );
        assert_eq!(tracker.own.performance, None);
        // An overwrite with a destination owns only what shows it.
        let mut tracker = baselined(O::PerformanceAutomatic);
        tracker.decide(
            O::PerformanceAutomatic,
            battery,
            Mode::Overwrite,
            false,
            now,
        );
        assert_eq!(tracker.own.performance, None);
    }

    #[test]
    fn a_resume_hold_clears_when_the_destination_is_read_within_the_window() {
        let now = Instant::now();
        let next = desired(Preset::BatterySaver, Fans::Automatic);
        let held = || {
            let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
            assert_eq!(
                tracker.decide(
                    O::BatteryBalancedAutomatic,
                    next,
                    Mode::WithPrior,
                    true,
                    now
                ),
                Some(Exclusion::External)
            );
            assert!(tracker.hold.is_some());
            tracker
        };
        let mut tracker = held();
        tracker.settle(O::BatteryBalancedAutomatic, now);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        assert!(tracker.hold.is_some());
        tracker.settle(O::BatterySaverAutomatic, now + RESUME_WINDOW / 2);
        assert!(tracker.external().is_empty());
        assert!(tracker.hold.is_none());
        assert_eq!(tracker.own.performance, next.performance);
        // Past the window the hold is dropped and the latch stays.
        let mut tracker = held();
        tracker.settle(O::BatterySaverAutomatic, now + RESUME_WINDOW);
        assert!(tracker.hold.is_none());
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // A new intent drops it at its reconciliation.
        let mut tracker = held();
        let other = desired(Preset::BatteryBalanced, Fans::Automatic);
        tracker.decide(O::BatterySaverAutomatic, other, Mode::WithPrior, false, now);
        assert!(tracker.hold.is_none());
        tracker.settle(O::BatterySaverAutomatic, now);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // The same intent keeps it.
        let mut tracker = held();
        tracker.decide(
            O::BatteryBalancedAutomatic,
            next,
            Mode::WithPrior,
            false,
            now,
        );
        assert!(tracker.hold.is_some());
        // OpenBlade's own performance write and `drop_hold` end it.
        let mut tracker = held();
        tracker.own_performance(Destination::Preset(Preset::Balanced));
        assert!(tracker.hold.is_none());
        let mut tracker = held();
        tracker.drop_hold();
        assert!(tracker.hold.is_none());
        tracker.settle(O::BatterySaverAutomatic, now);
        assert_eq!(tracker.external(), [PERFORMANCE]);
        // A performance change no longer recorded drops it.
        let mut tracker = held();
        tracker.performance = false;
        tracker.settle(O::BatteryBalancedAutomatic, now);
        assert!(tracker.hold.is_none());
        // Without the resume, with drift already recorded, or with nothing of
        // OpenBlade's own confirmed, nothing is held.
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        tracker.decide(
            O::BatteryBalancedAutomatic,
            next,
            Mode::WithPrior,
            false,
            now,
        );
        assert!(tracker.hold.is_none());
        let mut tracker = owned(O::PerformanceAutomatic, Preset::Performance);
        tracker.observe(O::SilentAutomatic);
        tracker.decide(
            O::BatteryBalancedAutomatic,
            next,
            Mode::WithPrior,
            true,
            now,
        );
        assert!(tracker.hold.is_none());
        let mut tracker = baselined(O::PerformanceAutomatic);
        tracker.decide(
            O::BatteryBalancedAutomatic,
            next,
            Mode::WithPrior,
            true,
            now,
        );
        assert!(tracker.hold.is_none());
        assert_eq!(tracker.external(), [PERFORMANCE]);
    }

    #[test]
    fn a_transition_decides_once_for_both_steps_on_its_own_clock() {
        let tracker = Arc::new(Mutex::new(owned(
            O::PerformanceAutomatic,
            Preset::Performance,
        )));
        let start = Instant::now() - std::time::Duration::from_secs(5);
        let transition = Transition::new(tracker.clone(), Mode::WithPrior, true, start);
        let next = desired(Preset::Balanced, Fans::Automatic);
        assert_eq!(transition.exclusion(), None);
        assert!(!transition.compared());
        assert_eq!(
            transition
                .decide(O::SilentAutomatic, next, &|| Ok(Observed::NoOffsets))
                .unwrap(),
            Some(Exclusion::External)
        );
        // The second step's reading follows the first step's own write.
        assert_eq!(
            transition
                .decide(O::BalancedAutomatic, next, &|| Ok(Observed::NoOffsets))
                .unwrap(),
            Some(Exclusion::External)
        );
        assert_eq!(transition.exclusion(), Some(Exclusion::External));
        assert!(transition.compared());
        // An observed HyperBoost compares nothing; any other decision does.
        for (reading, compared) in [(O::HyperBoostObserved, false), (O::BalancedAutomatic, true)] {
            let decision = Transition::new(
                Arc::new(Mutex::new(Tracker::default())),
                Mode::Overwrite,
                false,
                start,
            );
            decision
                .decide(reading, next, &|| Ok(Observed::NoOffsets))
                .unwrap();
            assert_eq!(decision.compared(), compared, "{reading:?}");
        }
        // The hold is stamped from the reconciliation's start.
        let mut tracker = tracker.lock().unwrap();
        assert_eq!(tracker.hold.unwrap().expires, start + RESUME_WINDOW);
        tracker.settle(O::BalancedAutomatic, start + RESUME_WINDOW);
        assert_eq!(tracker.external(), [PERFORMANCE]);
    }

    const OURS: GpuClockOffsets = GpuClockOffsets {
        core_megahertz: 125,
        memory_megahertz: 500,
    };
    const NEXT: GpuClockOffsets = GpuClockOffsets {
        core_megahertz: 50,
        memory_megahertz: 100,
    };
    const THEIRS: GpuClockOffsets = GpuClockOffsets {
        core_megahertz: 10,
        memory_megahertz: 20,
    };
    fn with_gpu(own: Option<GpuClockOffsets>, next: Option<GpuClockOffsets>) -> (Tracker, Desired) {
        let mut tracker = owned(O::BalancedAutomatic, Preset::Balanced);
        tracker.own_gpu(own);
        (
            tracker,
            Desired {
                gpu: next,
                ..desired(Preset::Balanced, Fans::Automatic)
            },
        )
    }

    /// Offsets another tool changed pause a reconciliation that preserves
    /// drift, though the reading shows the intent: they match neither what
    /// OpenBlade manages nor the new intent. One that overwrites drift, one
    /// with nothing of OpenBlade's own or no tuning to apply, and a reading
    /// that already compared something external do not look at them.
    #[test]
    fn offsets_changed_outside_pause_a_reconciliation_that_preserves_drift() {
        for (mode, own, next, seen, expected, asked) in [
            (
                Mode::WithPrior,
                Some(OURS),
                Some(NEXT),
                Observed::Offsets(THEIRS),
                Some(Exclusion::External),
                true,
            ),
            // Either tuning's own offsets are OpenBlade's.
            (
                Mode::WithPrior,
                Some(OURS),
                Some(NEXT),
                Observed::Offsets(OURS),
                None,
                true,
            ),
            (
                Mode::WithPrior,
                Some(OURS),
                Some(NEXT),
                Observed::Offsets(NEXT),
                None,
                true,
            ),
            // Offsets nothing showed are no evidence.
            (
                Mode::WithPrior,
                Some(OURS),
                Some(NEXT),
                Observed::NoOffsets,
                None,
                true,
            ),
            (
                Mode::Overwrite,
                Some(OURS),
                Some(NEXT),
                Observed::Offsets(THEIRS),
                None,
                false,
            ),
            (
                Mode::WithPrior,
                None,
                Some(NEXT),
                Observed::Offsets(THEIRS),
                None,
                false,
            ),
            (
                Mode::WithPrior,
                Some(OURS),
                None,
                Observed::Offsets(THEIRS),
                None,
                false,
            ),
        ] {
            let (tracker, next) = with_gpu(own, next);
            let tracker = Arc::new(Mutex::new(tracker));
            let transition = Transition::new(tracker.clone(), mode, false, Instant::now());
            let looked = std::cell::Cell::new(false);
            let decision = transition
                .decide(O::BalancedAutomatic, next, &|| {
                    looked.set(true);
                    Ok(seen)
                })
                .unwrap();
            let case = format!("{mode:?} {own:?} {next:?} {seen:?}");
            assert_eq!(decision, expected, "{case}");
            assert_eq!(looked.get(), asked, "{case}");
            assert_eq!(
                tracker.lock().unwrap().external(),
                if expected.is_some() {
                    vec![PERFORMANCE]
                } else {
                    vec![]
                },
                "{case}"
            );
        }
        // A reading that already compared a preset outside OpenBlade decides
        // without looking.
        let tracker = Arc::new(Mutex::new(owned(
            O::PerformanceAutomatic,
            Preset::Performance,
        )));
        let transition = Transition::new(tracker, Mode::WithPrior, false, Instant::now());
        assert_eq!(
            transition
                .decide(
                    O::SilentAutomatic,
                    desired(Preset::Balanced, Fans::Automatic),
                    &|| panic!("observed")
                )
                .unwrap(),
            Some(Exclusion::External)
        );
    }

    /// The pause lasts as long as the offsets match neither tuning: what they
    /// are compared with is OpenBlade's own confirmed offsets, so no read of
    /// the driver replaces it (managed compares the prior desired tuning). It
    /// ends when the offsets match again, at an overwrite, or once OpenBlade
    /// relinquishes them.
    #[test]
    fn the_offset_pause_lasts_until_the_offsets_match_again_or_are_overwritten() {
        let (tracker, next) = with_gpu(Some(OURS), Some(NEXT));
        let tracker = Arc::new(Mutex::new(tracker));
        let decide = |mode, seen| {
            Transition::new(tracker.clone(), mode, false, Instant::now())
                .decide(O::BalancedAutomatic, next, &|| Ok(seen))
                .unwrap()
        };
        let outside = Observed::Offsets(THEIRS);
        for _ in 0..3 {
            assert_eq!(decide(Mode::WithPrior, outside), Some(Exclusion::External));
            assert_eq!(tracker.lock().unwrap().external(), [PERFORMANCE]);
        }
        // Offsets nothing read are managed's matching ones: the pause ends.
        assert_eq!(decide(Mode::WithPrior, Observed::NoOffsets), None);
        assert_eq!(decide(Mode::WithPrior, outside), Some(Exclusion::External));
        // An overwrite applies over the drift: it decides nothing itself, and
        // the GPU half it settles clears the flag.
        assert_eq!(decide(Mode::Overwrite, outside), None);
        tracker.lock().unwrap().own_gpu(Some(OURS));
        assert!(tracker.lock().unwrap().external().is_empty());
        // The offsets matching again end it; relinquishing ends the comparison.
        assert_eq!(decide(Mode::WithPrior, outside), Some(Exclusion::External));
        assert_eq!(decide(Mode::WithPrior, Observed::Offsets(OURS)), None);
        assert_eq!(decide(Mode::WithPrior, outside), Some(Exclusion::External));
        tracker.lock().unwrap().own_gpu(None);
        assert_eq!(decide(Mode::WithPrior, outside), None);
    }

    /// The first reconciliation after a resume compares the offsets as any
    /// other does: a resume withdraws the lane's own confirmation, not what
    /// OpenBlade last confirmed.
    #[test]
    fn a_resume_does_not_clear_what_the_offsets_are_compared_with() {
        let (tracker, next) = with_gpu(Some(OURS), Some(NEXT));
        let tracker = Arc::new(Mutex::new(tracker));
        for resume in [false, true] {
            let transition =
                Transition::new(tracker.clone(), Mode::WithPrior, resume, Instant::now());
            assert_eq!(
                transition
                    .decide(O::BalancedAutomatic, next, &|| Ok(Observed::Offsets(
                        THEIRS
                    )))
                    .unwrap(),
                Some(Exclusion::External),
                "{resume}"
            );
        }
    }

    /// A lane that could not look at offsets the reconciliation compares gives
    /// no verdict, and no step may write on one that is not there: the single
    /// decision refuses both steps behind the thermal fence, and marks
    /// nothing, so a later reconciliation looks afresh.
    #[test]
    fn a_lane_that_could_not_look_refuses_both_steps_behind_one_decision() {
        let (tracker, next) = with_gpu(Some(OURS), Some(NEXT));
        let tracker = Arc::new(Mutex::new(tracker));
        let transition = Transition::new(tracker.clone(), Mode::WithPrior, false, Instant::now());
        let asked = std::cell::Cell::new(0);
        for _ in 0..2 {
            let decision = transition
                .decide(O::BalancedAutomatic, next, &|| {
                    asked.set(asked.get() + 1);
                    Ok(Observed::Blind)
                })
                .unwrap();
            assert_eq!(decision, Some(Exclusion::Unobserved));
        }
        assert_eq!(asked.get(), 1);
        assert_eq!(
            Exclusion::Unobserved.message("Fans"),
            super::super::thermal_mutation::PENDING_OTHER
        );
        assert!(tracker.lock().unwrap().external().is_empty());
        let later = Transition::new(tracker.clone(), Mode::WithPrior, false, Instant::now());
        assert_eq!(
            later
                .decide(O::BalancedAutomatic, next, &|| Ok(Observed::Offsets(OURS)))
                .unwrap(),
            None
        );
    }

    /// A GPU half a step dropped at its bound may have landed
    /// (`submitted_gpu`): offsets that show its target are OpenBlade's own, as
    /// a preset setter's are, and become what OpenBlade manages; offsets that
    /// show anything else, before or after, are another tool's.
    #[test]
    fn offsets_a_dropped_half_may_have_left_are_openblades_own() {
        let decide = |tracker: &Arc<Mutex<Tracker>>, next, seen| {
            Transition::new(tracker.clone(), Mode::WithPrior, false, Instant::now())
                .decide(O::BalancedAutomatic, next, &|| Ok(seen))
                .unwrap()
        };
        // Relinquished, then a half toward OURS was dropped and landed.
        let (mut tracker, next) = with_gpu(None, Some(NEXT));
        tracker.submitted_gpu(OURS);
        let tracker = Arc::new(Mutex::new(tracker));
        assert_eq!(decide(&tracker, next, Observed::Offsets(OURS)), None);
        assert!(tracker.lock().unwrap().external().is_empty());
        // It is what OpenBlade manages now: another tool's change after it
        // pauses, and the settled target no longer excuses anything else.
        assert_eq!(
            decide(&tracker, next, Observed::Offsets(THEIRS)),
            Some(Exclusion::External)
        );
        assert_eq!(decide(&tracker, next, Observed::Offsets(OURS)), None);
        // Offsets that show neither the target nor the intent pause.
        let (mut tracker, next) = with_gpu(None, Some(NEXT));
        tracker.submitted_gpu(OURS);
        let tracker = Arc::new(Mutex::new(tracker));
        assert_eq!(
            decide(&tracker, next, Observed::Offsets(THEIRS)),
            Some(Exclusion::External)
        );
        // The next settled half ends the question: the target no longer
        // matches, and an unreadable driver still decides nothing.
        tracker.lock().unwrap().own_gpu(Some(NEXT));
        assert_eq!(
            decide(&tracker, next, Observed::Offsets(OURS)),
            Some(Exclusion::External)
        );
        assert_eq!(decide(&tracker, next, Observed::NoOffsets), None);
        // With nothing managed or submitted there is nothing to compare.
        let (tracker, next) = with_gpu(None, Some(NEXT));
        let tracker = Arc::new(Mutex::new(tracker));
        assert_eq!(
            Transition::new(tracker, Mode::WithPrior, false, Instant::now())
                .decide(O::BalancedAutomatic, next, &|| panic!("observed"))
                .unwrap(),
            None
        );
    }

    /// The GPU comparison keeps its own flag: a preset reading or a settled
    /// preset write, which clear the preset latch, leave it, and only the
    /// comparison or a settled GPU half (an explicit tuning included) clears
    /// it, at once.
    #[test]
    fn the_offset_flag_is_its_own() {
        let (tracker, next) = with_gpu(Some(OURS), Some(NEXT));
        let tracker = Arc::new(Mutex::new(tracker));
        let decide = |seen| {
            Transition::new(tracker.clone(), Mode::WithPrior, false, Instant::now())
                .decide(O::BalancedAutomatic, next, &|| Ok(seen))
                .unwrap()
        };
        assert_eq!(decide(Observed::Offsets(THEIRS)), Some(Exclusion::External));
        {
            let mut tracker = tracker.lock().unwrap();
            assert_eq!(tracker.external(), [PERFORMANCE]);
            assert!(!tracker.performance);
            // The preset latch's own ends do not clear it.
            tracker.own_performance(Destination::Preset(Preset::Balanced));
            tracker.observe(O::BalancedAutomatic);
            assert_eq!(tracker.external(), [PERFORMANCE]);
            // A preset change outside OpenBlade adds to it, and a settled
            // preset write ends only its own.
            tracker.observe(O::SilentAutomatic);
            tracker.own_performance(Destination::Preset(Preset::Balanced));
            assert_eq!(tracker.external(), [PERFORMANCE]);
        }
        // Offsets that match again end it by the comparison alone.
        assert_eq!(decide(Observed::Offsets(OURS)), None);
        assert!(tracker.lock().unwrap().external().is_empty());
        // A settled explicit tuning, or a relinquish, ends it at once.
        for settled in [Some(THEIRS), None] {
            assert_eq!(decide(Observed::Offsets(THEIRS)), Some(Exclusion::External));
            tracker.lock().unwrap().own_gpu(settled);
            assert!(tracker.lock().unwrap().external().is_empty(), "{settled:?}");
            tracker.lock().unwrap().own_gpu(Some(OURS));
        }
    }

    /// A resume holds writes only for a preset firmware may still settle
    /// into. GPU-only drift at a resume creates no hold (nothing is written
    /// either way), and a hold a preset change created settles on the preset
    /// alone, where managed also requires the offsets to match.
    #[test]
    fn a_resume_creates_no_hold_for_offsets_alone() {
        let now = Instant::now();
        let later = now + std::time::Duration::from_secs(1);
        let (tracker, next) = with_gpu(Some(OURS), Some(OURS));
        let tracker = Arc::new(Mutex::new(tracker));
        let decision = Transition::new(tracker.clone(), Mode::WithPrior, true, now)
            .decide(O::BalancedAutomatic, next, &|| {
                Ok(Observed::Offsets(THEIRS))
            })
            .unwrap();
        assert_eq!(decision, Some(Exclusion::External));
        {
            let mut tracker = tracker.lock().unwrap();
            assert!(tracker.hold.is_none());
            // A status reading of the destination leaves the offsets' pause.
            tracker.settle(O::BalancedAutomatic, later);
            assert_eq!(tracker.external(), [PERFORMANCE]);
        }
        // The preset changed too: a hold is created, and a reading that shows
        // the destination settles it, whatever the offsets are by then.
        let (tracker, next) = with_gpu(Some(OURS), Some(OURS));
        let tracker = Arc::new(Mutex::new(tracker));
        let decision = Transition::new(tracker.clone(), Mode::WithPrior, true, now)
            .decide(O::SilentAutomatic, next, &|| panic!("observed"))
            .unwrap();
        assert_eq!(decision, Some(Exclusion::External));
        let mut tracker = tracker.lock().unwrap();
        assert!(tracker.hold.is_some());
        tracker.settle(O::BalancedAutomatic, later);
        assert!(tracker.hold.is_none());
        assert!(tracker.external().is_empty());
    }

    #[test]
    fn only_confirmed_own_manual_fans_with_no_change_since_are_owned() {
        let mut tracker = Tracker::default();
        assert!(!tracker.owns_manual_fans());
        // A reading alone is not OpenBlade's own.
        tracker.observe(O::PerformanceManual);
        assert!(!tracker.owns_manual_fans());
        tracker.own_fans_read(O::PerformanceManual);
        assert!(tracker.owns_manual_fans());
        // A performance change keeps the fans; a fan change ends them.
        tracker.observe(O::SilentManual);
        assert!(tracker.owns_manual_fans());
        tracker.observe(O::SilentAutomatic);
        assert!(!tracker.owns_manual_fans());
        // Back to manual outside OpenBlade is still not its own.
        tracker.observe(O::SilentManual);
        assert!(!tracker.owns_manual_fans());
        // Own Automatic fans are not manual ownership.
        tracker.own_fans(false);
        assert!(!tracker.owns_manual_fans());
        tracker.own_fans(true);
        assert!(tracker.owns_manual_fans());
    }
}
