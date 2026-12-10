//! The host lighting input on exact RZ09-0581 (slice L4d): the key pulses of
//! Reactive and Ripple, the session frames of Ambient Awareness and Audio
//! Meter, and the playback mute indicator, as managed's `PulseReactiveKeyAsync`,
//! `PushAmbientLightingFrameAsync` and `SetPlaybackMuteIndicatorAsync` serve
//! them (ServiceControlRuntime.cs 5325-5664, `ProductionLightingPort`).
//!
//! | Input | Managed | Native |
//! |---|---|---|
//! | `pulseReactiveKey` | the ladder, then a queue of 1024 trimmed to 256, a stream wake and no gate | the same ladder (`policy::pulse_input`), the same queue on the renderer's stream, a wake, no gate and no hardware |
//! | `pushAmbientLightingFrame` | the ladder, the frame in the effect, one write under the port's gate | the same ladder, the frame in the animation's single slot, one frame through `Runtime::input_frame` |
//! | `setPlaybackMuteIndicator` | the flag, and one redraw of an active effect, restored on failure | the flag (`Overlay`), and one redraw of an animated renderer, restored on failure |
//!
//! Every frame goes through the already admitted 03/0B matrix path
//! (`Runtime::submit_frame`) with the same admission as the stream's own: the
//! gate, the low-power boundary, a clean controller reading no older than one
//! second and its frame admission (`Clean::admits`), the frame budget and the
//! claim. No command is added.
//!
//! Deviations from managed, each named by a test or the guide
//! (docs/windows-native-lighting.md):
//!
//! - A frame waits for the operation gate only for the frame budget, and then
//!   replies Blocked, `INPUT_BUSY` (managed's port waits without a bound). The
//!   producer is paced by its own replies, so it skips the frame.
//! - A frame with no clean reading replies that laptop controls are
//!   unavailable, where managed writes; the stored frame is drawn by the next
//!   push.
//! - Controls are unavailable while a laptop-control record pauses writes or
//!   the Fan Stop guardian blocks hardware. Managed also reads its cached
//!   `DeviceVerified` and power source; native publishes `deviceVerified`
//!   only from a device-reading mutation, and refuses a frame at the frame
//!   admission instead.
//! - A mute change over a Static renderer redraws at the next origin tick (at
//!   most 500 ms) through the keepalive job, which carries the overlay; only
//!   an animated renderer is redrawn at once.
//! - A recovery (Q8) publishes no message and writes no history text, where
//!   managed records it in both; a renderer a recovery drew owes none again.
//! - Without the restore slice, the unmute's reconciliation (managed
//!   `ReconcileUnmutedLightingRendererAsync`) is not run; with it, it runs
//!   the owed recovery at once (`Runtime::reconcile_unmuted`).
use super::super::{Caller, MailboxSource, Outcome, Runtime, verify_retained_failure};
use super::{Session, Unwritten, policy, stream};
use crate::{
    discovery::performance::{Rgb, stream_report},
    service_status::{AmbientFrame, LightingView, ReactiveKeyPulse, StatusRequest},
};
use openblade_domain::lighting_policy::{
    self as domain, InputAdmission, PULSE_QUEUE_LIMIT, PULSE_QUEUE_TRIM, Reply,
};
use openblade_protocol::lighting::matrix::SLOT_COUNT;
use std::{io, rc::Rc, time::Duration};
use tokio::{
    sync::MutexGuard,
    time::{Instant, timeout_at},
};

/// The bound on the one automatic recovery's capture, classification and
/// apply: inside a keepalive's, since it runs on the origin tick.
const RECOVERY_BUDGET: Duration = Duration::from_secs(2);

/// One key pulse waiting for the stream's next frame.
pub(super) struct Pulse {
    /// The canvas slot, bounded by the matrix before it is queued. A hole is
    /// queued and dropped when the animation refuses it, as managed does.
    slot: usize,
    /// When the producer observed the press on the Service's clock, if it
    /// stamped one (`observed_instant`).
    observed: Option<Instant>,
}

