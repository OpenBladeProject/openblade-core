//! Verified Service status to the hook's two expiring observations: the
//! function row's and the shared default Fn layer's.
//!
//! Managed `ServiceReactiveLightingLoop.ObserveStatus` keeps Driver-mode
//! knowledge as Unknown, Inactive or Active, and only Active lets the hook
//! intercept a new press. Here every verified, fresh status replaces the
//! projection, and a reconnect, a stale or unverifiable status and stop make it
//! unknown at once. The hook reads one packed atomic and never takes this lock.
//!
//! Fn comes from the Agent's one Fn observer (`function_key`), which hands
//! every change here as it happens. The observer runs while the hook is
//! selected; without it Fn is unknown and the policy admits no press. Where
//! managed runs `ResetFunctionPInput` (`fn_input_reset`), the observer is
//! assumed released.
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, Weak,
        atomic::{AtomicBool, Ordering::Release},
    },
    time::{Duration, Instant},
};

use openblade_domain::{
    default_fn_layer::catalog::{self, Profile, Shortcuts},
    fn_input_reset::Resets,
    function_row::{Actions, Backend, Device, Lifecycle, Observation, PrimaryMode, Status},
};
use openblade_platform_windows::function_row_hook::{HookControl, LayerObservation};
use tokio::sync::watch;

use super::effects::{self, LayerShortcuts, Served};
use crate::{
    service_status::Snapshot,
    session_native::{
        function_key::{FunctionKey, Reader},
        service_client::StatusUpdate,
    },
};

/// The models managed `FunctionRowKeyboardHookProcessor` serves
/// (`RazerBladeFunctionRowMediaInput.SupportsDevice`), by the status's exact
/// model number. RZ09-0484 is refused: its Windows-hook function row is the
/// shared default Fn layer's, and only the Razer driver's helper serves it
/// (`relay_status`).
pub(crate) const ADMITTED_MODELS: [(&str, Device); 2] = [
    ("RZ09-0581", Device::Rz09_0581),
    ("RZ09-0528", Device::Rz09_0528),
];

/// The model whose driver function row the host admits itself, by the
/// status's exact model number.
#[cfg(feature = "agent-snap-tap-driver-v1")]
const HOST_ROW_MODEL: &str = "RZ09-0484";

/// How long one renewal keeps the projection admitted. The renewal leases the
/// open subscription, not the status's age: the Service sends no heartbeat.
/// The idle subscription checks its Service generation and pipe peer every
/// 500 ms; a failed read reconnects and a changed identity ends the watcher,
/// and either invalidates the admission. A renewal that stops (a stalled
/// runtime) lets the admission expire one lease after the last renewal, or
/// up to two seconds after a status arrived (its `fresh_until`), whichever
/// is later.
pub(crate) const LEASE: Duration = Duration::from_secs(1);

/// Managed `KeyboardDriverModeKnowledge`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DriverMode {
    Unknown,
    Inactive,
    Active,
}

/// What a Windows-hook run that owns the row does with it under the latest
/// status, as managed `PublishWindowsFunctionRowStatus` tells them apart.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum RowInput {
    /// Every key passes: no status admits the row.
    #[default]
    Paused,
    /// The default Fn layer serves Fn+F1-F12.
    Layer,
    /// The row's own policy serves F1-F12.
    Row,
}

/// What one verified status says about the function row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Projection {
    pub(crate) device: Option<Device>,
    /// The verified model's default Fn layer (managed
    /// `SynapseDefaultFnLayerCatalog.Find`), on every catalogued model.
    pub(crate) layer: Option<&'static Profile>,
    pub(crate) driver_mode: DriverMode,
    pub(crate) primary: Option<PrimaryMode>,
    /// The status names the RZ09-0484, whose driver function row is the
    /// host's: the primary mode it applies, none when the Service does not
    /// leave `FunctionKeyPrimary` to it.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    pub(crate) host_row: Option<Option<PrimaryMode>>,
    /// The actions' Service requests the status offers.
    pub(crate) service: Served,
}

