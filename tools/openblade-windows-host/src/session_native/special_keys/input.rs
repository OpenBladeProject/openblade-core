//! The special keys' input stage: managed `WindowsReactiveKeyboardSource`'s
//! special-key paths. Three inputs name a press, and all three end in
//! `Feed::press` for a key the status admits and a binding or the model
//! overrides:
//! - the low-level hook's Fn+Page Up and Fn+Page Down edges (M1, M2), which it
//!   swallows while the key is overridden;
//! - the same two keys as Raw Input sees them, for the case that the hook is
//!   not there, which never swallow;
//! - the keyboard's Fn-layer HID reports, which name M3, M4, M5 and, with Fn,
//!   M1 and M2. A report cannot be swallowed, so those keys are observe-only.
//!
//! The RZ09-0581's reports also name its own Game mode and microphone keys,
//! pressed without Fn. They queue the default of M3 or M5 whatever is bound
//! there (`Feed::press_laptop_key`).
//!
//! Fn itself is the shared observer's (`function_key`), which the function
//! row reads too: this stage asks for it while its sink is wanted and reads it,
//! but decodes no Fn of its own.
//!
//! The Raw Input sink is the platform crate's shared one (one registration for
//! the process, shared with the reactive lighting role), and the hook has a
//! thread and an owner token of its own, so neither a stall in one nor in the
//! function-row or SnapTap hook can make Windows drop the other: Windows counts
//! `LowLevelHooksTimeout` (300 ms) against each hook's callback alone, and a
//! hook it removed stays removed without a word. A shared hook thread would
//! put the decisions of two roles inside one budget, so the hook is separate
//! and no CPU affinity or priority is set on it.
//!
//! The hook callback reads atomics, then, for an edge it swallows, calls
//! `Feed::press`. That takes the feed's lock, which every other holder keeps for
//! a short assignment sequence and never across an await, a wait or I/O, may
//! allocate (the queue is created at its bound, so it does not grow), and wakes
//! the executor through a `watch` send. All of that is bounded and never waits
//! for another thread's work. The
//! supervisor keeps both running exactly while the status and the bindings
//! give them something to do: the sink while any admitted key is overridden,
//! the hook while Page Up or Page Down is.
//!
//! The hook's swallow decision of a Page Up or Page Down press is kept until its
//! release, in latches that belong to the whole input stage, not to one hook
//! generation, so replacing the hook in the middle of a press loses nothing. A
//! latch ends at the hook's own release edge or at a Raw Input release the hook
//! did not see, when that press is not newer than the packet (the sink can
//! handle an earlier press's packets late). A Raw Input press the hook did not
//! see sets a passed latch, since it reached Windows undecided. A swallowed latch also ends with the sink, at a session change,
//! or when the key shows no hook edge for longer than [`LATCH_EXPIRY_MS`]
//! (slower than any key repeat Windows offers), so a release Windows never
//! delivered cannot swallow a later press. A passed latch ends only at a release:
//! the key went down in Windows, and re-deciding it could strand the key.
use std::{
    io,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{
            AtomicBool, AtomicU8, AtomicU64, AtomicUsize,
            Ordering::{AcqRel, Acquire, Relaxed, Release},
        },
    },
    time::Duration,
};

use openblade_domain::{
    function_row::Device,
    special_keys::{
        SLOT_COUNT, Slot, Suppression, VK_PAGE_DOWN, VK_PAGE_UP, default_laptop_trigger,
        fn_layer_trigger, raw_keyboard_trigger, should_override, supports_device,
    },
};
use openblade_platform_windows::{
    agent_diagnostics::SpecialKeysNotice as Notice,
    reactive_input::{Event, Interest, Reset, Watch, watch_input},
    special_key_hook::{self, Decide, Edge},
};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};

use super::{Feed, feed::Refused, source::Bound};
use crate::session_native::{
    feature_lifetime::stopped,
    function_key::{FunctionKey, Reader, classify},
};