impl stream::Stream {
    /// Managed `PulseReactiveKeyAsync`'s enqueue: a queue at its limit first
    /// trims to its target by dropping the oldest, then the pulse joins it,
    /// and the next frame is due now (managed's stream wake renders at once).
    fn queue_pulse(&mut self, pulse: Pulse, now: Instant) {
        if self.pulses.len() >= PULSE_QUEUE_LIMIT {
            while self.pulses.len() > PULSE_QUEUE_TRIM {
                self.pulses.pop_front();
            }
        }
        self.pulses.push_back(pulse);
        let due = stream::ticks(self.started, now);
        self.next = Some(self.next.map_or(due, |next| next.min(due)));
    }

    /// Managed's drain at a frame: every queued pulse enters the animation
    /// at where `pulse_elapsed` places it, oldest first. A stamp that does not
    /// postdate the effect's start counts as none.
    pub(super) fn drain_pulses(&mut self, now: Instant) {
        let fallback = stream::ticks(self.started, now);
        while let Some(pulse) = self.pulses.pop_front() {
            let observed = pulse
                .observed
                .filter(|&at| at > self.started)
                .map(|at| stream::ticks(self.started, at));
            self.animation
                .pulse(pulse.slot, domain::pulse_elapsed(observed, fallback));
        }
    }
}

/// How `Runtime::input_frame` ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Frame {
    /// The frame was written.
    Written,
    /// No frame was written and none may have been submitted: the renderer
    /// is gone, a boundary ended it, or no clean reading admits a frame.
    Unavailable,
    /// The frame was refused or may have been submitted: the renderer ended,
    /// `Faulted` is owed publication, and an unconfirmed one latched the
    /// doubt.
    Failed,
}

/// The one automatic recovery a pair is owed (Q8), with the low-power
/// generation its renderer was drawn under: a suspend and resume since then
/// clears it, as managed clears its candidate at the boundary.
#[derive(Clone)]
pub(super) struct Recovery {
    sid: String,
    session: u32,
    boundary: Option<u64>,
}

/// What an automatic restore owes, in one slot: managed's
/// `faultedLightingRecoveryCandidate` (`Faulted`, the one recovery a frame
/// known unsent owes, Q8) and, with the restore slice, its
/// `pendingLightingRestore` (`Pending`, which the startup, resume and
/// arrival restores of slice L4f arm).
#[derive(Clone)]
pub(super) enum RestoreCandidate {
    Faulted(Recovery),
    #[cfg(feature = "service-lighting-restore-v1")]
    #[allow(dead_code, reason = "slice L4f arms the pending restore")]
    Pending(super::restore::Pending),
}

impl Session {
    /// Ends the renderer after a frame that was refused or not confirmed
    /// (managed publishes `Faulted` and clears the renderer). A frame known
    /// not to have been submitted also owes the pair one automatic recovery
    /// (Q8); one that may have been submitted owes none, and the next request
    /// resolves it read-only (`Claim::settle` latched it).
    pub(super) fn end_faulted(&self, unwritten: Unwritten) {
        // A renderer a recovery drew owes none (read before `retire` clears it).
        let owed = matches!(unwritten, Unwritten::Unsent) && !self.recovered.get();
        let who = self.owner.borrow().as_ref().map(|owner| Recovery {
            sid: owner.sid.clone(),
            session: owner.session,
            boundary: owner.boundary,
        });
        self.retire();
        self.faulted.set(true);
        self.republish.set(true);
        if owed {
            self.arm_recovery(who);
        }
    }

    /// A frame was confirmed written: a renderer a recovery drew has proved the
    /// refusal that ended its predecessor is over, so a later one is owed its
    /// own recovery again, as managed's is.
    pub(super) fn frame_written(&self) {
        self.recovered.set(false);
    }

    /// A renderer ended or began other than by a failed frame: the fault it
    /// left and the recovery it was owed are gone. A recovery is owed to the
    /// renderer a frame failed, and only until anything replaces or ends it.
    pub(super) fn clear_fault(&self) {
        self.faulted.set(false);
        let mut candidate = self.candidate.borrow_mut();
        if matches!(*candidate, Some(RestoreCandidate::Faulted(_))) {
            *candidate = None;
        }
        self.recovered.set(false);
    }

    /// Owes `who` one automatic recovery of the renderer a known-unsent frame
    /// ended (`RestoreCandidate::Faulted`). The unmute's reconciliation runs
    /// what this seam armed (`Runtime::reconcile_unmuted`).
    pub(super) fn arm_recovery(&self, who: Option<Recovery>) {
        if let Some(who) = who {
            *self.candidate.borrow_mut() = Some(RestoreCandidate::Faulted(who));
        }
    }