impl Projection {
    pub(crate) fn of(snapshot: &Snapshot) -> Self {
        let model = snapshot.verified_model_number();
        let device = ADMITTED_MODELS
            .iter()
            .find(|(name, _)| model == Some(*name))
            .map(|(_, device)| *device);
        Self {
            device,
            layer: catalog::find(model),
            driver_mode: match snapshot.keyboard_driver_mode_active() {
                Some(true) => DriverMode::Active,
                Some(false) => DriverMode::Inactive,
                None => DriverMode::Unknown,
            },
            // Managed falls back to the active profile's laptop behavior when
            // the Service omits FunctionKeyPrimary. That fallback is ported
            // for the RZ09-0484 only (`host_row`), whose Service never has
            // one: here an absent value stays unknown, which passes keys
            // through.
            primary: snapshot.function_key_primary(),
            #[cfg(feature = "agent-snap-tap-driver-v1")]
            host_row: (model == Some(HOST_ROW_MODEL)).then(|| snapshot.host_function_key_primary()),
            service: Served {
                keyboard_brightness: snapshot.supports_keyboard_brightness(),
                display_usage: snapshot.display_brightness_hid_available(),
            },
        }
    }

    /// The layer's observation, managed `ReadBlade18Admission`: the status
    /// admits its input (`admitted`, managed `blade18FnInputAdmitted`) and,
    /// where Driver mode owns the model's function row, confirms Driver mode.
    /// The layer takes Fn+F1-F12 only with the Windows hook selected.
    pub(crate) fn layer_observation(
        self,
        admitted: bool,
        backend: Option<Backend>,
        shortcuts: LayerShortcuts,
    ) -> LayerObservation {
        LayerObservation {
            profile: self.layer,
            admitted: admitted
                && self.layer.is_some_and(|profile| {
                    !profile.driver_mode_owns_function_row || self.driver_mode == DriverMode::Active
                }),
            windows_hook: backend == Some(Backend::WindowsHook),
            performance: shortcuts.performance,
            refresh_rate: shortcuts.refresh_rate,
            touchpad: shortcuts.touchpad,
        }
    }

    /// What an owning hook run does with the row. `admitted` is the layer's
    /// input admission.
    fn row_input(self, admitted: bool) -> RowInput {
        if admitted
            && self
                .layer
                .is_some_and(|profile| profile.allows(Shortcuts::FUNCTION_ROW))
        {
            RowInput::Layer
        } else if self.device.is_some()
            && self.driver_mode == DriverMode::Active
            && self.primary.is_some()
        {
            RowInput::Row
        } else {
            RowInput::Paused
        }
    }

    /// The hook's observation: `performable` is what the Agent performs
    /// itself, beside what this status says the Service takes.
    pub(crate) fn observation(
        self,
        backend: Option<Backend>,
        fn_pressed: Option<bool>,
        performable: Actions,
    ) -> Observation {
        let performable =
            Actions::from_bits(performable.bits() | effects::served(self.service).bits());
        Observation {
            exact_device: self.device,
            selected_backend: backend,
            status: match self.driver_mode {
                DriverMode::Active => Status::FirmwareDriverMode { active: true },
                DriverMode::Inactive => Status::FirmwareDriverMode { active: false },
                DriverMode::Unknown => Status::Unknown,
            },
            fn_pressed,
            primary_mode: self.primary,
            lifecycle: Lifecycle::Active,
            performable,
        }
    }
}

/// Where the admission goes: the running hook's control in production.
pub(crate) trait Sink: Send {
    fn publish(&self, observation: Observation, valid_until: Instant);
    fn publish_layer(&self, observation: LayerObservation, valid_until: Instant);
    /// Managed `ResetFunctionPInput` for the layer's Fn and actions.
    fn reset_layer_fn(&self);
    fn invalidate(&self);
}

impl Sink for HookControl {
    fn publish(&self, observation: Observation, valid_until: Instant) {
        HookControl::publish(self, observation, valid_until);
    }

    fn publish_layer(&self, observation: LayerObservation, valid_until: Instant) {
        HookControl::publish_layer(self, observation, valid_until);
    }

    fn reset_layer_fn(&self) {
        HookControl::reset_layer_fn(self);
    }

    fn invalidate(&self) {
        HookControl::invalidate(self);
    }
}

