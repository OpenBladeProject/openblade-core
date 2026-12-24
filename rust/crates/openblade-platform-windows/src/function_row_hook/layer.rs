//! The shared Synapse default Fn layer inside the function-row hook.
//!
//! Managed runs `ProcessBlade18KeyboardInput` in its one low-level keyboard
//! hook, before `FunctionRowKeyboardHookProcessor`, and decides from three
//! inputs that live on its message thread: the verified model's layer
//! admission, the Fn snapshot of the keyboard's report-4 collection and a
//! fresh exclusive-keyboard check. Here the hook thread owns the per-key latch
//! (`openblade_domain::default_fn_layer::keyboard`) and the hook-health
//! correlation; the rest reaches it without a lock:
//! - the host publishes the admission as one expiring atomic word
//!   ([`LayerObservation`], beside the row's own word);
//! - the shared Raw Input sink's subscriber ([`LayerFeed`]) owns the Fn source
//!   (`fn_source`), publishes whether Fn is held as one atomic, and queues
//!   each keyboard packet and every cancellation for the hook thread, which
//!   drains them between messages;
//! - the exclusive-keyboard check runs in the callback only for an edge that
//!   could be swallowed, as managed's does, over a bounded device list and a
//!   cached ancestry. Whether the session is local is read from an atomic
//!   the subscriber refreshes, because that query may wait on another
//!   process.
//!
//! A full queue loses knowledge, never an edge's suppression: the hook passes
//! every latched press through and cancels the queued actions.
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
        mpsc::{Receiver, SyncSender, TrySendError},
    },
    time::Instant,
};

use openblade_domain::default_fn_layer::{
    Key,
    catalog::{self, PROFILES, Profile},
    fn_source::{Collection, Device, FnSource},
    health::HookHealth,
    keyboard::Keyboard,
};

use super::Shared;

/// How many Raw Input observations may wait for the hook thread.
pub(super) const INPUTS: usize = 64;

/// `RAWKEYBOARD.Flags`: `RI_KEY_BREAK` and `RI_KEY_E0`.
const RI_KEY_BREAK: u16 = 0x01;
const RI_KEY_E0: u16 = 0x02;

/// The layer's admission, from one verified, fresh status.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LayerObservation {
    /// The verified model's exact profile (managed `ReadDefaultFnLayerProfile`).
    pub profile: Option<&'static Profile>,
    /// Managed `ReadBlade18Admission`: the status admits the layer
    /// (`IsBlade18FnInputAdmitted`) and, on a model whose function row Driver
    /// mode owns, confirmed Driver mode hands Fn to the host.
    pub admitted: bool,
    /// The effective function-row backend is the Windows hook, so the layer
    /// may take Fn+F1-F12 (managed `AllowsBlade18DefaultFunctionRow`).
    pub windows_hook: bool,
    /// The Agent can act on Fn+P, Fn+R and Fn+T now. A shortcut this build
    /// cannot perform passes through, as an F-row key the row cannot perform
    /// does: swallowing it would leave the user with neither.
    pub performance: bool,
    pub refresh_rate: bool,
    pub touchpad: bool,
}

const PROFILE_BITS: u64 = 0xFF;
const ADMITTED: u64 = 1 << 8;
const WINDOWS_HOOK: u64 = 1 << 9;
const PERFORMANCE: u64 = 1 << 10;
const REFRESH_RATE: u64 = 1 << 11;
const TOUCHPAD: u64 = 1 << 12;
const _: () = assert!(PROFILES.len() < PROFILE_BITS as usize);
const _: () = assert!(TOUCHPAD < 1 << super::OBSERVATION_BITS);

/// Whether both are the same laptop's profile. The USB product decides: two
/// products share the model number RZ09-0238.
fn same_laptop(left: &Profile, right: &Profile) -> bool {
    left.usb_product_id == right.usb_product_id
}

impl LayerObservation {
    fn index(profile: &Profile) -> u64 {
        PROFILES
            .iter()
            .position(|candidate| same_laptop(candidate, profile))
            .map_or(0, |index| index as u64 + 1)
    }