    /// The recovery owed now, if any.
    fn owed_recovery(&self) -> Option<Recovery> {
        match self.candidate.borrow().as_ref() {
            Some(RestoreCandidate::Faulted(recovery)) => Some(recovery.clone()),
            _ => None,
        }
    }

    /// The stream of the owned renderer, when it has one.
    fn with_stream<T>(&self, run: impl FnOnce(&mut stream::Stream) -> T) -> Option<T> {
        let mut owner = self.owner.borrow_mut();
        owner
            .as_mut()
            .and_then(|owner| owner.stream.as_mut())
            .map(run)
    }
}

/// The Service's instant of a pulse stamped `observed` on the QPC clock, when
/// `qpc` is the counter now at `frequency` ticks a second and `now` the
/// instant it was read at. A stamp in the future, or one the counter cannot
/// have produced, is none (`pulse_elapsed` then falls back to the drain's
/// own time).
fn observed_instant(observed: i64, qpc: i64, frequency: i64, now: Instant) -> Option<Instant> {
    if frequency <= 0 || observed > qpc || observed <= 0 {
        return None;
    }
    let age = u128::try_from(qpc - observed).ok()?;
    let nanos = age.checked_mul(1_000_000_000)? / u128::try_from(frequency).ok()?;
    now.checked_sub(Duration::from_nanos(u64::try_from(nanos).ok()?))
}

/// The machine's QPC reading and frequency, which managed's producer stamps
/// with (`Stopwatch.GetTimestamp`). `None` if the clock cannot be read.
#[cfg(not(test))]
#[allow(unsafe_code)]
fn qpc() -> Option<(i64, i64)> {
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    let (mut count, mut frequency) = (0, 0);
    // SAFETY: writable outputs, and neither call can fail on Windows XP or later.
    let read = unsafe {
        QueryPerformanceCounter(&mut count) != 0 && QueryPerformanceFrequency(&mut frequency) != 0
    };
    read.then_some((count, frequency))
}

/// Tests stamp no pulse by QPC: they queue an instant (`pulse_at`).
#[cfg(test)]
fn qpc() -> Option<(i64, i64)> {
    None
}

/// What a request on a lighting input connection may be.
enum Input {
    Pulse(ReactiveKeyPulse),
    Ambient(AmbientFrame),
    Mute(bool),
    Uniform,
}

impl Input {
    fn of(request: &StatusRequest) -> Option<Self> {
        Some(match request {
            StatusRequest::PulseReactiveKey { pulse, .. } => Self::Pulse(*pulse),
            StatusRequest::PushAmbientLightingFrame { rgb_bytes, .. } => {
                Self::Ambient(rgb_bytes.clone())
            }
            StatusRequest::SetPlaybackMuteIndicator { muted, .. } => Self::Mute(*muted),
            StatusRequest::PushUniformLightingFrame { .. } => Self::Uniform,
            _ => return None,
        })
    }
}

/// A connection's handle on the lighting input: the runtime and the narrow
/// views it reads, taken under the source lock once, so a stream of frames
/// never queues on that lock (`readiness::lighting_connection`). The runtime
/// is single-threaded, so the handle needs no lock of its own.
pub(crate) struct LightingInput {
    runtime: Runtime,
    mailbox: MailboxSource,
    /// The latest published lighting members (the delegation).
    view: Box<dyn Fn() -> LightingView>,
    /// Publishes the status again, with the ownership as it is now.
    publish: Box<dyn Fn() -> io::Result<()>>,
}