/// Managed `FailureRetryDelay`: how long a part that failed or ended waits
/// before it is started again.
const RETRY: Duration = Duration::from_secs(1);
/// Managed `LowLevelKeyboardHookHealthTracker.MaximumRecentEvents`.
const RING: usize = 64;
/// The least time between two hook replacements, so a hook that cannot be
/// made to see an edge is not replaced for every key.
const REINSTALL_SPACING: Duration = Duration::from_secs(1);
/// How long a swallowed press may go without a hook edge before its latch is
/// dropped. A held key repeats at the keyboard's typematic rate, but FilterKeys
/// (SlowKeys and RepeatKeys) accepts delays and repeat intervals of up to 2 s,
/// and managed has no expiry at all, so this is at least twice the slowest
/// setting Windows offers. It only has to recover a release lost to another
/// desktop, which nobody notices after five seconds. Only a swallowed latch
/// expires: re-deciding a passed press could swallow the rest of a key Windows
/// already saw go down.
const LATCH_EXPIRY_MS: i32 = 5000;
/// `RI_KEY_BREAK`.
const KEY_BREAK: u16 = 0x01;

const NO_LATCH: u8 = 0;
const PASSED: u8 = 1;
const SWALLOWED: u8 = 2;

/// A latch word: the decision in the high half, the `time` of the hook edge or
/// packet that made it in the low half.
const fn pack(code: u8, time: u32) -> u64 {
    (code as u64) << 32 | time as u64
}

const fn code_of(word: u64) -> u8 {
    (word >> 32) as u8
}

const fn time_of(word: u64) -> u32 {
    word as u32
}

/// `earlier` is not after `later`, as wrapping ticks.
const fn not_newer(earlier: u32, later: u32) -> bool {
    (later.wrapping_sub(earlier) as i32) >= 0
}

/// Managed `ShouldOverrideSpecialKey(deviceKind, slot, configured)`: a bound
/// driver-mode key, and M4 of the RZ09-0528 whatever the binding says.
pub(super) fn overrides(device: Option<Device>, slot: Slot, bound: &Bound) -> bool {
    should_override(device, slot, bound.overrides(slot))
}

const fn page_slot(virtual_key: u32) -> Option<Slot> {
    match virtual_key {
        VK_PAGE_UP => Some(Slot::M1),
        VK_PAGE_DOWN => Some(Slot::M2),
        _ => None,
    }
}

/// What the status and the bindings ask the input stage to run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Wanted {
    /// The Raw Input sink: some admitted key is overridden, or the laptop's own
    /// keys run their defaults.
    pub(super) input: bool,
    /// The low-level hook: Page Up or Page Down is.
    pub(super) hook: bool,
}

pub(super) fn wanted(feed: &Feed, bound: &Bound) -> Wanted {
    let device = feed.device();
    let active = |slot: &&Slot| {
        supports_device(device) && feed.admits(**slot) && overrides(device, **slot, bound)
    };
    Wanted {
        input: feed.laptop_keys() || Slot::ALL.iter().any(|slot| active(&slot)),
        hook: [Slot::M1, Slot::M2].iter().any(|slot| active(&slot)),
    }
}

/// Managed `LowLevelKeyboardHookHealthTracker`, without a lock: the hook
/// records each physical target edge, and the Raw Input packet of the same
/// edge consumes it.
struct Ring {
    cells: [AtomicU64; RING],
    next: AtomicUsize,
}

impl Ring {
    fn new() -> Self {
        Self {
            cells: std::array::from_fn(|_| AtomicU64::new(0)),
            next: AtomicUsize::new(0),
        }
    }

    fn code(scan_code: u16, key_down: bool, time: u32) -> u64 {
        1 << 63 | u64::from(key_down) << 62 | u64::from(scan_code) << 32 | u64::from(time)
    }

    fn record(&self, scan_code: u16, key_down: bool, time: u32) {
        let index = self.next.fetch_add(1, Relaxed) % RING;
        self.cells[index].store(Self::code(scan_code, key_down, time), Release);
    }

    fn consume(&self, scan_code: u16, key_down: bool, time: u32) -> bool {
        let code = Self::code(scan_code, key_down, time);
        self.cells
            .iter()
            .any(|cell| cell.compare_exchange(code, 0, AcqRel, Acquire).is_ok())
    }

