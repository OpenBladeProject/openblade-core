//! Current-user WindowsHook adapter. The host supplies verified identity, Fn
//! status and ownership observations, and executes typed actions off-thread.
//! The low-level hook has desktop scope. An exact host observation admits the
//! managed backend, while the callback packet itself has no device identity.
//!
//! The hook is the single owner of managed's one low-level keyboard hook for
//! the function row and the shared Synapse default Fn layer (`layer`): each
//! edge goes to the layer first, and an edge the layer does not swallow goes
//! on to the function-row policy, as managed's `ProcessLowLevelKeyboard` runs
//! `ProcessBlade18KeyboardInput` before `FunctionRowKeyboardHookProcessor`.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

use openblade_domain::{
    default_fn_layer::{
        ACTION_COUNT, Action as LayerAction, Key, Shortcut, allows_function_row,
        keyboard::Event as LayerEvent, pass_through_shortcut, profile_assigns,
    },
    function_row::{
        Actions, Backend, Device, Event, Lifecycle, Observation, Phase, PrimaryMode, Status,
        Stroke, WindowsHook,
    },
};

pub mod executor;
mod layer;
mod native;
#[cfg(test)]
mod tests;
#[cfg(feature = "default-fn-layer")]
pub mod topology;

pub use layer::{Exclusive, LayerFeed, LayerObservation, keyboard_profile};
use layer::{KeyState, LayerHook, LayerInput, LayerShared};

const ACTION_CAPACITY: usize = 64;
/// One pending release per row key and per layer key: repeats never take
/// these slots, and a press is admitted only while every suppressed key keeps
/// one (see `FunctionRowHook::has_release_room`).
const ROW_KEYS: usize = 12;
const RELEASE_RESERVE: usize = ROW_KEYS + ACTION_COUNT;
/// How long a run that was asked to stop, or lost its consumer or its hook,
/// waits for a key still held. A run that needs recovery for another reason
/// waits without a limit: nothing asked it to stop and its hook is in place, so
/// it sees that key again even after a release it missed, for example on the
/// secure desktop. Managed's hook runs on in that case. Every key that is not
/// held passes meanwhile.
const DRAIN_LIMIT: Duration = Duration::from_millis(250);
/// How often one run installs the hook again, within [`REINSTALL_WINDOW`],
/// after Raw Input showed that Windows removed it (managed
/// `ReinstallKeyboardHook`, which has no bound). A run whose hook is removed
/// faster than that retires as `HookLost` instead of spinning, and the
/// supervisor starts a fresh run after its backoff, as managed re-creates a
/// failed source after one second. The supervisor retries a failed install
/// within the same bound ([`Reinstalls::schedule`]).
const MAX_REINSTALLS: usize = 3;
const REINSTALL_WINDOW: Duration = Duration::from_secs(10);
static OWNED: AtomicBool = AtomicBool::new(false);

/// Proofs supplied by the current-user host before claiming this backend.
/// The startup guard must have checked the driver journal outside the hook.
///
/// The function row needs every proof. The default Fn layer needs only the
/// local session and the previous hook's retirement; without the function-row
/// proofs it takes no F-row key.
#[derive(Clone, Copy, Debug, Default)]
pub struct StartupAdmission {
    pub requested_backend: Option<Backend>,
    pub local_session_confirmed: bool,
    pub startup_recovery_clear: bool,
    pub driver_can_transfer: bool,
    pub previous_windows_hook_retired: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookError {
    StartupRefused,
    Cancelled,
    AlreadyOwned,
    WakeEvent(u32),
    Install(u32),
    MessageLoop(MessageLoopError),
    Unhook {
        code: u32,
        message_loop: Option<MessageLoopError>,
    },
    /// The replacement for a hook Windows removed could not be installed.
    Replace(u32),
    /// Windows removed the hook more often than one run replaces it.
    HookLost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageLoopError {
    Native(u32),
    UnexpectedQuit,
}

/// Sticky evidence from this run. A stopped thread alone cannot prove handoff.
#[derive(Clone, Copy, Debug)]
pub enum Recovery {
    DeliveryLost = 1,
    ReleaseLost = 2,
    OutputUncertain = 4,
    KeysHeld = 8,
    UnhookUnconfirmed = 16,
    MessageLoopFailed = 32,
    /// The hook was removed and could not be kept (`HookError::Replace`,
    /// `HookError::HookLost`).
    HookLost = 64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionFailure {
    NotSubmitted,
    PossiblySubmitted,
}

/// The hook may still be installed, or it ended with a suppressed key held:
/// managed `WindowsFunctionRowOwnershipTracker` never frees the row then.
const HOOK_HELD: usize = Recovery::KeysHeld as usize | Recovery::UnhookUnconfirmed as usize;
/// Output the run may have left down. The hook itself is gone.
const OUTPUT_LEFT: usize = Recovery::ReleaseLost as usize | Recovery::OutputUncertain as usize;

/// Pack the Windows-only projection and its expiry into one atomic word.
/// Relative microseconds retain a coherent deadline without a reader lock.
struct AdmissionSnapshot {
    origin: Instant,
    word: AtomicU64,
    /// The default Fn layer's admission, in the same layout: its own expiry
    /// above [`OBSERVATION_BITS`] and a [`LayerObservation`] below.
    layer: AtomicU64,
}

/// The observation's low bits: device, backend, Driver mode, Fn, primary mode
/// and the 12-bit performable set. The rest hold the expiry in microseconds
/// since the snapshot was made (2^44 us, about 203 days); a later expiry
/// saturates, so the snapshot then reads unknown and every key passes.
const OBSERVATION_BITS: u32 = 20;
const BACKEND_BIT: u64 = 1 << 2;
const DRIVER_MODE_BIT: u64 = 1 << 3;
const FN_SHIFT: u32 = 4;
const PRIMARY_SHIFT: u32 = 6;
const PERFORMABLE_SHIFT: u32 = 8;
const TWO_BITS: u64 = 0b11;

impl Default for AdmissionSnapshot {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            word: AtomicU64::new(0),
            layer: AtomicU64::new(0),
        }
    }
}

impl AdmissionSnapshot {
    fn ticks(&self, instant: Instant) -> u64 {
        let ticks = instant.saturating_duration_since(self.origin).as_micros();
        ticks.min(u128::from(u64::MAX >> OBSERVATION_BITS)) as u64
    }

