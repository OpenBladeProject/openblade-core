//! Managed `SetLightingOverrideAsync` on exact RZ09-0581, slices L1 to L3:
//! the keyboard Off and the logo modes through the reviewed brightness and
//! logo commands, and the Static and streamed effects through the
//! Service-owned matrix renderer (`LightingJob`), under the operation gate.
//! A Static renderer's keepalive runs on the origin tick
//! (`Runtime::maintain_lighting`); an animated renderer's frames run on the
//! stream task (`Runtime::run_lighting_stream`), with its clean controller
//! reading from the origin tick, in `lighting_stream.rs`.
//! `stepKeyboardBrightness` and `setLightingRefreshRate` are in
//! `lighting_controls.rs`.
//!
//! The order is managed `ExecuteScopedMutationAsync`'s (ServiceControlRuntime.cs
//! 14868-15060) for the Lighting subsystem:
//!
//! | Managed | Native reply |
//! |---|---|
//! | 14903-14919 low-power gate set: store, then `DeferLightingIntentForLowPower` (20209) | Stored, the committed message; a temporary override off Windows battery is Blocked, `LOW_POWER_TEMPORARY` (see below) |
//! | 14921-14924 `PendingWriteBlockedResult` (19255) | Blocked, `PENDING`, after a read-only resolution |
//! | 14926-14943 power resolution and unclassified adapter | Blocked, `UNCLASSIFIED_BLOCKED`, in the job (`LightingPermit::store_lighting`) |
//! | 14965-14981 store (`SetLightingOverrideCoreAsync`, 14820) | Failed, `The requested intent was rejected: ...`, in the job |
//! | 15005-15013 a clear on an unclassified adapter | Stored, `CLEARED_UNCLASSIFIED` |
//! | 15034-15053 apply, prefixed with the committed message unless Applied | see `reply` |
//! | 15213-15216 `IsKeyboardLightingDelegated`, in the apply after the store | Blocked, `DELEGATED`, before the store (stricter) |
//!
//! Stricter than managed, which stores the intent in each case and then
//! refuses only the apply:
//!
//! - A keyboard delegated to Windows Dynamic Lighting is refused before the
//!   store; managed stores and replies with the committed prefix
//!   (`a_keyboard_delegated_to_dynamic_lighting_blocks_before_any_store`).
//! - A competing controller is refused by the fresh admission before the job
//!   (`capture_intent`) and at each of its checkpoints, so nothing is stored.
//!   Managed's refresh after power resolution
//!   (`RefreshControllerPresenceAndRelinquishLightingAsync`) only observes the
//!   controller and relinquishes lighting; it stores, and the apply is refused
//!   (`refused_admission_stores_and_sends_nothing`).
//! - An unclassified adapter also needs a fresh firmware observation that
//!   HyperBoost is not engaged, which managed's Lighting arm does not ask for
//!   (`admits_unclassified`).
//! - A temporary override in low power needs Windows battery; managed stores
//!   it with no power class
//!   (`a_low_power_temporary_override_needs_windows_battery_divergence`).
//!
//! Interim divergences, each named by a test:
//!
//! - Capabilities admit Off, Static and the streamed effects, with every
//!   logo mode, and with `service-lighting-effects-v2` the host-rendered
//!   effects. Without it Reactive, Ripple and the host-input effects are
//!   stored and then refused as managed refuses an effect its capability
//!   table lacks (`deferred_effects_are_refused_by_the_table_divergence`);
//!   an effect the pinned manifest does not list is refused the same way
//!   (`a_request_for_an_effect_the_manifest_omits_sends_nothing`).
//! - Clearing the override on a classified adapter stores the clear, applies
//!   no profile lighting and replies Stored, `CLEARED_UNAPPLIED`: managed
//!   applies the profile's lighting there (ControlCoordinator.cs
//!   `ApplyLightingOutcomeAsync`), which is profile reconciliation
//!   (`a_clear_is_stored_and_says_what_waits`).
//! - Power-source transitions (`ApplyFullTransitionAsync`, 14948-14956) and
//!   profile reconciliation run no lighting step, so a request stored while
//!   the low-power gate is set is not applied after standby. Its reply is
//!   managed's committed message, Stored, instead of managed's promise to
//!   apply it (`the_low_power_store_promises_no_resume_apply_interim_divergence`).
//! - At the low-power boundary the renderer ends without a write; managed
//!   turns the keyboard Off and restores it after the resume
//!   (`low_power_retires_the_renderer_without_a_write`).
//!
//! Power is classified inside the job, under the gate and the job's own
//! admission, from Windows and the admitted 07/8C reading
//! (`Reader::lighting_power`). A classified adapter, and Windows battery,
//! admit lighting. An unclassified adapter needs managed's
//! `CanAdmitUnclassifiedExternalControl` (UnclassifiedExternalPower.cs 60-77)
//! for Lighting, from native's own fresh evidence, and the stricter
//! HyperBoost observation (`admits_unclassified`).
//!
//! An uncertain submission, or a request dropped while its job may still
//! run, latches this process (`Claim`) and ends the renderer: the next
//! request runs a read-only resolution instead of any write and replies
//! managed's pending refusal, and a complete read clears the latch. Nothing
//! is replayed.
use super::{
    Caller, Fresh, Logon, MailboxSource, Outcome, Runtime, Storage, UNCLASSIFIED_BLOCKED,
    is_fatal_admission, remember_failure, unavailable_reply, verify_retained_failure,
};
#[cfg(all(
    feature = "service-lighting-restore-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
use super::{Cleanup, CleanupScope};
use crate::{
    discovery::performance::{
        Animation, ColorMode, Effect, LightingConfirmation, LightingJob, LightingOutcome,
        LightingTarget, MatrixState, MatrixStream, ObservedPerformance, Overlay, Random,
        ReadAdmission, RefreshRate, RenderTarget, Renderer, Rgb, SystemRandom, Unwritten,
        lighting_approved, lighting_lists,
        mutation::{Permit, Settlement},
    },
    service_status::LightingOverride,
};
#[cfg(feature = "service-lighting-policy-v1")]
use openblade_domain::lighting_policy::Suppressions;
use openblade_domain::{
    automation::UNCLASSIFIED_EXTERNAL,
    profile_set::{
        ColorMode as WireColorMode, Direction, LightingDuration, LightingEffect,
        LightingParameters, LightingSettings, RgbColor,
    },
    thermal_mutation::{Destination, Progress},
};
use openblade_protocol::lighting::{LogoMode, percent_to_raw};
use std::{
    cell::{Cell, OnceCell, RefCell},
    io,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;

const STORED: u8 = 0;
const APPLIED: u8 = 1;
const FAILED: u8 = 3;

const COMMITTED: &str = "Lighting override intent was stored.";
/// A clear stored while the low-power gate is set (`store_deferred`).
#[cfg(any(
    feature = "service-profile-triggers-v1",
    feature = "service-lighting-policy-v1"
))]
const CLEARED: &str = "Lighting override was cleared.";
/// A clear on a classified adapter without the lighting policy slice, or with
/// no saved profile to take lighting from: nothing is applied.
const CLEARED_UNAPPLIED: &str =
    "Lighting override was cleared. The profile's lighting was not applied.";
/// Managed's clear on an unclassified adapter (ServiceControlRuntime.cs 15012).
const CLEARED_UNCLASSIFIED: &str =
    "Override cleared. Power-profile application waits for adapter classification.";
/// A temporary override while the low-power gate is set, off Windows battery.
#[cfg(feature = "service-profile-triggers-v1")]
const LOW_POWER_TEMPORARY: &str = "A temporary lighting override was not stored: OpenBlade does not read the power source while the laptop is entering or leaving a low-power state.";
const ALREADY: &str = "Lighting is already confirmed.";
const CONFIRMED: &str = "Lighting setting applied and confirmed by readback.";
const MISMATCH: &str = "Lighting write is indeterminate because readback did not match.";
const UNSUPPORTED: &str = "Lighting value is not supported by the verified capability table.";
const PENDING: &str =
    "Lighting was not written because OpenBlade must confirm the current laptop state first.";
/// Managed `WindowsDynamicLightingOwnsKeyboard`.
#[cfg(feature = "service-profiles-v1")]
const DELEGATED: &str = "Keyboard lighting is delegated to Windows Dynamic Lighting. OpenBlade did not write the keyboard.";
const ROLLBACK: &str =
    "The lighting change failed and the previous lighting state could not be fully restored.";
const PARTIAL: &str = "The lighting transition stopped after partial submission.";
/// Native's refusal when no saved profile or override names the lighting to
/// apply: managed always resolves its default profiles.
#[cfg(feature = "service-lighting-policy-v1")]
const UNRESOLVED_APPLY: &str =
    "The saved lighting could not be resolved; lighting was not changed.";
/// No automatic cause writes lighting while an earlier write is in doubt
/// (`Runtime::lighting_held`). It holds back a new change as well, so it does
/// not say that something was sent.
#[cfg(feature = "service-lighting-restore-v1")]
const HELD: &str = "The keyboard lighting was not changed because an earlier lighting change could not be confirmed. Set the lighting again if the keyboard does not show it.";
/// An apply that resolved the desired lighting at one power class and found
/// another when its job classified power.
#[cfg(feature = "service-lighting-policy-v1")]
const POWER_CHANGED: &str =
    "The power source changed while lighting was being applied; lighting was not changed.";
const ACTIVE_USER: &str = "The active interactive Windows user is required.";
const CUSTODY: &str = "Authenticated thermal custody is unavailable.";
const ADMISSION: &str = "Current lighting write admission is unavailable.";
const NOT_SUBMITTED: &str =
    "Current lighting write admission is unavailable; no lighting setter was submitted.";
const UNPACED: &str = "The remaining request time cannot cover this recipe at the measured device pace; no lighting setter was submitted.";
/// Managed `AppliedWithoutReadback("Lighting")`.
const RENDERED: &str =
    "Lighting command completed, but this laptop does not report the resulting state.";
const MATRIX_UNAVAILABLE: &str =
    "The keyboard matrix collection is unavailable; no lighting setter was submitted.";

/// What a lighting request leaves for status: whether intent or a reading
/// changed, and what the job leaves the confirmed lighting members.
pub(in super::super) struct Lit {
    pub(in super::super) outcome: Outcome,
    pub(in super::super) publish: bool,
    pub(in super::super) confirmation: LightingConfirmation,
}
impl Lit {
    fn refused(outcome: Outcome) -> Self {
        Self {
            outcome,
            publish: false,
            confirmation: LightingConfirmation::default(),
        }
    }

    /// What the job left the confirmed lighting members, as status carries
    /// them: brightness and the logo wire value, each `None` to keep the
    /// published one.
    #[cfg(feature = "service-lighting-policy-v1")]
    pub(in super::super) fn reading(&self) -> (Option<Option<u8>>, Option<Option<i32>>) {
        (
            self.confirmation.brightness,
            self.confirmation.logo.map(|mode| mode.map(logo_wire)),
        )
    }
}

/// Managed's suppression projection of the desired lighting
/// (`ResolveHardwareDesired`, 20331): Off with no logo mode. Managed keeps the
/// desired lighting's `ControlsKeyboardEffect` on it, which this model's
/// admission refuses, so the projection is the unflagged Off: a suppression
/// switches the keyboard off whatever the desired lighting is. The restore
/// writes the desired lighting itself and keeps the refusal for a flagged one.
fn suppressed_lighting() -> LightingSettings {
    LightingSettings::off()
}

/// Managed `Pid02E0LightingTiming.IdleKeepaliveInterval`: an owned Static
/// renderer's frame cadence.
pub(in super::super) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// The bound on one keepalive frame's job, well inside its interval.
const KEEPALIVE_BUDGET: Duration = Duration::from_secs(2);

