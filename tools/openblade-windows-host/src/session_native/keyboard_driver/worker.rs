//! One Razer-driver worker run (managed `SnapTapDriverLoop.Run`): the sole
//! subscription that owns the selected A/D and F1-F12 hook set, from
//! endpoint admission to verified cleanup, ending in a managed exit code.
//!
//! Order, as managed:
//! 1. Fresh endpoint admission (exit 3, `Unavailable`), the model's
//!    function-row support, the function-row context, the device file, the
//!    keyboard speed (exit 1) and the delivery monitor.
//! 2. Wait until this process's own notification reports the session
//!    display on, every key is up and the function row is ready, publishing
//!    `WaitingForRelease`, or `Paused` while another desktop has the input.
//!    A stop here ends cleanly (exit 0) and an off display pauses (exit 8,
//!    `Paused`): nothing is hooked yet.
//! 3. Add and read back each owned hook under the mutation gate, recording
//!    each, then enable the subscription at an idle keyboard. A stop, an off
//!    display or a held key before the enable defers it (exit 8, `Paused`).
//!    Once enabled, the display alone never ends the subscription.
//! 4. The input loop: A/D through the priority processor, function-row keys
//!    through the row's processor, every forwarded key confirmed through
//!    Raw Input, until a stop, a fault, a focus loss with a held winner, a
//!    lost key or an input-desktop loss.
//! 5. Cleanup: release a clean winner, drain held function keys for up to
//!    two seconds, release delivered keys when output stayed certain, then
//!    the row's media and the close. Uncertain output is never replayed or
//!    released: it fails (exit 1) and the supervisor clears only the owned
//!    hooks, verified by readback. A clean desktop loss pauses (exit 8), a
//!    function-row context failure with certain output pauses (exit 9).
//!
//! Everything the worker touches is injected: the machine (admission, the
//! device file, the gate, focus, layout, key state and desktop), the
//! supervisor link (stop, heartbeat, owned-hook evidence and progress), the
//! clock, the status files and the function-row context. Slice 5 hosts it in
//! the supervised worker process.
use openblade_domain::function_row::{
    Actions, Backend, Device, DriverFailure, DriverOutput as RowOutput, Event, Lifecycle,
    Observation, PrimaryMode, RazerDriver, Status as RowStatus, Stroke as RowStroke,
};
use openblade_platform_windows::snap_tap::{
    driver::{
        delivery::{FREEZE_GAP, Feed, Lost, Tracker},
        output::{
            Decision, DriverOutput, FunctionRowFault, Submit, Submitted,
            function_row_output_decision, output_decision,
        },
        priority::{A, Batch, D, Output, OutputFailure, Processor, Route, Sent, Uncertain},
        protocol::{HookRecord, Purpose, Stroke},
        session::{
            Cause, Failure as SessionFailure, HookSession, HookTable, Observer, RecordFailed,
        },
        transport::{Checks, Error, Fault, Io, Transport},
    },
    profile::Profile,
    repeat_cadence,
};

use super::admission::{Endpoint, Failure as AdmissionFailure};
use crate::session_native::{
    driver_journal::Features,
    input_release::{all_released, layout_released},
    snap_tap::status::{Failure, State, WORKER},
};

/// Managed helper exit codes.
pub(crate) const CLEAN: i32 = 0;
pub(crate) const FAILED: i32 = 1;
pub(crate) const ADMISSION: i32 = 3;
/// A clean pause after an input-desktop loss or a deferred subscription. The
/// supervisor rearms only with this code and the matching Paused status.
pub(crate) const CLEAN_PAUSE: i32 = 8;
/// The function-row context failed with keyboard output still certain.
pub(crate) const FUNCTION_ROW_CONTEXT_PAUSE: i32 = 9;

/// Managed `FunctionRowDriverLoop.StopDrainLimit`, in 100 ns ticks.
pub(crate) const STOP_DRAIN: u64 = 2_000 * TICKS_PER_MS;
const TICKS_PER_MS: u64 = 10_000;
/// The poll of the wait before setup.
const RELEASE_POLL_MS: u32 = 10;
const FUNCTION_ROW: &str = "FunctionRowDriver";

/// The worker's monotonic clock, in 100 ns ticks.
pub(crate) trait Clock {
    fn now(&self) -> u64;

    fn now_ms(&self) -> i64 {
        (self.now() / TICKS_PER_MS) as i64
    }
}

/// A step that failed without an output effect, such as an open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Unavailable {
    pub(crate) native_error: Option<u32>,
}

/// Windows reads, the device file and the gate of one run.
pub(crate) trait Machine {
    type Io: Io;
    type Gate;
    type Row: FunctionRow;
    type Delivery: Delivery;

    /// Managed `TryGetEndpointWithFailure` from a fresh capture.
    fn endpoint(&mut self) -> Result<Endpoint, AdmissionFailure>;
    /// Managed `new FunctionRowDriverContext(profile)`: the exact device's
    /// Fn observer and action pump.
    fn function_row(&mut self, device: Device) -> Result<Self::Row, Unavailable>;
    /// The device file between two fresh admissions of `endpoint`; its
    /// mutations repeat that admission. Every one of them runs inside
    /// `bracket` (see `bracket`).
    fn open(&mut self, endpoint: &Endpoint, bracket: Bracket) -> Result<Self::Io, Unavailable>;
    /// Registers for this session's display state (managed `new
    /// NativeSubscription()`), which `display_on` reads until the run ends.
    fn watch_display(&mut self) -> Result<(), Unavailable>;
    /// The display is on or dimmed, or off; `None` until Windows reports it.
    fn display_on(&self) -> Option<bool>;
    /// `SPI_GETKEYBOARDSPEED`.
    fn keyboard_speed(&mut self) -> Option<u32>;
    /// The delivery monitor: over the row's feed when there is a row.
    fn delivery(&mut self, feed: Option<Feed>) -> Result<Self::Delivery, Unavailable>;
    /// The shared hook-table mutation gate, held until setup ends.
    fn enter_gate(&mut self) -> Result<Self::Gate, ()>;
    fn sleep(&mut self, milliseconds: u32);
    fn foreground(&self) -> usize;
    /// The keyboard layout of `window`'s thread, or zero.
    fn window_layout(&self, window: usize) -> usize;
    /// This thread's own layout.
    fn thread_layout(&self) -> usize;
    /// `MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, layout)`.
    fn map_scan(&self, scan: u32, layout: usize) -> u32;
    fn key_state(&self, key: i32) -> i16;
    /// This session's desktop receives the input.
    fn receives_input(&self) -> bool;
}