impl LightingInput {
    pub(in super::super::super) fn new(
        runtime: Runtime,
        mailbox: MailboxSource,
        view: Box<dyn Fn() -> LightingView>,
        publish: Box<dyn Fn() -> io::Result<()>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            runtime,
            mailbox,
            view,
            publish,
        })
    }

    /// One request of a lighting input connection, for `caller` the active
    /// console pair and `sid`: its reply. A failure that ended the renderer
    /// publishes `Faulted` before it returns. Only fatal admission evidence is
    /// an error.
    pub(in super::super::super) async fn serve(
        &self,
        request: &StatusRequest,
        caller: Caller,
        sid: &str,
    ) -> io::Result<Outcome> {
        verify_retained_failure(&self.runtime.fatal)?;
        let Some(input) = Input::of(request) else {
            return Ok(Outcome::blocked(crate::service_status::UNSUPPORTED));
        };
        let (reply, publish) = match input {
            Input::Pulse(pulse) => (
                self.runtime.lighting_pulse(
                    self.admission(),
                    pulse.matrix_slot,
                    pulse.observed_timestamp,
                ),
                false,
            ),
            Input::Ambient(frame) => {
                self.runtime
                    .lighting_frame(self.admission(), &frame)
                    .await?
            }
            Input::Mute(muted) => {
                let (reply, publish) = self
                    .runtime
                    .lighting_mute(self.admission(), muted, Instant::now())
                    .await?;
                #[cfg(feature = "service-lighting-restore-v1")]
                let publish = publish
                    || (!muted
                        && reply.status == domain::Status::Applied
                        && self.runtime.reconcile_unmuted(&self.mailbox).await?);
                (reply, publish)
            }
            // L4a's refusal-only ladder: the exact model has no uniform frame.
            Input::Uniform => {
                let outcome = self
                    .runtime
                    .lighting_policy(
                        &self.mailbox,
                        caller,
                        sid,
                        policy::PolicyRequest::Uniform,
                        &|| (self.view)(),
                    )
                    .await?
                    .0;
                return Ok(outcome);
            }
        };
        if publish {
            self.runtime.lighting.republish.set(false);
            (self.publish)()?;
        }
        Ok(policy::reply(reply))
    }

    /// What the ladders read before they look at the renderer.
    fn admission(&self) -> InputAdmission {
        let reader = match &self.mailbox {
            MailboxSource::Reader(reader) => Some(reader),
            _ => None,
        };
        // The pause covers the Fan Stop guardian's block (`fan_stop_startup`
        // `pause` reads its fence and its delegation), as managed's unavailable
        // controls do; a frame also checks the block itself after the gate
        // wait (`input_frame`), where no pause is read.
        let paused = reader.is_none_or(|reader| reader.laptop_control_pause().is_some());
        InputAdmission {
            low_power: self.runtime.lighting_low_power(),
            delegated: (self.view)().delegated,
            controls_unavailable: paused,
            device: reader.is_some(),
            ownership: reader.map_or(domain::Ownership::None, |reader| {
                self.runtime.lighting_ownership(reader.custody().as_ref())
            }),
        }
    }
}

impl Runtime {
    /// `pulseReactiveKey`: the ladder, the slot bound, then the pulse joins the
    /// renderer's queue and wakes its stream. It takes no gate and touches no
    /// hardware, as managed's pulse bypasses its operation gate.
    /// `observed_timestamp` is the producer's QPC stamp, if any.
    fn lighting_pulse(
        &self,
        admission: InputAdmission,
        slot: u8,
        observed_timestamp: Option<i64>,
    ) -> Reply {
        let observed = observed_timestamp
            .zip(qpc())
            .and_then(|(stamp, (qpc, hz))| observed_instant(stamp, qpc, hz, Instant::now()));
        self.pulse_at(admission, slot, observed, Instant::now())
    }

    /// `lighting_pulse` with the pulse's stamp already on the Service's clock.
    fn pulse_at(
        &self,
        admission: InputAdmission,
        slot: u8,
        observed: Option<Instant>,
        now: Instant,
    ) -> Reply {
        if let Some(refusal) = domain::pulse_input(admission) {
            return refusal;
        }
        // Managed rejects a slot past the reviewed map before it queues, which
        // its runtime reports as a failure to apply.
        let slot = usize::from(slot);
        if slot >= SLOT_COUNT {
            return domain::PULSE_FAILED;
        }
        let queued = self.lighting.with_stream(|stream| {
            stream.queue_pulse(Pulse { slot, observed }, now);
        });
        if queued.is_none() {
            return domain::PULSE_FAILED;
        }
        self.lighting.wake.notify_one();
        domain::PULSE_APPLIED
    }