/// What lighting this process holds between requests (`Runtime::lighting`).
/// Requests and the keepalive change it only under the operation gate. Stop
/// ends the renderer without it (`Runtime::retire_renderer`): the Service is
/// stopping, the mutation worker's stop cancels a keepalive still running,
/// and the stream is settled (`Runtime::settle_lighting_stream`).
#[derive(Default)]
pub(super) struct Session {
    /// A lighting setter or matrix report may have been submitted
    /// unconfirmed: the next request resolves it read-only. While it is set
    /// nothing owns the renderer (`latch`), so no keepalive frame goes.
    doubt: Cell<bool>,
    /// The write that ended in doubt, until `Runtime::lighting_held` or a
    /// confirmed or explicit write ends it: the one record of it, set only by
    /// `latch`. It outlives the read that clears `doubt`.
    doubted: Cell<Option<Doubt>>,
    /// The 00/86 layout byte this session read: managed reads it once per
    /// port session, before the first lit write.
    layout: Cell<Option<u8>>,
    /// The renderer this process owns: a Static one, which the origin tick
    /// keeps alive (`Runtime::maintain_lighting`), or an animated one, which
    /// the stream draws (`Runtime::stream_frame`).
    owner: RefCell<Option<Owner>>,
    /// The animated matrix stream (`MatrixStream`). Unset, as in a
    /// composition without one, refuses every animated effect as one the
    /// capability table does not admit.
    stream: OnceCell<Rc<dyn MatrixStream>>,
    /// The stream's collection may be open: an animated request opened it,
    /// or a frame did, since the lane opens it for a frame when it is not
    /// (`Runtime::stream_frame`). It stays open while an animated renderer
    /// is owned, and `close_stream` closes it.
    stream_open: Cell<bool>,
    /// The deadline of the stream frame holding the operation gate
    /// (`Runtime::stream_frame`), which the origin tick waits for.
    stream_hold: Cell<Option<Instant>>,
    /// The refresh rate the animated cadence follows (managed
    /// `LightingRefreshRate`), as the saved preferences last read it.
    rate: Cell<RefreshRate>,
    /// The raw brightness the last step set (managed
    /// `lastKnownBrightnessRaw`). Every `setLightingOverride` request and a
    /// step that set no value clear it, so the next step reads 03/83 again;
    /// keepalive and stream frames keep it.
    raw: Cell<Option<u8>>,
    /// Managed `renderPlaybackMuted`: painted on every frame written, from a
    /// request, a keepalive or the stream, so it outlives each renderer. Only the
    /// host lighting input sets it.
    overlay: Overlay,
    /// Wakes the stream loop for a new animated renderer or cadence.
    wake: tokio::sync::Notify,
    /// What the keyboard shows while OpenBlade renders it, for a cooling pad
    /// that mirrors it.
    #[cfg(feature = "service-cooling-pad-v1")]
    mirror: crate::cooling_pad::mirror::Tap,
    /// A frame the host input drew was refused or unconfirmed and ended the
    /// renderer: managed publishes `Faulted` until the next renderer or
    /// relinquish (`Session::end_faulted`).
    #[cfg(feature = "service-lighting-input-v1")]
    faulted: Cell<bool>,
    /// Managed `faultedLightingRecoveryCandidate`: the one recovery a
    /// renderer a frame known not to have been submitted ended is owed
    /// (`Runtime::recover_lighting`, Q8).
    #[cfg(feature = "service-lighting-input-v1")]
    recovery: RefCell<Option<input::Recovery>>,
    /// Managed `pendingLightingRestore` and its lifecycle flag: the restore
    /// a startup, a suspend or a request stored in low power owes
    /// (`Runtime::restore_lighting`). It is a separate member from the
    /// recovery, as managed's are, so neither replaces the other.
    #[cfg(feature = "service-lighting-restore-v1")]
    pending: RefCell<Option<restore::Pending>>,
    /// Whose saved lighting a reconciliation has applied or found
    /// (`Runtime::follow_lighting`).
    #[cfg(all(
        feature = "service-lighting-restore-v1",
        feature = "service-profile-triggers-v1"
    ))]
    started: RefCell<super::Started>,
    /// The renderer owned now was drawn by that recovery and has not yet had a
    /// frame confirmed written: a frame of it refused unsent owes none again,
    /// so a persistent refusal is not retried without bound (managed
    /// ServiceControlRuntime.cs 22748-22752). A written frame clears it.
    #[cfg(feature = "service-lighting-input-v1")]
    recovered: Cell<bool>,
    /// The renderer's ownership changed outside a request (a stream frame
    /// failed, or a recovery drew): the next origin step publishes it.
    #[cfg(feature = "service-lighting-input-v1")]
    republish: Cell<bool>,
    /// Managed's lighting suppressions (`lighting_suppression.rs`): never
    /// saved, changed only under the operation gate and published as the
    /// public `lightingSuppressions` member.
    #[cfg(feature = "service-lighting-policy-v1")]
    suppressions: Cell<Suppressions>,
    /// The Agent's last accepted Windows Dynamic Lighting observation
    /// (`lighting_advisory.rs`): never saved, and read by status alone.
    #[cfg(feature = "service-dynamic-lighting-v1")]
    advisory: RefCell<Option<advisory::Observation>>,
    /// Managed's explicit ownership, pause message and restore cadence
    /// (`lighting_restore.rs`).
    #[cfg(feature = "service-lighting-restore-v1")]
    ownership: restore::Ownership,
    /// The console display state the last tick saw, for its transitions.
    #[cfg(all(
        feature = "service-lighting-policy-v1",
        feature = "service-profile-triggers-v1"
    ))]
    display: Cell<Option<u32>>,
    /// A display transition was refused before any submission and recorded:
    /// the Service owes its write one attempt (`apply_owed_display`).
    #[cfg(feature = "service-lighting-restore-v1")]
    display_owed: Cell<bool>,
    /// A test's palette selector in place of `SystemRandom`.
    #[cfg(test)]
    random: RefCell<Option<RandomSource>>,
    /// A test's bound on one stream frame in place of `FRAME_BUDGET`.
    #[cfg(test)]
    frame_budget: Cell<Option<Duration>>,
    /// A test withholds the semantic admission from this session's
    /// requests (`approved`).
    #[cfg(test)]
    withheld: Cell<bool>,
    /// A test removes one effect name from the manifest's list
    /// (`lists`), as a manifest that omitted it would.
    #[cfg(test)]
    unlisted: Cell<Option<&'static str>>,
}

/// An owned renderer, the request whose admission its frames take, and
/// when the next keepalive frame is due.
struct Owner {
    renderer: Renderer,
    sid: String,
    session: u32,
    due: Instant,
    /// The low-power generation it was drawn under (`Runtime::lighting_boundary`).
    boundary: Option<u64>,
    /// An animated renderer's stream; `None` for Static.
    stream: Option<Stream>,
    /// The power class it was last drawn at, for a frame that ends in doubt.
    class: Option<i32>,
}

/// Where a lighting write ended in doubt, managed's pending lighting
/// confirmation (`PendingWriteConfirmationTracker`).
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "service-lighting-restore-v1"), allow(dead_code))]
struct Doubt {
    /// The Windows power generation, and the class; `None` when unknown.
    generation: Option<u64>,
    class: Option<i32>,
    /// It wrote Off, the one lighting a read confirms.
    off: bool,
}

#[path = "lighting_hosted.rs"]
mod hosted;
#[cfg(feature = "service-lighting-input-v1")]
#[path = "lighting_input.rs"]
mod input;
#[path = "lighting_stream.rs"]
mod stream;
#[cfg(feature = "service-lighting-input-v1")]
pub(in super::super::super) use input::LightingInput;
#[cfg(feature = "service-lighting-restore-v1")]
#[path = "lighting_lifecycle.rs"]
mod lifecycle;
#[cfg(feature = "service-lighting-restore-v1")]
#[path = "lighting_restore.rs"]
mod restore;
#[cfg(feature = "service-lighting-restore-v1")]
#[path = "lighting_step.rs"]
mod step;
#[cfg(all(
    feature = "service-lighting-restore-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
pub(super) use lifecycle::STANDBY_BUDGET;
#[cfg(feature = "service-lighting-restore-v1")]
pub(super) use step::{Drawn, LightingStep};
#[cfg(test)]
pub(in super::super) use stream::Next;
pub(in super::super) use stream::STREAM_SETTLE_BUDGET;
use stream::{Clean, Stream};

impl Session {
    /// The semantic admission a request's target needs
    /// (`lighting_approved`), which only a test can withhold.
    fn approved(&self) -> bool {
        #[cfg(test)]
        if self.withheld.get() {
            return false;
        }
        lighting_approved()
    }

    /// The request `settings` make under this session's admissions: the
    /// semantic admission and the manifest's list of effects (`target`).
    fn request_for(&self, settings: &LightingSettings) -> Option<Request> {
        target(settings, self.approved(), &|name| self.lists(name))
    }

    /// Whether the pinned manifest lists `effect` (`lighting_lists`), which
    /// only a test can narrow.
    fn lists(&self, effect: &str) -> bool {
        #[cfg(test)]
        if self.unlisted.get() == Some(effect) {
            return false;
        }
        lighting_lists(effect)
    }

    fn renderer(&self) -> Option<Renderer> {
        self.owner.borrow().as_ref().map(|owner| owner.renderer)
    }

    /// Ends the renderer without a write: no further keepalive or stream
    /// frame is sent, the stream's frames are recalled and its collection
    /// closes, and the next lit request starts a new renderer.
    fn retire(&self) {
        self.owner.replace(None);
        #[cfg(feature = "service-cooling-pad-v1")]
        self.mirror.clear();
        self.close_stream();
        #[cfg(feature = "service-lighting-input-v1")]
        self.clear_fault();
    }

    /// Ends the renderer after a frame that was not written, the one outcome
    /// of a frame refused before submission, of one that may have been
    /// submitted (which `Claim::settle` latched) and of an animation that drew
    /// nothing: with the host input it is `Faulted` (`Session::end_faulted`),
    /// without it a plain retire. The next request draws anew.
    pub(super) fn end_unwritten(&self, unwritten: Unwritten) {
        #[cfg(feature = "service-lighting-input-v1")]
        self.end_faulted(unwritten);
        #[cfg(not(feature = "service-lighting-input-v1"))]
        {
            let _ = unwritten;
            self.retire();
        }
    }

    /// The palette selector a new animation draws from.
    fn random(&self) -> Box<dyn Random> {
        #[cfg(test)]
        if let Some(random) = self.random.borrow().as_ref() {
            return random();
        }
        Box::new(SystemRandom)
    }

    pub(super) fn latched(&self) -> bool {
        self.doubt.get()
    }

    /// Latches the doubt and ends the renderer: nothing owns what an
    /// unconfirmed submission left, so no keepalive draws over it, and the
    /// request after the resolution draws anew.
    fn latch(&self, doubt: Doubt) {
        self.doubt.set(true);
        self.doubted.set(Some(doubt));
        self.retire();
    }

    /// A complete read-only resolution, which found the keyboard Off or not,
    /// clears the latch. It ends the doubt only of an Off it finds: a lit
    /// effect has no readback.
    fn resolve(&self, off: bool) {
        self.doubt.set(false);
        if off && self.doubted.get().is_some_and(|doubt| doubt.off) {
            self.doubted.set(None);
        }
    }

    /// A lighting job, which reads the keyboard before it writes, confirmed
    /// OpenBlade's own lighting: nothing is in doubt, and the keyboard is no
    /// longer as another controller left it. A keepalive or stream frame says
    /// neither: it reads nothing.
    fn confirmed(&self) {
        self.doubted.set(None);
        #[cfg(feature = "service-lighting-restore-v1")]
        self.ownership.set_yielded(false);
    }

    /// Whether a lighting write is unconfirmed at the Windows power
    /// `generation`, for managed's `UnconfirmedWrites`:
    /// not read since, or still holding automatic lighting back
    /// (`Runtime::lighting_held`), as managed's pending entry stays until it
    /// is resolved (ServiceControlRuntime.cs 22778-22787).
    pub(super) fn unconfirmed(&self, generation: Option<u64>) -> bool {
        #[cfg(feature = "service-lighting-restore-v1")]
        if self
            .doubted
            .get()
            .is_some_and(|doubt| !other(doubt.generation, generation))
        {
            return true;
        }
        let _ = generation;
        self.latched()
    }