    fn publish(&self, observation: Observation, valid_until: Instant) {
        let device = match observation.exact_device {
            Some(Device::Rz09_0581) => 1,
            Some(Device::Rz09_0528) => 2,
            _ => 0,
        };
        let backend = if observation.selected_backend == Some(Backend::WindowsHook) {
            BACKEND_BIT
        } else {
            0
        };
        let driver_mode = if observation.status == (Status::FirmwareDriverMode { active: true }) {
            DRIVER_MODE_BIT
        } else {
            0
        };
        let function = observation
            .fn_pressed
            .map_or(0, |pressed| 1 + u64::from(pressed));
        let primary = match observation.primary_mode {
            Some(PrimaryMode::FunctionKeys) => 1,
            Some(PrimaryMode::MultimediaKeys) => 2,
            None => 0,
        };
        let word = (self.ticks(valid_until) << OBSERVATION_BITS)
            | device
            | backend
            | driver_mode
            | (function << FN_SHIFT)
            | (primary << PRIMARY_SHIFT)
            | (u64::from(observation.performable.bits()) << PERFORMABLE_SHIFT);
        self.word.store(word, SeqCst);
    }

    fn publish_layer(&self, observation: LayerObservation, valid_until: Instant) {
        let word = (self.ticks(valid_until) << OBSERVATION_BITS) | observation.pack();
        self.layer.store(word, SeqCst);
    }

    /// The layer's admission, or nothing once it expired.
    fn read_layer(&self, now: Instant) -> LayerObservation {
        let word = self.layer.load(SeqCst);
        if self.ticks(now) >= word >> OBSERVATION_BITS {
            return LayerObservation::default();
        }
        LayerObservation::unpack(word & ((1 << OBSERVATION_BITS) - 1))
    }

    fn read(&self, now: Instant) -> Observation {
        let word = self.word.load(SeqCst);
        if self.ticks(now) >= word >> OBSERVATION_BITS {
            return UNKNOWN;
        }
        Observation {
            exact_device: match word & TWO_BITS {
                1 => Some(Device::Rz09_0581),
                2 => Some(Device::Rz09_0528),
                _ => None,
            },
            selected_backend: (word & BACKEND_BIT != 0).then_some(Backend::WindowsHook),
            status: if word & DRIVER_MODE_BIT != 0 {
                Status::FirmwareDriverMode { active: true }
            } else {
                Status::Unknown
            },
            fn_pressed: match (word >> FN_SHIFT) & TWO_BITS {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            },
            primary_mode: match (word >> PRIMARY_SHIFT) & TWO_BITS {
                1 => Some(PrimaryMode::FunctionKeys),
                2 => Some(PrimaryMode::MultimediaKeys),
                _ => None,
            },
            lifecycle: Lifecycle::Active,
            performable: Actions::from_bits((word >> PERFORMABLE_SHIFT) as u16),
        }
    }
}

#[derive(Default)]
struct Shared {
    admission: AdmissionSnapshot,
    wake: Mutex<Option<Arc<native::Wake>>>,
    stop: AtomicBool,
    recovery: AtomicUsize,
    pending: AtomicUsize,
    retired: AtomicBool,
    /// This run's hook is in place.
    installed: AtomicBool,
    owns_slot: AtomicBool,
    handoff_ready: AtomicBool,
    slot: OnceLock<&'static AtomicBool>,
    consumer_ready: AtomicBool,
    worker_pending: AtomicBool,
    cancel_actions: AtomicBool,
    /// One more than the scan code of the press or repeat the consumer is
    /// running, or zero.
    running: AtomicU32,
    layer: LayerShared,
}

impl Shared {
    fn notify(&self) {
        // The callback may record a delivery failure. If another sender
        // holds the lock, its wake covers this caller's sticky change too.
        if let Ok(wake) = self.wake.try_lock()
            && let Some(wake) = wake.as_ref()
        {
            wake.signal();
        }
    }

    /// The run is stopping, its consumer is gone or it needs recovery: no new
    /// press is admitted, and every edge passes or pairs an earlier one.
    fn retiring(&self) -> bool {
        self.stop.load(SeqCst)
            || !self.consumer_ready.load(SeqCst)
            || self.recovery.load(SeqCst) != 0
    }

    fn flag(&self, reason: Recovery) {
        if self.recovery.fetch_or(reason as usize, SeqCst) == 0 {
            self.notify();
        }
    }

    fn finish(&self) {
        self.retired.store(true, SeqCst);
        self.release_slot_if_safe();
    }

    /// The hook thread, the queue and the worker ended, and none of
    /// `blockers` was recorded.
    fn ended_without(&self, blockers: usize) -> bool {
        self.retired.load(SeqCst)
            && self.pending.load(SeqCst) == 0
            && !self.worker_pending.load(SeqCst)
            && self.recovery.load(SeqCst) & blockers == 0
    }

    fn release_slot_if_safe(&self) {
        if self.ended_without(HOOK_HELD | OUTPUT_LEFT) {
            self.release_slot();
        }
    }