    /// `pushAmbientLightingFrame`: the ladder, the frame in the animation, one
    /// frame drawn now. The reply and whether the status is published again.
    async fn lighting_frame(
        &self,
        admission: InputAdmission,
        frame: &AmbientFrame,
    ) -> io::Result<(Reply, bool)> {
        if let Some(refusal) = domain::ambient_input(admission, true) {
            return Ok((refusal, false));
        }
        let bytes = frame.bytes();
        let mut slots = [Rgb::default(); SLOT_COUNT];
        for (slot, color) in slots.iter_mut().zip(bytes.as_chunks::<3>().0) {
            *slot = Rgb {
                red: color[0],
                green: color[1],
                blue: color[2],
            };
        }
        // The frame is stored under the gate, after the wait, so a Busy reply
        // leaves nothing a stream frame could draw.
        let Some(serial) = self.input_gate().await else {
            return Ok((domain::INPUT_BUSY, false));
        };
        let stored = self
            .lighting
            .with_stream(|stream| stream.animation.session_frame(slots));
        if stored != Some(true) {
            return Ok((domain::AMBIENT_FAILED, false));
        }
        Ok(match self.input_frame(&serial).await? {
            Frame::Written => (domain::AMBIENT_APPLIED, false),
            Frame::Unavailable => (
                domain::ambient_input(
                    InputAdmission {
                        controls_unavailable: true,
                        ..admission
                    },
                    true,
                )
                .unwrap_or(domain::AMBIENT_FAILED),
                false,
            ),
            Frame::Failed => (domain::AMBIENT_FAILED, true),
        })
    }

    /// `setPlaybackMuteIndicator`: the ladder, the flag, and one redraw of an
    /// animated renderer. A frame that does not go restores the flag, as managed
    /// restores it, so the indicator never claims what the keyboard does not
    /// show.
    async fn lighting_mute(
        &self,
        admission: InputAdmission,
        muted: bool,
        now: Instant,
    ) -> io::Result<(Reply, bool)> {
        if let Some(refusal) = domain::mute_input(admission) {
            return Ok((refusal, false));
        }
        if !self.lighting.animated() {
            // A Static renderer draws it with its next keepalive frame, which
            // carries the overlay; no renderer only keeps the flag.
            if self.lighting.overlay.set(muted) != muted {
                self.lighting.defer(now);
            }
            return Ok((domain::mute_applied(muted), false));
        }
        // The flag changes under the gate, after the wait, so a Busy reply
        // leaves no flag a stream frame could draw.
        let Some(serial) = self.input_gate().await else {
            return Ok((domain::MUTE_BUSY, false));
        };
        let previous = self.lighting.overlay.set(muted);
        if previous == muted {
            return Ok((domain::mute_applied(muted), false));
        }
        let restore = |reply: Reply, publish: bool| {
            self.lighting.overlay.set(previous);
            (reply, publish)
        };
        Ok(match self.input_frame(&serial).await? {
            Frame::Written => (domain::mute_applied(muted), false),
            Frame::Unavailable => restore(
                domain::mute_input(InputAdmission {
                    controls_unavailable: true,
                    ..admission
                })
                .unwrap_or(domain::MUTE_FAILED),
                false,
            ),
            Frame::Failed => restore(domain::MUTE_FAILED, true),
        })
    }