    /// Holds the session for one `job` that may submit (`Claim`), which
    /// leaves `doubt` when nothing confirms it.
    fn claim(&self, doubt: Doubt, job: Option<Arc<dyn Underway>>) -> Claim<'_> {
        Claim {
            session: self,
            doubt,
            job,
            settled: false,
        }
    }

    /// The owned renderer's next keepalive instant.
    fn defer(&self, due: Instant) {
        if let Some(owner) = self.owner.borrow_mut().as_mut() {
            owner.due = due;
        }
    }

    /// Advances the keepalive after a job that ran with the gate released to
    /// other requests: only if the due the job started from still stands, so a
    /// due a request moved meanwhile (a Static mute, for its redraw) is kept.
    fn defer_from(&self, seen: Instant, due: Instant) {
        if let Some(owner) = self.owner.borrow_mut().as_mut()
            && owner.due == seen
        {
            owner.due = due;
        }
    }

    /// The renderer a render job left (`LightingJob::matrix`): a new one
    /// owned by this request from now, the same one kept for this request's
    /// user, or none. An animated renderer's stream starts from its
    /// handshake, as managed's effect clock does, with this request's fresh
    /// admission as its first clean reading, and continues a retained one's
    /// phase. One animated renderer replacing another keeps the stream's
    /// collection open.
    fn render(
        &self,
        job: &LightingJob,
        fresh: &Arc<dyn Fresh>,
        caller: (&str, u32),
        boundary: Option<u64>,
        now: Instant,
    ) {
        let (sid, session) = caller;
        if let Some(layout) = job.layout() {
            self.layout.set(Some(layout));
        }
        match job.matrix() {
            MatrixState::Owned(renderer) => {
                #[cfg(feature = "service-lighting-input-v1")]
                self.clear_fault();
                // A renderer drawn now supersedes a pending restore
                // (managed `UpdateOwnedLightingSnapshot`).
                #[cfg(feature = "service-lighting-restore-v1")]
                self.pending.borrow_mut().take();
                let stream = renderer.effect.animated().then(|| {
                    job.take_animation().map(|animation| Stream {
                        // The handshake precedes this call; a job clock ahead of
                        // the runtime's (a paused test runtime) cannot start the
                        // effect in the future.
                        started: job.effect_started().map_or(now, |at| at.min(now)),
                        next: animation.next_delay(0, self.rate.get()),
                        animation,
                        clean: Some(Clean::new(fresh.clone(), now)),
                        #[cfg(feature = "service-lighting-input-v1")]
                        pulses: Default::default(),
                    })
                });
                // An animated renderer whose animation is gone has nothing
                // to draw: nothing owns what its first frame left.
                let Some(stream) = stream.map_or(Some(None), |stream| stream.map(Some)) else {
                    self.retire();
                    return;
                };
                let animated = stream.is_some();
                if animated {
                    self.owner.replace(None);
                } else {
                    self.retire();
                }
                self.owner.replace(Some(Owner {
                    renderer,
                    sid: sid.into(),
                    session,
                    due: now + KEEPALIVE_INTERVAL,
                    boundary,
                    stream,
                    class: None,
                }));
                #[cfg(feature = "service-cooling-pad-v1")]
                self.mirror.publish(job.take_written().as_ref());
                if animated {
                    self.wake.notify_one();
                }
            }
            MatrixState::Lost => self.retire(),
            MatrixState::Kept => {
                if job.outcome() == LightingOutcome::Rendered
                    && let Some(owner) = self.owner.borrow_mut().as_mut()
                {
                    owner.sid = sid.into();
                    owner.session = session;
                    if let Some(stream) = owner.stream.as_mut() {
                        stream.clean = Some(Clean::new(fresh.clone(), now));
                    }
                }
            }
        }
    }
}

/// One lighting job's hold on the session, from before it can submit until
/// its outcome is read (`settle`). The job runs on the worker, so a request
/// or tick dropped meanwhile leaves it running: a claim dropped unsettled
/// latches the doubt, since nothing will confirm what the job left. Until
/// the lane registered the job nothing can be submitted, so a claim dropped
/// before that, as when its share of time ends while the lane is still busy,
/// leaves the session as it was. A frame of the stream names no job and
/// latches always.
#[must_use]
struct Claim<'a> {
    session: &'a Session,
    doubt: Doubt,
    job: Option<Arc<dyn Underway>>,
    settled: bool,
}

/// How far a claim's job has come, as its permit knows it.
trait Underway {
    /// The lane registered the job, after which it may submit.
    fn registered(&self) -> bool;
    /// The power class the job classified.
    fn class(&self) -> Option<i32> {
        None
    }
}

impl Claim<'_> {
    /// The job's outcome was read: one that may have submitted unconfirmed
    /// latches the doubt.
    fn settle(mut self, in_doubt: bool) {
        self.settled = true;
        if in_doubt {
            self.latch();
        }
    }
    /// Latches the doubt, at the class the job classified when the writer
    /// named none.
    fn latch(&self) {
        let class = self.job.as_ref().and_then(|job| job.class());
        self.session.latch(Doubt {
            class: self.doubt.class.or(classified(class)),
            ..self.doubt
        });
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if !self.settled && self.job.as_ref().is_none_or(|job| job.registered()) {
            self.latch();
        }
    }
}

/// Whether both are known and differ.
#[cfg(feature = "service-lighting-restore-v1")]
fn other<T: PartialEq>(then: Option<T>, now: Option<T>) -> bool {
    then.zip(now).is_some_and(|(then, now)| then != now)
}

/// `class` unless it names none.
fn classified(class: Option<i32>) -> Option<i32> {
    class.filter(|&class| class != UNCLASSIFIED_EXTERNAL)
}

/// Whether an Off job may have changed the keyboard the renderer drew, so
/// the renderer ends as managed's Off retires it. Only a job that stopped
/// before its first setter, or restored the baseline it confirmed, keeps it.
fn retires_renderer(outcome: LightingOutcome) -> bool {
    !matches!(
        outcome,
        LightingOutcome::Refused
            | LightingOutcome::Pending
            | LightingOutcome::Unclassified
            | LightingOutcome::NotAdmitted
            | LightingOutcome::Stored
            | LightingOutcome::Unavailable
            | LightingOutcome::Unread(_)
            | LightingOutcome::Malformed
            | LightingOutcome::Unpaced
            | LightingOutcome::Mismatched {
                restored: Some(true),
                ..
            }
    )
}

/// The first keepalive instant on `due`'s 5 s grid after `now` (managed
/// `AdvanceFrameDeadline`): a late frame skips the instants it missed.
fn advance(due: Instant, now: Instant) -> Instant {
    let mut next = due;
    while next <= now {
        next += KEEPALIVE_INTERVAL;
    }
    next
}

/// What the job's power admission and store decided (`store_lighting`).
enum Admission {
    /// The intent was stored at this power class.
    Stored(i32),
    /// Nothing was stored, with this reply.
    Refused(Outcome),
}

/// What a lighting job's permit does once the job has classified power
/// (`LightingPermit::store`).
enum Intent {
    /// A job that never asks for a store: a keepalive or a resolution. A
    /// store it asks for is refused.
    Nothing,
    /// Stores this override, or clears it.
    Save(Option<LightingOverride>),
    /// A brightness step's power admission, which stores nothing and
    /// resolves the desired lighting at the job's class instead.
    #[cfg(feature = "service-profiles-v1")]
    Step(controls::StepState),
    /// A refresh-rate change's power admission, which stores nothing.
    #[cfg(feature = "service-profiles-v1")]
    Admit,
    /// Applies the desired lighting resolved at this power class and stores
    /// nothing (`Runtime::apply_at`). A job that classifies another
    /// class writes nothing: the desired lighting was resolved for this one.
    #[cfg(feature = "service-lighting-policy-v1")]
    Apply(i32),
}

/// One lighting job's permit: its request's fresh admission before every
/// exchange, and the power admission and store the job asks for once it has
/// classified power. It keeps no journal row.
struct LightingPermit {
    fresh: Arc<dyn Fresh>,
    storage: Arc<Storage>,
    intent: Intent,
    #[cfg(feature = "service-hyperboost-v1")]
    hyperboost: Option<super::Probes>,
    job: LightingJob,
    admission: Mutex<Option<Admission>>,
    fatal: Arc<Mutex<Option<&'static str>>>,
    /// The lane registered the job, after which it may submit.
    registered: AtomicBool,
}
impl Underway for LightingPermit {
    fn registered(&self) -> bool {
        self.registered.load(Ordering::Acquire)
    }
    fn class(&self) -> Option<i32> {
        self.power()
    }
}
impl LightingPermit {
    /// `job`'s permit under `fresh`. A job that classifies power admits an
    /// unclassified adapter with the runtime's HyperBoost evidence
    /// (`admits_unclassified`); a keepalive and a resolution classify none.
    fn new(
        runtime: &Runtime,
        fresh: Arc<dyn Fresh>,
        storage: Arc<Storage>,
        job: LightingJob,
        intent: Intent,
    ) -> Arc<Self> {
        #[cfg(feature = "service-hyperboost-v1")]
        let hyperboost = match intent {
            Intent::Nothing => None,
            _ => runtime.hyperboost.get().cloned(),
        };
        Arc::new(Self {
            fresh,
            storage,
            intent,
            #[cfg(feature = "service-hyperboost-v1")]
            hyperboost,
            job,
            admission: Mutex::new(None),
            fatal: runtime.fatal.clone(),
            registered: AtomicBool::new(false),
        })
    }
    /// The override a `Save` stores; `None` for a clear or another intent.
    fn value(&self) -> Option<&LightingOverride> {
        match &self.intent {
            Intent::Save(value) => value.as_ref(),
            _ => None,
        }
    }
    /// The power class a clear was stored at.
    #[cfg(feature = "service-lighting-policy-v1")]
    fn cleared_at(&self) -> Option<i32> {
        self.power()
            .filter(|_| matches!(self.intent, Intent::Save(None)))
    }
    /// The power class the job classified and was admitted at.
    fn power(&self) -> Option<i32> {
        match self.admission.lock().ok()?.as_ref()? {
            Admission::Stored(power) => Some(*power),
            Admission::Refused(_) => None,
        }
    }
    /// A brightness step's state.
    #[cfg(feature = "service-profiles-v1")]
    fn step(&self) -> Option<&controls::StepState> {
        match &self.intent {
            Intent::Step(step) => Some(step),
            _ => None,
        }
    }
    /// Managed `CanAdmitUnclassifiedExternalControl(Lighting)`
    /// (UnclassifiedExternalPower.cs 60-77) from native's own fresh evidence,
    /// plus one stricter clause. Fresh external presence was required by the
    /// job (`Reader::lighting_power`). `Storage::pending` is the store's
    /// quarantine or an unsettled last row of the one native journal, which
    /// holds the thermal, fan and battery rows; native keeps no other
    /// battery or HyperBoost doubt, and every native HyperBoost write is a
    /// journaled thermal step, so it stands for managed's pending
    /// indeterminate HyperBoost intents. It is not managed's `WritesBlocked`
    /// status flag; each exchange's fresh admission is native's gate. With
    /// owned HyperBoost, managed's journal safety block and pending restore
    /// are its journal (`Probes`), and native's own session is its history
    /// (`Storage::owns_hyperboost`). Stricter than managed, whose Lighting arm
    /// has no `HyperBoostActive` clause: a fresh firmware observation must
    /// confirm HyperBoost inactive, and one that failed admits nothing.
    fn admits_unclassified(&self, performance: Option<ObservedPerformance>) -> bool {
        performance.is_some_and(|observed| observed != ObservedPerformance::HyperBoostObserved)
            && !self.storage.pending()
            && self.hyperboost_admits()
    }
    #[cfg(feature = "service-hyperboost-v1")]
    fn hyperboost_admits(&self) -> bool {
        #[cfg(feature = "service-profile-triggers-v1")]
        if self.storage.owns_hyperboost() {
            return false;
        }
        self.hyperboost
            .as_ref()
            .is_some_and(super::Probes::admits_unclassified_control)
    }
    #[cfg(not(feature = "service-hyperboost-v1"))]
    fn hyperboost_admits(&self) -> bool {
        true
    }
    fn store(&self, power: i32, performance: Option<ObservedPerformance>) -> Admission {
        if power == UNCLASSIFIED_EXTERNAL && !self.admits_unclassified(performance) {
            return Admission::Refused(Outcome::blocked(UNCLASSIFIED_BLOCKED));
        }
        // The class becomes current before the store, as a thermal step's
        // does, so the temporary carries this Windows power generation.
        let observed = match self.fresh.power_generation() {
            Some(generation) if self.fresh.authorize().is_some() => {
                self.storage.observe_power(power, generation)
            }
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        };
        if let Err(error) = observed {
            remember_failure(&self.fatal, &error);
            return Admission::Refused(Outcome::blocked(ADMISSION));
        }
        let value = match &self.intent {
            Intent::Nothing => return Admission::Refused(Outcome::blocked(ADMISSION)),
            Intent::Save(value) => value.as_ref(),
            #[cfg(feature = "service-profiles-v1")]
            Intent::Step(step) => {
                let desired =
                    controls::desired_lighting(&self.storage, &step.application, power).ok();
                if let Ok(mut slot) = step.desired.lock() {
                    *slot = desired;
                }
                return Admission::Stored(power);
            }
            #[cfg(feature = "service-profiles-v1")]
            Intent::Admit => return Admission::Stored(power),
            #[cfg(feature = "service-lighting-policy-v1")]
            Intent::Apply(resolved) => {
                return if power == *resolved {
                    Admission::Stored(power)
                } else {
                    Admission::Refused(Outcome::blocked(POWER_CHANGED))
                };
            }
        };
        match self.storage.save_lighting(value, power) {
            Ok(()) => Admission::Stored(power),
            Err(error) => {
                remember_failure(&self.fatal, &error);
                Admission::Refused(rejected(&error))
            }
        }
    }
    /// The reply.
    fn finish(&self) -> Lit {
        let admission = self.admission.lock().ok().and_then(|mut a| a.take());
        let power = match admission {
            Some(Admission::Stored(power)) => power,
            Some(Admission::Refused(outcome)) => return Lit::refused(outcome),
            None => {
                let refusal = match self.job.outcome() {
                    LightingOutcome::Unclassified => UNCLASSIFIED_BLOCKED,
                    _ => ADMISSION,
                };
                return Lit::refused(Outcome::blocked(refusal));
            }
        };
        let stores = matches!(self.intent, Intent::Save(_));
        if stores && self.value().is_none() {
            // A clear is a store-only job, which wrote nothing.
            return stored_clear(power);
        }
        let outcome = reply(&self.job);
        // Only a request that stored an intent says so before its hardware
        // result.
        let outcome = if outcome.status == APPLIED || !stores {
            outcome
        } else {
            Outcome {
                status: outcome.status,
                message: format!("{COMMITTED} Hardware result: {}", outcome.message),
            }
        };
        Lit {
            outcome,
            publish: true,
            confirmation: self.job.confirmation(),
        }
    }
}
impl Permit for LightingPermit {
    fn mutation_registered(&self) {
        self.registered.store(true, Ordering::Release);
    }
    fn lighting(&self) -> Option<&LightingJob> {
        Some(&self.job)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        self.fresh.authorize()
    }
    fn windows_on_battery(&self) -> Option<bool> {
        self.fresh.on_battery()
    }
    fn store_lighting(&self, power: i32, performance: Option<ObservedPerformance>) -> bool {
        let admission = self.store(power, performance);
        let stored = matches!(admission, Admission::Stored(_));
        // A step reads and writes no lighting unless the desired lighting is lit.
        #[cfg(feature = "service-profiles-v1")]
        let stored = stored && self.step().is_none_or(controls::StepState::lit);
        match self.admission.lock() {
            Ok(mut slot) => *slot = Some(admission),
            Err(_) => return false,
        }
        stored
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Ok(None)
    }
    fn failed(&self, error: &io::Error) {
        remember_failure(&self.fatal, error)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.fresh.verify_health()?;
        Ok(Settlement::Complete)
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::Error::other(
            "A keyboard lighting write keeps no thermal journal row.",
        ))
    }
}

