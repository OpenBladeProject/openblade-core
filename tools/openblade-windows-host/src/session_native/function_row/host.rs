//! The hook lifetime: when to install, when to retire, and the proof required
//! before installing again.
//!
//! The hook is installed while the Agent's session is the active console and
//! a fresh status names either an admitted function-row laptop (RZ09-0581 or
//! RZ09-0528) with the per-user preference selecting WindowsHook, or any model
//! with a shared default Fn layer (managed installs its one hook for both).
//! A run owns the function row (Fn+F1-F12, through the row policy or the
//! layer) only when the preference selects WindowsHook and no Razer-driver
//! owner or journal may own the row (`ownership`); otherwise it serves the
//! layer's other keys alone.
//! A later unverified or unknown status only makes the hook pass keys
//! through, as managed keeps its hook installed. A preference change that
//! changes the row's owner, or a stop, retires it: the admission first drops
//! the backend, the hook drains its held keys for at most 250 ms, unhooks,
//! and the worker resets.
//!
//! What a run left decides the next install, as managed's source and its
//! `WindowsFunctionRowOwnershipTracker` do:
//! - A clean retirement (`HookControl::retired_cleanly`) allows it after the
//!   backoff.
//! - A run whose hook is gone with no key held, but which could not confirm
//!   some output or release (`HookControl::hook_released`), is settled once
//!   every key and button reads up on the user's desktop. Its request is never
//!   sent again: the fresh run owns nothing of it.
//! - A hook that may still be installed, or a suppressed key held at the end,
//!   ends this supervisor's installs. Nothing latches that across role runs;
//!   the in-process hook slot still refuses a second hook while one holds it.
//!
//! Retries after a failure are bounded as a run's own reinstalls.
//!
//! A run that may own the row registers in `RowHooks` before the guard is
//! read, and stays registered until it retired cleanly or was settled: the
//! Razer-driver coordinator takes the row only while none is registered
//! (managed `WindowsFunctionRowOwnershipTracker`). The coordinator's
//! ownership changes refresh the guard: a confirmed cleanup ends the backoff
//! of an ownership refusal (managed `RefreshFunctionRowOwnershipGuard`), and
//! any change notes the next refusal again (managed
//! `InvalidateFunctionRowBackendStatus`).
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Release},
        mpsc::{Receiver, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use openblade_domain::function_row::Backend;
use openblade_platform_windows::{
    agent_diagnostics::{Event, FunctionRowNotice},
    function_row_hook::{
        FunctionRowHook, HookControl, HookError, LayerFeed, Reinstalls, StartupAdmission,
        topology::{Topology, Win32},
    },
    key_input::SendInputInjector,
    reactive_input::{Interest, Watch, watch_input},
};

use super::{
    PerformancePort, RefreshPort,
    admission::Admission,
    effects::StageEffects,
    ownership::{Guard, Ownership},
    preference::Preference,
    service,
    status::{Inputs, Publisher},
};
use crate::{
    loaded_origin::Origin,
    session_native::{
        input_owner::{RowHooks, RowRun},
        input_release::{desktop_released, windows::WindowsDesktop},
    },
};

/// The wait before another install attempt after a refusal or a clean run.
pub(crate) const RETRY: Duration = Duration::from_secs(1);
/// How long the hook thread waits for the action worker to acquire its Service
/// generation before the hook starts routing.
const PRIME_WAIT: Duration = Duration::from_secs(2);

/// The worker's notice that it holds its Service generation, and the wait for
/// it. The notice is sent once, on every path through `service::serve`.
pub(super) fn prime_signal() -> (impl FnOnce() + Send + 'static, Receiver<()>) {
    let (sender, ready) = sync_channel(1);
    (
        move || {
            let _ = sender.send(());
        },
        ready,
    )
}

/// Run `then` once the worker has signaled, or after `wait` without it.
pub(super) fn after_prime<T>(ready: &Receiver<()>, wait: Duration, then: impl FnOnce() -> T) -> T {
    let _ = ready.recv_timeout(wait);
    then()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Retirement {
    pub(crate) clean: bool,
    pub(crate) error: Option<HookError>,
}

pub(crate) trait Running {
    /// Stop admitting actions and retire (`HookControl::cancel`). Held releases
    /// and the worker's final reset still run.
    fn stop(&self);
    /// The run's hook is installed and takes new presses
    /// (`HookControl::serving`).
    fn serving(&self) -> bool;
    fn finished(&self) -> bool;
    /// What the run left, and how to settle it when its hook is gone with no
    /// key held.
    fn join(self) -> (Retirement, Option<Settle>);
}

/// Ends the ownership of a run whose hook is gone, once every input reads
/// released. False when it could not (`HookControl::settle_released`).
pub(crate) type Settle = Box<dyn FnOnce() -> bool + Send>;

pub(crate) trait Hooks {
    type Running: Running;
    /// Start one hook run. Its control is attached to `admission` before the
    /// hook reads its startup snapshot.
    fn start(
        &mut self,
        startup: StartupAdmission,
        admission: &Admission,
    ) -> io::Result<Self::Running>;
    /// Every key and button reads up on the desktop that has the user's input.
    fn inputs_released(&self) -> bool;
}

pub(crate) struct WindowsHooks {
    record: fn(Event),
    /// The Agent's verified origin, which admits its Service requests.
    origin: Arc<Origin>,
    /// Fn+P's destination, when the performance shortcut role is built.
    performance: Option<PerformancePort>,
    /// Fn+R's destination, when the refresh-rate write is built.
    refresh: Option<RefreshPort>,
    #[cfg(openblade_function_row_brightness)]
    display: super::display_brightness::DisplayBrightness,
}

impl WindowsHooks {
    pub(crate) fn new(
        record: fn(Event),
        origin: Arc<Origin>,
        performance: Option<PerformancePort>,
        refresh: Option<RefreshPort>,
        #[cfg(openblade_function_row_brightness)]
        display: super::display_brightness::DisplayBrightness,
    ) -> Self {
        Self {
            record,
            origin,
            performance,
            refresh,
            #[cfg(openblade_function_row_brightness)]
            display,
        }
    }
}

pub(crate) struct WindowsRunning {
    control: HookControl,
    hook: JoinHandle<Result<(), HookError>>,
    worker: JoinHandle<()>,
    /// Ends a display brightness step or a Service request other than a
    /// release before its submission.
    canceled: Arc<AtomicBool>,
    /// The layer's Raw Input feed on the shared sink, for this run only.
    /// None when the subscription failed: Fn stays unknown and the layer
    /// passes every key.
    _input: Option<Watch>,
}

impl Hooks for WindowsHooks {
    type Running = WindowsRunning;

    fn start(
        &mut self,
        startup: StartupAdmission,
        admission: &Admission,
    ) -> io::Result<WindowsRunning> {
        let (hook, control, worker) = FunctionRowHook::with_executor();
        // The exclusive-keyboard check runs on the hook thread for an edge
        // the layer could swallow, as managed's does.
        let mut topology = Topology::new(Win32);
        let hook = hook.with_exclusive(Box::new(move |profile, local| {
            topology.exclusive(profile, local)
        }));
        let input = subscribe(hook.layer_feed(), self.origin.session, self.record);
        admission.attach(Box::new(control.clone()));
        let record = self.record;
        let canceled = Arc::new(AtomicBool::new(false));
        #[cfg(openblade_function_row_brightness)]
        let display = self.display.effects(Arc::clone(&canceled), record);
        let (origin, usage, requests) = (
            Arc::clone(&self.origin),
            admission.display_usage(),
            Arc::clone(&canceled),
        );
        let (performance, refresh) = (self.performance.clone(), self.refresh.clone());
        let (primed, ready) = prime_signal();
        let worker = thread::Builder::new()
            .name("OpenBlade function-row actions".into())
            .spawn(move || {
                service::serve(&origin, requests, primed, |service| {
                    let mut effects = StageEffects::new(
                        record,
                        Box::new(SendInputInjector),
                        service,
                        usage,
                        #[cfg(openblade_function_row_brightness)]
                        display,
                    )
                    .with_shortcuts(performance, refresh);
                    // The report's failures are already sticky in the control.
                    let _ = worker.run(&mut effects);
                });
            })
            .inspect_err(|_| admission.detach())?;
        // The hook thread installs the hook only once the worker holds its
        // Service generation, so the package check does not hold the queue
        // while presses arrive. Until then no hook exists and every key
        // passes, and the supervisor stays free to stop the run. Past
        // `PRIME_WAIT` the hook routes anyway, and the queue holds presses
        // until the worker is ready.
        let hook = match thread::Builder::new()
            .name("OpenBlade function-row hook".into())
            .spawn(move || after_prime(&ready, PRIME_WAIT, || hook.run(startup)))
        {
            Ok(hook) => hook,
            Err(error) => {
                // The unstarted hook was dropped with its sender, so the worker ends.
                admission.detach();
                let _ = worker.join();
                return Err(error);
            }
        };
        Ok(WindowsRunning {
            control,
            hook,
            worker,
            canceled,
            _input: input,
        })
    }

    fn inputs_released(&self) -> bool {
        desktop_released(&WindowsDesktop)
    }
}

/// The layer's Raw Input feed for one run, on the shared sink: every keyboard
/// packet for the hook-health check, the profiled keyboards' report-4
/// collections and every device or session change. The session was the
/// active console when the run was admitted; a session or device change reads
/// it again, off the hook thread.
fn subscribe(feed: LayerFeed, session: u32, record: fn(Event)) -> Option<Watch> {
    feed.set_local_session(true);
    let feed = Arc::new(feed);
    let classify = Arc::clone(&feed);
    match watch_input(
        Interest::KEYS_AND_HID,
        move |path| Some(classify.classify(path)),
        move |event| {
            feed.event(event, || {
                crate::session_native::user_environment::active_console(session)
            });
        },
        move |opened| note_input(record, opened),
    ) {
        Ok(watch) => Some(watch),
        Err(code) => {
            note_input(record, Err(code));
            None
        }
    }
}

/// A feed that could not start leaves Fn unknown for the run, so the layer
/// passes every key: record why.
pub(super) fn note_input(record: fn(Event), opened: Result<(), u32>) {
    if let Err(code) = opened {
        record(Event::FunctionRow(
            FunctionRowNotice::LayerInputUnavailable(code),
        ));
    }
}

impl Running for WindowsRunning {
    fn stop(&self) {
        self.control.cancel();
        self.canceled.store(true, Release);
    }

    fn serving(&self) -> bool {
        self.control.serving()
    }

    fn finished(&self) -> bool {
        self.hook.is_finished() && self.worker.is_finished()
    }

    fn join(self) -> (Retirement, Option<Settle>) {
        let hook = self.hook.join();
        let worker = self.worker.join();
        // A hook thread that panicked never finished its run, so its hook does
        // not count as released.
        let settle = self.control.hook_released().then(|| {
            let control = self.control.clone();
            Box::new(move || control.settle_released()) as Settle
        });
        (
            Retirement {
                clean: hook.is_ok() && worker.is_ok() && self.control.retired_cleanly(),
                error: hook.ok().and_then(Result::err),
            },
            settle,
        )
    }
}

enum Phase<R> {
    Idle,
    Running {
        hook: R,
        stopping: bool,
        /// The run owns the function row (Fn+F1-F12) for the Windows hook,
        /// registered until it retires.
        row: Option<RowRun<'static>>,
    },
    /// The last run's hook is gone with no key held, but output it could not
    /// confirm may be left down. The row stays registered, and nothing is
    /// installed, until every input reads released.
    Unsettled {
        settle: Settle,
        row: Option<RowRun<'static>>,
    },
    /// The last run's hook may still be installed, ended with a key held or
    /// never owned the hook slot: never install again.
    Blocked,
}

pub(crate) struct Supervisor<H: Hooks, P, G, L> {
    hooks: H,
    preference: P,
    guard: G,
    local_session: L,
    admission: Arc<Admission>,
    record: fn(Event),
    phase: Phase<H::Running>,
    /// The Windows hook's runs that may own the row.
    rows: &'static RowHooks,
    retry_at: Option<Instant>,
    /// `retry_at` is the backoff of an ownership refusal.
    ownership_backoff: bool,
    /// The retries after failed installs, failed message loops and uncertain
    /// output, bounded as a run's reinstalls.
    retries: Reinstalls,
    previous_retired: bool,
    ownership_noted: Option<Ownership>,
    /// The guard's last word, for the published status; none until it is
    /// read, and after a change that may have made it stale.
    ownership: Option<Ownership>,
    /// The status the Tray reads.
    status: Option<Publisher>,
}

impl<H, P, G, L> Supervisor<H, P, G, L>
where
    H: Hooks,
    P: Preference,
    G: Guard,
    L: Fn() -> bool,
{
    pub(crate) fn new(
        hooks: H,
        preference: P,
        guard: G,
        local_session: L,
        admission: Arc<Admission>,
        record: fn(Event),
        rows: &'static RowHooks,
    ) -> Self {
        Self {
            hooks,
            preference,
            guard,
            local_session,
            admission,
            record,
            phase: Phase::Idle,
            rows,
            retry_at: None,
            ownership_backoff: false,
            retries: Reinstalls::default(),
            // No earlier run of this Agent holds the hook slot.
            previous_retired: true,
            ownership_noted: None,
            ownership: None,
            status: None,
        }
    }

    /// Keep the Tray's function-row status up to date through `status`.
    pub(crate) fn publishing(mut self, status: Publisher) -> Self {
        self.status = Some(status);
        self
    }

    /// One bounded step. Returns true once `stop` is set and no hook is left.
    pub(crate) fn step(&mut self, now: Instant, stop: bool) -> io::Result<bool> {
        if let Some(cleanup_confirmed) = self.guard.ownership_changed() {
            if cleanup_confirmed && self.ownership_backoff {
                self.retry_at = None;
                self.ownership_backoff = false;
            }
            self.ownership_noted = None;
            self.ownership = None;
            if let Some(status) = &mut self.status {
                status.forget();
            }
        }
        let prefers_hook = self.preference.poll(now) == Some(Backend::WindowsHook);
        let due = self.retry_at.is_none_or(|retry| now >= retry);
        if !stop
            && due
            && matches!(self.phase, Phase::Unsettled { .. })
            && self.hooks.inputs_released()
        {
            self.settle();
        }
        match &mut self.phase {
            Phase::Running {
                hook,
                stopping,
                row,
            } => {
                // A run that owns the row retires when the preference leaves
                // the hook; a layer-only run retires so a run that owns the
                // row can start once no driver owner may hold the row.
                let handoff = if row.is_some() {
                    !prefers_hook
                } else {
                    prefers_hook && due && {
                        let ownership = self.guard.inspect();
                        self.ownership = Some(ownership);
                        let clear = ownership == Ownership::Clear;
                        if !clear {
                            // The phase is borrowed: `back_off` by hand.
                            self.retry_at = Some(now + RETRY);
                            self.ownership_backoff = true;
                        }
                        clear
                    }
                };
                if (stop || handoff) && !*stopping {
                    // Pass-through before the drain, so no new press is admitted.
                    self.admission.select(None);
                    hook.stop();
                    *stopping = true;
                }
                if hook.finished() {
                    let Phase::Running { hook, row, .. } =
                        std::mem::replace(&mut self.phase, Phase::Idle)
                    else {
                        unreachable!("matched above");
                    };
                    let (retirement, settle) = hook.join();
                    self.retire(retirement, settle, row, now);
                }
            }
            Phase::Idle
                if !stop
                    && due
                    && ((prefers_hook && self.admission.admits_install(now))
                        || self.admission.admits_layer_install(now)) =>
            {
                self.install(now, prefers_hook)?;
            }
            Phase::Idle | Phase::Unsettled { .. } | Phase::Blocked => {}
        }
        self.publish_status(now, prefers_hook);
        Ok(stop && !matches!(self.phase, Phase::Running { .. }))
    }

    /// The Tray's status after this step, on this thread. With another
    /// backend selected the Razer-driver owner writes that file.
    fn publish_status(&mut self, now: Instant, prefers_hook: bool) {
        let Some(status) = &mut self.status else {
            return;
        };
        if !prefers_hook {
            status.forget();
            self.ownership = None;
            return;
        }
        let ownership = *self.ownership.get_or_insert_with(|| self.guard.inspect());
        let (row, statuses) = self.admission.row_input();
        status.publish(
            Inputs {
                row,
                statuses,
                live: matches!(
                    &self.phase,
                    Phase::Running {
                        hook,
                        stopping: false,
                        row: Some(_),
                    } if hook.serving()
                ),
                ownership,
            },
            now,
        );
    }

    fn back_off(&mut self, until: Instant, ownership: bool) {
        self.retry_at = Some(until);
        self.ownership_backoff = ownership;
    }

    fn install(&mut self, now: Instant, prefers_hook: bool) -> io::Result<()> {
        if !(self.local_session)() {
            self.back_off(now + RETRY, false);
            return Ok(());
        }
        // A run that may own the row registers before the guard reads the
        // driver coordinator's claim, which that coordinator records before
        // it reads the registrations.
        let registration = prefers_hook.then(|| self.rows.begin());
        // Fresh evidence for every install, never a cached startup result.
        let ownership = if prefers_hook {
            let ownership = self.guard.inspect();
            self.ownership = Some(ownership);
            ownership
        } else {
            Ownership::Clear
        };
        let row = match registration {
            Some(registration) if ownership == Ownership::Clear => Some(registration),
            registration => {
                // Nothing that owns the row is installed.
                if let Some(registration) = registration {
                    registration.complete(true, false);
                }
                None
            }
        };
        if ownership != Ownership::Clear {
            if self.ownership_noted != Some(ownership) {
                (self.record)(Event::FunctionRow(match ownership {
                    Ownership::JournalOwned => FunctionRowNotice::DriverOwnershipJournalPresent,
                    Ownership::DriverHolds => FunctionRowNotice::DriverOwnerHoldsRow {
                        recovery_required: false,
                    },
                    Ownership::DriverRecoveryRequired => FunctionRowNotice::DriverOwnerHoldsRow {
                        recovery_required: true,
                    },
                    _ => FunctionRowNotice::DriverOwnershipUnobservable,
                }));
            }
            self.ownership_noted = Some(ownership);
            // The layer's other keys need no row ownership.
            if !self.admission.admits_layer_install(now) {
                self.back_off(now + RETRY, true);
                return Ok(());
            }
        } else {
            self.ownership_noted = None;
        }
        let owns_row = row.is_some();
        self.admission
            .select(owns_row.then_some(Backend::WindowsHook));
        let startup = StartupAdmission {
            requested_backend: owns_row.then_some(Backend::WindowsHook),
            local_session_confirmed: true,
            startup_recovery_clear: owns_row,
            // The guard read the driver coordinator's transfer flags and the
            // journals above.
            driver_can_transfer: owns_row,
            previous_windows_hook_retired: self.previous_retired,
        };
        match self.hooks.start(startup, &self.admission) {
            Ok(hook) => {
                if let Some(row) = &row {
                    row.confirm_active();
                }
                self.phase = Phase::Running {
                    hook,
                    stopping: false,
                    row,
                };
                Ok(())
            }
            Err(error) => {
                // A failed start installed no hook.
                if let Some(row) = row {
                    row.complete(true, false);
                }
                self.admission.select(None);
                self.admission.detach();
                Err(error)
            }
        }
    }

    /// Every input reads released, so no key the last run injected is left
    /// down: free its slot and the row. A fresh run owns no earlier request and
    /// repeats none. A display usage the Service may still hold is replaced by
    /// the next press and release of a brightness key; with the row blocked
    /// nothing would clear it.
    fn settle(&mut self) {
        let Phase::Unsettled { settle, row } = std::mem::replace(&mut self.phase, Phase::Blocked)
        else {
            unreachable!("matched by the caller");
        };
        let settled = settle();
        if let Some(row) = row {
            row.complete(settled, false);
        }
        self.previous_retired = settled;
        if settled {
            self.phase = Phase::Idle;
        }
    }

    fn retire(
        &mut self,
        retirement: Retirement,
        settle: Option<Settle>,
        row: Option<RowRun<'static>>,
        now: Instant,
    ) {
        self.admission.detach();
        self.admission.select(None);
        (self.record)(Event::FunctionRow(FunctionRowNotice::HookRetired {
            clean: retirement.clean,
            error: retirement.error,
        }));
        self.previous_retired = retirement.clean;
        // Managed's source frees the row, and is re-created one second after
        // any fault, unless its hook may still be installed or a suppressed
        // key was held at its end. Those two, and a slot another hook holds,
        // end this supervisor's installs.
        let failed_install = matches!(
            retirement.error,
            Some(HookError::Install(_) | HookError::WakeEvent(_))
        );
        let failed_loop = matches!(retirement.error, Some(HookError::MessageLoop(_)));
        let replaceable = failed_install
            || failed_loop
            || matches!(
                retirement.error,
                None | Some(
                    HookError::StartupRefused
                        | HookError::Cancelled
                        | HookError::HookLost
                        | HookError::Replace(_)
                )
            );
        let bounded = failed_install || failed_loop || !retirement.clean;
        self.phase = match settle {
            Some(settle) if !retirement.clean && replaceable => Phase::Unsettled { settle, row },
            _ => {
                if let Some(row) = row {
                    // A clean retirement holds no key: no held key, lost
                    // release, uncertain output or unconfirmed unhook retires
                    // a hook cleanly (`HookControl::retired_cleanly`).
                    row.complete(retirement.clean, false);
                }
                if retirement.clean && replaceable {
                    Phase::Idle
                } else {
                    Phase::Blocked
                }
            }
        };
        let backoff = now + RETRY;
        // Managed retries every second without a bound; a persistent failure
        // here retries as often as a run reinstalls.
        let until = if bounded {
            self.retries.schedule(backoff)
        } else {
            backoff
        };
        self.back_off(until, false);
    }
}