#[derive(Default)]
struct State {
    status: Option<Projection>,
    valid_until: Option<Instant>,
    /// The effective backend after the preference and ownership guard.
    backend: Option<Backend>,
    /// The Fn observer's last word: unknown until it reports.
    fn_pressed: Option<bool>,
    /// What the Agent performs itself now (`effects::performable`); none
    /// until the role says.
    performable: Actions,
    /// What decides managed `ResetFunctionPInput`.
    resets: Resets,
    /// The layer shortcuts the Agent performs now; none until the role says.
    layer_shortcuts: LayerShortcuts,
    /// The row's input under the latest status, and how many statuses there
    /// were. The published status reads both; no expiry applies to them.
    row_input: RowInput,
    statuses: u32,
    sink: Option<Box<dyn Sink>>,
}

impl State {
    fn push(&self, usage: &AtomicBool) {
        usage.store(
            self.status
                .is_some_and(|status| status.service.display_usage),
            Release,
        );
        let Some(sink) = &self.sink else {
            return;
        };
        match (self.status, self.valid_until) {
            (Some(status), Some(until)) => {
                sink.publish(
                    status.observation(self.backend, self.fn_pressed, self.performable),
                    until,
                );
                sink.publish_layer(
                    status.layer_observation(
                        self.resets.admitted(),
                        self.backend,
                        self.layer_shortcuts,
                    ),
                    until,
                );
            }
            _ => sink.invalidate(),
        }
    }

    /// The latest status, while it is still admitted at `now`, as the
    /// driver worker reads it.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    fn relay_status(
        &self,
        now: Instant,
    ) -> Option<crate::session_native::keyboard_driver::relay::wire::RowStatus> {
        use crate::session_native::keyboard_driver::relay::wire::{
            DriverMode as Relayed, RowStatus,
        };
        let status = self
            .status
            .filter(|_| self.valid_until.is_some_and(|until| now < until))?;
        // The RZ09-0484's row: the layer's own input admission, and
        // `FunctionKeyPrimary` left to the host.
        let (device, primary, host_row) = match status.host_row {
            Some(primary) => (
                Device::Rz09_0484,
                primary,
                self.resets.admitted() && primary.is_some(),
            ),
            None => (status.device?, status.primary, false),
        };
        Some(RowStatus {
            device,
            primary,
            driver_mode: match status.driver_mode {
                DriverMode::Unknown => Relayed::Unknown,
                DriverMode::Inactive => Relayed::Inactive,
                DriverMode::Active => Relayed::Active,
            },
            keyboard_brightness: status.service.keyboard_brightness,
            display_usage: status.service.display_usage,
            // The hook performs the display keys itself only while its
            // panel route is built and published (`effects::performable`),
            // and the relayed panel step takes that same route.
            panel_step: self
                .performable
                .contains(openblade_domain::function_row::Action::DisplayBrightnessDown),
            host_row,
        })
    }
}