/// The standby Off's permit (`Runtime::run_standby`): the Service's cleanup
/// admission for one suspend generation before every exchange, and no power
/// class, store or journal row.
#[cfg(all(
    feature = "service-lighting-restore-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
struct StandbyPermit {
    cleanup: Arc<dyn Cleanup>,
    job: LightingJob,
    fatal: Arc<Mutex<Option<&'static str>>>,
    /// The lane registered the job, after which it may submit the setter.
    registered: AtomicBool,
}
#[cfg(all(
    feature = "service-lighting-restore-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
impl Permit for StandbyPermit {
    fn mutation_registered(&self) {
        self.registered.store(true, Ordering::Release);
    }
    fn lighting(&self) -> Option<&LightingJob> {
        Some(&self.job)
    }
    fn authorize(&self) -> Option<ReadAdmission> {
        self.cleanup.authorize()
    }
    fn cleanup(&self) -> bool {
        true
    }
    fn resolve(
        &self,
        _: i32,
        _: ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<Destination>> {
        Ok(None)
    }
    fn failed(&self, error: &io::Error) {
        remember_failure(&self.fatal, error)
    }
    fn retired(&self) -> io::Result<Settlement> {
        verify_retained_failure(&self.fatal)?;
        self.cleanup.verify_health()?;
        Ok(Settlement::Complete)
    }
    fn record(&self, _: Progress) -> io::Result<()> {
        Err(io::Error::other(
            "A keyboard lighting write keeps no thermal journal row.",
        ))
    }
}

#[cfg(all(
    feature = "service-lighting-restore-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
impl Underway for StandbyPermit {
    fn registered(&self) -> bool {
        self.registered.load(Ordering::Acquire)
    }
}

/// A stored clear's reply. On an unclassified adapter it is managed's:
/// profile application waits for adapter classification. On a classified
/// one the profile's lighting follows (`Runtime::apply_cleared`).
fn stored_clear(power: i32) -> Lit {
    let message = if power == UNCLASSIFIED_EXTERNAL {
        CLEARED_UNCLASSIFIED
    } else {
        CLEARED_UNAPPLIED
    };
    Lit {
        outcome: Outcome {
            status: STORED,
            message: message.into(),
        },
        publish: true,
        confirmation: LightingConfirmation::default(),
    }
}

/// Managed's rejected intent (`RecordRejectedIntent`).
fn rejected(error: &io::Error) -> Outcome {
    Outcome {
        status: FAILED,
        message: format!("The requested intent was rejected: {error}"),
    }
}

/// What the verified capability table admits of a request: the keyboard
/// Off, or a lit effect the matrix renderer draws.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    /// The keyboard Off (well-formedness makes it black at zero brightness).
    Off(LightingTarget),
    /// A lit effect at this raw brightness, logo mode and settings color.
    Lit {
        brightness: u8,
        logo: Option<LogoMode>,
        effect: Effect,
        color: Rgb,
        /// The frames of a Sequence effect; `None` for every other.
        timeline: Option<Arc<Timeline>>,
    },
}

fn rgb(color: &RgbColor) -> Rgb {
    Rgb {
        red: color.red,
        green: color.green,
        blue: color.blue,
    }
}

/// Managed `StarlightDuration`, in ticks.
fn starlight(duration: LightingDuration) -> Option<i64> {
    Some(match duration {
        LightingDuration::SHORT => 5_000_000,
        LightingDuration::MEDIUM => 15_000_000,
        LightingDuration::LONG => 20_000_000,
        _ => return None,
    })
}

/// Managed `ProductionLightingPort.CreateEffect` for the effects this slice
/// draws: the effect the parameters name, with each mode's required colors,
/// and the legacy Spectrum and Breathing settings without parameters.
/// Static without parameters stays refused before any write (slice L2).
fn effect(settings: &LightingSettings) -> Option<Effect> {
    use LightingParameters as P;
    let mode = |mode: WireColorMode| match mode {
        WireColorMode::SINGLE => Some(ColorMode::Single),
        WireColorMode::DUAL => Some(ColorMode::Dual),
        WireColorMode::RANDOM => Some(ColorMode::Random),
        _ => None,
    };
    // Each mode's colors: Single needs the primary and Dual both; Random
    // keeps neither (managed's `default`).
    let colors = |mode: ColorMode, primary: &Option<RgbColor>, secondary: &Option<RgbColor>| {
        let primary = primary.as_ref().map(rgb);
        let secondary = secondary.as_ref().map(rgb);
        match mode {
            ColorMode::Single => Some((Some(primary?), None)),
            ColorMode::Dual => Some((Some(primary?), Some(secondary?))),
            ColorMode::Random => Some((None, None)),
        }
    };
    Some(match (&settings.parameters, settings.effect) {
        (Some(P::Static { .. }), _) => Effect::Static,
        (Some(P::SpectrumCycling), _) | (None, LightingEffect::SPECTRUM) => Effect::Spectrum,
        (
            Some(P::Breathing {
                color_mode,
                primary_color,
                secondary_color,
            }),
            _,
        ) => {
            let mode = mode(*color_mode)?;
            let (primary, secondary) = colors(mode, primary_color, secondary_color)?;
            Effect::Breathing {
                mode,
                primary,
                secondary,
            }
        }
        (None, LightingEffect::BREATHING) => Effect::Breathing {
            mode: ColorMode::Single,
            primary: Some(rgb(&settings.color)),
            secondary: None,
        },
        (Some(P::Fire), LightingEffect::FIRE) => Effect::Fire,
        (
            Some(P::Tidal {
                primary_color,
                secondary_color,
                random_colors,
                direction,
            }),
            _,
        ) => Effect::Tidal {
            primary: rgb(primary_color),
            secondary: rgb(secondary_color),
            random: *random_colors,
            rightward: rightward(*direction)?,
        },
        (
            Some(P::Starlight {
                color_mode,
                primary_color,
                secondary_color,
                duration,
            }),
            _,
        ) => {
            let mode = mode(*color_mode)?;
            let (primary, secondary) = colors(mode, primary_color, secondary_color)?;
            Effect::Starlight {
                mode,
                primary,
                secondary,
                duration: starlight(*duration)?,
            }
        }
        (Some(P::Wave { direction }), _) => Effect::Wave {
            rightward: rightward(*direction)?,
        },
        // Managed `LightingRotationDirection`: Clockwise 0, Counterclockwise 1.
        (Some(P::Wheel { direction }), _) => Effect::Wheel {
            counterclockwise: rightward(*direction)?,
        },
        _ => return None,
    })
}

/// The second of a two-valued direction: Rightward, or Counterclockwise.
fn rightward(direction: Direction) -> Option<bool> {
    match direction {
        Direction::FIRST => Some(false),
        Direction::SECOND => Some(true),
        _ => None,
    }
}

/// The frames of a Sequence request. Without the effects feature no request
/// names one, and this type has no value.
#[cfg(feature = "service-lighting-effects-v2")]
use crate::discovery::performance::Timeline;
#[cfg(not(feature = "service-lighting-effects-v2"))]
#[derive(Debug, PartialEq, Eq)]
enum Timeline {}

#[cfg(test)]
type RandomSource = Box<dyn Fn() -> Box<dyn Random>>;

/// The request `settings` makes, `None` when the verified capability table
/// does not admit it or the pinned semantic admission is not `approved`
/// (`lighting_approved`). The table admits Off, Static, the streamed effects and, with
/// `service-lighting-effects-v2`, the host-rendered ones, with every logo mode
/// (managed `CreateEffect`, `effect`); the pinned manifest must list the
/// effect (`lists`). A Static request
/// carries its color in its parameters (managed `CreateEffect`), which
/// well-formedness makes the settings color; a legacy request without
/// parameters is refused before any write, where managed refuses it inside
/// its recipe.
fn target(
    settings: &LightingSettings,
    approved: bool,
    lists: &dyn Fn(&str) -> bool,
) -> Option<Request> {
    if !approved || settings.independent_controls.is_some() || settings.controls_keyboard_effect {
        return None;
    }
    let logo = match settings.logo_mode.map(|mode| mode.0) {
        None => None,
        Some(0) => Some(LogoMode::Static),
        Some(1) => Some(LogoMode::Breathing),
        Some(2) => Some(LogoMode::Off),
        Some(_) => return None,
    };
    if settings.effect == LightingEffect::OFF {
        if !lists("off") {
            return None;
        }
        return Some(Request::Off(LightingTarget {
            brightness: 0,
            logo,
        }));
    }
    let (effect, timeline) = match hosted::effect(settings) {
        Some(hosted) => hosted,
        None => (effect(settings)?, None),
    };
    // Only an effect the pinned manifest lists is admitted.
    if !lists(effect.manifest_name()) {
        return None;
    }
    let color = match (effect, &settings.parameters) {
        (Effect::Static, Some(LightingParameters::Static { color })) => rgb(color),
        (Effect::Static, _) => return None,
        _ => rgb(&settings.color),
    };
    Some(Request::Lit {
        brightness: percent_to_raw(settings.brightness).filter(|&raw| raw != 0)?,
        logo,
        effect,
        color,
        timeline,
    })
}

/// Managed `LogoLightingMode`'s wire value.
pub(in super::super) fn logo_wire(mode: LogoMode) -> i32 {
    match mode {
        LogoMode::Static => 0,
        LogoMode::Breathing => 1,
        LogoMode::Off => 2,
    }
}