    fn release_slot(&self) {
        if let Some(slot) = self.slot.get() {
            if !self.owns_slot.swap(false, SeqCst) {
                return;
            }
            slot.store(false, SeqCst);
        }
        // Publish after releasing the slot so a replacement can start as
        // soon as it observes clean retirement.
        self.handoff_ready.store(true, SeqCst);
    }
}

const UNKNOWN: Observation = Observation {
    exact_device: None,
    selected_backend: None,
    status: Status::Unknown,
    fn_pressed: None,
    primary_mode: None,
    lifecycle: Lifecycle::Active,
    performable: Actions::NONE,
};

#[derive(Clone)]
pub struct HookControl(Arc<Shared>);

impl HookControl {
    /// Replace all callback inputs together. The host controls expiry and may
    /// invalidate the snapshot immediately on status, session or ownership loss.
    pub fn publish(&self, observation: Observation, valid_until: Instant) {
        if observation.lifecycle == Lifecycle::Stopping {
            self.stop();
        }
        self.0.admission.publish(observation, valid_until);
    }

    /// Replace the default Fn layer's admission. The host controls its
    /// expiry as it does the row's.
    pub fn publish_layer(&self, observation: LayerObservation, valid_until: Instant) {
        self.0.admission.publish_layer(observation, valid_until);
    }

    /// Nothing is known: every key passes through, the layer's included.
    pub fn invalidate(&self) {
        self.0.admission.word.store(0, SeqCst);
        self.0.admission.layer.store(0, SeqCst);
    }

    /// Managed `ResetFunctionPInput` for the layer: Fn reads released at
    /// once, the Fn source resets before its next report and the hook cancels
    /// the layer's actions before its next edge.
    pub fn reset_layer_fn(&self) {
        let layer = &self.0.layer;
        layer.function_held.store(false, SeqCst);
        layer.resets.fetch_add(1, SeqCst);
        self.0.notify();
    }

    pub fn stop(&self) {
        if !self.0.stop.swap(true, SeqCst) {
            self.0.notify();
        }
    }

    /// Stop action admission and skip queued Down and Repeat effects.
    /// Held releases and the final worker reset remain eligible.
    pub fn cancel(&self) {
        self.0.cancel_actions.store(true, SeqCst);
        self.stop();
    }

    pub fn needs_recovery(&self, reason: Recovery) -> bool {
        self.0.recovery.load(SeqCst) & reason as usize != 0
    }

    /// This run's hook is installed and takes new presses. Before and after, and
    /// while the run only waits for held keys to end, every new press passes.
    pub fn serving(&self) -> bool {
        self.0.installed.load(SeqCst) && !self.0.retiring()
    }

    /// This run has no remaining native or output ownership. A refused start
    /// gives no information about the independent owner that caused refusal.
    pub fn retired_cleanly(&self) -> bool {
        self.0.handoff_ready.load(SeqCst)
    }

    /// This run ended with its hook removed and no suppressed key held. Output
    /// it could not confirm may still be left down.
    pub fn hook_released(&self) -> bool {
        self.0.ended_without(HOOK_HELD)
    }

    /// Ends the ownership of a run whose `hook_released`. The caller has just
    /// read every input as released on the desktop that has the user's input,
    /// so no injected key is left down. A display brightness usage the Service
    /// may still hold does not show there: its state is absolute, so the next
    /// run's own press and release replace it. Nothing is sent and no request
    /// is repeated. False when the run left more than output.
    pub fn settle_released(&self) -> bool {
        if self.hook_released() {
            self.0.release_slot();
        }
        self.retired_cleanly()
    }
}

/// The default Fn layer's navigation keys, which managed's function-row
/// executor sends as the named key (`SendKeyboardShortcut`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Navigation {
    PageUp,
    Home,
    PageDown,
    End,
    Insert,
}

impl Navigation {
    const fn of(action: LayerAction) -> Option<Self> {
        Some(match action {
            LayerAction::PageUp => Self::PageUp,
            LayerAction::Home => Self::Home,
            LayerAction::PageDown => Self::PageDown,
            LayerAction::End => Self::End,
            LayerAction::Insert => Self::Insert,
            _ => return None,
        })
    }
}

/// One queued action for the consumer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivered {
    /// A function-row action edge: the row's own, or a layer F-row key's,
    /// which managed sends to the same function-row executor.
    Row(Event),
    /// A layer navigation key's press or repeat (its release does nothing).
    Navigation {
        key: Navigation,
        scan_code: u16,
        phase: Phase,
    },
    /// A layer shortcut, on its release (managed `PublishBlade18Input`) or
    /// from a fresh pass-through Raw Input packet.
    Shortcut(Shortcut),
    /// Managed `ResetFunctionRowInput`: the layer cancelled a press whose
    /// action was delivered, so the executor releases what it holds.
    Reset,
}

impl Delivered {
    fn phase(self) -> Option<Phase> {
        match self {
            Self::Row(event) => Some(event.phase),
            Self::Navigation { phase, .. } => Some(phase),
            Self::Shortcut(_) | Self::Reset => None,
        }
    }

    fn scan_code(self) -> Option<u16> {
        match self {
            Self::Row(event) => Some(event.scan_code),
            Self::Navigation { scan_code, .. } => Some(scan_code),
            Self::Shortcut(_) | Self::Reset => None,
        }
    }

    /// A release or a reset, which a cancellation still performs.
    fn is_cleanup(self) -> bool {
        matches!(self, Self::Reset) || self.phase() == Some(Phase::Up)
    }
}

struct Delivery {
    shared: Arc<Shared>,
    event: Option<Delivered>,
    in_flight: bool,
}

impl Drop for Delivery {
    fn drop(&mut self) {
        if self.event.is_some() {
            self.shared.flag(Recovery::DeliveryLost);
        }
        if self
            .event
            .is_some_and(|event| event.phase() == Some(Phase::Up))
        {
            self.shared.flag(Recovery::ReleaseLost);
        }
        if self.in_flight {
            self.shared.flag(Recovery::OutputUncertain);
        }
        self.shared.pending.fetch_sub(1, SeqCst);
        self.shared.release_slot_if_safe();
    }
}

/// How one wait for a delivery ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    Dispatched,
    /// Nothing was delivered by the time given.
    Elapsed,
    /// The hook closed its sender.
    Closed,
}