/// The supervisor's side of a run. Every member is diagnostics or a
/// signal, so it takes `&self`.
pub(crate) trait Link {
    fn should_stop(&self) -> bool;
    /// Only the input loop and the stages around it report progress, so a
    /// blocked driver request cannot be masked by a timer.
    fn heartbeat(&self);
    /// Open while a per-mutation admission or an ownership record runs
    /// (`ProgressWindow`).
    fn progress_window(&self, open: bool);
    /// The owned-hook evidence after each confirmed hook.
    fn record_owned(&self, owned: &[HookRecord]) -> Result<(), RecordFailed>;
    /// The progress record (managed `SnapTapWorkerProgress`).
    fn enter(&self, stage: &str, now_ms: i64);
    fn hooks_set(&self, count: usize);
    fn admission(&self, elapsed_ms: i64);
}

/// The status files (managed `SnapTapStatusPublisher` with
/// `KeyboardDriverStatusStore`).
pub(crate) trait Publish {
    /// Managed `ConfigureScope`.
    fn configure(&mut self, features: Features);
    fn set_profile(&mut self, profile: &'static Profile);
    /// Managed `AdmitFeatures`' function-row `UnsupportedModel` status.
    fn function_row_unsupported(&mut self, profile: &'static Profile);
    fn set_function_key_known(&mut self, known: bool);
    fn publish(&mut self, state: State, failure: Option<Failure>);
    fn failed(&self) -> bool;
}

/// Managed `FunctionRowDriverContext`: exact Fn metadata and the typed
/// action pump inside the sole driver worker.
pub(crate) trait FunctionRow {
    fn failed(&self) -> bool;
    /// The context is ready for its own device. The worker consults it only
    /// through `row_ready`, which also requires `device` to be the admitted
    /// one, so a changed or lost device reads as not ready.
    fn ready(&self) -> bool;
    /// Known and pressed as one observation.
    fn function_key(&self) -> Option<bool>;
    fn function_key_known(&self) -> bool;
    /// The verified input device. The worker compares it with the admitted
    /// device wherever it asks for readiness, and the stop drain ends when it
    /// changes.
    fn device(&self) -> Option<Device>;
    fn primary_mode(&self) -> Option<PrimaryMode>;
    fn driver_mode_allows(&self) -> bool;
    /// The actions the pump can perform.
    fn performable(&self) -> Actions;
    /// The Fn observer's keyboard packets, which the delivery check shares.
    fn take_delivery_feed(&mut self) -> Option<Feed>;
    fn publish(&mut self, event: Event) -> Result<(), Rejected>;
    fn reset(&mut self);
    /// Stops the pump (its final native-brightness reset first) and the
    /// observer; true when nothing failed.
    fn stop(&mut self) -> bool;
    /// The final reset completed and no output step faulted.
    fn stop_completed(&self) -> bool;
    /// Which condition failed, with type names only.
    fn describe_failure(&self) -> Option<String>;
    fn describe_stop_failure(&self) -> String;
}

/// The pump's queue refused an edge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Rejected;

/// Managed `SnapTapDeliveryMonitor`.
pub(crate) trait Delivery {
    fn can_observe(&mut self, target: usize) -> bool;
    fn pump(&mut self, tracker: &mut Tracker);
}

impl<I, S> Delivery for openblade_platform_windows::snap_tap::driver::delivery::Monitor<I, S>
where
    I: openblade_platform_windows::snap_tap::driver::delivery::Integrity,
    S: openblade_platform_windows::snap_tap::driver::delivery::Sink,
{
    fn can_observe(&mut self, target: usize) -> bool {
        Self::can_observe(self, target)
    }

    fn pump(&mut self, tracker: &mut Tracker) {
        Self::pump(self, tracker);
    }
}

/// Managed `ProgressWindow`: gives one user-mode step of the input thread
/// the supervisor's extended budget. It brackets only the admission before a
/// driver mutation and the ownership record after a hook's readback, never a
/// driver request. Progress is signalled before the window closes, so the
/// supervisor never sees a closed window with a stale heartbeat.
struct ProgressWindow<'a, L: Link>(&'a L);

impl<'a, L: Link> ProgressWindow<'a, L> {
    fn open(link: &'a L) -> Self {
        link.heartbeat();
        link.progress_window(true);
        Self(link)
    }
}

impl<L: Link> Drop for ProgressWindow<'_, L> {
    fn drop(&mut self) {
        self.0.heartbeat();
        self.0.progress_window(false);
    }
}

/// Managed `AdmitWithProgress` around `TimedAdmission`.
pub(crate) fn admit_with_progress(
    admit: impl FnOnce() -> bool,
    link: &impl Link,
    clock: &impl Clock,
) -> bool {
    let _window = ProgressWindow::open(link);
    let started = clock.now_ms();
    let admitted = admit();
    link.admission(clock.now_ms() - started);
    admitted
}

/// Runs one admission of the device file: the closure it gets is that
/// admission, and it returns the admission's result.
pub(crate) type Bracket = Box<dyn FnMut(&mut dyn FnMut() -> bool) -> bool>;

/// The bracket a run binds to its device file (managed binds
/// `AdmitWithProgress(() => TimedAdmission(...), heartbeat.Set, progressWindow)`
/// to its transport): the supervisor's progress window is open, and the
/// admission's time recorded, around every admission of the file.
pub(crate) fn bracket<L, C>(link: &L, clock: &C) -> Bracket
where
    L: Link + Clone + 'static,
    C: Clock + Clone + 'static,
{
    let (link, clock) = (link.clone(), clock.clone());
    Box::new(move |admit| admit_with_progress(admit, &link, &clock))
}

/// Managed `AdmitFeatures`: the function row only on its three models.
pub(crate) fn device(profile: &Profile) -> Option<Device> {
    match profile.product_id {
        "02E0" => Some(Device::Rz09_0581),
        "02C6" => Some(Device::Rz09_0528),
        "02A0" => Some(Device::Rz09_0484),
        _ => None,
    }
}

fn has(features: Features, feature: Features) -> bool {
    features.0 & feature.0 != 0
}

/// Managed `RazerKeyboardHookScope.Purpose`.
pub(crate) fn purpose(features: Features) -> Option<Purpose> {
    match features {
        Features::SNAP_TAP => Some(Purpose::SnapTap),
        Features::FUNCTION_ROW => Some(Purpose::FunctionRow),
        Features::BOTH => Some(Purpose::Combined),
        _ => None,
    }
}

/// Managed `HookSetupDecision`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HookSetup {
    Wait,
    Pause,
    Start,
}

/// Managed `DecideHookSetup`. This process registers independently of its
/// supervisor, so it waits for its own first notification: an unknown state
/// read as off would keep restarting a worker whose supervisor already sees
/// the display on. Input is read only once the display is on.
pub(crate) fn decide_hook_setup(
    display_on: Option<bool>,
    input_ready: impl FnOnce() -> bool,
) -> HookSetup {
    match display_on {
        Some(false) => HookSetup::Pause,
        Some(true) if input_ready() => HookSetup::Start,
        _ => HookSetup::Wait,
    }
}