    /// The operation gate, waited for at most the frame budget (`INPUT_BUSY`
    /// when it stays busy): the origin tick waits for a frame the same way.
    async fn input_gate(&self) -> Option<MutexGuard<'_, ()>> {
        timeout_at(
            Instant::now() + self.lighting.frame_budget(),
            self.gate.lock(),
        )
        .await
        .ok()
    }

    /// One frame of the animated renderer drawn now, outside its cadence, for
    /// a session frame or an overlay change. It is `stream_frame` without the
    /// due check and in the same order: the gate, a low-power boundary, a
    /// clean controller reading no older than a second and its frame
    /// admission, the frame budget, the claim and a retire on failure.
    ///
    /// The caller holds the gate (`input_gate`), so it can change what the
    /// frame draws under it. Only fatal admission evidence is an error.
    pub(super) async fn input_frame(&self, _serial: &MutexGuard<'_, ()>) -> io::Result<Frame> {
        let lighting = &self.lighting;
        verify_retained_failure(&self.fatal)?;
        if self.crossed_low_power() {
            self.retire_renderer();
            return Ok(Frame::Unavailable);
        }
        let Some(port) = lighting.stream.get().cloned() else {
            return Ok(Frame::Unavailable);
        };
        if lighting.latched() {
            return Ok(Frame::Unavailable);
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        if self.fan_stop_blocks_hardware() {
            return Ok(Frame::Unavailable);
        }
        let now = Instant::now();
        let report = {
            let mut guard = lighting.owner.borrow_mut();
            let Some(owner) = guard.as_mut() else {
                return Ok(Frame::Unavailable);
            };
            let layout = owner.renderer.layout;
            let Some(stream) = owner.stream.as_mut() else {
                return Ok(Frame::Unavailable);
            };
            // The clean reading and its frame admission come first, as a
            // stream frame's: a refused chance writes nothing.
            if !stream.admits(now) {
                return Ok(Frame::Unavailable);
            }
            stream.drain_pulses(now);
            let elapsed = stream::ticks(stream.started, now);
            match stream_report(&mut stream.animation, layout, elapsed, &lighting.overlay) {
                Some(report) => report,
                // The effect drew nothing: nothing was sent.
                None => {
                    drop(guard);
                    lighting.end_unwritten(Unwritten::Unsent);
                    return Ok(Frame::Failed);
                }
            }
        };
        match self.submit_frame(&port, report).await? {
            Ok(()) => Ok(Frame::Written),
            Err(unwritten) => {
                lighting.end_unwritten(unwritten);
                Ok(Frame::Failed)
            }
        }
    }

    /// Managed `ReconcileUnmutedLightingRendererAsync` (5666-5688), after an
    /// applied unmute: under the gate, waited for only the frame budget, a
    /// renderer still owned yields as the tick's would, and a recovery the
    /// `arm_recovery` seam owes runs now rather than at the next tick.
    /// Whether the ownership changed, so the status is published again.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(super) async fn reconcile_unmuted(&self, mailbox: &MailboxSource) -> io::Result<bool> {
        let owner = self
            .lighting
            .owner
            .borrow()
            .as_ref()
            .map(|owner| (owner.sid.clone(), owner.session));
        if owner.is_none() && self.lighting.owed_recovery().is_none() {
            return Ok(false);
        }
        let Some(_serial) = self.input_gate().await else {
            return Ok(false);
        };
        verify_retained_failure(&self.fatal)?;
        let MailboxSource::Reader(reader) = mailbox else {
            return Ok(false);
        };
        if let Some((sid, session)) = owner
            && let super::restore::Automatic::Yield(decision) =
                self.capture_automatic(&sid, session, reader.custody(), false)?
        {
            self.yield_lighting(decision);
        }
        self.recover_lighting(mailbox).await?;
        Ok(self.lighting.republish.get())
    }

    /// Q8: the one automatic recovery a frame known not to have been submitted
    /// owes. Managed publishes Faulted and tries one recovery
    /// (`RecoverFaultedLightingRendererCoreAsync`); native runs it on the
    /// origin tick, under the gate, as the desired lighting applied again
    /// (`apply_at`, forced, since nothing owns the keyboard's last frame): a
    /// fresh capture, the write gate, power classification, then one write.
    /// The recovery is consumed immediately before that write, so a failure
    /// of the recovery is not repeated. A locked console keeps it owed until
    /// the session unlocks; a competing controller, a pause, a doubt, low power or a
    /// suspend and resume since the frame failed, a new renderer or any other
    /// refusal ends it unwritten. An uncertain first
    /// submission owes none (`Session::end_faulted`).
    pub(super) async fn recover_lighting(&self, mailbox: &MailboxSource) -> io::Result<()> {
        let lighting = &self.lighting;
        let Some(Recovery {
            sid,
            session,
            boundary,
        }) = lighting.owed_recovery()
        else {
            return Ok(());
        };
        let end = || {
            lighting.candidate.borrow_mut().take();
            Ok(())
        };
        let MailboxSource::Reader(reader) = mailbox else {
            return end();
        };
        // No renderer is owned here (the caller's branch), so no renderer's
        // boundary generation notices a suspend and resume that no tick saw:
        // the recovery carries its own.
        if lighting.latched() || boundary != self.lighting_boundary() || self.lighting_low_power() {
            return end();
        }
        reader.custody().verify_integrity()?;
        // With the restore slice: a suppression keeps it owed (managed
        // 22668-22676), the lighting capture admits the locked console session,
        // and a yield discards or pauses it (22690-22720).
        #[cfg(feature = "service-lighting-restore-v1")]
        let (storage, fresh) = {
            if lighting.suppressions.get().any() {
                return Ok(());
            }
            match self.capture_automatic(&sid, session, reader.custody(), false)? {
                super::restore::Automatic::Write(storage, fresh) => (storage, fresh),
                super::restore::Automatic::Yield(decision) => {
                    self.yield_lighting(decision);
                    return Ok(());
                }
                super::restore::Automatic::Refused(_) => return end(),
            }
        };
        #[cfg(not(feature = "service-lighting-restore-v1"))]
        let (storage, fresh) = match self.capture_intent(&sid, session, reader.custody()) {
            Ok(captured) => captured,
            Err(error) if super::super::is_fatal_admission(&error) => return Err(error),
            Err(error) if super::super::is_locked_session(&error) => return Ok(()),
            Err(_) => return end(),
        };
        fresh.verify_health()?;
        let deadline = Instant::now() + RECOVERY_BUDGET;
        // The writers' gate: a pause or an unresolved doubt ends it.
        if self
            .lighting_write_gate(reader, &storage, &fresh, deadline)
            .await?
            .is_some()
        {
            return end();
        }
        let power = match self
            .classify_power(reader, &storage, &fresh, deadline)
            .await?
        {
            Ok(power) => power,
            Err(_) => return end(),
        };
        // Consumed before the write.
        lighting.candidate.borrow_mut().take();
        lighting.republish.set(true);
        let applied = self
            .apply_at(
                reader,
                storage,
                fresh,
                (&sid, session),
                power,
                true,
                deadline,
            )
            .await;
        // The renderer it drew, if any, is not recovered again. Drawing it
        // cleared the mark (`Session::render`), so the mark is set after.
        lighting.recovered.set(lighting.owner.borrow().is_some());
        // An applied recovery acknowledges an external change, as managed's
        // does (22819).
        #[cfg(feature = "service-lighting-restore-v1")]
        if applied
            .as_ref()
            .is_ok_and(|lit| lit.outcome.status == super::APPLIED)
        {
            self.clear_lighting_drift();
        }
        applied.map(drop)
    }
}

