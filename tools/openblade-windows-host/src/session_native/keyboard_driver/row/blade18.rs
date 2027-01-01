//! The RZ09-0484's own Fn in the driver worker (managed
//! `SynapseFnLayerInputState` as `WindowsReactiveKeyboardSource` feeds and
//! reads it for the driver): the Razer driver hands the row its strokes, and
//! Fn comes from the report-4 collection of the same laptop's keyboard.
//!
//! - **Sink thread** (`observe`). It owns the domain `FnSource`: exact
//!   collection binding, ambiguity, report length, lost packets, arrival,
//!   removal and session changes. Every packet first applies the Agent's
//!   pending Fn resets, then the row's admission by the last pushed status.
//! - **Stroke reads** (`read`). They run on every stroke, so they take no
//!   lock and allocate nothing. The source publishes one word, whose serial
//!   moves on with every change, and the bound collection beside it. A read
//!   admits the word only while the leased status admits the row, the
//!   session is the console's and the collection is still this model's, and
//!   only if neither the word nor the Agent's resets moved meanwhile.
//!
//! A read those checks refuse forgets that Fn, as managed's does, so it takes
//! another report to know it again. A lapsed lease alone does not: managed
//! has none, and every report since is still observed here.
use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicU32, AtomicU64, Ordering::SeqCst},
};

use openblade_domain::default_fn_layer::{
    catalog::{self, Profile},
    fn_source::{Collection, Device as Keyboard, FnSource},
};
use openblade_platform_windows::reactive_input::{Event, Hid, Reset};

use super::observer::Lease;

const KNOWN: u64 = 1;
const PRESSED: u64 = 1 << 1;
/// The word's serial starts here.
const SERIAL: u64 = 1 << 2;

const fn pressed(word: u64) -> Option<bool> {
    if word & KNOWN == 0 {
        None
    } else {
        Some(word & PRESSED != 0)
    }
}

/// The model's keyboard: its product ID and its report's exact length.
pub(crate) fn profile() -> Option<&'static Profile> {
    catalog::find(Some("RZ09-0484"))
}

/// What a stroke read checks beside the status, each without waiting.
pub(crate) struct Place {
    /// This process's session is the local console's (managed
    /// `IsLocalInputSession`).
    pub(crate) local: Box<dyn Fn() -> bool + Send + Sync>,
    /// The collection is still the expected model's keyboard (managed
    /// `TryResolveInputDevice(collection) == expected`).
    pub(crate) expected: Box<dyn Fn(Collection) -> bool + Send + Sync>,
}

/// What only the sink's thread changes.
struct Source {
    source: FnSource,
    serial: u64,
}

pub(crate) struct Blade18Fn {
    profile: Option<&'static Profile>,
    lease: Lease,
    place: Place,
    source: Mutex<Source>,
    /// The Agent's resets the source has applied (managed
    /// `blade18ResetRequested`, as a count).
    applied: AtomicU32,
    /// The published Fn: `KNOWN`, `PRESSED` and the serial. A read may clear
    /// a word it refused; only the sink's thread writes a new one.
    word: AtomicU64,
    /// The collection the word's Fn came from, stored before it.
    collection: AtomicU64,
}

impl Blade18Fn {
    pub(crate) fn new(lease: Lease, place: Place) -> Self {
        Self {
            profile: profile(),
            lease,
            place,
            source: Mutex::new(Source {
                source: FnSource::default(),
                serial: 0,
            }),
            applied: AtomicU32::new(0),
            word: AtomicU64::new(0),
            collection: AtomicU64::new(0),
        }
    }

    /// Only the sink's thread takes it, and the stop once (`gone`).
    fn source(&self) -> MutexGuard<'_, Source> {
        self.source.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes the source's Fn as a new observation.
    fn publish(&self, source: &mut Source, collection: Collection) {
        source.serial = source.serial.wrapping_add(SERIAL);
        // No reader may pair the new collection with the word before it.
        self.word.store(source.serial, SeqCst);
        if let Some(held) = source.source.read() {
            self.collection.store(collection, SeqCst);
            source.serial = source.serial.wrapping_add(SERIAL);
            let held = if held { PRESSED } else { 0 };
            self.word.store(source.serial | KNOWN | held, SeqCst);
        }
    }

