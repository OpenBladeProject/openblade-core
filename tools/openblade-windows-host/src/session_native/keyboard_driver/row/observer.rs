//! The driver context's observer: the Agent's leased status and the Fn
//! observer, with the delivery feed both share.
//!
//! - **Status.** The relay's last pushed status counts only while its lease
//!   holds and only when it names this context's own device (`Lease`), so a
//!   status the Agent stopped pushing, one of another device and a lost
//!   relay all read as unknown: the context is not ready and its keys pass
//!   through. The verified device itself is read unfiltered, so the worker
//!   sees a changed device as one. A relay that ended other than by this
//!   context's own stop faults the observation.
//! - **Fn.** On the RZ09-0581 and RZ09-0528 the keyboard's report 4, decoded
//!   by the shared `special_keys::fn_report` through `function_key`, from
//!   one Raw Input subscription that names only this device's internal
//!   keyboard. It starts released, as managed's does, and is assumed
//!   released again as the relay delivers the Agent's Fn resets; a later
//!   report wins (managed `ResetFunctionKeyKnowledge`). The RZ09-0484 has its
//!   own source (`blade18`), which starts unknown, admitted by the row
//!   admission the relay status carries instead of Driver mode.
//! - **Feed.** A second subscription of the same sink hands every real
//!   keyboard's packets to the delivery check, with the sink's caught-up
//!   mark after them, so the worker keeps the process's one registration.
//!
//! Either subscription ending, or failing to open, ends the Fn source: the
//! context fails, as managed's does when its source completes.
use std::{
    sync::{Arc, OnceLock, mpsc::sync_channel},
    thread,
    time::Instant,
};

use openblade_domain::{
    default_fn_layer::catalog::Profile,
    function_row::{Device, PrimaryMode},
};
use openblade_platform_windows::{
    reactive_input::{Event, Hid},
    snap_tap::driver::delivery::{Feed, FeedSender},
};

use super::{
    super::{
        context::{Cause, Observer, Outcome, STOP_STEP_BOUND},
        relay::{
            client::{End, Shared},
            wire::{DriverMode, RowStatus},
        },
    },
    blade18::Blade18Fn,
};
use crate::session_native::function_key::FunctionKey;

/// The time the lease is read at.
pub(crate) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The relay's status, as one context may read it.
#[derive(Clone)]
pub(crate) struct Lease {
    shared: Arc<Shared>,
    expected: Device,
    clock: Clock,
}

impl Lease {
    pub(crate) fn new(shared: Arc<Shared>, expected: Device, clock: Clock) -> Self {
        Self {
            shared,
            expected,
            clock,
        }
    }

    /// The leased status of any device.
    fn any(&self) -> Option<RowStatus> {
        self.shared.status((self.clock)())
    }

    /// The device the Agent last verified, kept after its lease lapsed as
    /// managed keeps `verifiedInputDeviceKind` across a failed status read
    /// (`ServiceReactiveLightingLoop`); a status of none, the Agent's `not
    /// verified`, and the relay's end clear it.
    fn verified(&self) -> Option<Device> {
        self.shared.latest().map(|status| status.device)
    }

    /// The leased status, when it names this context's device.
    pub(crate) fn current(&self) -> Option<RowStatus> {
        self.any().filter(|status| status.device == self.expected)
    }

    /// The last status pushed for this context's device, its lease held or
    /// not: what the Agent last said.
    pub(crate) fn last(&self) -> Option<RowStatus> {
        self.shared
            .latest()
            .filter(|status| status.device == self.expected)
    }

    /// The Agent's Fn resets, as last pushed.
    pub(crate) fn resets(&self) -> u32 {
        self.shared.resets()
    }

    /// How the relay ended, as the observation's fault. The context's own
    /// stop ends it as `Stopped`, which is no fault.
    fn fault(&self) -> Option<Cause> {
        Some(match self.shared.end()? {
            End::Stopped => return None,
            End::Closed => Cause::new("IOException", None),
            End::TimedOut => Cause::TIMED_OUT,
            End::Malformed | End::StaleNonce | End::OutOfSequence => {
                Cause::new("InvalidDataException", None)
            }
        })
    }

    fn ended(&self) -> bool {
        self.shared.end().is_some()
    }
}

/// How the Fn source ended: once, with its fault when it failed to open.
#[derive(Default)]
pub(crate) struct SourceEnd(OnceLock<Option<Cause>>);

impl SourceEnd {
    fn end(&self, fault: Option<Cause>) {
        let _ = self.0.set(fault);
    }

    fn get(&self) -> Option<Option<Cause>> {
        self.0.get().copied()
    }
}

/// A subscription that could not open: its Win32 error, as managed names it.
const OPEN_FAILED: Cause = Cause::new("Win32Exception", None);

/// Where a context's Fn comes from.
#[derive(Clone)]
pub(crate) enum FnKey {
    /// The RZ09-0581's and RZ09-0528's shared report-4 observation.
    Report(Arc<FunctionKey>),
    /// The RZ09-0484's own source.
    Blade18(Arc<Blade18Fn>),
}

impl FnKey {
    fn gone(&self) {
        match self {
            Self::Report(key) => key.gone(),
            Self::Blade18(key) => key.gone(),
        }
    }

    fn report(&self) -> Option<&FunctionKey> {
        match self {
            Self::Report(key) => Some(key),
            Self::Blade18(_) => None,
        }
    }

    fn blade18(&self) -> Option<&Blade18Fn> {
        match self {
            Self::Report(_) => None,
            Self::Blade18(key) => Some(key),
        }
    }
}