    /// The observation as the low bits of the expiring word.
    pub(super) fn pack(self) -> u64 {
        let flag = |set: bool, bit: u64| if set { bit } else { 0 };
        self.profile.map_or(0, Self::index)
            | flag(self.admitted, ADMITTED)
            | flag(self.windows_hook, WINDOWS_HOOK)
            | flag(self.performance, PERFORMANCE)
            | flag(self.refresh_rate, REFRESH_RATE)
            | flag(self.touchpad, TOUCHPAD)
    }

    pub(super) fn unpack(bits: u64) -> Self {
        let index = (bits & PROFILE_BITS) as usize;
        Self {
            profile: index.checked_sub(1).and_then(|index| PROFILES.get(index)),
            admitted: bits & ADMITTED != 0,
            windows_hook: bits & WINDOWS_HOOK != 0,
            performance: bits & PERFORMANCE != 0,
            refresh_rate: bits & REFRESH_RATE != 0,
            touchpad: bits & TOUCHPAD != 0,
        }
    }

    /// An admitted layer of a profiled model.
    pub(super) fn active(self) -> Option<&'static Profile> {
        self.profile.filter(|_| self.admitted)
    }
}

/// What the Raw Input subscriber tells the hook thread.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LayerInput {
    /// One keyboard packet: its key, edge and `GetMessageTime`, and the
    /// profile whose laptop keyboard sent it, if any.
    Key {
        key: Key,
        down: bool,
        time: u32,
        keyboard: Option<&'static Profile>,
    },
    /// Managed `CancelBlade18Input`: the Fn source became ambiguous, a packet
    /// was lost or the subscription ended.
    Cancel,
    /// Managed `CancelBlade18InputForTopology`: a device arrived or left.
    PassThroughAll,
}

/// The layer's cross-thread state, part of the hook's shared state.
#[derive(Default)]
pub(super) struct LayerShared {
    /// Managed `SynapseFnLayerInputState.FunctionHeld`, as the subscriber
    /// last published it.
    pub(super) function_held: AtomicBool,
    /// The input session is local, as the subscriber last read it.
    pub(super) local_session: AtomicBool,
    /// Managed `ResetFunctionPInput`: each reset moves this on; the
    /// subscriber resets its Fn source and the hook cancels its actions.
    pub(super) resets: AtomicU32,
    /// An observation did not fit in the queue.
    pub(super) overflowed: AtomicBool,
}

/// Feeds the hook from the shared Raw Input sink, on the sink's worker
/// thread. Owns the Fn source, as managed's message thread does.
pub struct LayerFeed {
    shared: Arc<Shared>,
    sender: SyncSender<LayerInput>,
    source: Mutex<Source>,
    /// The interface paths of the profiled collections seen, in order.
    paths: Mutex<Vec<Box<str>>>,
}

struct Source {
    fn_source: FnSource,
    resets_seen: u32,
}

impl LayerFeed {
    pub(super) fn new(shared: Arc<Shared>, sender: SyncSender<LayerInput>) -> Self {
        let resets_seen = shared.layer.resets.load(SeqCst);
        Self {
            shared,
            sender,
            source: Mutex::new(Source {
                fn_source: FnSource::default(),
                resets_seen,
            }),
            paths: Mutex::default(),
        }
    }