/// Managed `ControlCoordinator.ApplyScopedAsync` and
/// `ProductionLightingPort.SetLightingAsync` results for a job that stored
/// its intent, as managed words them. Whether a setter may be in doubt is
/// the outcome's own (`LightingOutcome::in_doubt`). Managed's transport
/// descriptions (`NativeFailureDescription.Describe`) carry diagnostic
/// detail native cannot read, so native names the stop. A final read that
/// could not confirm the write is managed's indeterminate write with
/// confirmation unavailable, which managed holds as a pending confirmation;
/// native latches it the same way.
fn reply(job: &LightingJob) -> Outcome {
    let failed = |message: String| Outcome {
        status: FAILED,
        message,
    };
    let applied = |message: &str| Outcome {
        status: APPLIED,
        message: message.into(),
    };
    let indeterminate = |reason: &str| failed(format!("Lighting write is indeterminate: {reason}"));
    let not_applied = |reason: &str| failed(format!("Lighting write was not applied: {reason}"));
    match job.outcome() {
        LightingOutcome::Observed => applied(ALREADY),
        LightingOutcome::Written => {
            let confirmed = job
                .target()
                .zip(job.final_reading())
                .is_some_and(|(target, reading)| target.matches(reading));
            if confirmed {
                applied(CONFIRMED)
            } else {
                failed(MISMATCH.into())
            }
        }
        LightingOutcome::Unconfirmed(reason) => indeterminate(reason),
        LightingOutcome::Mismatched {
            failure,
            restored: Some(true),
        } => indeterminate(failure),
        LightingOutcome::Mismatched { .. } => indeterminate(ROLLBACK),
        LightingOutcome::InDoubt(reason) => indeterminate(reason),
        LightingOutcome::Interrupted => indeterminate(PARTIAL),
        LightingOutcome::Unread(reason) => failed(format!(
            "Lighting could not be read before writing: {reason}"
        )),
        LightingOutcome::Malformed => failed(
            "Lighting could not be read before writing: Logo lighting response was malformed or unsupported."
                .into(),
        ),
        LightingOutcome::Unpaced => not_applied(UNPACED),
        // Managed `AppliedWithoutReadback`: the lit keyboard reports no
        // state, so the setter readbacks are the completion evidence.
        LightingOutcome::Rendered => applied(RENDERED),
        // The step composes its own reply from the raw it set (managed
        // `StepKeyboardBrightnessAsync`); this is its setter completion.
        LightingOutcome::Stepped => applied(RENDERED),
        LightingOutcome::Unavailable => not_applied(MATRIX_UNAVAILABLE),
        // A store-only job for a value outside the capability table; a
        // clear gets its own reply (`stored_clear`).
        LightingOutcome::Stored => Outcome::blocked(UNSUPPORTED),
        LightingOutcome::Refused
        | LightingOutcome::Pending
        | LightingOutcome::Unclassified
        | LightingOutcome::NotAdmitted => not_applied(NOT_SUBMITTED),
    }
}

/// The request as `set_lighting` reads it.
pub(in super::super) struct LightingRequest {
    pub(in super::super) caller: Caller,
    pub(in super::super) sid: String,
    pub(in super::super) value: Option<LightingOverride>,
    pub(in super::super) deadline: Instant,
}

/// One lighting write's request context (`Runtime::run_lighting`): the
/// saved store and fresh admission it captured, the pair it draws for, what
/// its permit stores, and whether managed's `forceWrite` applies.
struct Draw<'a> {
    storage: Arc<Storage>,
    fresh: Arc<dyn Fresh>,
    sid: &'a str,
    session: u32,
    deadline: Instant,
    intent: Intent,
    force: bool,
}