    fn clear(&self) {
        for cell in &self.cells {
            cell.store(0, Release);
        }
    }
}

/// How the sink asks for a new hook.
type Reinstall = Arc<dyn Fn() + Send + Sync>;

/// What the Raw Input sink and the hook share.
pub(super) struct Shared {
    /// The Fn key of the internal keyboard, as the shared observer reads it.
    function_key: Arc<FunctionKey>,
    /// Managed `specialKeyPressed`, one bit per slot.
    pressed: AtomicU8,
    /// Managed `defaultGamingModePressed` (bit 0) and
    /// `defaultMicrophoneMutePressed` (bit 1).
    laptop_pressed: AtomicU8,
    ring: Ring,
    /// The swallow decision of each slot's press in progress: `NO_LATCH`,
    /// `PASSED` or `SWALLOWED`. Kept here, not in a hook generation, so that a
    /// replaced hook inherits it.
    latches: [AtomicU64; SLOT_COUNT],
    /// The hook is installed and decides edges.
    hook_active: AtomicBool,
    reinstall: Mutex<Option<Reinstall>>,
    reinstalled: Mutex<Option<std::time::Instant>>,
}

impl Shared {
    pub(super) fn new(function_key: Arc<FunctionKey>) -> Self {
        Self {
            function_key,
            pressed: AtomicU8::new(0),
            laptop_pressed: AtomicU8::new(0),
            ring: Ring::new(),
            latches: std::array::from_fn(|_| AtomicU64::new(0)),
            hook_active: AtomicBool::new(false),
            reinstall: Mutex::new(None),
            reinstalled: Mutex::new(None),
        }
    }

    /// Fn known held. An unknown Fn reads as released, so it swallows nothing.
    fn fn_pressed(&self) -> bool {
        self.function_key.pressed()
    }

    /// Update the pressed slots with a pure function of them. It runs again if
    /// the other thread changed them meanwhile.
    fn update<R>(&self, step: impl Fn(&mut [bool; SLOT_COUNT]) -> R) -> R {
        let mut old = self.pressed.load(Acquire);
        loop {
            let mut array = std::array::from_fn(|index| old & (1 << index) != 0);
            let result = step(&mut array);
            let new = array.iter().enumerate().fold(0, |bits, (index, pressed)| {
                bits | u8::from(*pressed) << index
            });
            match self
                .pressed
                .compare_exchange_weak(old, new, AcqRel, Acquire)
            {
                Ok(_) => return result,
                Err(now) => old = now,
            }
        }
    }

    /// The key a report newly names as the laptop's own. Only the sink's thread
    /// decodes reports; a clear from another thread that races one is of a sink
    /// that has ended.
    fn laptop_key(&self, report: &[u8]) -> Option<Slot> {
        let held = self.laptop_pressed.load(Acquire);
        let (mut gaming, mut microphone) = (held & 1 != 0, held & 2 != 0);
        let trigger = default_laptop_trigger(report, &mut gaming, &mut microphone);
        self.laptop_pressed
            .store(u8::from(gaming) | u8::from(microphone) << 1, Release);
        trigger
    }

    fn release_all(&self) {
        self.pressed.store(0, Release);
        self.laptop_pressed.store(0, Release);
    }

    /// A fresh sink starts with nothing held.
    fn sink_started(&self) {
        self.release_all();
    }

    /// Nothing is held while no sink reports keys, and no swallowed press goes on.
    fn sink_gone(&self) {
        self.release_all();
        self.clear_latches();
    }

    /// Nothing held before a session change, a console switch or a resume holds:
    /// keys went up or down while another desktop or the sleeping machine had
    /// the keyboard. Fn is the observer's, which resets itself.
    fn session_changed(&self) {
        self.release_all();
        self.clear_latches();
    }

    /// Drop the swallowed latches. A passed latch stays: the key went down in
    /// Windows, and its release must pass too, whatever Fn says by then. One
    /// compare-exchange each, on the value read: a press decided meanwhile
    /// changes it, and is left alone.
    fn clear_latches(&self) {
        for latch in &self.latches {
            let seen = latch.load(Acquire);
            if code_of(seen) == SWALLOWED {
                let _ =
                    latch.compare_exchange(seen, pack(NO_LATCH, time_of(seen)), AcqRel, Acquire);
            }
        }
    }