/// Managed `CanInstallHook`, read again before every hook and the enable: the
/// display can turn off at any point of the setup, an admission included.
fn can_install_hook(machine: &impl Machine, link: &impl Link) -> bool {
    !link.should_stop() && machine.display_on() == Some(true)
}

/// Managed `FocusLossAction`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FocusLoss {
    Keep,
    SuspendPriority,
    DesktopPause,
}

/// Managed `DecideFocusLoss`, called only with no winner held. Losing the
/// input desktop pauses; losing only the focused window turns priority off
/// and keeps the subscription. The desktop is read only without focus.
pub(crate) fn decide_focus_loss(
    has_target: bool,
    receives_input: impl FnOnce() -> bool,
    can_suspend: bool,
) -> FocusLoss {
    if has_target {
        FocusLoss::Keep
    } else if !receives_input() {
        FocusLoss::DesktopPause
    } else if can_suspend {
        FocusLoss::SuspendPriority
    } else {
        FocusLoss::Keep
    }
}

/// Managed `CanTakeDesktopPause`: only after the stop proved certain output.
pub(crate) fn can_take_desktop_pause(
    desktop_loss: bool,
    failed: bool,
    session_failed: bool,
    snap_failed: bool,
    function_failed: bool,
    delivered: usize,
) -> bool {
    desktop_loss && !failed && !session_failed && !snap_failed && !function_failed && delivered == 0
}

/// Managed `CanPauseForFunctionRowContext`: a failed media action, its
/// reset or the Fn source says nothing about keyboard output, so the worker
/// may pause for a rearm only while that output stayed certain.
#[allow(clippy::too_many_arguments)]
pub(crate) fn can_pause_for_function_row_context(
    processor_faulted: bool,
    session_closed: bool,
    status_failed: bool,
    function_faulted: bool,
    function_output_uncertain: bool,
    release_uncertain: bool,
    delivered: usize,
    context_stop_completed: bool,
) -> bool {
    !processor_faulted
        && session_closed
        && !status_failed
        && !function_faulted
        && !function_output_uncertain
        && !release_uncertain
        && delivered == 0
        && context_stop_completed
}

/// Managed `LoopState`: the one status both features share.
pub(crate) fn loop_state(
    snap_enabled: bool,
    priority_on: bool,
    has_focus: bool,
    confirmed_input: bool,
) -> State {
    let working = if confirmed_input {
        State::Active
    } else {
        State::Armed
    };
    if !snap_enabled || priority_on || !has_focus {
        working
    } else {
        State::WaitingForRelease
    }
}

/// Managed `FunctionRowDriverContext.Ready`, whose last clause requires the
/// admitted device: the worker enforces that clause itself, so a changed or
/// lost device reads as not ready whatever the context reports. Without a
/// row there is nothing to wait for.
fn row_ready<R: FunctionRow>(row: Option<&R>, device: Option<Device>) -> bool {
    row.is_none_or(|row| device.is_some() && row.device() == device && row.ready())
}

fn machine_released(machine: &impl Machine) -> bool {
    all_released(
        |key| machine.key_state(key),
        || machine.receives_input(),
        || ad_released(machine),
    )
}

/// Managed `Released`: without a focused window, A/D map through this
/// thread's own layout.
fn ad_released(machine: &impl Machine) -> bool {
    layout_released(
        machine.window_layout(machine.foreground()),
        || machine.thread_layout(),
        |scan, layout| machine.map_scan(scan, layout),
        |key| machine.key_state(key),
    )
}

/// Which failure the input loop ended on (managed compares references).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LoopFailure {
    /// The A/D processor's own output failure.
    Snap,
    /// The function-row processor's own failure.
    FunctionRow,
    Other(Failure),
}

/// Managed `StopRefusalExit`: after the supervisor requests a stop, the
/// loop refuses new output before submission, which faults a processor.
/// That stop is clean only when the refusal is the sole failure and every
/// delivered key is released again.
#[derive(Clone, Debug)]
pub(crate) struct StopRefusal<'a> {
    pub(crate) snap_stop_refused: bool,
    pub(crate) function_stop_refused: bool,
    pub(crate) publish_failed: bool,
    pub(crate) session_failed: bool,
    pub(crate) snap_faulted: bool,
    pub(crate) snap_failure: Option<OutputFailure>,
    pub(crate) function_faulted: bool,
    pub(crate) function_failed: bool,
    pub(crate) loop_failure: Option<&'a LoopFailure>,
    /// Every function key still held was delivered, and so is released, or
    /// is the press the stop refused. A held media key keeps the failure.
    pub(crate) function_keys_settled: bool,
}

impl StopRefusal<'_> {
    pub(crate) fn may_release(&self) -> bool {
        (self.snap_stop_refused || self.function_stop_refused)
            && !self.publish_failed
            && !self.session_failed
            && self.function_keys_settled
            && if self.snap_faulted {
                self.snap_stop_refused
                    && self.snap_failure
                        == Some(OutputFailure::CountMismatch {
                            any_submitted: false,
                        })
            } else {
                self.snap_failure.is_none()
            }
            && if self.function_faulted {
                self.function_stop_refused && self.function_failed
            } else {
                !self.function_failed
            }
            && match self.loop_failure {
                None => true,
                Some(LoopFailure::Snap) => self.snap_failure.is_some(),
                Some(LoopFailure::FunctionRow) => self.function_failed,
                Some(LoopFailure::Other(_)) => false,
            }
    }

    pub(crate) fn is_clean(
        &self,
        keys_released: bool,
        closed: bool,
        function_stopped: bool,
    ) -> bool {
        self.may_release() && keys_released && closed && function_stopped
    }
}

fn worker(
    operation: &'static str,
    stage: &'static str,
    reason: &'static str,
    submitted: bool,
) -> Failure {
    Failure::new(WORKER, operation, stage, reason, submitted)
}