/// Single consumer. Invoke the executor only here, away from the hook thread.
pub struct HookActions(Receiver<Delivery>, Arc<Shared>);

impl Drop for HookActions {
    fn drop(&mut self) {
        self.1.consumer_ready.store(false, SeqCst);
        self.1.notify();
    }
}

impl HookActions {
    /// Wait for one function-row delivery; every other delivery succeeds
    /// unperformed. Returns false after the hook closes its sender.
    pub fn dispatch_next(
        &mut self,
        mut execute: impl FnMut(Event) -> Result<(), ActionFailure>,
    ) -> bool {
        self.dispatch(|delivered| match delivered {
            Delivered::Row(event) => execute(event),
            _ => Ok(()),
        })
    }

    /// Wait for one delivery. Returns false after the hook closes its sender.
    /// No event is retried, including when the executor unwinds.
    pub fn dispatch(
        &mut self,
        execute: impl FnMut(Delivered) -> Result<(), ActionFailure>,
    ) -> bool {
        self.dispatch_until(None, execute) != Next::Closed
    }

    /// `dispatch`, waiting no longer than `until`. Past it nothing more is
    /// taken, so queued deliveries cannot postpone what is due then.
    fn dispatch_until(
        &mut self,
        until: Option<Instant>,
        mut execute: impl FnMut(Delivered) -> Result<(), ActionFailure>,
    ) -> Next {
        let received = match until.map(|until| until.saturating_duration_since(Instant::now())) {
            None => self.0.recv().map_err(|_| Next::Closed),
            Some(Duration::ZERO) => return Next::Elapsed,
            Some(wait) => self.0.recv_timeout(wait).map_err(|error| match error {
                RecvTimeoutError::Timeout => Next::Elapsed,
                RecvTimeoutError::Disconnected => Next::Closed,
            }),
        };
        let mut delivery = match received {
            Ok(delivery) => delivery,
            Err(end) => return end,
        };
        let Some(event) = delivery.event else {
            return Next::Dispatched;
        };
        if delivery.shared.recovery.load(SeqCst) != 0 {
            return Next::Dispatched;
        }
        delivery.in_flight = true;
        if let Some(scan_code) = event.scan_code()
            && event.phase() != Some(Phase::Up)
        {
            delivery
                .shared
                .running
                .store(u32::from(scan_code) + 1, SeqCst);
        }
        let result = execute(event);
        delivery.shared.running.store(0, SeqCst);
        delivery.in_flight = result == Err(ActionFailure::PossiblySubmitted);
        if result.is_ok() {
            delivery.event = None;
        }
        Next::Dispatched
    }
}

/// Run on a dedicated current-user message thread. The native Agent role
/// `agent-function-row-v1` runs it on RZ09-0581 and RZ09-0528; packaging still
/// refuses that role.
pub struct FunctionRowHook {
    shared: Arc<Shared>,
    sender: SyncSender<Delivery>,
    /// A typematic repeat is queued only while fewer deliveries than this are
    /// pending, so repeats behind a slow action leave room for a release of
    /// every row and layer key.
    repeat_limit: usize,
    capacity: usize,
    layer_sender: SyncSender<LayerInput>,
    layer_inputs: Receiver<LayerInput>,
    exclusive: Exclusive,
    key_down: KeyState,
}

impl FunctionRowHook {
    /// A fresh press is admitted only while the slots left after its own
    /// delivery still cover a release for every key left suppressed after the
    /// press: the row policy's and the layer's. Taps of other keys behind a
    /// slow action therefore cannot take the slot a held key's release needs.
    fn has_release_room(&self, suppressed: usize) -> bool {
        let pending = self.shared.pending.load(SeqCst);
        self.capacity.saturating_sub(pending + 1) >= suppressed
    }

    /// A run that needs recovery queues nothing more, so its consumer ends now
    /// and performs its last reset: no output stays down for as long as the run
    /// waits for its keys.
    fn end_deliveries(&mut self) {
        (self.sender, _) = sync_channel(0);
    }

    pub fn new() -> (Self, HookControl, HookActions) {
        Self::with_capacity(ACTION_CAPACITY)
    }

    fn with_capacity(capacity: usize) -> (Self, HookControl, HookActions) {
        let shared = Arc::new(Shared {
            consumer_ready: AtomicBool::new(true),
            ..Shared::default()
        });
        let (sender, receiver) = sync_channel(capacity);
        let (layer_sender, layer_inputs) = sync_channel(layer::INPUTS);
        (
            Self {
                shared: Arc::clone(&shared),
                sender,
                repeat_limit: capacity.saturating_sub(RELEASE_RESERVE),
                capacity,
                layer_sender,
                layer_inputs,
                exclusive: layer::refuse_exclusive(),
                #[cfg(not(test))]
                key_down: Box::new(native::async_key_down),
                #[cfg(test)]
                key_down: layer::no_key_down(),
            },
            HookControl(Arc::clone(&shared)),
            HookActions(receiver, shared),
        )
    }

    /// The fresh exclusive-keyboard check the layer runs before it swallows
    /// an edge. Without one the layer swallows nothing.
    #[must_use]
    pub fn with_exclusive(mut self, exclusive: Exclusive) -> Self {
        self.exclusive = exclusive;
        self
    }

    /// The Raw Input side of the layer for this run. Its observations reach
    /// only this run's hook.
    #[must_use]
    pub fn layer_feed(&self) -> LayerFeed {
        LayerFeed::new(Arc::clone(&self.shared), self.layer_sender.clone())
    }

    pub fn run(self, admission: StartupAdmission) -> Result<(), HookError> {
        self.run_with(admission, &mut native::WindowsMessages::default(), &OWNED)
    }

    fn run_with<M: Messages>(
        self,
        admission: StartupAdmission,
        messages: &mut M,
        ownership: &'static AtomicBool,
    ) -> Result<(), HookError> {
        let shared = Arc::clone(&self.shared);
        let result = self.run_registered(admission, messages, ownership);
        shared.finish();
        result
    }