/// Shared by the status watcher, the renewal tick, the supervisor and the Fn
/// observer. One without an observer keeps Fn unknown.
#[derive(Default)]
pub(crate) struct Admission {
    state: Mutex<State>,
    function_key: Option<Arc<FunctionKey>>,
    /// The latest status offers the display-brightness usage, for the effects.
    usage: Arc<AtomicBool>,
    /// How often managed would have run `ResetFunctionPInput`, moved on under
    /// the state's lock with what caused it, for the driver worker's Fn.
    fn_resets: watch::Sender<u32>,
    /// Told of each reset, for the layer's queued actions.
    on_reset: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Admission {
    /// An admission that reads Fn from `function_key` and asks for it while
    /// the hook is selected.
    pub(crate) fn observing(function_key: Arc<FunctionKey>) -> Arc<Self> {
        let admission = Arc::new(Self {
            state: Mutex::default(),
            function_key: Some(Arc::clone(&function_key)),
            usage: Arc::default(),
            fn_resets: watch::Sender::default(),
            on_reset: OnceLock::new(),
        });
        // Weak: the observer outlives no role, and a cycle would keep both.
        let listener: Weak<Self> = Arc::downgrade(&admission);
        function_key.listen(Box::new(move |pressed| {
            if let Some(admission) = listener.upgrade() {
                admission.observe_fn(pressed);
            }
        }));
        admission
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// A verified status, admitted until it stops being fresh.
    pub(crate) fn observe(&self, snapshot: &Snapshot, fresh_until: Instant) {
        let reset = {
            let mut state = self.state();
            state.status = Some(Projection::of(snapshot));
            state.valid_until = Some(fresh_until);
            // The reset decides the layer's admission before it is pushed.
            let reset = state.resets.status(&snapshot.fn_input_reset());
            if reset {
                self.count_reset();
            }
            state.row_input = Projection::of(snapshot).row_input(state.resets.admitted());
            state.statuses = state.statuses.wrapping_add(1);
            state.push(&self.usage);
            reset
        };
        if reset {
            self.release_fn();
        }
    }

    /// Nothing is known: every key passes through.
    pub(crate) fn invalidate(&self) {
        let mut state = self.state();
        state.status = None;
        state.valid_until = None;
        state.push(&self.usage);
    }

    /// A reconnect or a status that failed its checks: nothing is known, and
    /// managed resets the Fn input (`InvalidateBlade18FnInput`).
    fn interrupt(&self) {
        self.invalidate();
        {
            let mut state = self.state();
            state.resets.interrupt();
            state.row_input = RowInput::Paused;
            self.count_reset();
        }
        self.release_fn();
    }

    /// A suspend or resume, as managed's power notification runs
    /// `ResetFunctionPInput`: Fn reads released, the layer's queued actions
    /// are dropped and Fn+R's running one is canceled before its submission.
    /// The status stays, so a press after it is a new one. Windows waits for
    /// the caller, so this takes only short locks and waits for no action.
    #[cfg(any(
        feature = "agent-session-power-relay-v1",
        all(test, openblade_function_row_refresh)
    ))]
    pub(crate) fn reset_input(&self) {
        {
            let _state = self.state();
            self.count_reset();
        }
        self.release_fn();
    }

    /// Managed `ResetFunctionPInput` for the driver worker's own Fn source,
    /// which only the count reaches. Call it under the state's lock.
    fn count_reset(&self) {
        self.fn_resets
            .send_modify(|resets| *resets = resets.wrapping_add(1));
    }

    /// Managed `ResetFunctionPInput`: the layer forgets its Fn and pending
    /// actions, its queued ones are canceled, and the shared observer
    /// `AssumeReleased`, outside the lock because the observer calls back
    /// into it.
    fn release_fn(&self) {
        self.cancel_layer_actions();
        if let Some(sink) = &self.state().sink {
            sink.reset_layer_fn();
        }
        if let Some(function_key) = &self.function_key {
            function_key.assume_released();
        }
    }

    /// Call `cancel` for each reset, outside this admission's lock. The role
    /// sets it once.
    #[cfg(openblade_function_row_refresh)]
    pub(super) fn on_reset(&self, cancel: Box<dyn Fn() + Send + Sync>) {
        let set = self.on_reset.set(cancel);
        debug_assert!(set.is_ok(), "one role observes the resets");
    }

    /// Managed `CancelBlade18FnActions` and `ClearPendingBlade18FnActions`.
    pub(super) fn cancel_layer_actions(&self) {
        if let Some(cancel) = self.on_reset.get() {
            cancel();
        }
    }

    /// Whether the latest status, still admitted at `now`, admits the layer's
    /// input on a model whose layer has `shortcut`: a queued action's check
    /// before it runs.
    #[cfg(openblade_function_row_refresh)]
    pub(super) fn admits_layer_shortcut(&self, shortcut: Shortcuts, now: Instant) -> bool {
        let state = self.state();
        state.resets.admitted()
            && state
                .status
                .and_then(|status| status.layer)
                .is_some_and(|profile| profile.allows(shortcut))
            && state.valid_until.is_some_and(|until| now < until)
    }

    /// The subscription is still open: extend the lease from `now`.
    pub(crate) fn renew(&self, now: Instant) {
        let mut state = self.state();
        if state.status.is_none() {
            return;
        }
        let lease = now + LEASE;
        if state.valid_until.is_none_or(|until| until < lease) {
            state.valid_until = Some(lease);
            state.push(&self.usage);
        }
    }

    pub(crate) fn select(&self, backend: Option<Backend>) {
        {
            let mut state = self.state();
            state.backend = backend;
            state.push(&self.usage);
        }
        // Outside the lock: the observer calls back into it.
        if let Some(function_key) = &self.function_key {
            function_key.want(Reader::FunctionRow, backend == Some(Backend::WindowsHook));
        }
    }

    /// Hand the admission to a new hook before it reads its startup snapshot.
    pub(crate) fn attach(&self, sink: Box<dyn Sink>) {
        let mut state = self.state();
        state.sink = Some(sink);
        state.push(&self.usage);
    }

    pub(crate) fn detach(&self) {
        let mut state = self.state();
        if let Some(sink) = state.sink.take() {
            sink.invalidate();
        }
    }

    /// A hook may start: the latest status names an admitted laptop and is
    /// still admitted. Driver mode is not required; the hook passes keys
    /// through until it is confirmed.
    pub(crate) fn admits_install(&self, now: Instant) -> bool {
        let state = self.state();
        state.status.is_some_and(|status| status.device.is_some())
            && state.valid_until.is_some_and(|until| now < until)
    }

    /// A layer-only hook may start: the latest status, still admitted, names
    /// a model with a default Fn layer. Its input admission is not required;
    /// the hook passes keys through until the status grants it.
    pub(crate) fn admits_layer_install(&self, now: Instant) -> bool {
        let state = self.state();
        state.status.is_some_and(|status| status.layer.is_some())
            && state.valid_until.is_some_and(|until| now < until)
    }

    /// The row's input under the latest status, and the count of statuses.
    pub(super) fn row_input(&self) -> (RowInput, u32) {
        let state = self.state();
        (state.row_input, state.statuses)
    }

    /// What the Razer-driver worker's relay forwards now: the Fn resets, and
    /// the latest status while it is still admitted, only for a model whose
    /// row the driver serves.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    pub(crate) fn published(
        &self,
        now: Instant,
    ) -> crate::session_native::keyboard_driver::relay::wire::Published {
        // One lock, so no status travels with a count from before its reset.
        let state = self.state();
        crate::session_native::keyboard_driver::relay::wire::Published {
            resets: *self.fn_resets.borrow(),
            status: state.relay_status(now),
        }
    }

    /// The Fn resets as they happen, for the relay's prompt push.
    #[cfg(feature = "agent-snap-tap-driver-v1")]
    pub(crate) fn fn_resets(&self) -> watch::Receiver<u32> {
        self.fn_resets.subscribe()
    }

    #[cfg(all(test, feature = "agent-snap-tap-driver-v1"))]
    pub(crate) fn relay_status(
        &self,
        now: Instant,
    ) -> Option<crate::session_native::keyboard_driver::relay::wire::RowStatus> {
        self.published(now).status
    }

    /// Whether the latest status offers the display-brightness usage, as the
    /// effects read it.
    pub(crate) fn display_usage(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.usage)
    }

    #[cfg(test)]
    pub(crate) fn fn_pressed(&self) -> Option<bool> {
        self.state().fn_pressed
    }

    /// What the Agent performs itself now. Every other key the status does
    /// not offer to the Service passes through.
    pub(crate) fn set_performable(&self, performable: Actions) {
        let mut state = self.state();
        if state.performable != performable {
            state.performable = performable;
            state.push(&self.usage);
        }
    }

    /// The layer shortcuts the Agent performs now. A shortcut it cannot
    /// perform passes through.
    pub(crate) fn set_layer_shortcuts(&self, shortcuts: LayerShortcuts) {
        let mut state = self.state();
        if state.layer_shortcuts != shortcuts {
            state.layer_shortcuts = shortcuts;
            state.push(&self.usage);
        }
    }

    /// Fn as the observer last reported it.
    pub(crate) fn observe_fn(&self, pressed: Option<bool>) {
        let mut state = self.state();
        state.fn_pressed = pressed;
        state.push(&self.usage);
    }
}

/// Hand a status update to the admission. A failed origin check or a stale
/// status invalidates it and releases Fn before the error ends the watcher,
/// as does a reconnect: a new Service generation must prove itself again.
pub(crate) fn publish_status(
    admission: &Admission,
    update: &StatusUpdate,
    verify: impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let result = (|| match update {
        StatusUpdate::Opened(initial) => {
            verify()?;
            let until = initial.fresh_until()?;
            admission.observe(initial.snapshot(), until);
            Ok(())
        }
        StatusUpdate::Event(observation) => {
            verify()?;
            let until = observation.fresh_until()?;
            admission.observe(&observation.snapshot, until);
            Ok(())
        }
        StatusUpdate::Reconnecting => {
            admission.interrupt();
            Ok(())
        }
    })();
    if result.is_err() {
        admission.interrupt();
    }
    result
}
