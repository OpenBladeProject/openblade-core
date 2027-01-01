//! The display registration's callback slot and the readers against fakes. No
//! Windows function is called.
use std::thread;

use windows_sys::Win32::System::Power::POWERBROADCAST_SETTING;

use super::*;

/// Records the registered callback; answers with `registered` and
/// `unregistered`.
#[derive(Clone)]
struct Fake {
    callback: Arc<Mutex<Option<(Callback, usize)>>>,
    registered: Result<(), u32>,
    unregistered: u32,
}

impl Fake {
    fn new(registered: Result<(), u32>, unregistered: u32) -> Self {
        Self {
            callback: Arc::default(),
            registered,
            unregistered,
        }
    }

    /// Windows calling back on its own thread with `setting`.
    fn call(&self, kind: u32, setting: Setting) -> thread::JoinHandle<u32> {
        let (callback, context) = self
            .callback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expect("registered");
        // SAFETY: the callback with the context it was registered with, and
        // a setting buffer that lives for the call.
        thread::spawn(move || unsafe { callback(context as *const c_void, kind, setting.as_ptr()) })
    }
}

impl Notifications for Fake {
    fn register(&self, callback: Callback, context: *mut c_void) -> Result<*mut c_void, u32> {
        self.registered?;
        *self.callback.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((callback, context as usize));
        Ok(ptr::dangling_mut())
    }

    fn unregister(&self, _handle: *mut c_void) -> u32 {
        self.unregistered
    }
}

/// A `POWERBROADCAST_SETTING` for `guid` carrying `data`, as Windows lays it
/// out: the header, then the data. Owned, and sendable to another thread.
struct Setting(Box<[u8]>);

impl Setting {
    fn new(guid: GUID, length: u32, data: &[u8]) -> Self {
        let header = size_of::<POWERBROADCAST_SETTING>() - 1;
        let mut bytes = vec![0u8; header + data.len().max(4)];
        bytes[..4].copy_from_slice(&guid.data1.to_le_bytes());
        bytes[4..6].copy_from_slice(&guid.data2.to_le_bytes());
        bytes[6..8].copy_from_slice(&guid.data3.to_le_bytes());
        bytes[8..16].copy_from_slice(&guid.data4);
        bytes[16..20].copy_from_slice(&length.to_le_bytes());
        bytes[20..20 + data.len()].copy_from_slice(data);
        Self(bytes.into_boxed_slice())
    }

    fn display(value: u32) -> Self {
        Self::new(SESSION_DISPLAY_STATUS, 4, &value.to_le_bytes())
    }

    fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr().cast()
    }
}

// SAFETY: plain bytes.
unsafe impl Send for Setting {}

fn read(setting: &Setting) -> Option<bool> {
    // SAFETY: a header and data laid out as Windows does.
    unsafe { read_display(setting.as_ptr()) }
}

#[test]
fn the_layout_matches_windows() {
    // 16-byte GUID, then DataLength, then Data.
    assert_eq!(std::mem::offset_of!(POWERBROADCAST_SETTING, DataLength), 16);
    assert_eq!(std::mem::offset_of!(POWERBROADCAST_SETTING, Data), 20);
}

// Managed: SessionDisplayState_MapsOffOnAndDimmed and _IgnoresUnknownValues.
#[test]
fn the_display_state_is_read_from_the_session_display_setting() {
    assert_eq!(read(&Setting::display(0)), Some(false));
    assert_eq!(read(&Setting::display(1)), Some(true));
    assert_eq!(read(&Setting::display(2)), Some(true));
    assert_eq!(read(&Setting::display(3)), None);
    assert_eq!(read(&Setting::display(u32::MAX)), None);
    // Another setting is not this one, and neither is a short payload.
    let other = GUID::from_u128(0x6FE69556_704A_47A0_8F24_C28D936FDA47);
    assert_eq!(read(&Setting::new(other, 4, &0u32.to_le_bytes())), None);
    assert_eq!(
        read(&Setting::new(SESSION_DISPLAY_STATUS, 3, &[0, 0, 0])),
        None
    );
    // SAFETY: a null setting is the documented empty input.
    assert_eq!(unsafe { read_display(ptr::null()) }, None);
}

/// Records what a registration delivers.
#[derive(Default)]
struct Seen {
    states: Mutex<Vec<bool>>,
    failed: Mutex<Option<u32>>,
}

impl Seen {
    fn states(&self) -> Vec<bool> {
        self.states.lock().unwrap().clone()
    }
}

impl Sink for Seen {
    fn display(&self, on: bool) {
        self.states.lock().unwrap().push(on);
    }

    fn unregistration_failed(&self, code: u32) {
        *self.failed.lock().unwrap() = Some(code);
    }
}

#[test]
fn a_callback_delivers_the_display_state_while_registered_and_not_after() {
    let sink = Arc::new(Seen::default());
    let fake = Fake::new(Ok(()), 0);
    let registration = Registration::register(fake.clone(), sink.clone()).unwrap();
    assert_eq!(
        fake.call(POWER_SETTING_CHANGE, Setting::display(0))
            .join()
            .unwrap(),
        0
    );
    assert_eq!(sink.states(), [false]);
    // Another kind of notification is not a setting change.
    fake.call(0x7, Setting::display(1)).join().unwrap();
    assert_eq!(sink.states(), [false]);
    fake.call(POWER_SETTING_CHANGE, Setting::display(1))
        .join()
        .unwrap();
    assert_eq!(sink.states(), [false, true]);
    drop(registration);
    assert_eq!(Arc::strong_count(&sink), 1, "the slot gave the sink back");
    assert_eq!(*sink.failed.lock().unwrap(), None);
    // A late callback reaches the kept slot, finds it empty, and changes
    // nothing.
    assert_eq!(
        fake.call(POWER_SETTING_CHANGE, Setting::display(0))
            .join()
            .unwrap(),
        0
    );
    assert_eq!(sink.states(), [false, true]);
}

#[test]
fn a_refused_registration_releases_the_sink_and_a_failed_unregistration_keeps_it() {
    let sink = Arc::new(Seen::default());
    assert_eq!(
        Registration::register(Fake::new(Err(5), 0), sink.clone()).err(),
        Some(5)
    );
    assert_eq!(Arc::strong_count(&sink), 1);
    // Windows may still call back after a failed unregistration, and the
    // callback still reaches the sink.
    let fake = Fake::new(Ok(()), 5);
    drop(Registration::register(fake.clone(), sink.clone()).unwrap());
    assert_eq!(*sink.failed.lock().unwrap(), Some(5));
    assert_eq!(Arc::strong_count(&sink), 2);
    fake.call(POWER_SETTING_CHANGE, Setting::display(0))
        .join()
        .unwrap();
    assert_eq!(sink.states(), [false]);
}

#[test]
fn the_session_display_is_unknown_until_its_first_notification() {
    assert_eq!(
        SessionDisplay::register(Fake::new(Err(5), 0)).err(),
        Some(5)
    );
    let fake = Fake::new(Ok(()), 0);
    let display = SessionDisplay::register(fake.clone()).unwrap();
    assert_eq!(display.on(), None);
    for (value, expected) in [
        // Not a display state: still unknown.
        (3, None),
        (2, Some(true)),
        (0, Some(false)),
        (3, Some(false)),
        (1, Some(true)),
    ] {
        fake.call(POWER_SETTING_CHANGE, Setting::display(value))
            .join()
            .unwrap();
        assert_eq!(display.on(), expected, "{value}");
    }
}