/// .NET's `bool.ToString()`.
fn dotnet(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

pub(crate) fn output_failure(failure: OutputFailure) -> Failure {
    match failure {
        OutputFailure::CountMismatch { any_submitted } => worker(
            "SendOutput",
            "InputLoop",
            "OutputCountMismatch",
            any_submitted,
        ),
        OutputFailure::SubmissionFailed => {
            worker("SendOutput", "InputLoop", "OutputSubmissionFailed", true)
        }
    }
}

/// The tracker's loss; counts only, never which keys.
pub(crate) fn lost_failure(lost: Lost) -> Failure {
    worker("Run", "InputLoop", "OutputNotDelivered", true).with_context(format!(
        "Sent={}; Delivered={}; Pending={}; OldestAgeMs={}; Pumps={}; Overflow={}",
        lost.sent,
        lost.delivered,
        lost.pending,
        lost.oldest_age_ms,
        lost.pumps,
        dotnet(lost.overflow)
    ))
}

pub(crate) fn input_desktop_unavailable(physically_released: bool) -> Failure {
    worker("Run", "InputLoop", "InputDesktopUnavailable", false).with_context(format!(
        "PhysicallyReleased={}",
        dotnet(physically_released)
    ))
}

pub(crate) fn subscription_deferred() -> Failure {
    worker("Run", "HookSetup", "SubscriptionDeferred", false)
}

pub(crate) fn function_row_context_failure(condition: String, submitted: bool) -> Failure {
    worker("Run", "InputLoop", "FunctionRowContextFailed", submitted).with_context(condition)
}

/// Managed `TryGetEndpointWithFailure`'s detail, without the snapshot
/// context and package causes.
pub(crate) fn admission_failure(failure: AdmissionFailure) -> Failure {
    let stage = if failure == AdmissionFailure::DiscoveryFailed {
        "Capture"
    } else {
        "Evaluate"
    };
    Failure::new(
        "SnapTapAdmission",
        "ResolveEndpoint",
        stage,
        failure.name(),
        false,
    )
}

pub(crate) fn session_failure(failure: &SessionFailure) -> Failure {
    let mut mapped = worker(
        "HookSession",
        failure.stage,
        failure.reason,
        failure.may_have_submitted,
    );
    if let Cause::Transport(Error::Io(Fault::Win32(code))) = failure.cause {
        mapped = mapped.with_native_error(code);
    }
    if let Some(previous) = &failure.previous {
        mapped = mapped.with_cause(session_failure(previous));
    }
    mapped
}

fn function_row_failure(error: &DriverFailure<RowError>, output_uncertain: bool) -> Failure {
    match error {
        DriverFailure::UnexpectedScan => Failure::new(
            FUNCTION_ROW,
            "ProcessInput",
            "InputLoop",
            "UnexpectedScanCode",
            false,
        ),
        _ => Failure::new(
            FUNCTION_ROW,
            "ProcessInput",
            "InputLoop",
            "InputFailed",
            output_uncertain,
        ),
    }
}

/// A function-row output step that failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RowError {
    Rejected,
    Output(FunctionRowFault),
}

/// An unexpected failure (managed's catch): the run fails and only a
/// recorded session or processor failure names it more precisely.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Unexpected {
    native_error: Option<u32>,
}

impl From<Error> for Unexpected {
    fn from(error: Error) -> Self {
        Self {
            native_error: match error {
                Error::Io(Fault::Win32(code)) => Some(code),
                _ => None,
            },
        }
    }
}

impl From<Unavailable> for Unexpected {
    fn from(unavailable: Unavailable) -> Self {
        Self {
            native_error: unavailable.native_error,
        }
    }
}

/// The routes' decisions and the transport, for one output step.
struct Wire<'a, M: Machine, L, C> {
    transport: &'a mut Transport<M::Io>,
    machine: &'a M,
    link: &'a L,
    clock: &'a C,
    target: (usize, usize),
    stopping: bool,
    tracker: &'a mut Tracker,
    observable: bool,
}

/// Managed `DecideOutput` and `FunctionRowOutputDecision`.
fn decide(
    machine: &impl Machine,
    link: &impl Link,
    target: (usize, usize),
    stopping: bool,
    focus_free: bool,
) -> Decision {
    if focus_free {
        function_row_output_decision(stopping, link.should_stop())
    } else {
        output_decision(
            target.0,
            target.1,
            machine.foreground(),
            machine.window_layout(target.0),
            stopping,
            link.should_stop(),
        )
    }
}

impl<M: Machine, L: Link, C: Clock> Submit for Wire<'_, M, L, C> {
    fn decide(&mut self, focus_free: bool) -> Decision {
        decide(
            self.machine,
            self.link,
            self.target,
            self.stopping,
            focus_free,
        )
    }

    fn submit(&mut self, stroke: Stroke, focus_free: bool) -> Result<Submitted, Uncertain> {
        let (machine, link, target, stopping) =
            (self.machine, self.link, self.target, self.stopping);
        // The transport's final check, on the stroke's own route.
        let mut check = || decide(machine, link, target, stopping, focus_free) == Decision::Allowed;
        match self.transport.send(stroke, Some(&mut check)) {
            Ok(()) => {
                // The deadline starts once the driver accepted the key: each
                // send first repeats full admission, which can take a second.
                if self.observable {
                    self.tracker.expect(stroke, self.clock.now());
                }
                Ok(Submitted::Sent)
            }
            Err(Error::Io(Fault::Deferred)) => Ok(Submitted::Deferred),
            Err(_) => Err(Uncertain),
        }
    }
}

/// The A/D processor's output.
struct Snap<'a, W> {
    output: &'a mut DriverOutput,
    wire: W,
}

impl<W: Submit> Output for Snap<'_, W> {
    fn send(&mut self, batch: Batch, route: Route) -> Sent {
        self.output
            .send_batch(batch, route == Route::PassThrough, &mut self.wire)
    }
}

/// The function-row processor's output.
struct Row<'a, W, R> {
    output: &'a mut DriverOutput,
    wire: W,
    row: &'a mut R,
}

impl<W: Submit, R: FunctionRow> RowOutput for Row<'_, W, R> {
    type Error = RowError;

    fn publish(&mut self, event: Event) -> Result<(), RowError> {
        self.row
            .publish(event)
            .map_err(|Rejected| RowError::Rejected)
    }

    fn forward(&mut self, stroke: RowStroke) -> Result<(), RowError> {
        let stroke = Stroke {
            scan: stroke.scan_code,
            down: stroke.down,
        };
        self.output
            .send_function_row(stroke, &mut self.wire)
            .map_err(RowError::Output)
    }

    fn reset_actions(&mut self) {
        self.row.reset();
    }
}

/// The function row's final media release, after the device file is gone:
/// cleanup publishes releases and resets, and never forwards a key.
struct Releasing<'a, R>(&'a mut R);

impl<R: FunctionRow> RowOutput for Releasing<'_, R> {
    type Error = RowError;

    fn publish(&mut self, event: Event) -> Result<(), RowError> {
        self.0.publish(event).map_err(|Rejected| RowError::Rejected)
    }

    fn forward(&mut self, _stroke: RowStroke) -> Result<(), RowError> {
        Err(RowError::Output(FunctionRowFault::Uncertain))
    }

    fn reset_actions(&mut self) {
        self.0.reset();
    }
}

/// The hook table with the worker's own checks.
struct Table<'a, M: Machine, L> {
    transport: &'a mut Transport<M::Io>,
    machine: &'a M,
    link: &'a L,
    row: Option<&'a M::Row>,
    device: Option<Device>,
}