impl Runtime {
    /// Managed `SetLightingOverrideAsync` (ServiceControlRuntime.cs 3269),
    /// in the order the module documents.
    pub(in super::super) async fn set_lighting(
        &self,
        mailbox: MailboxSource,
        request: LightingRequest,
    ) -> io::Result<Lit> {
        #[cfg(test)]
        self.entered.set(self.entered.get() + 1);
        let LightingRequest {
            caller,
            sid,
            value,
            deadline,
        } = request;
        let _serial = self.gate.lock().await;
        verify_retained_failure(&self.fatal)?;
        if caller.logon != Logon::Interactive || caller.control_session != Some(caller.session) {
            return Ok(Lit::refused(Outcome::blocked(ACTIVE_USER)));
        }
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(Lit::refused(Outcome::blocked(CUSTODY)));
        };
        reader.custody().verify_integrity()?;
        let (storage, fresh) = match self.capture_intent(&sid, caller.session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => {
                // Managed relinquishes before the request; native still
                // refuses it before the store.
                #[cfg(feature = "service-lighting-restore-v1")]
                self.yield_on_refusal(&reader, (&sid, caller.session), &error)?;
                return Ok(Lit::refused(self.refused_capture(
                    &reader,
                    (&sid, caller.session),
                    UNAVAILABLE,
                    &error,
                )));
            }
        };
        fresh.verify_health()?;
        reader.retain_policy(self.thermal_policy(sid.clone(), caller.session, reader.custody()));
        if let Some(pause) = self.write_pause(&reader) {
            return Ok(Lit::refused(Outcome::blocked(pause)));
        }
        #[cfg(feature = "service-profile-triggers-v1")]
        if self.in_low_power() {
            let stored = store_deferred(&storage, fresh.as_ref(), value.as_ref())?;
            // With the restore slice its desired lighting is owed after
            // standby, as managed's `DeferLightingIntentForLowPower` owes it.
            #[cfg(feature = "service-lighting-restore-v1")]
            let stored = self.defer_for_standby(stored, (&sid, caller.session));
            return Ok(stored);
        }
        if self.lighting.latched() {
            return self
                .resolve_lighting_doubt(&reader, storage, fresh, deadline)
                .await;
        }
        // Stricter than managed, which stores the intent and refuses only the
        // apply with the committed prefix (15213): a delegated keyboard is
        // refused before the store. Without a profile store there are no
        // stored preferences, and managed's defaults do not delegate.
        #[cfg(feature = "service-profiles-v1")]
        match storage.lighting_delegated() {
            Ok(false) => {}
            Ok(true) => return Ok(Lit::refused(Outcome::blocked(DELEGATED))),
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return Ok(Lit::refused(unavailable(&error))),
        }
        // Managed resolves the hardware desired lighting with the
        // suppressions applied (`ResolveHardwareDesired`, 20331): a lighting
        // intent set while a reason holds writes Off. The intent stays the
        // stored one, which `LastKnownLighting` remembers below.
        let suppressed = match self.lighting_suppressed(&storage) {
            Ok(suppressed) => suppressed,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(error) => return Ok(Lit::refused(unavailable(&error))),
        };
        let request = match &value {
            Some(value) if suppressed => self.lighting.request_for(&suppressed_lighting()),
            Some(value) => self.lighting.request_for(&value.settings),
            None => None,
        };
        let permit = self
            .run_lighting(
                &reader,
                Draw {
                    storage,
                    fresh,
                    sid: &sid,
                    session: caller.session,
                    deadline,
                    intent: Intent::Save(value),
                    force: false,
                },
                request,
            )
            .await?;
        #[cfg(feature = "service-lighting-policy-v1")]
        let cleared = permit.cleared_at();
        let lit = permit.finish();
        #[cfg(feature = "service-lighting-policy-v1")]
        if let Some(power) = cleared {
            let who = (sid.as_str(), caller.session);
            return self
                .apply_cleared(&reader, &permit, who, power, deadline, lit)
                .await;
        }
        #[cfg(feature = "service-lighting-restore-v1")]
        if lit.outcome.status == APPLIED {
            self.lighting_request_applied(
                permit
                    .value()
                    .is_some_and(|value| value.settings.effect != LightingEffect::OFF),
            );
        }
        // Managed `TryPersistRememberedLightingIntentAsync` after an applied
        // or unchanged lighting intent: the override just stored is the
        // desired lighting at the job's power class.
        #[cfg(feature = "service-profiles-v1")]
        if lit.outcome.status == APPLIED
            && let Some(value) = permit.value()
        {
            controls::remember_lighting(&permit.storage, &value.settings);
        }
        Ok(lit)
    }

    /// The lighting of a stored clear (managed `ExecuteScopedMutationAsync`,
    /// ServiceControlRuntime.cs 15085-15135): on a classified adapter the
    /// lighting now in effect, the active application rule's or the power
    /// profile's, applied under the clear's own admission; on an unclassified
    /// one nothing is written, and the renderer of the cleared choice ends.
    /// The clear stays stored whatever the apply does.
    #[cfg(feature = "service-lighting-policy-v1")]
    async fn apply_cleared(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        permit: &LightingPermit,
        who: (&str, u32),
        power: i32,
        deadline: Instant,
        stored: Lit,
    ) -> io::Result<Lit> {
        if power == UNCLASSIFIED_EXTERNAL {
            #[cfg(feature = "service-lighting-restore-v1")]
            self.forget_renderer();
            return Ok(stored);
        }
        let admitted = (permit.storage.clone(), permit.fresh.clone());
        let (mut lit, _) = self
            .apply_target(reader, admitted, who, power, false, deadline, None)
            .await?;
        if lit.outcome.status == APPLIED {
            #[cfg(feature = "service-lighting-restore-v1")]
            self.lighting_request_applied(false);
            return Ok(lit);
        }
        if lit.outcome.message == UNRESOLVED_APPLY {
            return Ok(stored);
        }
        lit.outcome.message = format!("{CLEARED} Hardware result: {}", lit.outcome.message);
        lit.publish = true;
        Ok(lit)
    }

    /// What pauses a lighting write before it reads or writes anything:
    /// managed refuses every lighting mutation while its Fan Stop guardian
    /// blocks ordinary hardware (`ExecuteScopedMutationAsync`,
    /// ServiceControlRuntime.cs 15159; the device provider's delegation,
    /// `WindowsVerifiedBladeDeviceProvider.cs` 3240-3250), which includes the
    /// read-only resolution of a latched doubt, and then
    /// `RequiresReconciliation` (15176), which a latched doubt's read-only
    /// resolution does not need. Every lighting writer takes it.
    fn write_pause(&self, reader: &super::super::mailbox_read::ReadSource) -> Option<String> {
        #[cfg(feature = "service-fan-stop-v1")]
        if let Some(pause) = reader.fan_stop_startup().pause() {
            return Some(pause);
        }
        if !self.lighting.latched() {
            return reader.laptop_control_pause();
        }
        None
    }

    /// The gate every write of the lighting policy slice takes before it
    /// classifies power, as `set_lighting` does after the low-power check: the
    /// pauses, then, for a latched doubt, the read-only resolution and
    /// managed's pending refusal, never a write. `Some` is the reply.
    #[cfg(feature = "service-lighting-policy-v1")]
    async fn lighting_write_gate(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        storage: &Arc<Storage>,
        fresh: &Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Option<Lit>> {
        if let Some(pause) = self.write_pause(reader) {
            return Ok(Some(Lit::refused(Outcome::blocked(pause))));
        }
        if self.lighting.latched() {
            return self
                .resolve_lighting_doubt(reader, storage.clone(), fresh.clone(), deadline)
                .await
                .map(Some);
        }
        Ok(None)
    }

    /// Managed `ResolveCurrentPowerSourceAsync` for the apply that follows:
    /// one store-only job under `fresh`, which classifies power as every
    /// lighting job does and stores and writes nothing. The class, or why
    /// none was established.
    #[cfg(feature = "service-lighting-policy-v1")]
    async fn classify_power(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        storage: &Arc<Storage>,
        fresh: &Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Result<i32, Outcome>> {
        self.classify(reader, storage, fresh, deadline)
            .await
            .map(|(class, _)| class)
    }

    /// `classify_power`, and whether its job ended without an error. A job
    /// the Reader refused to run, or whose port failed, did not.
    #[cfg(feature = "service-lighting-policy-v1")]
    async fn classify(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        storage: &Arc<Storage>,
        fresh: &Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<(Result<i32, Outcome>, bool)> {
        let permit = LightingPermit::new(
            self,
            fresh.clone(),
            storage.clone(),
            LightingJob::store(),
            Intent::Admit,
        );
        let result = reader.mutate(permit.clone(), deadline).await;
        verify_retained_failure(&self.fatal)?;
        let ended = match result {
            Ok(_) => true,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => false,
        };
        let class = match permit.admission.lock().ok().and_then(|mut a| a.take()) {
            Some(Admission::Stored(power)) => Ok(power),
            Some(Admission::Refused(outcome)) => Err(outcome),
            None => Err(Outcome::blocked(match permit.job.outcome() {
                LightingOutcome::Unclassified => UNCLASSIFIED_BLOCKED,
                _ => ADMISSION,
            })),
        };
        Ok((class, ended))
    }

    /// Managed `ApplyLightingOutcomeAsync(desired, forceWrite)` at the power
    /// class `power` the caller classified: the desired lighting, which the
    /// suppressions turn Off, written through the one lighting job with
    /// `Intent::Apply` (nothing is stored). `force` writes it although the
    /// keyboard already reads it. Applied lighting remembers the desired
    /// lighting as `LastKnownLighting`, not its suppressed projection.
    #[cfg(feature = "service-lighting-policy-v1")]
    #[allow(clippy::too_many_arguments)]
    async fn apply_at(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        storage: Arc<Storage>,
        fresh: Arc<dyn Fresh>,
        who: (&str, u32),
        power: i32,
        force: bool,
        deadline: Instant,
    ) -> io::Result<Lit> {
        self.apply_target(reader, (storage, fresh), who, power, force, deadline, None)
            .await
            .map(|(lit, _)| lit)
    }

    /// `apply_at` for `requested`, or for the desired lighting at `power`
    /// when `None` (managed `ApplyLightingOutcomeAsync(requested)`), with the
    /// permit whose job ran, when one did.
    #[cfg(feature = "service-lighting-policy-v1")]
    #[allow(clippy::too_many_arguments)]
    async fn apply_target(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        (storage, fresh): (Arc<Storage>, Arc<dyn Fresh>),
        who: (&str, u32),
        power: i32,
        force: bool,
        deadline: Instant,
        requested: Option<LightingSettings>,
    ) -> io::Result<(Lit, Option<Arc<LightingPermit>>)> {
        let (sid, session) = who;
        #[cfg(feature = "service-lighting-restore-v1")]
        let held = self.lighting_held(Some(power));
        let desired = match requested {
            Some(requested) => requested,
            None => {
                let application = self.foreground(sid, session);
                match controls::desired_lighting(&storage, &application, power) {
                    Ok(Some(desired)) => desired,
                    Ok(None) => {
                        return Ok((Lit::refused(Outcome::blocked(UNRESOLVED_APPLY)), None));
                    }
                    Err(error) if is_fatal_admission(&error) => return Err(error),
                    Err(error) => return Ok((Lit::refused(unavailable(&error)), None)),
                }
            }
        };
        #[cfg(feature = "service-lighting-restore-v1")]
        if held {
            return Ok((Lit::refused(Outcome::blocked(HELD)), None));
        }
        let suppressed = self.lighting.suppressions.get().any();
        let hardware = if suppressed {
            suppressed_lighting()
        } else {
            desired.clone()
        };
        let request = self.lighting.request_for(&hardware);
        let permit = self
            .run_lighting(
                reader,
                Draw {
                    storage,
                    fresh,
                    sid,
                    session,
                    deadline,
                    intent: Intent::Apply(power),
                    force,
                },
                request,
            )
            .await?;
        let lit = permit.finish();
        if lit.outcome.status == APPLIED {
            controls::remember_lighting(&permit.storage, &desired);
        }
        Ok((lit, Some(permit)))
    }

    /// The doubt a lighting write at `class` leaves now when nothing confirms
    /// it.
    fn doubt_at(&self, class: Option<i32>, off: bool) -> Doubt {
        Doubt {
            generation: self.lighting_generation(),
            class: classified(class),
            off,
        }
    }

    /// The Windows power generation now, in the compositions that read it.
    fn lighting_generation(&self) -> Option<u64> {
        #[cfg(feature = "service-profile-triggers-v1")]
        return self.power_generation.get().and_then(|read| read());
        #[cfg(not(feature = "service-profile-triggers-v1"))]
        None
    }

    /// Whether a lighting write in doubt holds back every automatic one at
    /// `class` now, as managed's pending confirmation does
    /// (`GetWriteExclusions`, ServiceControlRuntime.cs 17314-17316 and
    /// 19661-19668; the scoped writes, 15293; the restore, 14526; the standby
    /// Off, 13667). Each of them sends through `apply_target` or
    /// `standby_under_gate`, which ask here directly before; a keepalive and
    /// the stream need a renderer, which the doubt ended. A read alone does
    /// not end it: a matrix effect has no readback. Another power source does
    /// (managed 18865, 19425-19433): its lighting is a new destination. So do
    /// the user's own lighting request (`run_lighting`) and a confirmed write
    /// (`Session::confirmed`). An unknown generation or class ends nothing.
    ///
    /// The class may come from one adapter reading, and ends the doubt before
    /// anything is admitted, as managed's one classification ends its pending
    /// entry. A wrong reading replays nothing: the write that was in doubt is
    /// never sent again. What comes after it is a new write with its own
    /// admission, for the lighting saved at the class its job reads itself
    /// (`Intent::Apply` writes at no other), and it leaves a doubt of its own.
    #[cfg(feature = "service-lighting-restore-v1")]
    fn lighting_held(&self, class: Option<i32>) -> bool {
        let Some(doubt) = self.lighting.doubted.get() else {
            return false;
        };
        let now = self.doubt_at(class, false);
        let ended = other(doubt.generation, now.generation) || other(doubt.class, now.class);
        if ended {
            self.lighting.doubted.set(None);
        }
        !ended
    }

    /// `lighting_held` at the class the last reading of the adapter named for
    /// `storage`, which asks the device for nothing. A restore pass asks so,
    /// and a reconciliation's lighting step does before it reads or writes:
    /// the change to another class ends the doubt also when that step only
    /// reads and the class has returned by the next one.
    #[cfg(feature = "service-lighting-restore-v1")]
    fn lighting_held_here(&self, storage: &Storage) -> bool {
        let class = self
            .lighting_generation()
            .and_then(|generation| storage.observed_power(generation).ok()?);
        self.lighting_held(class)
    }

    /// Whether managed's suppressions make the hardware desired lighting
    /// Off, after adopting the display-off report the current profile
    /// enables (`suppression`).
    fn lighting_suppressed(&self, storage: &Storage) -> io::Result<bool> {
        #[cfg(feature = "service-lighting-policy-v1")]
        return self.suppressed(storage);
        #[cfg(not(feature = "service-lighting-policy-v1"))]
        {
            let _ = storage;
            Ok(false)
        }
    }

    /// One lighting write under the gate and `draw`'s fresh admission: the
    /// stream, the job for `request`, its renderer and its doubt. The one
    /// path from a request to the lighting job (`setLightingOverride`, and
    /// `apply_at` for the desired lighting). Returns the permit, whose
    /// `finish` is the reply.
    async fn run_lighting(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        draw: Draw<'_>,
        mut request: Option<Request>,
    ) -> io::Result<Arc<LightingPermit>> {
        let Draw {
            storage,
            fresh,
            sid,
            session,
            deadline,
            intent,
            force,
        } = draw;
        // A renderer drawn before a low-power boundary is not retained: the
        // keyboard may have reset under it.
        if self.crossed_low_power() {
            self.retire_at_boundary();
        }
        let boundary = self.lighting_boundary();
        let lighting = &self.lighting;
        #[cfg(feature = "service-profiles-v1")]
        if let Some(rate) = storage.lighting_refresh_rate().ok().flatten() {
            lighting.rate.set(rate);
        }
        // An animated effect draws its first frame from its own animation,
        // and needs the stream to continue it; without either the request
        // is one the capability table does not admit.
        let mut animation = None;
        if let Some(Request::Lit {
            effect,
            color,
            timeline,
            ..
        }) = &request
            && effect.animated()
        {
            animation = lighting.stream.get().and_then(|_| match timeline {
                #[cfg(feature = "service-lighting-effects-v2")]
                Some(timeline) => {
                    Animation::sequence(*effect, Arc::clone(timeline), lighting.random())
                }
                _ => Animation::new(*effect, *color, lighting.random()),
            });
            if animation.is_none() {
                request = None;
            }
        }
        // The stream's collection opens, or is confirmed open, before
        // anything is sent: an animated request whose collection does not
        // open is stored and refused, so no stream ends after an Applied
        // reply.
        let mut unopened = false;
        if animation.is_some()
            && let Some(port) = lighting.stream.get().cloned()
        {
            unopened = !self.open_stream(&port, deadline).await;
        }
        lighting.raw.set(None);
        // Managed `forceWrite` changes only whether an admitted setter is
        // sent, never which one.
        let forced = |job: LightingJob| if force { job.forced() } else { job };
        let job = match &request {
            Some(Request::Off(target)) => forced(LightingJob::write(*target)),
            Some(Request::Lit { .. }) if unopened => LightingJob::unopened(),
            Some(Request::Lit {
                brightness,
                logo,
                effect,
                color,
                ..
            }) => forced(
                LightingJob::render(
                    RenderTarget {
                        brightness: *brightness,
                        logo: *logo,
                        effect: *effect,
                        color: *color,
                        layout: lighting.layout.get(),
                        previous: lighting.renderer(),
                    },
                    animation,
                )
                .overlaid(lighting.overlay.clone()),
            ),
            None => LightingJob::store(),
        };
        let admitted = fresh.clone();
        #[cfg(feature = "service-lighting-restore-v1")]
        let evidence = fresh.clone();
        let permit = LightingPermit::new(self, fresh, storage, job, intent);
        // A write job holds the session until its outcome is read, so a
        // request dropped meanwhile latches the doubt.
        let claim = request.as_ref().map(|request| {
            let doubt = self.doubt_at(None, matches!(request, Request::Off(_)));
            lighting.claim(doubt, Some(permit.clone()))
        });
        let result = reader.mutate(permit.clone(), deadline).await;
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        match &request {
            Some(Request::Off(_)) if retires_renderer(permit.job.outcome()) => lighting.retire(),
            Some(Request::Lit { .. }) => lighting.render(
                &permit.job,
                &admitted,
                (sid, session),
                boundary,
                Instant::now(),
            ),
            _ => {}
        }
        // The lighting the user stored is not the one in doubt.
        let class = permit.power();
        if class.is_some() && matches!(permit.intent, Intent::Save(_)) {
            lighting.doubted.set(None);
        }
        if let Some(claim) = claim {
            claim.settle(permit.job.outcome().in_doubt());
        }
        if reply(&permit.job).status == APPLIED {
            lighting.confirmed();
            if let Some(owner) = lighting.owner.borrow_mut().as_mut() {
                owner.class = classified(class);
            }
        }
        #[cfg(feature = "service-lighting-restore-v1")]
        self.observe_lighting_drift(
            &permit.job.outcome(),
            (permit.job.baseline(), permit.job.final_reading()),
            request.as_ref(),
            &evidence,
        );
        // A request that leaves no animated renderer closes the collection
        // it opened.
        if !lighting.animated() {
            lighting.close_stream();
        }
        Ok(permit)
    }

    /// The standby Off's job (`LightingJob::standby`) under `cleanup`, on the
    /// cleanup lane for `scope` until `deadline`, and how it ended:
    /// `Pending` when it never ran. It holds the session until its outcome
    /// is read (`Claim`), so one dropped after the lane registered the job
    /// latches the doubt, and one that may have submitted unconfirmed latches
    /// it too. The caller holds the gate
    /// (`turn_off_lighting_for_standby`). Only fatal admission evidence is an
    /// error.
    #[cfg(all(
        feature = "service-lighting-restore-v1",
        feature = "service-keyboard-driver-mode-v1"
    ))]
    async fn run_standby(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        cleanup: Arc<dyn Cleanup>,
        scope: CleanupScope,
        deadline: Instant,
    ) -> io::Result<LightingOutcome> {
        let permit = Arc::new(StandbyPermit {
            cleanup,
            job: LightingJob::standby(),
            fatal: self.fatal.clone(),
            registered: AtomicBool::new(false),
        });
        let claim = self
            .lighting
            .claim(self.doubt_at(None, true), Some(permit.clone()));
        let result = reader
            .mutate_cleanup_in(permit.clone(), scope, deadline)
            .await;
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        let outcome = permit.job.outcome();
        claim.settle(outcome.in_doubt());
        Ok(outcome)
    }

    /// Managed's pending refusal after a possible submission: a read-only
    /// job under this request's admission, which writes nothing, and whose
    /// complete read clears the latch. A correlated logo pair outside the
    /// contract is a complete read too: nothing is in doubt about what was
    /// sent, and the next write's own baseline refuses that pair. What it
    /// read is published either way.
    async fn resolve_lighting_doubt(
        &self,
        reader: &super::super::mailbox_read::ReadSource,
        storage: Arc<Storage>,
        fresh: Arc<dyn Fresh>,
        deadline: Instant,
    ) -> io::Result<Lit> {
        let permit = LightingPermit::new(
            self,
            fresh,
            storage,
            LightingJob::resolution(),
            Intent::Nothing,
        );
        let result = reader.mutate(permit.clone(), deadline).await;
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        let read = matches!(
            permit.job.outcome(),
            LightingOutcome::Observed | LightingOutcome::Malformed
        );
        let confirmation = permit.job.confirmation();
        if read {
            self.lighting
                .resolve(confirmation.brightness == Some(Some(0)));
        }
        Ok(Lit {
            outcome: Outcome::blocked(PENDING),
            publish: confirmation != LightingConfirmation::default(),
            confirmation,
        })
    }

    /// The owned renderer's keepalive on the origin tick, after the power
    /// check and before the keyboard Driver-mode step: one frame when it is
    /// due at `now`, managed `RunStreamAsync`'s idle frame every 5 s. The
    /// grid starts when the request that drew the renderer completed, and a
    /// late frame skips the instants it missed (`advance`). A frame goes at
    /// the first tick at or after its instant that finds the operation gate
    /// free, so it is late by up to one 500 ms tick, plus any request
    /// holding the gate; the frame's own job then takes its time. Each frame
    /// takes the owning request's fresh write admission. A frame refused
    /// before submission keeps the renderer and waits for the next instant;
    /// one that may have been submitted unconfirmed latches the doubt, which
    /// ends the renderer. The next instant follows the tick's instant plus
    /// the frame's own time, as managed advances from the instant observed
    /// after the write. A renderer that crossed a low-power boundary ends
    /// without a write (`crossed_low_power`). Only fatal admission evidence
    /// is an error.
    ///
    /// The step skips a gate a request holds, and waits for one a stream
    /// frame holds until that frame's deadline: the stream's own frames never
    /// cost it the clean reading they need (`confirm_stream_clean`).
    ///
    /// With the restore slice, every 30th tick also runs managed's 15 s
    /// restore pass after the owned renderer's step (`restore_lighting`); a
    /// pass due while a request holds the gate runs at the next tick that
    /// finds it free.
    pub(in super::super) async fn maintain_lighting(
        &self,
        mailbox: &MailboxSource,
        now: Instant,
    ) -> io::Result<()> {
        #[cfg(feature = "service-lighting-restore-v1")]
        let restore_due = self.lighting.ownership.tick(self.lighting_boundary());
        let started = Instant::now();
        let _serial = match self.gate.try_lock() {
            Ok(serial) => serial,
            Err(_) => {
                let Some(frame) = self.lighting.stream_hold.get() else {
                    return Ok(());
                };
                match tokio::time::timeout_at(frame, self.gate.lock()).await {
                    Ok(serial) => serial,
                    Err(_) => return Ok(()),
                }
            }
        };
        self.maintain_owner(mailbox, now, started).await?;
        #[cfg(feature = "service-lighting-restore-v1")]
        if restore_due {
            self.lighting.ownership.ran();
            // A held suppression stops the restore, so a display report whose
            // write is still owed goes first, as managed's does (14462).
            self.apply_owed_display(mailbox).await?;
            self.restore_lighting(mailbox, now).await?;
        }
        Ok(())
    }

    /// The owned renderer's step of the origin tick, under the gate the tick
    /// holds (`maintain_lighting`).
    async fn maintain_owner(
        &self,
        mailbox: &MailboxSource,
        now: Instant,
        started: Instant,
    ) -> io::Result<()> {
        // The console display's transitions, which managed's lifecycle loop
        // turns into display-off suppression requests (G14).
        #[cfg(all(
            feature = "service-lighting-policy-v1",
            feature = "service-profile-triggers-v1"
        ))]
        self.observe_console_display(mailbox).await?;
        if self.crossed_low_power() {
            self.retire_at_boundary();
            return Ok(());
        }
        let lighting = &self.lighting;
        let Some((renderer, sid, session, due, animated, class)) =
            lighting.owner.borrow().as_ref().map(|owner| {
                (
                    owner.renderer,
                    owner.sid.clone(),
                    owner.session,
                    owner.due,
                    owner.stream.is_some(),
                    owner.class,
                )
            })
        else {
            // No renderer: a frame the host input lost before it was submitted
            // owes the pair its one automatic recovery (Q8).
            #[cfg(feature = "service-lighting-input-v1")]
            return self.recover_lighting(mailbox).await;
            #[cfg(not(feature = "service-lighting-input-v1"))]
            return Ok(());
        };
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(());
        };
        if animated {
            return self.confirm_stream_clean(reader, &sid, session, now);
        }
        if now < due {
            return Ok(());
        }
        verify_retained_failure(&self.fatal)?;
        // The tick's instant on its own clock, after what this step took.
        let observed = || now + started.elapsed();
        reader.custody().verify_integrity()?;
        // Managed `RequiresReconciliation` (ServiceControlRuntime.cs 14432):
        // the keepalive waits, as for a refused capture.
        if reader.laptop_control_pause().is_some() {
            lighting.defer(advance(due, observed()));
            return Ok(());
        }
        // With the restore slice the keepalive takes the automatic lighting
        // capture: the locked console session's own renderer keeps its
        // frames, the user's override policy admits a present controller, and
        // without it a controller relinquishes the renderer and a detection
        // warning pauses it (managed's periodic relinquish).
        #[cfg(feature = "service-lighting-restore-v1")]
        let (storage, fresh) =
            match self.capture_automatic(&sid, session, reader.custody(), false)? {
                restore::Automatic::Write(storage, fresh) => (storage, fresh),
                restore::Automatic::Yield(decision) => {
                    if self.yield_lighting(decision) {
                        lighting.defer(advance(due, observed()));
                    }
                    return Ok(());
                }
                restore::Automatic::Refused(_) => {
                    lighting.defer(advance(due, observed()));
                    return Ok(());
                }
            };
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let (storage, fresh) = match self.capture(&sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if is_fatal_admission(&error) => return Err(error),
            Err(_) => {
                lighting.defer(advance(due, observed()));
                return Ok(());
            }
        };
        fresh.verify_health()?;
        let permit = LightingPermit::new(
            self,
            fresh,
            storage,
            LightingJob::keepalive(renderer).overlaid(lighting.overlay.clone()),
            Intent::Nothing,
        );
        let claim = lighting.claim(self.doubt_at(class, false), Some(permit.clone()));
        let result = reader
            .mutate(permit.clone(), Instant::now() + KEEPALIVE_BUDGET)
            .await;
        verify_retained_failure(&self.fatal)?;
        if let Err(error) = result
            && is_fatal_admission(&error)
        {
            return Err(error);
        }
        let in_doubt = permit.job.outcome().in_doubt();
        claim.settle(in_doubt);
        if !in_doubt {
            lighting.defer_from(due, advance(due, observed()));
            #[cfg(feature = "service-cooling-pad-v1")]
            lighting.mirror.publish(permit.job.take_written().as_ref());
        }
        Ok(())
    }

    /// Ends the owned renderer without a write, at Stop (managed's port
    /// disposal stops its stream) and after a low-power boundary, and
    /// forgets the session's layout byte, which the next session reads
    /// again.
    pub(in super::super) fn retire_renderer(&self) {
        self.lighting.retire();
        self.lighting.layout.set(None);
        // Managed clears the explicit ownership and the pause at the
        // boundary (`InvalidatePendingWriteConfirmations`, 18745-18761).
        #[cfg(feature = "service-lighting-restore-v1")]
        self.lighting.ownership.released();
    }

    /// The keyboard frames a cooling pad may mirror.
    #[cfg(feature = "service-cooling-pad-v1")]
    pub(in super::super) fn mirror_tap(&self) -> crate::cooling_pad::mirror::Tap {
        self.lighting.mirror.clone()
    }

    /// Ends a renderer a low-power boundary crossed (`crossed_low_power`),
    /// or the one the standby Off ends, without a write. With the restore
    /// slice it is first kept as the lifecycle candidate
    /// (`keep_for_lifecycle`), as managed's suspend invalidation keeps it.
    fn retire_at_boundary(&self) {
        #[cfg(feature = "service-lighting-restore-v1")]
        self.keep_for_lifecycle();
        self.retire_renderer();
    }

    /// Whether the owned renderer crossed a low-power boundary: the gate
    /// reads set now, or a suspend or resume arrived since it was drawn. The
    /// generation catches a boundary that came and went while requests held
    /// the gate from every tick, so the renderer ends at the first tick that
    /// finds the gate free, or at the next request, whichever comes first.
    fn crossed_low_power(&self) -> bool {
        let Some(boundary) = self
            .lighting
            .owner
            .borrow()
            .as_ref()
            .map(|owner| owner.boundary)
        else {
            return false;
        };
        boundary != self.lighting_boundary() || self.lighting_low_power()
    }

    /// The low-power generation a renderer is drawn under: every accepted
    /// suspend and resume advances it. `None` without a lifecycle reading,
    /// in a composition that reads none or while it is unreadable, which
    /// `lighting_low_power` reads as low power.
    fn lighting_boundary(&self) -> Option<u64> {
        #[cfg(any(
            feature = "service-profile-triggers-v1",
            feature = "service-keyboard-driver-mode-v1"
        ))]
        if let Some(read) = self.low_power.get() {
            return read().map(|transition| transition.generation);
        }
        None
    }

    /// Whether the low-power gate reads set, unreadable or exhausted, in the
    /// compositions that read it. Without either, each frame's own write
    /// admission is the only gate.
    fn lighting_low_power(&self) -> bool {
        #[cfg(feature = "service-profile-triggers-v1")]
        if self.in_low_power() {
            return true;
        }
        #[cfg(feature = "service-keyboard-driver-mode-v1")]
        if self.driver_mode_low_power() {
            return true;
        }
        false
    }
}