    /// A key-up that reached Windows at `time` ends the press the slot holds, but
    /// only if that press is not newer than the packet: the sink can handle the
    /// packets of an earlier press after a later one went down. Code and time are
    /// one word, so one compare-exchange checks and clears; if it fails a newer
    /// decision was made and stays.
    fn release_latch(&self, index: usize, time: u32) {
        let seen = self.latches[index].load(Acquire);
        if code_of(seen) != NO_LATCH && not_newer(time_of(seen), time) {
            let _ = self.latches[index].compare_exchange(
                seen,
                pack(NO_LATCH, time_of(seen)),
                AcqRel,
                Acquire,
            );
        }
    }

    /// A key-down that reached Windows without a hook decision went down
    /// whatever the hook would have said: the press passes, repeat and release
    /// included, so no later decision can swallow the rest of a key Windows
    /// already has down. The same ordering rule as a release.
    fn pass_latch(&self, index: usize, time: u32) {
        let seen = self.latches[index].load(Acquire);
        // A slot no press has touched carries time 0, which a tick count past
        // 2^31 ms of uptime would read as newer: it orders nothing, so it seeds.
        if code_of(seen) != PASSED && (seen == 0 || not_newer(time_of(seen), time)) {
            let _ = self.latches[index].compare_exchange(seen, pack(PASSED, time), AcqRel, Acquire);
        }
    }

    fn decode(code: u8) -> Option<bool> {
        match code {
            PASSED => Some(false),
            SWALLOWED => Some(true),
            _ => None,
        }
    }

    /// Keep the latch this thread's hook decided from `old`, with the time of the
    /// edge. A compare-exchange: a clear that came in between wins, and its
    /// press is over.
    fn keep_latch(&self, index: usize, old: u64, latch: Option<bool>, time: u32) {
        let code = match latch {
            None => NO_LATCH,
            Some(false) => PASSED,
            Some(true) => SWALLOWED,
        };
        let new = pack(code, time);
        if new != old {
            let _ = self.latches[index].compare_exchange(old, new, AcqRel, Acquire);
        }
    }

    /// A swallowed press whose release was lost leaves its latch behind; the next
    /// press of the key must not inherit it. A passed latch never expires. The
    /// signed difference of two wrapping ticks makes the wrap harmless; a gap of
    /// 2^31 ms (24 days) or more reads as negative and never expires, which is
    /// negligible.
    fn expire_latch(&self, index: usize, time: u32) {
        let seen = self.latches[index].load(Acquire);
        if code_of(seen) == SWALLOWED && (time.wrapping_sub(time_of(seen)) as i32) > LATCH_EXPIRY_MS
        {
            let _ = self.latches[index].compare_exchange(
                seen,
                pack(NO_LATCH, time_of(seen)),
                AcqRel,
                Acquire,
            );
        }
    }

    fn hook_installed(&self, reinstall: Reinstall) {
        *self
            .reinstall
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reinstall);
    }

    fn hook_gone(&self) {
        self.hook_active.store(false, Release);
        *self
            .reinstall
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.ring.clear();
    }

    /// The Raw Input packet of a Page Up or Page Down edge: the hook must have
    /// seen it first. One it did not see means Windows removed the hook, so a
    /// fresh one is asked for (managed `ReinstallKeyboardHook`).
    /// Whether the hook saw the edge.
    fn check_hook(&self, scan_code: u16, key_down: bool, time: u32) -> bool {
        if self.ring.consume(scan_code, key_down, time) {
            return true;
        }
        if !self.hook_active.load(Acquire) {
            return false;
        }
        {
            let mut last = self
                .reinstalled
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let now = std::time::Instant::now();
            if last.is_some_and(|last| now.duration_since(last) < REINSTALL_SPACING) {
                return false;
            }
            *last = Some(now);
        }
        let reinstall = self
            .reinstall
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(reinstall) = reinstall {
            self.ring.clear();
            reinstall();
        }
        false
    }
}