impl<M: Machine, L: Link> HookTable for Table<'_, M, L> {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        self.transport.read_hooks()
    }

    fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error> {
        // A stop or an off display refuses the next hook, so setup ends
        // within one hook.
        let (machine, link) = (self.machine, self.link);
        self.transport
            .set_hook_checked(record, Some(&mut || can_install_hook(machine, link)))
    }

    fn enable(&mut self) -> Result<(), Error> {
        let (machine, link, row, device) = (self.machine, self.link, self.row, self.device);
        self.transport.enable_checked(&mut || {
            can_install_hook(machine, link) && machine_released(machine) && row_ready(row, device)
        })
    }

    fn close_subscription(&mut self) -> Result<(), Error> {
        self.transport.close_subscription()
    }
}

/// Setup's ownership records and progress.
struct Setup<'a, M, L, C> {
    machine: &'a M,
    link: &'a L,
    clock: &'a C,
}

impl<M: Machine, L: Link, C: Clock> Observer for Setup<'_, M, L, C> {
    fn record_ownership(&mut self, owned: &[HookRecord]) -> Result<(), RecordFailed> {
        // After the hook's readback and before the next request: the record's
        // write-through flush can outlast the input budget during standby.
        let _window = ProgressWindow::open(self.link);
        self.link.record_owned(owned)?;
        self.link.hooks_set(owned.len());
        Ok(())
    }

    fn report_stage(&mut self, stage: &'static str) {
        self.link.enter(stage, self.clock.now_ms());
    }

    fn should_stop(&mut self) -> bool {
        !can_install_hook(self.machine, self.link)
    }
}

/// One run's parts, so the failure and cleanup paths see what exists.
struct Parts<M: Machine> {
    stage: &'static str,
    device: Option<Device>,
    row: Option<M::Row>,
    row_processor: Option<RazerDriver>,
    row_failure: Option<Failure>,
    transport: Option<Transport<M::Io>>,
    processor: Option<Processor>,
    delivery: Option<M::Delivery>,
    session: Option<HookSession>,
    output: DriverOutput,
    tracker: Tracker,
    observable: bool,
    target: (usize, usize),
    stopping: bool,
    confirmed_input: bool,
}

/// Runs one worker and returns its managed exit code.
pub(crate) fn run<M: Machine, L: Link + Clone + 'static, C: Clock + Clone + 'static>(
    machine: &mut M,
    link: &L,
    clock: &C,
    status: &mut impl Publish,
    features: Features,
) -> i32 {
    status.configure(features);
    let mut parts = Parts::<M> {
        stage: "Admission",
        device: None,
        row: None,
        row_processor: None,
        row_failure: None,
        transport: None,
        processor: None,
        delivery: None,
        session: None,
        output: DriverOutput::default(),
        tracker: Tracker::default(),
        observable: false,
        target: (0, 0),
        stopping: false,
        confirmed_input: false,
    };
    let code = match body(&mut parts, machine, link, clock, status, features) {
        Ok(code) => code,
        Err(unexpected) => fail_unexpected(&mut parts, status, unexpected),
    };
    // Managed's finally: dropping the device file releases its handle, which
    // ends any subscription a failure left open; the row's media are
    // released and its context stopped.
    drop(parts.transport.take());
    if let (Some(row_processor), Some(row)) = (&mut parts.row_processor, &mut parts.row) {
        let _ = row_processor.cleanup(&mut Releasing(row));
    }
    if let Some(row) = &mut parts.row {
        row.stop();
    }
    code
}

/// Managed's catch: names the recorded failure, poisons and fails.
fn fail_unexpected<M: Machine>(
    parts: &mut Parts<M>,
    status: &mut impl Publish,
    unexpected: Unexpected,
) -> i32 {
    let session = parts.session.as_ref().and_then(HookSession::failure);
    let processor_failure = parts.processor.as_ref().and_then(Processor::failure);
    let may_have_submitted = session.is_some_and(|failure| failure.may_have_submitted)
        || processor_failure.is_some_and(OutputFailure::may_have_submitted)
        || parts
            .row_processor
            .as_ref()
            .is_some_and(|row| row.output_uncertain() || row.has_tracked_keys());
    let failure = session
        .map(session_failure)
        .or_else(|| parts.row_failure.clone())
        .or_else(|| processor_failure.map(output_failure))
        .unwrap_or_else(|| {
            let failure = worker("Run", parts.stage, "UnexpectedFailure", may_have_submitted);
            match unexpected.native_error {
                Some(code) => failure.with_native_error(code),
                None => failure,
            }
        });
    if let Some(processor) = &mut parts.processor {
        processor.poison();
    }
    status.publish(State::Failed, Some(failure));
    FAILED
}

fn body<M: Machine, L: Link + Clone + 'static, C: Clock + Clone + 'static>(
    parts: &mut Parts<M>,
    machine: &mut M,
    link: &L,
    clock: &C,
    status: &mut impl Publish,
    features: Features,
) -> Result<i32, Unexpected> {
    let endpoint = match machine.endpoint() {
        Ok(endpoint) => endpoint,
        Err(failure) => {
            status.publish(State::Unavailable, Some(admission_failure(failure)));
            return Ok(ADMISSION);
        }
    };
    let profile = endpoint.profile;
    status.set_profile(profile);
    let mut features = features;
    let device = device(profile);
    if has(features, Features::FUNCTION_ROW) && device.is_none() {
        status.function_row_unsupported(profile);
        features = Features(features.0 & !Features::FUNCTION_ROW.0);
    }
    if features == Features(0) {
        return Ok(ADMISSION);
    }
    status.configure(features);
    let purpose = purpose(features).ok_or_else(Unexpected::default)?;
    let snap_enabled = has(features, Features::SNAP_TAP);
    if has(features, Features::FUNCTION_ROW) {
        parts.stage = "FunctionRowMetadata";
        let device = device.ok_or_else(Unexpected::default)?;
        parts.device = Some(device);
        parts.row = Some(machine.function_row(device)?);
        parts.row_processor = Some(RazerDriver::new(device));
    }
    parts.stage = "SessionDisplay";
    machine.watch_display()?;
    parts.stage = "TransportOpen";
    parts.transport = Some(Transport::new(
        machine.open(&endpoint, bracket(link, clock))?,
        purpose,
        Checks::default(),
    ));
    parts.stage = "InputConfiguration";
    let Some(speed) = machine.keyboard_speed().filter(|speed| *speed <= 31) else {
        status.publish(
            State::Failed,
            Some(worker(
                "Run",
                parts.stage,
                "KeyboardSpeedUnavailable",
                false,
            )),
        );
        return Ok(FAILED);
    };
    parts.processor = Some(Processor::new(Some(repeat_cadence(speed))));
    // Before any hook exists, so a worker that cannot confirm delivery
    // never consumes keys.
    parts.stage = "DeliveryMonitor";
    let feed = parts.row.as_mut().and_then(FunctionRow::take_delivery_feed);
    parts.delivery = Some(machine.delivery(feed)?);

    status.publish(State::WaitingForRelease, None);
    parts.stage = "WaitingForRelease";
    link.enter("WaitingForRelease", clock.now_ms());
    if let Some(code) = wait_for_setup(parts, machine, link, status)? {
        return Ok(code);
    }

    parts.stage = "HookSetup";
    let mut session = HookSession::new(purpose);
    let gate = machine.enter_gate();
    let started = {
        let Parts {
            transport,
            row,
            device,
            ..
        } = parts;
        let mut table = Table::<M, _> {
            transport: transport.as_mut().ok_or_else(Unexpected::default)?,
            machine,
            link,
            row: row.as_ref(),
            device: *device,
        };
        let mut setup = Setup {
            machine,
            link,
            clock,
        };
        session.start(&mut table, || gate, &mut setup)
    };
    if !started {
        let deferred = session.subscription_deferred();
        let failure = session.failure().map(session_failure);
        parts.session = Some(session);
        if deferred {
            // Refused before submission: the guardian clears and reads back
            // the owned hooks, then rearms.
            status.publish(State::Paused, Some(subscription_deferred()));
            return Ok(CLEAN_PAUSE);
        }
        status.publish(
            State::Failed,
            Some(
                failure.unwrap_or_else(|| {
                    worker("HookSession", "HookSetup", "HookSetupFailed", false)
                }),
            ),
        );
        return Ok(FAILED);
    }
    parts.session = Some(session);

    parts.stage = "InputLoop";
    link.enter("InputLoop", clock.now_ms());
    let ended = input_loop(parts, machine, link, clock, status, snap_enabled)?;
    cleanup(parts, machine, link, clock, status, ended)
}