    fn run_registered<M: Messages>(
        mut self,
        admission: StartupAdmission,
        messages: &mut M,
        ownership: &'static AtomicBool,
    ) -> Result<(), HookError> {
        let now = messages.now();
        let startup = self.shared.admission.read(now);
        // The function row needs every ownership proof and an exact row model;
        // the layer needs a profiled model and only the local session and the
        // previous hook's retirement. Either admits the run.
        let owns_function_row = admission.requested_backend == Some(Backend::WindowsHook)
            && admission.startup_recovery_clear
            && admission.driver_can_transfer;
        let device = startup
            .exact_device
            .filter(|device| matches!(device, Device::Rz09_0581 | Device::Rz09_0528))
            .filter(|_| {
                owns_function_row && startup.selected_backend == Some(Backend::WindowsHook)
            });
        let layer = self.shared.admission.read_layer(now).profile.is_some();
        if !admission.local_session_confirmed
            || !admission.previous_windows_hook_retired
            || (device.is_none() && !layer)
        {
            return Err(HookError::StartupRefused);
        }
        if self.shared.stop.load(SeqCst) || !self.shared.consumer_ready.load(SeqCst) {
            return Err(HookError::Cancelled);
        }
        if ownership.swap(true, SeqCst) {
            return Err(HookError::AlreadyOwned);
        }
        let _ = self.shared.slot.set(ownership);
        self.shared.owns_slot.store(true, SeqCst);
        let shared = Arc::clone(&self.shared);
        let exclusive = std::mem::replace(&mut self.exclusive, layer::refuse_exclusive());
        let key_down = std::mem::replace(&mut self.key_down, Box::new(|_| false));
        let (_, idle) = sync_channel(0);
        let inputs = std::mem::replace(&mut self.layer_inputs, idle);
        let mut callback = Callback {
            hook: self,
            device,
            policy: WindowsHook::default(),
            released_keys: 0,
            draining: false,
            layer: LayerHook::new(
                inputs,
                exclusive,
                key_down,
                owns_function_row,
                shared.layer.resets.load(SeqCst),
            ),
        };
        let mut handle = messages.install(&shared)?;
        shared.installed.store(true, SeqCst);
        callback.layer.installed_at = messages.message_time();
        let mut drain_deadline = None;
        let mut deliveries_ended = false;
        let mut reinstalls = Reinstalls::default();
        let mut kept = Ok(());
        let result = loop {
            let now = messages.now();
            callback.drain_layer(now);
            if std::mem::take(&mut callback.layer.reinstall) && kept.is_ok() {
                kept = callback.replace(messages, &mut handle, &mut reinstalls, now);
            }
            callback.draining |= shared.retiring();
            if callback.draining {
                if !callback.holds_keys() {
                    break Ok(());
                }
                // Once this run ended the deliveries, its consumer ends too.
                if shared.stop.load(SeqCst)
                    || kept.is_err()
                    || !(deliveries_ended || shared.consumer_ready.load(SeqCst))
                {
                    let deadline = *drain_deadline.get_or_insert(now + DRAIN_LIMIT);
                    if now >= deadline {
                        break Ok(());
                    }
                } else if !std::mem::replace(&mut deliveries_ended, true) {
                    callback.hook.end_deliveries();
                }
            }
            let wait =
                drain_deadline.map(|deadline: Instant| deadline.saturating_duration_since(now));
            match messages.pump(&mut callback, wait) {
                Ok(true) => {}
                Ok(false) => break Err(MessageLoopError::UnexpectedQuit),
                Err(code) => break Err(MessageLoopError::Native(code)),
            }
        };
        if result.is_err() {
            shared.flag(Recovery::MessageLoopFailed);
        }
        if callback.holds_keys() {
            shared.flag(Recovery::KeysHeld);
            shared.flag(Recovery::ReleaseLost);
        }
        shared.installed.store(false, SeqCst);
        if let Err(code) = messages.uninstall(handle, &shared) {
            shared.flag(Recovery::UnhookUnconfirmed);
            return Err(HookError::Unhook {
                code,
                message_loop: result.err(),
            });
        }
        result.map_err(HookError::MessageLoop).and(kept)
    }
}

trait Messages {
    type Handle;

    fn now(&self) -> Instant;
    /// The message clock (`GetTickCount`), which stamps both a hook edge and
    /// the Raw Input packet of that edge.
    fn message_time(&self) -> u32;
    fn install(&mut self, shared: &Arc<Shared>) -> Result<Self::Handle, HookError>;
    fn pump(&mut self, callback: &mut Callback, wait: Option<Duration>) -> Result<bool, u32>;
    fn uninstall(&mut self, handle: Self::Handle, shared: &Shared) -> Result<(), u32>;
    /// Managed `WindowsKeyboardHookLifetime.InstallOrReplace`: install a new
    /// hook, then unhook `handle`, which then names the new one. A failed
    /// install keeps `handle`; a failed unhook leaves the old hook unconfirmed.
    fn replace(&mut self, handle: &mut Self::Handle, shared: &Arc<Shared>)
    -> Result<(), HookError>;
}

/// When a hook was installed again, oldest first: at most [`MAX_REINSTALLS`]
/// within [`REINSTALL_WINDOW`]. A run spends one for each hook it replaces;
/// the host's supervisor spends one for each retry after a failed install.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reinstalls([Option<Instant>; MAX_REINSTALLS]);

impl Reinstalls {
    /// Spend one reinstall at `now`, unless [`MAX_REINSTALLS`] were spent
    /// within the last [`REINSTALL_WINDOW`].
    pub fn take(&mut self, now: Instant) -> bool {
        if self.opens().is_some_and(|open| now < open) {
            return false;
        }
        self.spend(now);
        true
    }