impl stream::Stream {
    /// Whether the stream's clean reading admits a frame at `now`
    /// (`Clean::admits`).
    fn admits(&self, now: Instant) -> bool {
        self.clean.as_ref().is_some_and(|clean| clean.admits(now))
    }
}

#[cfg(test)]
#[path = "lighting_input_tests.rs"]
mod tests;

impl Runtime {
    /// Whether the ownership changed since it was last published, once.
    pub(in super::super::super) fn take_lighting_republish(&self) -> bool {
        self.lighting.republish.replace(false)
    }
    /// The lighting ownership's message to publish (a yield, a pause or a
    /// restore), once.
    #[cfg(feature = "service-lighting-restore-v1")]
    pub(in super::super::super) fn take_lighting_notice(&self) -> Option<&'static str> {
        self.lighting.ownership.take_notice()
    }
}

#[cfg(test)]
impl Runtime {
    /// The pulses waiting on the owned stream.
    pub(in super::super::super) fn pulses_queued_for_tests(&self) -> Option<usize> {
        self.lighting.with_stream(|stream| stream.pulses.len())
    }
    /// `count` pulses of one slot queued as the request does, at `now`.
    pub(in super::super::super) fn queue_pulses_for_tests(&self, count: usize, now: Instant) {
        self.lighting.with_stream(|stream| {
            for _ in 0..count {
                stream.queue_pulse(
                    Pulse {
                        slot: 5,
                        observed: None,
                    },
                    now,
                );
            }
        });
    }
    /// Whether an automatic recovery is owed.
    pub(in super::super::super) fn recovery_owed_for_tests(&self) -> bool {
        self.lighting.owed_recovery().is_some()
    }
    /// A frame of the owned renderer ended it, as `end_faulted` does.
    pub(in super::super::super) fn end_faulted_for_tests(&self, unwritten: Unwritten) {
        self.lighting.end_faulted(unwritten);
    }
    /// Whether the renderer owned now was drawn by a recovery.
    pub(in super::super::super) fn recovered_for_tests(&self) -> bool {
        self.lighting.recovered.get()
    }
}