/// The report-4 observation of a new subscription, and its generation. The
/// Agent's Fn resets release it from here on, off the stroke path: a stroke
/// only loads it.
pub(crate) fn report_key(lease: &Lease) -> (Arc<FunctionKey>, u64) {
    let key = Arc::new(FunctionKey::default());
    let generation = key.started();
    let observed = Arc::clone(&key);
    lease
        .shared
        .on_reset(Box::new(move || observed.assume_released()));
    (key, generation)
}

/// The Fn subscription's callback, for the subscription `generation` of
/// `key`. Only this device's internal keyboard reaches it.
pub(crate) fn fn_input(
    key: Arc<FunctionKey>,
    generation: u64,
    source: Arc<SourceEnd>,
) -> impl Fn(Event<Device>) + Send + 'static {
    move |event| match event {
        Event::Ended => source.end(None),
        Event::Key(_) => {}
        event @ (Event::Hid(Hid { .. }) | Event::Reset(_)) => key.observe(generation, &event),
    }
}

/// The RZ09-0484's Fn subscription's callback: every profiled laptop
/// keyboard's packets reach it.
pub(crate) fn blade18_input(
    key: Arc<Blade18Fn>,
    source: Arc<SourceEnd>,
) -> impl Fn(Event<&'static Profile>) + Send + 'static {
    move |event| match event {
        Event::Ended => source.end(None),
        event => key.observe(&event),
    }
}

/// The feed subscription's callback: every real keyboard's packet.
pub(crate) fn feed_input(
    feed: FeedSender,
    source: Arc<SourceEnd>,
) -> impl Fn(Event<()>) + Send + 'static {
    move |event| match event {
        Event::Key(key) => feed.post(key.make_code, key.flags),
        Event::Ended => source.end(None),
        Event::Hid(_) | Event::Reset(_) => {}
    }
}

/// A subscription's setup answer.
pub(crate) fn opened(source: Arc<SourceEnd>) -> impl FnOnce(Result<(), u32>) + Send + 'static {
    move |result| {
        if result.is_err() {
            source.end(Some(OPEN_FAILED));
        }
    }
}

/// The context's observer over its lease and its Raw Input subscriptions.
pub(crate) struct RowObserver {
    lease: Lease,
    key: FnKey,
    source: Arc<SourceEnd>,
    feed: Option<Feed>,
    /// The sink subscriptions; dropping them leaves the sink.
    watches: Option<Box<dyn Send>>,
}

impl RowObserver {
    pub(crate) fn new(
        lease: Lease,
        key: FnKey,
        source: Arc<SourceEnd>,
        feed: Feed,
        watches: Box<dyn Send>,
    ) -> Self {
        Self {
            lease,
            key,
            source,
            feed: Some(feed),
            watches: Some(watches),
        }
    }
}

impl Observer for RowObserver {
    /// Lease-free, so a held key still drains after a lapse; every
    /// admission reads the leased status (`primary_mode`,
    /// `driver_mode_allows`), so a lapse still admits no new press.
    fn verified_device(&self) -> Option<Device> {
        self.lease.verified()
    }

    fn primary_mode(&self) -> Option<PrimaryMode> {
        self.lease.current().and_then(|status| status.primary)
    }

    fn driver_mode_allows(&self) -> bool {
        self.lease
            .current()
            .is_some_and(|status| status.driver_mode == DriverMode::Active)
    }

    fn blade18_admitted(&self) -> bool {
        self.lease.current().is_some_and(|status| status.host_row)
    }

    fn observation_fault(&self) -> Option<Cause> {
        self.lease.fault()
    }

    fn source_end(&self) -> Option<Option<Cause>> {
        self.source.get()
    }

    fn blade18_reset_requested(&self) -> bool {
        self.key.blade18().is_some_and(Blade18Fn::reset_requested)
    }

    fn function_key(&self) -> Option<bool> {
        self.key.report().and_then(FunctionKey::read)
    }

    fn blade18_function_key(&self) -> Option<bool> {
        self.key.blade18().and_then(Blade18Fn::read)
    }

    fn blade18_known(&self) -> bool {
        self.key.blade18().and_then(Blade18Fn::snapshot).is_some()
    }

    fn take_delivery_feed(&mut self) -> Option<Feed> {
        self.feed.take()
    }

    /// The status observation is the relay's, which the action client's
    /// stop ends; nothing runs here to cancel.
    fn cancel(&mut self) {}

    fn stop_observation(&mut self) -> Outcome {
        Outcome::Completed
    }

    /// Leaves the sink. The last subscriber's leaving waits for the sink's
    /// thread, so it runs on its own thread within the step's bound.
    fn stop_observer(&mut self) -> Outcome {
        let Some(watches) = self.watches.take() else {
            return Outcome::Completed;
        };
        self.key.gone();
        let (done, left) = sync_channel(1);
        let spawned = thread::Builder::new()
            .name("OpenBlade function-row observer stop".into())
            .spawn(move || {
                drop(watches);
                let _ = done.send(());
            });
        if spawned.is_err() {
            return Outcome::Faulted(Cause::new("OutOfMemoryException", None));
        }
        match left.recv_timeout(STOP_STEP_BOUND) {
            Ok(()) => Outcome::Completed,
            Err(_) => Outcome::TimedOut,
        }
    }

    /// The relay ends once the pump's handle is gone.
    fn stop_status_client(&mut self) -> Outcome {
        let deadline = Instant::now() + STOP_STEP_BOUND;
        while !self.lease.ended() {
            if Instant::now() >= deadline {
                return Outcome::TimedOut;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        Outcome::Completed
    }
}