/// Publish a press that the status admits and a binding or the model
/// overrides, for the exact model the status admitted, and whether it was one.
fn publish(feed: &Feed, bound: &Bound, device: Device, slot: Slot) -> bool {
    let published =
        feed.device() == Some(device) && feed.admits(slot) && overrides(Some(device), slot, bound);
    if published {
        // A press that is refused is dropped: the admission changed under the
        // check, or the executor is behind and reports the overflow itself.
        let _: Result<(), Refused> = feed.press(slot);
    }
    published
}

/// One edge in the low-level hook: `true` swallows it. It reads atomics, shows
/// the edge to the ring, and queues a press for an edge it swallows.
pub(super) fn hook_edge(shared: &Shared, feed: &Feed, bound: &Bound, edge: Edge) -> bool {
    let Some(slot) = page_slot(edge.virtual_key) else {
        return false;
    };
    let index = slot.index();
    shared
        .ring
        .record(edge.scan_code as u16, edge.key_down, edge.time);
    if edge.key_down {
        shared.expire_latch(index, edge.time);
    }
    let old = shared.latches[index].load(Acquire);
    let mut latched = [None; SLOT_COUNT];
    latched[index] = Shared::decode(code_of(old));
    let mut suppression = Suppression::from_latches(latched);
    let device = feed.device();
    let decision = suppression.edge(
        edge.virtual_key,
        edge.key_down,
        shared.fn_pressed(),
        device,
        |slot| feed.admits(slot),
        |slot| overrides(device, slot, bound),
    );
    shared.keep_latch(index, old, suppression.latches()[index], edge.time);
    if let Some(slot) = decision.trigger {
        // The Raw Input packet of this press must not trigger it a second time.
        shared.update(|pressed| pressed[slot.index()] = true);
        let _: Result<(), Refused> = feed.press(slot);
    }
    decision.suppress
}

/// One event of the Raw Input sink, on the sink's thread.
pub(super) fn sink_event(shared: &Shared, feed: &Feed, bound: &Bound, event: Event<Device>) {
    match event {
        Event::Key(key) => {
            let virtual_key = u32::from(key.virtual_key);
            let Some(page) = page_slot(virtual_key) else {
                return;
            };
            let key_down = key.flags & KEY_BREAK == 0;
            let seen = shared.check_hook(key.make_code, key_down, key.message_time);
            if !seen {
                if key_down {
                    // It reached Windows undecided: the press passes.
                    shared.pass_latch(page.index(), key.message_time);
                } else {
                    // The release reached Windows but not the hook: whatever the hook
                    // decided for this press ended with it.
                    shared.release_latch(page.index(), key.message_time);
                }
            }
            let fn_pressed = shared.fn_pressed();
            let trigger = shared.update(|pressed| {
                raw_keyboard_trigger(Some(key.device), virtual_key, key_down, fn_pressed, pressed)
            });
            if let Some(slot) = trigger {
                publish(feed, bound, key.device, slot);
            }
        }
        Event::Hid(hid) => {
            // A function report carries its own Fn, which the decoder reads; a
            // keyboard report reads the observer's, which has seen every
            // earlier report by now (the sink hands each packet to every
            // subscriber before the next).
            let fn_pressed = shared.fn_pressed();
            let trigger = shared.update(|pressed| {
                let mut fn_now = fn_pressed;
                fn_layer_trigger(Some(hid.device), hid.report.bytes(), &mut fn_now, pressed)
            });
            let published = trigger.is_some_and(|slot| publish(feed, bound, hid.device, slot));
            // Managed `ProcessHid` ends an overridden M4 packet here, and an
            // RZ09-0528's always: only the RZ09-0581 has keys of its own.
            if (published && trigger == Some(Slot::M4)) || hid.device != Device::Rz09_0581 {
                return;
            }
            if let Some(slot) = shared.laptop_key(hid.report.bytes()) {
                // Refused as `publish`'s are, and while the status names no
                // RZ09-0581.
                let _: Result<(), Refused> = feed.press_laptop_key(slot);
            }
        }
        Event::Reset(Reset::Session) => {
            shared.session_changed();
            feed.forget();
        }
        // Managed keeps the held keys across a failed packet and a device change:
        // a press is not repeated on a guess, and a release that was missed is
        // the session change's concern, which forgets them.
        Event::Reset(Reset::PacketFailed | Reset::DeviceChanged) | Event::Ended => (),
    }
}