/// Managed's wait for the display, an idle keyboard and a ready row: an
/// in-flight hold whose initial down was not seen must not be hooked. `None`
/// starts the setup; otherwise the exit code of a stop or an off display,
/// published and with nothing hooked.
fn wait_for_setup<M: Machine>(
    parts: &mut Parts<M>,
    machine: &mut M,
    link: &impl Link,
    status: &mut impl Publish,
) -> Result<Option<i32>, Unexpected> {
    while !link.should_stop() {
        let row = parts.row.as_ref();
        if row.is_some_and(FunctionRow::failed) {
            return Err(Unexpected::default());
        }
        match decide_hook_setup(machine.display_on(), || {
            machine_released(machine) && row_ready(row, parts.device)
        }) {
            HookSetup::Start => return Ok(None),
            HookSetup::Pause => {
                status.publish(State::Paused, Some(subscription_deferred()));
                return Ok(Some(CLEAN_PAUSE));
            }
            HookSetup::Wait => {}
        }
        status.publish(
            if machine.receives_input() {
                State::WaitingForRelease
            } else {
                State::Paused
            },
            None,
        );
        if let Some(delivery) = &mut parts.delivery {
            delivery.pump(&mut parts.tracker);
        }
        link.heartbeat();
        machine.sleep(RELEASE_POLL_MS);
    }
    status.publish(State::Off, None);
    Ok(Some(CLEAN))
}

/// How the input loop ended.
struct Ended {
    failure: Option<LoopFailure>,
    desktop_pause: bool,
}

#[allow(clippy::too_many_lines)]
fn input_loop<M: Machine>(
    parts: &mut Parts<M>,
    machine: &mut M,
    link: &impl Link,
    clock: &impl Clock,
    status: &mut impl Publish,
    snap_enabled: bool,
) -> Result<Ended, Unexpected> {
    let Parts {
        stage,
        device,
        row,
        row_processor,
        row_failure,
        transport,
        processor,
        delivery,
        output,
        tracker,
        observable,
        target,
        stopping,
        confirmed_input,
        ..
    } = parts;
    let (Some(transport), Some(processor), Some(delivery)) = (transport, processor, delivery)
    else {
        return Err(Unexpected::default());
    };
    // Every delivery time is the clock's own, as managed's one stopwatch.
    let mut last_pass = clock.now();
    let mut failure = None;
    let mut desktop_pause = false;
    while !link.should_stop()
        && !processor.faulted()
        && !status.failed()
        && !row_processor.as_ref().is_some_and(RazerDriver::faulted)
        && !row.as_ref().is_some_and(FunctionRow::failed)
    {
        let foreground = machine.foreground();
        let layout = machine.window_layout(foreground);
        if processor.winner() != 0 && (foreground != target.0 || layout != target.1) {
            processor.poison();
            failure = Some(LoopFailure::Other(worker(
                "Run",
                stage,
                "ForegroundChanged",
                true,
            )));
            break;
        }
        if processor.winner() == 0 {
            *target = (foreground, layout);
            match decide_focus_loss(
                foreground != 0 && layout != 0,
                || machine.receives_input(),
                processor.should_suspend_priority(),
            ) {
                FocusLoss::DesktopPause => {
                    // The lock screen, a UAC prompt or another secure desktop
                    // has the input: close without reading queued input. Only
                    // the guardian rearms after verified cleanup.
                    desktop_pause = processor.can_pause_for_desktop_loss();
                    failure = Some(LoopFailure::Other(input_desktop_unavailable(
                        processor.physically_released(),
                    )));
                    break;
                }
                FocusLoss::SuspendPriority => {
                    // No window has focus: priority needs a target, so it
                    // turns off and every key passes through until focus
                    // returns.
                    let wire = Wire::<M, _, _> {
                        transport,
                        machine,
                        link,
                        clock,
                        target: *target,
                        stopping: *stopping,
                        tracker,
                        observable: *observable,
                    };
                    processor.disable(&mut Snap { output, wire });
                }
                FocusLoss::Keep => {}
            }
        }
        if snap_enabled
            && !processor.enabled()
            && foreground != 0
            && layout != 0
            && processor.physically_released()
            && ad_released(machine)
        {
            processor.enable();
        }
        *observable = delivery.can_observe(target.0);
        if !*observable {
            tracker.clear();
        }
        if let Some(stroke) = transport.try_read()? {
            let mut wire = Wire::<M, _, _> {
                transport,
                machine,
                link,
                clock,
                target: *target,
                stopping: *stopping,
                tracker,
                observable: *observable,
            };
            let handled = if stroke.scan == A || stroke.scan == D {
                processor.handle(stroke, clock.now(), &mut Snap { output, wire })
            } else if let (Some(row), Some(row_processor), Some(device)) =
                (row.as_mut(), row_processor.as_mut(), *device)
            {
                // Known and pressed are one observation.
                let function_key = row.function_key();
                let observation = observe(
                    device,
                    row,
                    Some(function_key == Some(true)),
                    row_ready(Some(&*row), Some(device)) && function_key.is_some(),
                    Lifecycle::Active,
                );
                let result = row_processor.handle(
                    RowStroke {
                        scan_code: stroke.scan,
                        down: stroke.down,
                    },
                    observation,
                    &mut Row {
                        output,
                        wire: &mut wire,
                        row,
                    },
                );
                if let Err(error) = &result {
                    row_failure.get_or_insert_with(|| {
                        function_row_failure(error, row_processor.output_uncertain())
                    });
                }
                result.is_ok()
            } else {
                false
            };
            if !handled {
                failure = Some(if row_failure.is_some() {
                    LoopFailure::FunctionRow
                } else if processor.failure().is_some() {
                    LoopFailure::Snap
                } else {
                    LoopFailure::Other(worker("Run", stage, "InputProcessingFailed", false))
                });
                break;
            }
            *confirmed_input = true;
        }
        let wire = Wire::<M, _, _> {
            transport,
            machine,
            link,
            clock,
            target: *target,
            stopping: *stopping,
            tracker,
            observable: *observable,
        };
        processor.repeat_restored_winner(clock.now(), &mut Snap { output, wire });
        let pass = clock.now();
        if pass.saturating_sub(last_pass) > FREEZE_GAP {
            tracker.rebase(pass);
        }
        last_pass = pass;
        delivery.pump(tracker);
        if let Some(lost) = tracker.check(pass) {
            // The driver accepted a key Windows never received: stop all
            // output and let the guardian clear the hooks. It may still
            // arrive late.
            processor.poison();
            failure = Some(LoopFailure::Other(lost_failure(lost)));
            break;
        }
        status.set_function_key_known(row.as_ref().is_none_or(FunctionRow::function_key_known));
        status.publish(
            loop_state(
                snap_enabled,
                processor.enabled(),
                foreground != 0,
                *confirmed_input,
            ),
            None,
        );
        link.heartbeat();
    }
    if processor.faulted() && failure.is_none() {
        failure = Some(if processor.failure().is_some() {
            LoopFailure::Snap
        } else {
            LoopFailure::Other(worker("Run", stage, "ProcessorFaulted", false))
        });
    } else if status.failed() && failure.is_none() {
        failure = Some(LoopFailure::Other(worker(
            "PublishStatus",
            stage,
            "StatusWriteFailed",
            false,
        )));
    }
    Ok(Ended {
        failure,
        desktop_pause,
    })
}