    /// Spend one reinstall at the first time from `at` that the window has
    /// room, and return that time.
    pub fn schedule(&mut self, at: Instant) -> Instant {
        let at = self.opens().map_or(at, |open| open.max(at));
        self.spend(at);
        at
    }

    /// When the oldest of [`MAX_REINSTALLS`] spent reinstalls leaves the
    /// window; none while fewer were ever spent.
    fn opens(&self) -> Option<Instant> {
        self.0[0].map(|oldest| oldest + REINSTALL_WINDOW)
    }

    fn spend(&mut self, at: Instant) {
        self.0.rotate_left(1);
        self.0[MAX_REINSTALLS - 1] = Some(at);
    }
}

struct Callback {
    hook: FunctionRowHook,
    /// The row model this run serves, or none when it serves only the layer.
    device: Option<Device>,
    policy: WindowsHook,
    released_keys: u16,
    draining: bool,
    layer: LayerHook,
}

impl Callback {
    /// Record a row key's edge and return whether the key was already down.
    /// A suppressed down does not update Windows async key state, so until
    /// the run sees a key up, a down may belong to a press that began before
    /// it.
    fn note_row_key(&mut self, bit: u16, down: bool) -> bool {
        let was_down = self.released_keys & bit == 0;
        if down {
            self.released_keys &= !bit;
        } else {
            self.released_keys |= bit;
        }
        was_down
    }

    fn route(&mut self, stroke: Stroke, was_down: bool, now: Instant) -> bool {
        let shared = &self.hook.shared;
        let mut observation = shared.admission.read(now);
        if self.device.is_none() || observation.exact_device != self.device {
            observation = UNKNOWN;
        }
        self.draining |= shared.retiring();
        if self.draining {
            observation.lifecycle = Lifecycle::Stopping;
        }

        // Commit a new suppression only after queuing its action.
        let mut candidate = self.policy.clone();
        let mut decision = candidate.handle(stroke, was_down, observation);
        if decision
            .event
            .is_some_and(|event| event.phase == Phase::Down)
            && !self
                .hook
                .has_release_room(candidate.suppressed_keys() + self.layer.keyboard.consumed_keys())
        {
            // No room to owe another release: this press passes unsuppressed,
            // as one whose action cannot be performed does, so no release
            // already owed is dropped for it and nothing is lost.
            candidate = self.policy.clone();
            let refused = Observation {
                performable: Actions::NONE,
                ..observation
            };
            decision = candidate.handle(stroke, was_down, refused);
        }
        let Some(event) = decision.event else {
            self.policy = candidate;
            return decision.suppress;
        };
        // Coalesce typematic repeats into the running action of the same key:
        // queued behind a slow action, they would fill the queue while the
        // key is held. Windows repeats again within one typematic interval
        // of the action ending, which queues the next one.
        if event.phase == Phase::Repeat
            && shared.running.load(SeqCst) == u32::from(event.scan_code) + 1
        {
            self.policy = candidate;
            return decision.suppress;
        }
        // A repeat carries no pairing obligation, so one with no room is
        // dropped, as managed's full pump drops repeats; the key stays
        // suppressed and its release still pairs with its press.
        let repeat = event.phase == Phase::Repeat;
        if shared.recovery.load(SeqCst) == 0 {
            if repeat && shared.pending.load(SeqCst) >= self.hook.repeat_limit {
                self.policy = candidate;
                return decision.suppress;
            }
            shared.pending.fetch_add(1, SeqCst);
            let delivery = Delivery {
                shared: Arc::clone(shared),
                event: Some(Delivered::Row(event)),
                in_flight: false,
            };
            match self.hook.sender.try_send(delivery) {
                Ok(()) => {
                    self.policy = candidate;
                    return decision.suppress;
                }
                Err(TrySendError::Full(mut delivery)) if repeat => {
                    delivery.event = None;
                    self.policy = candidate;
                    return decision.suppress;
                }
                Err(_) => {}
            }
        }

        // Preserve old pairing even on failure. A fresh down which reached
        // Windows must pass its matching up. Never replay an undelivered event.
        self.draining = true;
        observation.lifecycle = Lifecycle::Stopping;
        let fallback = self.policy.handle(stroke, was_down, observation);
        if fallback.event.is_some_and(|event| event.phase == Phase::Up) {
            shared.flag(Recovery::ReleaseLost);
        }
        fallback.suppress
    }
}

impl Callback {
    /// A row or layer press holds output whose release is still owed: a
    /// swallowed row key, or a delivered layer F-row action. A swallowed layer
    /// key whose delivery holds nothing owes nothing at a stop.
    fn holds_keys(&self) -> bool {
        self.policy.has_suppressed_keys() || self.layer.holding != 0
    }

    /// Install the hook again after Raw Input showed Windows removed it, at
    /// most [`MAX_REINSTALLS`] times within [`REINSTALL_WINDOW`]. Past that,
    /// or on any failure, the run retires.
    fn replace<M: Messages>(
        &mut self,
        messages: &mut M,
        handle: &mut M::Handle,
        reinstalls: &mut Reinstalls,
        now: Instant,
    ) -> Result<(), HookError> {
        let shared = Arc::clone(&self.hook.shared);
        let result = if reinstalls.take(now) {
            messages.replace(handle, &shared)
        } else {
            Err(HookError::HookLost)
        };
        match result {
            // The health records stay: the Raw Input copies of edges the old
            // hook saw may still be on their way.
            Ok(()) => self.layer.installed_at = messages.message_time(),
            Err(HookError::Unhook { .. }) => {
                shared.flag(Recovery::UnhookUnconfirmed);
                shared.flag(Recovery::HookLost);
            }
            Err(_) => shared.flag(Recovery::HookLost),
        }
        result
    }