/// What the supervisor starts, so tests can script it.
pub(super) trait Starter {
    type Input;
    type Hook;

    fn input(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<Self::Input, u32>;

    fn hook(
        &mut self,
        decide: Decide,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
        ended: Box<dyn FnOnce(Option<u32>) + Send>,
    ) -> Result<(Self::Hook, Reinstall), u32>;
}

/// The real Raw Input sink and low-level hook.
pub(super) struct Windows;

impl Starter for Windows {
    type Input = Watch;
    type Hook = special_key_hook::Hook;

    fn input(
        &mut self,
        publish: Box<dyn Fn(Event<Device>) + Send>,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
    ) -> Result<Watch, u32> {
        watch_input(Interest::KEYS_AND_HID, classify, publish, opened)
    }

    fn hook(
        &mut self,
        decide: Decide,
        opened: Box<dyn FnOnce(Result<(), u32>) + Send>,
        ended: Box<dyn FnOnce(Option<u32>) + Send>,
    ) -> Result<(special_key_hook::Hook, Reinstall), u32> {
        let hook = special_key_hook::start(decide, opened, ended)?;
        let reinstaller = hook.reinstaller();
        Ok((hook, Arc::new(move || reinstaller.request())))
    }
}

#[derive(Clone, Copy)]
enum Which {
    Input,
    Hook,
}

enum Signal {
    Opened(Result<(), u32>),
    /// The part ended; a hook says with which Win32 error, when it has one.
    Ended(Option<u32>),
}

/// One part the supervisor keeps running.
struct Part<H> {
    handle: Option<H>,
    generation: u64,
    retry: Option<Instant>,
    last: Option<Notice>,
}

impl<H> Part<H> {
    fn new() -> Self {
        Self {
            handle: None,
            generation: 0,
            retry: None,
            last: None,
        }
    }

    fn note(&mut self, notice: Notice, report: &mut impl FnMut(Notice)) {
        if self.last.replace(notice) != Some(notice) {
            report(notice);
        }
    }

    /// The part is not wanted: stop it, and forget its failures.
    fn retire(&mut self) {
        // A late signal of the part just stopped no longer matches.
        self.generation += 1;
        self.handle = None;
        self.retry = None;
        self.last = None;
    }

    /// The part failed or ended: stop it and try again later.
    fn lost(&mut self, notice: Notice, now: Instant, report: &mut impl FnMut(Notice)) {
        self.handle = None;
        self.retry = Some(now + RETRY);
        self.note(notice, report);
    }

    /// Whether the part is to be started now.
    fn due(&self, now: Instant) -> bool {
        self.handle.is_none() && self.retry.is_none_or(|retry| retry <= now)
    }
}

struct Unwant<'a>(&'a FunctionKey);

impl Drop for Unwant<'_> {
    fn drop(&mut self) {
        self.0.want(Reader::SpecialKeys, false);
    }
}