/// The function-row observation: the admitted device, driver-selected,
/// with the row's own admission folded into its status.
fn observe(
    device: Device,
    row: &impl FunctionRow,
    function_key: Option<bool>,
    active: bool,
    lifecycle: Lifecycle,
) -> Observation {
    Observation {
        exact_device: Some(device),
        selected_backend: Some(Backend::RazerDriver),
        status: if device == Device::Rz09_0484 {
            RowStatus::HostManagedFn {
                stroke_admitted: active,
            }
        } else {
            RowStatus::FirmwareDriverMode { active }
        },
        fn_pressed: function_key,
        primary_mode: row.primary_mode(),
        lifecycle,
        performable: row.performable(),
    }
}

/// Managed `FunctionRowDriverLoop.Pump` during the stop: function keys
/// still held drain for up to two seconds, starting no media action. A/D
/// read meanwhile still pass through the priority processor.
fn drain<M: Machine>(
    parts: &mut Parts<M>,
    machine: &mut M,
    link: &impl Link,
    clock: &impl Clock,
) -> Result<bool, Unexpected> {
    let Parts {
        device,
        row,
        row_processor,
        row_failure,
        transport,
        processor,
        output,
        tracker,
        target,
        stopping,
        ..
    } = parts;
    let (Some(row), Some(row_processor), Some(device), Some(transport), Some(processor)) = (
        row.as_mut(),
        row_processor.as_mut(),
        *device,
        transport,
        processor,
    ) else {
        return Ok(true);
    };
    let started = clock.now();
    while !row_processor.faulted() {
        if !row_processor.has_tracked_keys() {
            return Ok(true);
        }
        if clock.now().saturating_sub(started) >= STOP_DRAIN {
            return Ok(false);
        }
        if row.device() != Some(device) {
            return Ok(!row_processor.has_tracked_keys());
        }
        link.heartbeat();
        let Some(stroke) = transport.try_read()? else {
            continue;
        };
        let mut wire = Wire::<M, _, _> {
            transport,
            machine,
            link,
            clock,
            target: *target,
            stopping: *stopping,
            tracker,
            observable: false,
        };
        if stroke.scan == A || stroke.scan == D {
            if !processor.handle(stroke, clock.now(), &mut Snap { output, wire }) {
                // Keyboard output became uncertain during the drain.
                return Err(Unexpected::default());
            }
            continue;
        }
        let observation = observe(
            device,
            row,
            Some(row.function_key() == Some(true)),
            row.driver_mode_allows(),
            Lifecycle::Stopping,
        );
        let result = row_processor.handle(
            RowStroke {
                scan_code: stroke.scan,
                down: stroke.down,
            },
            observation,
            &mut Row {
                output,
                wire: &mut wire,
                row,
            },
        );
        if let Err(error) = &result {
            row_failure.get_or_insert_with(|| {
                function_row_failure(error, row_processor.output_uncertain())
            });
        }
    }
    Ok(!row_processor.has_tracked_keys() && !row_processor.output_uncertain())
}