#[cfg(feature = "service-fan-stop-guardian-client-v1")]
impl Runtime {
    /// Whether the lighting doubt is latched: an unconfirmed lighting write,
    /// which managed counts as a pending write confirmation
    /// (`fan_stop::service`). One that was read since holds back lighting
    /// alone: no report of it is under way, so it is no reason to refuse and
    /// fence a Fan Stop, where managed's pending entry does both.
    pub(super) fn lighting_doubt_latched(&self) -> bool {
        self.lighting.latched()
    }
}

#[cfg(test)]
impl Runtime {
    /// Draws every later animation's palette from `random` (`Session::random`).
    pub(in super::super) fn script_lighting_random(
        &self,
        random: impl Fn() -> Box<dyn Random> + 'static,
    ) {
        self.lighting.random.replace(Some(Box::new(random)));
    }

    /// Holds the operation gate, as a request or the origin tick in flight
    /// does.
    pub(in super::super) fn hold_lighting_gate_for_tests(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.try_lock().unwrap()
    }

    /// Latches the lighting doubt, as an unconfirmed submission does.
    #[cfg(feature = "service-lighting-policy-v1")]
    pub(in super::super) fn latch_lighting_for_tests(&self) {
        self.lighting.latch(self.doubt_at(None, false));
    }

    /// Whether the lighting doubt is latched.
    pub(in super::super) fn lighting_latched_for_tests(&self) -> bool {
        self.lighting.latched()
    }

    /// The refresh rate the stream's cadence follows.
    #[cfg(feature = "service-profiles-v1")]
    pub(in super::super) fn lighting_rate_for_tests(&self) -> RefreshRate {
        self.lighting.rate.get()
    }

    /// When the owned renderer's next keepalive frame is due.
    pub(in super::super) fn keepalive_due_for_tests(&self) -> Option<Instant> {
        self.lighting.owner.borrow().as_ref().map(|owner| owner.due)
    }

    /// Withholds the semantic admission from later lighting requests.
    pub(in super::super) fn withhold_lighting_approval_for_tests(&self) {
        self.lighting.withheld.set(true);
    }

    /// Removes `effect` from the manifest's list for later lighting requests.
    pub(in super::super) fn unlist_lighting_effect_for_tests(&self, effect: &'static str) {
        self.lighting.unlisted.set(Some(effect));
    }
}

const UNAVAILABLE: &str = "Saved configuration or fresh admission is unavailable";
/// A capture or saved configuration that cannot be read.
fn unavailable(error: &io::Error) -> Outcome {
    unavailable_reply(UNAVAILABLE, error)
}

/// Managed's store while the low-power gate is set, before any other gate,
/// with no read or write. Only Windows battery classifies power without an
/// adapter reading, so a temporary override needs it, as an explicit thermal
/// request's deferred store does (`triggers::deferred_store_refusal`), and is
/// otherwise refused as `LOW_POWER_TEMPORARY`: stricter than managed, which
/// stores it with no power class (ServiceControlRuntime.cs 14903-14918). A
/// persistent override and a clear carry no power class. The reply is
/// managed's committed message, Stored. With the restore slice the stored
/// intent is owed after standby and the reply says so
/// (`Runtime::defer_for_standby`); without it nothing applies the intent
/// after standby, so the reply makes no such promise.
#[cfg(feature = "service-profile-triggers-v1")]
fn store_deferred(
    storage: &Storage,
    fresh: &dyn Fresh,
    value: Option<&LightingOverride>,
) -> io::Result<Lit> {
    use crate::service_status::LIGHTING_PERSISTENT;
    if !fresh.authorize_storage() {
        return Ok(Lit::refused(Outcome::blocked(ADMISSION)));
    }
    let temporary = value.is_some_and(|value| value.lifetime != LIGHTING_PERSISTENT);
    let power = if temporary {
        match (fresh.on_battery(), fresh.power_generation()) {
            (Some(true), Some(generation)) => {
                storage.observe_power(1, generation)?;
                1
            }
            (Some(true), None) => return Ok(Lit::refused(Outcome::blocked(ADMISSION))),
            _ => return Ok(Lit::refused(Outcome::blocked(LOW_POWER_TEMPORARY))),
        }
    } else {
        -1
    };
    if let Err(error) = storage.save_lighting(value, power) {
        if is_fatal_admission(&error) {
            return Err(error);
        }
        return Ok(Lit::refused(rejected(&error)));
    }
    Ok(Lit {
        outcome: Outcome {
            status: STORED,
            message: if value.is_some() { COMMITTED } else { CLEARED }.into(),
        },
        publish: true,
        confirmation: LightingConfirmation::default(),
    })
}