/// Keep the sink and the hook running exactly while the feed and the
/// bindings want them. `stop` ends the supervisor and drops what it started.
/// A part that cannot start, or ends before it is stopped, is reported once
/// while it repeats and is started again after the retry delay.
pub(super) async fn supervise<S: Starter>(
    feed: &Arc<Feed>,
    bound: &Arc<Bound>,
    shared: &Arc<Shared>,
    mut starter: S,
    stop: &mut watch::Receiver<bool>,
    mut report: impl FnMut(Notice),
) -> io::Result<()> {
    let mut feed_changes = feed.subscribe();
    let mut bound_changes = bound.subscribe();
    let (signals, mut received) = mpsc::unbounded_channel::<(Which, u64, Signal)>();
    let mut input = Part::<S::Input>::new();
    let mut hook = Part::<S::Hook>::new();
    // However the supervisor ends, it no longer wants Fn.
    let _unwant = Unwant(&shared.function_key);
    loop {
        feed_changes.borrow_and_update();
        bound_changes.borrow_and_update();
        let now = Instant::now();
        let want = wanted(feed, bound);
        // Fn is observed while the sink is wanted; the hook needs no more.
        shared.function_key.want(Reader::SpecialKeys, want.input);
        if !want.hook {
            if hook.handle.is_some() {
                shared.hook_gone();
            }
            hook.retire();
        }
        if !want.input {
            if input.handle.is_some() {
                shared.sink_gone();
            }
            input.retire();
        }
        if want.input && input.due(now) {
            input.generation += 1;
            let generation = input.generation;
            shared.sink_started();
            let publish = {
                let (shared, feed, bound, signals) = (
                    Arc::clone(shared),
                    Arc::clone(feed),
                    Arc::clone(bound),
                    signals.clone(),
                );
                Box::new(move |event: Event<Device>| match event {
                    Event::Ended => {
                        let _ = signals.send((Which::Input, generation, Signal::Ended(None)));
                    }
                    other => sink_event(&shared, &feed, &bound, other),
                })
            };
            let opened = {
                let signals = signals.clone();
                Box::new(move |result| {
                    let _ = signals.send((Which::Input, generation, Signal::Opened(result)));
                })
            };
            match starter.input(publish, opened) {
                Ok(handle) => input.handle = Some(handle),
                Err(code) => {
                    shared.sink_gone();
                    input.lost(Notice::InputFailed(code), now, &mut report);
                }
            }
        }
        if want.hook && hook.due(now) {
            hook.generation += 1;
            let generation = hook.generation;
            let decide: Decide = {
                let (shared, feed, bound) =
                    (Arc::clone(shared), Arc::clone(feed), Arc::clone(bound));
                Box::new(move |edge| hook_edge(&shared, &feed, &bound, edge))
            };
            let opened = {
                let signals = signals.clone();
                Box::new(move |result| {
                    let _ = signals.send((Which::Hook, generation, Signal::Opened(result)));
                })
            };
            let ended = {
                let signals = signals.clone();
                Box::new(move |code| {
                    let _ = signals.send((Which::Hook, generation, Signal::Ended(code)));
                })
            };
            match starter.hook(decide, opened, ended) {
                Ok((handle, reinstall)) => {
                    hook.handle = Some(handle);
                    shared.hook_installed(reinstall);
                }
                Err(code) => hook.lost(Notice::HookFailed(code), now, &mut report),
            }
        }
        let deadline = [
            (want.input && input.handle.is_none())
                .then_some(input.retry)
                .flatten(),
            (want.hook && hook.handle.is_none())
                .then_some(hook.retry)
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .min();
        tokio::select! {
            biased;
            () = stopped(stop) => {
                shared.hook_gone();
                shared.sink_gone();
                return Ok(());
            }
            signal = received.recv() => {
                let Some((which, generation, signal)) = signal else { return Ok(()) };
                let now = Instant::now();
                match (which, signal) {
                    (Which::Input, signal) if generation == input.generation => match signal {
                        Signal::Opened(Ok(())) => {
                            input.last = None;
                        }
                        Signal::Opened(Err(code)) => {
                            shared.sink_gone();
                            input.lost(Notice::InputFailed(code), now, &mut report);
                        }
                        Signal::Ended(_) => {
                            shared.sink_gone();
                            input.lost(Notice::InputEnded, now, &mut report);
                        }
                    },
                    (Which::Hook, signal) if generation == hook.generation => match signal {
                        Signal::Opened(Ok(())) => {
                            hook.last = None;
                            shared.hook_active.store(true, Release);
                        }
                        Signal::Opened(Err(code)) => {
                            shared.hook_gone();
                            hook.lost(Notice::HookFailed(code), now, &mut report);
                        }
                        Signal::Ended(code) => {
                            shared.hook_gone();
                            let notice = code.map_or(Notice::HookEnded, Notice::HookFailed);
                            hook.lost(notice, now, &mut report);
                        }
                    },
                    // A part that was replaced has nothing more to say.
                    _ => (),
                }
            }
            changed = feed_changes.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            changed = bound_changes.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            () = async {
                match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => (),
        }
    }
}

#[cfg(test)]
mod tests;