#[allow(clippy::too_many_lines)]
fn cleanup<M: Machine>(
    parts: &mut Parts<M>,
    machine: &mut M,
    link: &impl Link,
    clock: &impl Clock,
    status: &mut impl Publish,
    ended: Ended,
) -> Result<i32, Unexpected> {
    let Ended {
        failure: loop_failure,
        desktop_pause,
    } = ended;
    // The loop also ends when the function-row context fails. Name it before
    // the context stops; otherwise only a generic CleanupFailed remains.
    let mut context_failure = parts
        .row
        .as_ref()
        .filter(|row| loop_failure.is_none() && row.failed())
        .map(|row| {
            row.describe_failure()
                .unwrap_or_else(|| "Condition=Unknown".to_owned())
        });
    parts.stopping = true;
    let target = parts.target;
    {
        let Parts {
            transport,
            processor,
            output,
            tracker,
            ..
        } = parts;
        let (Some(transport), Some(processor)) = (transport, processor) else {
            return Err(Unexpected::default());
        };
        if !processor.faulted()
            && machine.foreground() == target.0
            && machine.window_layout(target.0) == target.1
        {
            let wire = Wire::<M, _, _> {
                transport,
                machine,
                link,
                clock,
                target,
                stopping: true,
                tracker,
                observable: false,
            };
            processor.disable(&mut Snap { output, wire });
        } else if processor.winner() != 0 {
            processor.poison();
        }
    }
    let row_faulted = parts
        .row_processor
        .as_ref()
        .is_some_and(RazerDriver::faulted);
    let processor_faulted = parts.processor.as_ref().is_some_and(Processor::faulted);
    let mut function_drained = !parts
        .row_processor
        .as_ref()
        .is_some_and(RazerDriver::has_tracked_keys);
    if !function_drained
        && !processor_faulted
        && !row_faulted
        && !parts.row.as_ref().is_some_and(FunctionRow::failed)
    {
        function_drained = drain(parts, machine, link, clock)?;
    }

    // On ambiguous output, close without more writes; the guardian
    // reconciles only owned hook configuration after exit.
    parts.stage = "Cleanup";
    link.enter("Cleanup", clock.now_ms());
    let Parts {
        stage,
        device,
        row,
        row_processor,
        row_failure,
        transport,
        processor,
        session,
        output,
        tracker,
        ..
    } = parts;
    let (Some(transport), Some(processor), Some(session)) = (transport, processor, session) else {
        return Err(Unexpected::default());
    };
    let session_failed = session.failure().is_some();
    let row_faulted = row_processor.as_ref().is_some_and(RazerDriver::faulted);
    let row_uncertain = row_processor
        .as_ref()
        .is_some_and(RazerDriver::output_uncertain);
    let stop = StopRefusal {
        snap_stop_refused: output.snap_stop_refused(),
        function_stop_refused: output.function_stop_refused(),
        publish_failed: status.failed(),
        session_failed,
        snap_faulted: processor.faulted(),
        snap_failure: processor.failure(),
        function_faulted: row_faulted,
        function_failed: row_failure.is_some(),
        loop_failure: loop_failure.as_ref(),
        function_keys_settled: row_processor.as_ref().is_none_or(|row| {
            row.tracks_only(|scan| {
                output.is_delivered(scan) || output.function_refused_down() == Some(scan)
            })
        }),
    };
    // Release every key this worker delivered and Windows still holds down
    // after a clean stop refusal or an ordinary stop, never after uncertain
    // output, and before the media cleanup, which can fail.
    let ordinary_clean = !processor.faulted()
        && function_drained
        && !row_uncertain
        && !session_failed
        && !status.failed();
    let release_attempted = stop.may_release() || ordinary_clean;
    let mut wire = Wire::<M, _, _> {
        transport,
        machine,
        link,
        clock,
        target,
        stopping: true,
        tracker,
        observable: false,
    };
    let keys_released = release_attempted && output.try_release_delivered(&mut wire);
    if let (Some(row_processor), Some(row)) = (row_processor.as_mut(), row.as_mut()) {
        row_processor
            .cleanup(&mut Row {
                output,
                wire: &mut wire,
                row,
            })
            .map_err(|_| Unexpected::default())?;
    }
    let closed = {
        let mut table = Table::<M, _> {
            transport: wire.transport,
            machine,
            link,
            row: row.as_ref(),
            device: *device,
        };
        session.stop(&mut table)
    };
    let function_stopped = row.as_mut().is_none_or(FunctionRow::stop);
    if stop.is_clean(keys_released, closed, function_stopped) {
        status.publish(State::Off, None);
        return Ok(if status.failed() { FAILED } else { CLEAN });
    }
    // A context stop can fail after the loop ended for another reason; name
    // its step. The pause below still needs certain output.
    if !function_stopped && context_failure.is_none() {
        context_failure = row.as_ref().map(FunctionRow::describe_stop_failure);
    }
    let stopped = !processor.faulted()
        && closed
        && function_drained
        && function_stopped
        && !row_uncertain
        && (!release_attempted || keys_released);
    // Counts only: never which keys were held.
    let release_failure = if output.release_uncertain() {
        Some(worker("Run", stage, "StopReleaseFailed", true))
    } else if release_attempted && !keys_released {
        Some(
            worker("Run", stage, "KeysNotReleased", false)
                .with_context(format!("Held={}", output.delivered_count())),
        )
    } else {
        None
    };
    let session_mapped = session.failure().map(session_failure);
    let processor_mapped = processor.failure().map(output_failure);
    let loop_mapped = match &loop_failure {
        Some(LoopFailure::Other(failure)) => Some(failure.clone()),
        Some(LoopFailure::Snap) => processor_mapped.clone(),
        Some(LoopFailure::FunctionRow) => row_failure.clone(),
        None => None,
    };
    // With a desktop pause the loop failure is its own, so it is the
    // terminal one exactly when nothing earlier in this order failed.
    let earlier = session_mapped.is_some()
        || release_failure.is_some()
        || row_failure.is_some()
        || processor_mapped.is_some();
    let mut terminal = session_mapped
        .or(release_failure)
        .or_else(|| row_failure.clone())
        .or(processor_mapped)
        .or(loop_mapped.clone());
    let failed = !stopped || status.failed();
    if can_take_desktop_pause(
        desktop_pause,
        failed,
        session_failed,
        processor.failure().is_some(),
        row_failure.is_some(),
        output.delivered_count(),
    ) {
        status.publish(State::Paused, loop_mapped);
        return Ok(CLEAN_PAUSE);
    }
    let desktop_only = desktop_pause && !earlier;
    if let Some(condition) = &context_failure
        && (terminal.is_none() || desktop_only)
        && can_pause_for_function_row_context(
            processor.faulted(),
            closed,
            status.failed(),
            row_faulted,
            row_uncertain,
            output.release_uncertain(),
            output.delivered_count(),
            row.as_ref().is_some_and(FunctionRow::stop_completed),
        )
    {
        status.publish(
            State::Paused,
            Some(function_row_context_failure(condition.clone(), false)),
        );
        return Ok(FUNCTION_ROW_CONTEXT_PAUSE);
    }
    if let Some(condition) = context_failure
        && terminal.is_none()
    {
        terminal = Some(function_row_context_failure(
            condition,
            row_uncertain || output.release_uncertain(),
        ));
    }
    if failed || terminal.is_some() {
        let terminal = terminal.unwrap_or_else(|| {
            worker(
                "Run",
                stage,
                if status.failed() {
                    "StatusWriteFailed"
                } else {
                    "CleanupFailed"
                },
                session
                    .failure()
                    .is_some_and(|failure| failure.may_have_submitted)
                    || processor
                        .failure()
                        .is_some_and(OutputFailure::may_have_submitted),
            )
        });
        status.publish(State::Failed, Some(terminal));
    } else {
        status.publish(State::Off, None);
    }
    Ok(if failed { FAILED } else { CLEAN })
}

#[cfg(test)]
mod tests;