    fn send(&self, input: LayerInput) {
        match self.sender.try_send(input) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.shared.layer.overflowed.store(true, SeqCst),
            // The hook run ended: nothing reads the layer any more.
            Err(TrySendError::Disconnected(_)) => return,
        }
        self.shared.notify();
    }

    /// The source, after the admission's pending reset and its own
    /// admission (managed `ReadBlade18Admission` on every packet).
    fn source(&self, admitted: bool) -> std::sync::MutexGuard<'_, Source> {
        let mut source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        let resets = self.shared.layer.resets.load(SeqCst);
        if resets != source.resets_seen {
            source.resets_seen = resets;
            source.fn_source.reset();
        }
        if !admitted {
            source.fn_source.invalidate();
        }
        source
    }

    fn publish(&self, source: &Source) {
        self.shared
            .layer
            .function_held
            .store(source.fn_source.function_held(), SeqCst);
    }

    fn observation(&self) -> super::LayerObservation {
        self.shared.admission.read_layer(Instant::now())
    }

    /// Whether the input session is local, read off the hook thread.
    pub fn set_local_session(&self, local: bool) {
        self.shared.layer.local_session.store(local, SeqCst);
    }

    /// One keyboard packet of any named keyboard: `RAWKEYBOARD.MakeCode`,
    /// `Flags` and `GetMessageTime`. `keyboard` is the profile whose laptop
    /// keyboard has this product ID, if any.
    pub fn key(&self, make_code: u16, flags: u16, time: u32, keyboard: Option<&'static Profile>) {
        let admitted = self.observation().admitted;
        let source = self.source(admitted);
        self.publish(&source);
        drop(source);
        self.send(LayerInput::Key {
            key: Key::new(make_code, flags & RI_KEY_E0 != 0),
            down: flags & RI_KEY_BREAK == 0,
            time,
            keyboard,
        });
    }

    /// One report of a profiled keyboard's collection (managed `ProcessHid`
    /// for an `OwnsRazerKeyReport` device).
    pub fn report(&self, keyboard: &'static Profile, collection: Collection, report: &[u8]) {
        let observation = self.observation();
        let mut source = self.source(observation.admitted);
        let device = Device::classify(observation.profile, Some(keyboard.usb_product_id));
        let bound = source.fn_source.is_bound_collection(collection);
        let mut cancel = false;
        if device
            .profile
            .is_some_and(|profile| !profile.accepts_report_length(report.len()))
        {
            if bound {
                source.fn_source.invalidate();
                cancel = true;
            }
        } else {
            source
                .fn_source
                .observe(device, collection, report, observation.admitted);
            cancel = source.fn_source.is_ambiguous();
        }
        self.publish(&source);
        drop(source);
        if cancel {
            self.send(LayerInput::Cancel);
        }
    }

    /// Managed `InvalidateBlade18Packet`: a packet failed and may have hidden
    /// an Fn transition. Also the end of the subscription.
    pub fn packet_failed(&self) {
        let mut source = self.source(false);
        source.fn_source.invalidate();
        self.publish(&source);
        drop(source);
        self.send(LayerInput::Cancel);
    }

    /// Managed `WM_INPUT_DEVICE_CHANGE`: `ResetFunctionPInput` and
    /// `CancelBlade18InputForTopology`. A session change counts the same.
    pub fn device_changed(&self) {
        let mut source = self.source(false);
        source.fn_source.reset();
        self.publish(&source);
        drop(source);
        self.send(LayerInput::PassThroughAll);
    }
}

/// The hook thread's side of the layer.
pub(super) struct LayerHook {
    pub(super) keyboard: Keyboard,
    pub(super) health: HookHealth,
    /// Managed `GetAsyncKeyState` of a virtual key, read on the hook thread:
    /// whether a down repeats a press Windows already holds. A swallowed down
    /// never sets it, so the latch keeps a consumed press's repeats paired.
    pub(super) key_down: KeyState,
    /// The message time of the hook's latest install. A Raw Input packet
    /// stamped no later was typed before that hook existed, so it cannot
    /// show that the hook was removed.
    pub(super) installed_at: u32,
    /// Managed `blade18ConfirmedPresses`: one bit per key whose press was
    /// delivered and whose release is still owed to the executor.
    pub(super) confirmed: u32,
    /// The confirmed presses whose delivery holds output until its release:
    /// the F-row actions. A navigation key or a shortcut holds nothing.
    pub(super) holding: u32,
    pub(super) resets_seen: u32,
    pub(super) inputs: Receiver<LayerInput>,
    /// The fresh exclusive-keyboard check for this profile, given whether
    /// the session is local (managed `HasExclusiveDefaultFnLayerKeyboard`).
    pub(super) exclusive: Exclusive,
    /// The run admits Fn+F1-F12 for the layer: its startup proved function-row
    /// ownership for the Windows hook.
    pub(super) owns_function_row: bool,
    /// The hook may have been removed: install it again.
    pub(super) reinstall: bool,
}