    /// The layer's admission now: none while the run drains, as the row's
    /// `route` admits nothing once the run is retiring.
    fn layer_observation(&mut self, now: Instant) -> LayerObservation {
        let shared = &self.hook.shared;
        self.draining |= shared.retiring();
        let resets = shared.layer.resets.load(SeqCst);
        if resets != self.layer.resets_seen {
            self.layer.resets_seen = resets;
            self.cancel_layer();
        }
        let mut observation = self.hook.shared.admission.read_layer(now);
        if self.draining || observation.active().is_none() {
            observation.admitted = false;
            // Managed `ReadBlade18Admission`: an unadmitted layer cancels.
            self.cancel_layer();
        }
        observation.windows_hook &= self.layer.owns_function_row;
        observation
    }

    /// Whether this run can perform `action` now. A key it cannot perform
    /// passes through.
    fn performs(&self, action: LayerAction, observation: LayerObservation, now: Instant) -> bool {
        if let Some(row) = action.function_row() {
            return self
                .hook
                .shared
                .admission
                .read(now)
                .performable
                .contains(row);
        }
        match action.shortcut() {
            Some(Shortcut::Performance) => observation.performance,
            Some(Shortcut::RefreshRate) => observation.refresh_rate,
            Some(Shortcut::Touchpad) => observation.touchpad,
            None => true,
        }
    }

    /// Managed `ProcessBlade18KeyboardInput` for one physical edge. Returns
    /// whether the layer swallows it; an edge it passes goes on to the row.
    fn route_layer(&mut self, key: Key, virtual_key: u32, down: bool, now: Instant) -> bool {
        let Some(action) = key.action() else {
            return false;
        };
        // The callback runs before Windows updates the key state, so it tells
        // a held repeat from a new down whose release the hook never saw.
        let was_down = down && (self.layer.key_down)(virtual_key);
        let observation = self.layer_observation(now);
        let assigned = observation.admitted
            && allows_function_row(key.scan_code, observation.windows_hook)
            && profile_assigns(observation.profile, key)
            && self.performs(action, observation, now);
        let function_held = self.hook.shared.layer.function_held.load(SeqCst);
        let local = self.hook.shared.layer.local_session.load(SeqCst);
        let profile = observation.profile;
        let exclusive = &mut self.layer.exclusive;
        let mut candidate = self.layer.keyboard;
        let decision =
            candidate.process_exclusive(key, down, was_down, function_held, assigned, || {
                profile.is_some_and(|profile| exclusive(profile, local))
            });
        if decision.topology_lost {
            // Managed `CancelBlade18InputForSharedKeyboard`.
            self.layer.keyboard = candidate;
            self.cancel_layer();
        }
        let Some(event) = decision.event.filter(|_| decision.suppress) else {
            self.layer.keyboard = candidate;
            if !down {
                self.settle_layer_release(action);
            }
            return decision.suppress;
        };
        if event.phase == Phase::Down
            && !self
                .hook
                .has_release_room(self.policy.suppressed_keys() + candidate.consumed_keys())
        {
            // No room to owe another release: this press passes, as one the
            // layer cannot perform does.
            let mut refused = self.layer.keyboard;
            let (suppress, _) = refused.process(key, down, was_down, function_held, false);
            self.layer.keyboard = refused;
            return suppress;
        }
        self.layer.keyboard = candidate;
        self.confirm(event);
        true
    }

    /// Managed `ConfirmBlade18Input` and `PublishBlade18Input`: deliver a
    /// press, a repeat of a delivered press, and the release that pairs with
    /// a delivered press. A press that cannot be delivered is not confirmed.
    fn confirm(&mut self, event: LayerEvent) {
        let bit = 1 << event.action.index();
        let row = event.action.function_row();
        match event.phase {
            Phase::Down => {
                self.layer.confirmed |= bit;
                if row.is_some() {
                    self.layer.holding |= bit;
                }
            }
            Phase::Up if self.layer.confirmed & bit == 0 => return,
            Phase::Up => self.unconfirm(bit),
            Phase::Repeat if self.layer.confirmed & bit == 0 => return,
            Phase::Repeat => {}
        }
        let delivered = if let Some(row) = row {
            Some(Delivered::Row(Event {
                scan_code: event.key.scan_code,
                action: row,
                phase: event.phase,
            }))
        } else if let Some(shortcut) = event.action.shortcut() {
            (event.phase == Phase::Up).then_some(Delivered::Shortcut(shortcut))
        } else {
            Navigation::of(event.action)
                .filter(|_| event.phase != Phase::Up)
                .map(|key| Delivered::Navigation {
                    key,
                    scan_code: event.key.scan_code,
                    phase: event.phase,
                })
        };
        if let Some(delivered) = delivered
            && !self.deliver(delivered)
            && event.phase == Phase::Down
        {
            self.unconfirm(bit);
        }
    }

    /// A canceled press ended. After a failure the reset of its cancel reached no
    /// executor, so its output still counted as held; the key is up now, and only
    /// the worker's last reset is left to release that output. The release itself
    /// was never delivered, as a row key's is not then.
    fn settle_layer_release(&mut self, action: LayerAction) {
        let bit = 1 << action.index();
        if self.layer.holding & bit != 0 && self.hook.shared.recovery.load(SeqCst) != 0 {
            self.layer.holding &= !bit;
            self.hook.shared.flag(Recovery::ReleaseLost);
        }
    }

    /// The presses of `bits` no longer owe a release.
    fn unconfirm(&mut self, bits: u32) {
        self.layer.confirmed &= !bits;
        self.layer.holding &= !bits;
    }