#[cfg(feature = "service-profiles-v1")]
#[path = "lighting_controls.rs"]
mod controls;
#[cfg(feature = "service-profiles-v1")]
pub(in super::super) use controls::{StepRequest, lifetime as step_lifetime};
#[cfg(feature = "service-dynamic-lighting-v1")]
#[path = "lighting_advisory.rs"]
mod advisory;
#[cfg(feature = "service-lighting-policy-v1")]
#[path = "lighting_policy.rs"]
mod policy;
#[cfg(feature = "service-lighting-policy-v1")]
pub(in super::super) use policy::PolicyRequest as LightingPolicyRequest;
#[cfg(feature = "service-lighting-policy-v1")]
#[path = "lighting_suppression.rs"]
mod suppression;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::performance::LightingReading;
    use openblade_domain::profile_set::RgbColor;

    fn off(logo: Option<i32>) -> LightingSettings {
        let mut settings = LightingSettings::off();
        settings.logo_mode = logo.map(openblade_domain::profile_set::LogoLightingMode);
        settings
    }

    #[test]
    fn the_table_admits_off_static_and_the_streamed_effects_with_every_logo_mode() {
        assert_eq!(
            target(&off(None), true, &lighting_lists),
            Some(Request::Off(LightingTarget {
                brightness: 0,
                logo: None
            }))
        );
        let lit = |logo: Option<i32>| {
            let color = RgbColor {
                red: 0x47,
                green: 0xe1,
                blue: 0x0c,
            };
            let mut settings = LightingSettings::of(
                LightingEffect::STATIC,
                color,
                77,
                LightingParameters::Static { color },
            );
            settings.logo_mode = logo.map(openblade_domain::profile_set::LogoLightingMode);
            settings
        };
        for (wire, mode) in [
            (0, LogoMode::Static),
            (1, LogoMode::Breathing),
            (2, LogoMode::Off),
        ] {
            let Some(Request::Off(off)) = target(&off(Some(wire)), true, &lighting_lists) else {
                panic!("an Off request");
            };
            assert_eq!(off.logo, Some(mode));
            assert_eq!(
                target(&lit(Some(wire)), true, &lighting_lists),
                Some(Request::Lit {
                    brightness: 0xc5,
                    logo: Some(mode),
                    effect: Effect::Static,
                    color: Rgb {
                        red: 0x47,
                        green: 0xe1,
                        blue: 0x0c
                    },
                    timeline: None,
                })
            );
            assert_eq!(logo_wire(mode), wire);
        }
        // A legacy Static request without parameters stays refused (L2).
        let mut legacy = lit(None);
        legacy.parameters = None;
        assert_eq!(target(&legacy, true, &lighting_lists), None);
        // Managed `CreateEffect` for each streamed effect, and its refusals.
        let red = RgbColor {
            red: 200,
            green: 1,
            blue: 2,
        };
        let blue = RgbColor {
            red: 3,
            green: 4,
            blue: 250,
        };
        let (r, b) = (rgb(&red), rgb(&blue));
        let of = |effect, parameters| LightingSettings::of(effect, red, 50, parameters);
        use LightingParameters as P;
        let cases = vec![
            (
                of(LightingEffect::SPECTRUM, P::SpectrumCycling),
                Some(Effect::Spectrum),
            ),
            (
                of(
                    LightingEffect::BREATHING,
                    P::Breathing {
                        color_mode: WireColorMode::DUAL,
                        primary_color: Some(red),
                        secondary_color: Some(blue),
                    },
                ),
                Some(Effect::Breathing {
                    mode: ColorMode::Dual,
                    primary: Some(r),
                    secondary: Some(b),
                }),
            ),
            (
                of(
                    LightingEffect::BREATHING,
                    P::Breathing {
                        color_mode: WireColorMode::SINGLE,
                        primary_color: None,
                        secondary_color: None,
                    },
                ),
                None,
            ),
            (
                of(
                    LightingEffect::BREATHING,
                    P::Breathing {
                        color_mode: WireColorMode::RANDOM,
                        primary_color: Some(red),
                        secondary_color: None,
                    },
                ),
                Some(Effect::Breathing {
                    mode: ColorMode::Random,
                    primary: None,
                    secondary: None,
                }),
            ),
            (
                of(
                    LightingEffect::WAVE,
                    P::Wave {
                        direction: Direction::SECOND,
                    },
                ),
                Some(Effect::Wave { rightward: true }),
            ),
            (
                of(
                    LightingEffect::WHEEL,
                    P::Wheel {
                        direction: Direction::FIRST,
                    },
                ),
                Some(Effect::Wheel {
                    counterclockwise: false,
                }),
            ),
            (
                of(
                    LightingEffect::TIDAL,
                    P::Tidal {
                        primary_color: red,
                        secondary_color: blue,
                        random_colors: false,
                        direction: Direction::FIRST,
                    },
                ),
                Some(Effect::Tidal {
                    primary: r,
                    secondary: b,
                    random: false,
                    rightward: false,
                }),
            ),
            (
                of(
                    LightingEffect::STARLIGHT,
                    P::Starlight {
                        color_mode: WireColorMode::SINGLE,
                        primary_color: Some(blue),
                        secondary_color: None,
                        duration: LightingDuration::LONG,
                    },
                ),
                Some(Effect::Starlight {
                    mode: ColorMode::Single,
                    primary: Some(b),
                    secondary: None,
                    duration: 20_000_000,
                }),
            ),
            (of(LightingEffect::FIRE, P::Fire), Some(Effect::Fire)),
            // Fire parameters under another effect.
            (of(LightingEffect::STATIC, P::Fire), None),
        ];
        // The host-rendered effects are refused without their feature.
        #[cfg(not(feature = "service-lighting-effects-v2"))]
        let cases = {
            let mut cases = cases;
            cases.push((
                of(
                    LightingEffect::REACTIVE,
                    P::Reactive {
                        color: red,
                        duration: LightingDuration::SHORT,
                    },
                ),
                None,
            ));
            cases.push((of(LightingEffect::RIPPLE, P::Ripple { color: red }), None));
            cases
        };
        for (settings, expected) in cases {
            let request = target(&settings, true, &lighting_lists);
            assert_eq!(
                request,
                expected.map(|effect| Request::Lit {
                    brightness: 0x80,
                    logo: None,
                    effect,
                    color: r,
                    timeline: None,
                }),
                "{settings:?}"
            );
        }
        // Managed's legacy Spectrum and Breathing without parameters.
        let mut legacy = of(LightingEffect::BREATHING, P::SpectrumCycling);
        legacy.parameters = None;
        assert_eq!(
            target(&legacy, true, &lighting_lists),
            Some(Request::Lit {
                brightness: 0x80,
                logo: None,
                effect: Effect::Breathing {
                    mode: ColorMode::Single,
                    primary: Some(r),
                    secondary: None,
                },
                color: r,
                timeline: None,
            })
        );
        let mut keyboard = off(None);
        keyboard.controls_keyboard_effect = true;
        assert_eq!(target(&keyboard, true, &lighting_lists), None);
        // Without the pinned semantic admission the table admits nothing.
        assert_eq!(target(&off(None), false, &lighting_lists), None);
        assert_eq!(target(&lit(Some(0)), false, &lighting_lists), None);
    }

    /// An Off job ends the renderer once it may have changed what the
    /// renderer drew; one that stopped before a setter, or restored its
    /// confirmed baseline, keeps it.
    #[test]
    fn an_off_job_retires_the_renderer_once_it_may_have_written() {
        for outcome in [
            LightingOutcome::Observed,
            LightingOutcome::Written,
            LightingOutcome::Interrupted,
            LightingOutcome::InDoubt("x"),
            LightingOutcome::Unconfirmed("x"),
            LightingOutcome::Mismatched {
                failure: "x",
                restored: Some(false),
            },
            LightingOutcome::Mismatched {
                failure: "x",
                restored: None,
            },
        ] {
            assert!(retires_renderer(outcome), "{outcome:?}");
        }
        for outcome in [
            LightingOutcome::Refused,
            LightingOutcome::Pending,
            LightingOutcome::Unread("x"),
            LightingOutcome::Malformed,
            LightingOutcome::Unpaced,
            LightingOutcome::Mismatched {
                failure: "x",
                restored: Some(true),
            },
        ] {
            assert!(!retires_renderer(outcome), "{outcome:?}");
        }
    }

    /// A late keepalive skips the 5 s instants it missed, on its first
    /// frame's grid (managed `AdvanceFrameDeadline`).
    #[test]
    fn the_keepalive_grid_skips_missed_instants() {
        let due = Instant::now();
        assert_eq!(advance(due, due - Duration::from_millis(1)), due);
        assert_eq!(advance(due, due), due + KEEPALIVE_INTERVAL);
        assert_eq!(
            advance(due, due + Duration::from_millis(10_500)),
            due + KEEPALIVE_INTERVAL * 3
        );
    }
    /// Every job outcome's managed reply, and which ones latch.
    #[test]
    fn each_outcome_replies_as_managed_and_only_doubt_latches() {
        let indeterminate = |reason: &str| format!("Lighting write is indeterminate: {reason}");
        let not_submitted = "Lighting write was not applied: Current lighting write admission is unavailable; no lighting setter was submitted.";
        let cases: Vec<(LightingOutcome, u8, String, bool)> = vec![
            (LightingOutcome::Observed, APPLIED, ALREADY.into(), false),
            (LightingOutcome::Written, FAILED, MISMATCH.into(), false),
            (
                LightingOutcome::Unconfirmed("Lighting brightness could not be read."),
                FAILED,
                indeterminate("Lighting brightness could not be read."),
                true,
            ),
            (
                LightingOutcome::Mismatched {
                    failure: "Lighting brightness did not match independent readback.",
                    restored: Some(true),
                },
                FAILED,
                indeterminate("Lighting brightness did not match independent readback."),
                false,
            ),
            (
                LightingOutcome::Mismatched {
                    failure: "x",
                    restored: Some(false),
                },
                FAILED,
                indeterminate(ROLLBACK),
                false,
            ),
            (
                LightingOutcome::Mismatched {
                    failure: "x",
                    restored: None,
                },
                FAILED,
                indeterminate(ROLLBACK),
                true,
            ),
            (
                LightingOutcome::InDoubt(
                    "A logo command may have been submitted and was not confirmed.",
                ),
                FAILED,
                indeterminate("A logo command may have been submitted and was not confirmed."),
                true,
            ),
            (
                LightingOutcome::Interrupted,
                FAILED,
                indeterminate(PARTIAL),
                false,
            ),
            (
                LightingOutcome::Unread("Logo lighting could not be read."),
                FAILED,
                "Lighting could not be read before writing: Logo lighting could not be read."
                    .into(),
                false,
            ),
            (
                LightingOutcome::Malformed,
                FAILED,
                "Lighting could not be read before writing: Logo lighting response was malformed or unsupported.".into(),
                false,
            ),
            (
                LightingOutcome::Unpaced,
                FAILED,
                "Lighting write was not applied: The remaining request time cannot cover this recipe at the measured device pace; no lighting setter was submitted.".into(),
                false,
            ),
            (LightingOutcome::Stored, 2, UNSUPPORTED.into(), false),
            (LightingOutcome::Refused, FAILED, not_submitted.into(), false),
            (LightingOutcome::Pending, FAILED, not_submitted.into(), false),
            (LightingOutcome::Rendered, APPLIED, RENDERED.into(), false),
            (
                LightingOutcome::Unavailable,
                FAILED,
                "Lighting write was not applied: The keyboard matrix collection is unavailable; no lighting setter was submitted.".into(),
                false,
            ),
        ];
        for (outcome, status, message, doubt) in cases {
            let job = LightingJob::recorded(None, outcome, None);
            let reply = reply(&job);
            assert_eq!(
                (reply.status, reply.message.as_str(), outcome.in_doubt()),
                (status, message.as_str(), doubt),
                "{outcome:?}"
            );
        }
    }

    /// A written job is confirmed only when its final read confirms every
    /// member its target sets (`LightingTarget::matches`).
    #[test]
    fn a_written_job_is_confirmed_by_a_matching_final_read_only() {
        let target = LightingTarget {
            brightness: 0,
            logo: Some(LogoMode::Off),
        };
        let written = |reading: LightingReading| {
            let job = LightingJob::recorded(Some(target), LightingOutcome::Written, Some(reading));
            reply(&job).message
        };
        assert_eq!(
            written(LightingReading {
                brightness: Some(0),
                logo: Some(LogoMode::Off),
            }),
            CONFIRMED
        );
        assert_eq!(
            written(LightingReading {
                brightness: Some(0),
                logo: Some(LogoMode::Static),
            }),
            MISMATCH
        );
    }
}