impl LayerHook {
    pub(super) fn new(
        inputs: Receiver<LayerInput>,
        exclusive: Exclusive,
        key_down: KeyState,
        owns_function_row: bool,
        resets_seen: u32,
    ) -> Self {
        Self {
            keyboard: Keyboard::default(),
            health: HookHealth::default(),
            key_down,
            installed_at: 0,
            confirmed: 0,
            holding: 0,
            resets_seen,
            inputs,
            exclusive,
            owns_function_row,
            reinstall: false,
        }
    }

    /// A layer with no feed and no topology evidence, which swallows nothing.
    #[cfg(test)]
    pub(super) fn idle() -> Self {
        Self::new(
            std::sync::mpsc::sync_channel(0).1,
            refuse_exclusive(),
            no_key_down(),
            false,
            0,
        )
    }
}

/// Whether Windows holds a virtual key down (managed `GetAsyncKeyState`).
pub type KeyState = Box<dyn FnMut(u32) -> bool + Send>;

/// No key reads down, so tests read no real keyboard state.
#[cfg(test)]
pub(super) fn no_key_down() -> KeyState {
    Box::new(|_| false)
}

/// The exclusive-keyboard check: profile and local session.
pub type Exclusive = Box<dyn FnMut(&'static Profile, bool) -> bool + Send>;

/// No topology evidence: nothing is ever swallowed.
pub(super) fn refuse_exclusive() -> Exclusive {
    Box::new(|_, _| false)
}

/// The laptop keyboard of `profile` sent this packet.
pub(super) fn same_profile(keyboard: Option<&'static Profile>, profile: &Profile) -> bool {
    keyboard.is_some_and(|keyboard| same_laptop(keyboard, profile))
}

/// The profile whose laptop keyboard has this device path's product ID.
#[must_use]
pub fn keyboard_profile(path: &str) -> Option<&'static Profile> {
    catalog::read_razer_product_id(path)
        .and_then(|product| catalog::find_by_usb_product_id(product.as_str()))
}

/// How many profiled keyboard collections one feed tells apart. A further
/// one has no collection, which binds no Fn.
const COLLECTIONS: usize = 32;

/// A Raw Input device as the layer names it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LayerDevice {
    /// The profile whose laptop keyboard has this device's product ID.
    pub keyboard: Option<&'static Profile>,
    /// The device's collection, zero for none.
    pub collection: Collection,
}

impl LayerFeed {
    /// The Raw Input sink's `classify`. Every device is named, so every
    /// keyboard packet reaches the hook-health check and every arrival or
    /// removal the latch, as managed's `WM_INPUT_DEVICE_CHANGE` does.
    pub fn classify(&self, path: &str) -> LayerDevice {
        let keyboard = keyboard_profile(path);
        LayerDevice {
            keyboard,
            collection: keyboard.map_or(0, |_| self.collection(path)),
        }
    }

    /// The collection of a profiled keyboard's interface path: one per path,
    /// up to [`COLLECTIONS`], then none.
    pub(super) fn collection(&self, path: &str) -> Collection {
        let mut paths = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        let index = paths.iter().position(|known| **known == *path);
        index
            .or_else(|| {
                (paths.len() < COLLECTIONS).then(|| {
                    paths.push(path.into());
                    paths.len() - 1
                })
            })
            .map_or(0, |index| index as Collection + 1)
    }

    #[cfg(feature = "default-fn-layer")]
    /// The Raw Input sink's `publish`. `local_session` reads whether the
    /// input session is local, after a session or device change.
    pub fn event(
        &self,
        event: crate::reactive_input::Event<LayerDevice>,
        local_session: impl FnOnce() -> bool,
    ) {
        use crate::reactive_input::{Event, Reset};
        match event {
            Event::Key(key) => self.key(
                key.make_code,
                key.flags,
                key.message_time,
                key.device.keyboard,
            ),
            Event::Hid(hid) => {
                if let Some(keyboard) = hid.device.keyboard {
                    self.report(keyboard, hid.device.collection, hid.report.bytes());
                }
            }
            Event::Reset(Reset::PacketFailed) | Event::Ended => self.packet_failed(),
            Event::Reset(Reset::DeviceChanged | Reset::Session) => {
                self.set_local_session(local_session());
                self.device_changed();
            }
        }
    }
}