    /// Queue one layer delivery. A repeat with no room is dropped; any other
    /// that cannot be queued is lost, which the delivery records and which
    /// retires the run.
    fn deliver(&mut self, delivered: Delivered) -> bool {
        let shared = &self.hook.shared;
        if shared.recovery.load(SeqCst) != 0 {
            return false;
        }
        let repeat = delivered.phase() == Some(Phase::Repeat);
        if repeat
            && (shared.pending.load(SeqCst) >= self.hook.repeat_limit
                || delivered.scan_code().map(|scan| u32::from(scan) + 1)
                    == Some(shared.running.load(SeqCst)))
        {
            return true;
        }
        shared.pending.fetch_add(1, SeqCst);
        let delivery = Delivery {
            shared: Arc::clone(shared),
            event: Some(delivered),
            in_flight: false,
        };
        match self.hook.sender.try_send(delivery) {
            Ok(()) => true,
            Err(TrySendError::Full(mut delivery)) if repeat => {
                delivery.event = None;
                true
            }
            Err(_) => {
                self.draining = true;
                false
            }
        }
    }

    /// Managed `CancelBlade18Input`: latched presses stay swallowed through
    /// their release without their action, and the executor releases what a
    /// delivered press holds.
    fn cancel_layer(&mut self) {
        self.layer.keyboard.cancel();
        // Output stays held until the executor has its reset.
        if std::mem::take(&mut self.layer.confirmed) != 0 && self.deliver(Delivered::Reset) {
            self.layer.holding = 0;
        }
    }

    /// Managed `ProcessKeyboard`'s layer half, for the Raw Input observations
    /// queued since the last message: hook health, a missed edge of the
    /// laptop keyboard, and Fn shortcuts that passed through the hook.
    fn drain_layer(&mut self, now: Instant) {
        if self.hook.shared.layer.overflowed.swap(false, SeqCst) {
            self.layer.keyboard.pass_through_all_presses();
            self.cancel_layer();
        }
        while let Ok(input) = self.layer.inputs.try_recv() {
            match input {
                LayerInput::Cancel => self.cancel_layer(),
                LayerInput::PassThroughAll => {
                    self.layer.keyboard.pass_through_all_presses();
                    self.cancel_layer();
                }
                LayerInput::Key {
                    key,
                    down,
                    time,
                    keyboard,
                } => self.observe_packet(key, down, time, keyboard, now),
            }
        }
    }

    fn observe_packet(
        &mut self,
        key: Key,
        down: bool,
        time: u32,
        keyboard: Option<&'static openblade_domain::default_fn_layer::catalog::Profile>,
        now: Instant,
    ) {
        let observed = self
            .layer
            .health
            .consume(u32::from(key.scan_code), down, time);
        // An edge typed before the hook's latest install reached Windows
        // without it: reconcile it, but it shows nothing about that hook.
        let after_install = time.wrapping_sub(self.layer.installed_at).cast_signed() > 0;
        let observation = self.layer_observation(now);
        let laptop = observation
            .profile
            .is_some_and(|profile| layer::same_profile(keyboard, profile));
        if !observed && laptop {
            let reconciled =
                self.layer
                    .keyboard
                    .reconcile_missed_edge(key, down, observation.windows_hook);
            if reconciled.reconciled {
                if observation.admitted
                    && let Some(release) = reconciled.release
                {
                    self.confirm(release);
                }
                if !down && let Some(action) = key.action() {
                    self.settle_layer_release(action);
                }
                if let Some(action) = key.action()
                    && down
                    && self.layer.confirmed & (1 << action.index()) != 0
                {
                    let bit = 1 << action.index();
                    self.layer.confirmed &= !bit;
                    if self.deliver(Delivered::Reset) {
                        self.layer.holding &= !bit;
                    }
                }
                self.layer.reinstall |= reconciled.reinstall && after_install;
            }
        }
        let function_held = self.hook.shared.layer.function_held.load(SeqCst);
        if down
            && laptop
            && observation.admitted
            && function_held
            && let Some(action) = self.layer.keyboard.take_fresh_pass_through(key)
            && let Some(shortcut) = pass_through_shortcut(
                action,
                observation.profile,
                observation.admitted,
                function_held,
            )
            && self.performs(action, observation, now)
        {
            self.deliver(Delivered::Shortcut(shortcut));
        }
        if self.recover_row_edge(key, down, observed, keyboard, now) {
            self.layer.reinstall |= after_install;
        }
    }

    /// Managed `FunctionRowHookRecovery.EvaluateTargetPacket`: an F-row edge
    /// of the row model's own keyboard that the hook did not see already
    /// reached the foreground application, and the run records it as the
    /// key's state. A missed down passes the rest of its press, and its
    /// repeats read the key as already down; a missed release delivers the
    /// release a suppressed press owes, and the next down is a new press.
    /// Returns whether the hook may have been removed.
    fn recover_row_edge(
        &mut self,
        key: Key,
        down: bool,
        observed: bool,
        keyboard: Option<&'static openblade_domain::default_fn_layer::catalog::Profile>,
        now: Instant,
    ) -> bool {
        let Some(device) = self.device else {
            return false;
        };
        if key.extended || !row_keyboard(device, keyboard) {
            return false;
        }
        if !observed && let Some(bit) = native::row_bit(key.scan_code) {
            self.note_row_key(bit, down);
        }
        // The packet's keyboard is the run's row model, whatever the status
        // says now (managed reads the packet's device kind).
        let observation = Observation {
            exact_device: Some(device),
            ..self.hook.shared.admission.read(now)
        };
        let stroke = Stroke {
            scan_code: key.scan_code,
            down,
        };
        let recovery = self
            .policy
            .recover_missed_edge(stroke, observed, observation);
        if let Some(release) = recovery.release
            && !self.deliver(Delivered::Row(release))
        {
            self.hook.shared.flag(Recovery::ReleaseLost);
        }
        recovery.reinstall
    }
}

/// The laptop keyboard of the row's model sent the packet.
fn row_keyboard(
    device: Device,
    keyboard: Option<&'static openblade_domain::default_fn_layer::catalog::Profile>,
) -> bool {
    let model = match device {
        Device::Rz09_0581 => "RZ09-0581",
        Device::Rz09_0528 => "RZ09-0528",
        Device::Rz09_0484 => "RZ09-0484",
    };
    keyboard.is_some_and(|profile| profile.model_number == model)
}