    /// Managed `ReadBlade18Admission`, before every packet: the Agent's
    /// pending resets, then whether its last status admits the row, which
    /// the reset count read after it covers. Without it Fn is unknown.
    fn admit(&self, source: &mut Source) -> bool {
        let admitted = self.lease.last().is_some_and(|status| status.host_row);
        let resets = self.lease.resets();
        if self.applied.load(SeqCst) != resets {
            source.source.reset();
            self.publish(source, 0);
            // Readable again only once the word before the reset is gone.
            self.applied.store(resets, SeqCst);
        }
        if !admitted {
            source.source.invalidate();
            self.publish(source, 0);
        }
        admitted
    }

    /// One event of the sink's subscription that names every profiled
    /// laptop keyboard, on the sink's thread.
    pub(crate) fn observe(&self, event: &Event<&'static Profile>) {
        let mut guard = self.source();
        let source = &mut *guard;
        match event {
            Event::Key(_) => {
                self.admit(source);
            }
            Event::Hid(hid) => {
                let admitted = self.admit(source);
                self.report(source, hid, admitted);
            }
            Event::Reset(Reset::PacketFailed) => {
                source.source.invalidate();
                self.publish(source, 0);
            }
            // The handles and the held keys may no longer mean what they did.
            Event::Reset(Reset::DeviceChanged | Reset::Session) => {
                source.source.reset();
                self.publish(source, 0);
            }
            Event::Ended => {}
        }
    }

    /// Managed `ProcessHid` for a profiled keyboard's collection.
    fn report(&self, source: &mut Source, hid: &Hid<&'static Profile>, admitted: bool) {
        let keyboard = Keyboard::classify(self.profile, Some(hid.device.usb_product_id));
        let report = hid.report.bytes();
        if keyboard
            .profile
            .is_some_and(|profile| !profile.accepts_report_length(report.len()))
        {
            if source.source.is_bound_collection(hid.handle) {
                source.source.invalidate();
                self.publish(source, 0);
            }
            return;
        }
        // A report of another kind leaves the source as it was: it must not
        // publish again a Fn that a read has refused since.
        let mut before = source.source;
        before.invalidate_knowledge();
        let mut after = before;
        after.observe(keyboard, hid.handle, report, admitted);
        if after != before {
            source.source = after;
            self.publish(source, hid.handle);
        }
    }

    /// The Agent reset its Fn input and no packet has applied it yet.
    pub(crate) fn reset_requested(&self) -> bool {
        self.lease.resets() != self.applied.load(SeqCst)
    }

    /// Fn as last published, without checking its place.
    pub(crate) fn snapshot(&self) -> Option<bool> {
        pressed(self.word.load(SeqCst))
    }

    #[cfg(test)]
    pub(crate) fn bound(&self) -> Collection {
        self.collection.load(SeqCst)
    }

    /// Managed `ReadAdmitted`: Fn for one stroke.
    pub(crate) fn read(&self) -> Option<bool> {
        let word = self.word.load(SeqCst);
        let held = pressed(word)?;
        let collection = self.collection.load(SeqCst);
        let status = self.lease.current()?;
        if !(status.host_row && (self.place.local)() && (self.place.expected)(collection)) {
            // Only the observation just checked: a newer one stands.
            let forgotten = word & !(KNOWN | PRESSED);
            let _ = self.word.compare_exchange(word, forgotten, SeqCst, SeqCst);
            return None;
        }
        (!self.reset_requested() && self.word.load(SeqCst) == word).then_some(held)
    }

    /// The subscription is being left: nothing reports Fn any more.
    pub(crate) fn gone(&self) {
        let mut source = self.source();
        source.source.reset();
        self.publish(&mut source, 0);
    }
}
