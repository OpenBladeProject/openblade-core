//! The session display state of the signed-in user's session (managed
//! `WindowsSessionDisplayStateSource`), which the lighting suppression role
//! follows and the Razer-driver supervisor and worker read. Windows does not
//! deliver it to session 0, so only the Agent image registers for it.
//!
//! The notification comes from the System32 powrprof.dll at run time, through
//! the shared loader, as the session power relay's registration does, and
//! follows its lifetime rules: Windows holds a callback context that is never
//! freed, the context holds the sink only while registered, a successful
//! unregistration empties it, and once a registration succeeds the library is
//! never released.
#![allow(unsafe_code)]
use std::{
    cell::Cell,
    ffi::c_void,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{Arc, Mutex, PoisonError},
};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_MOD_NOT_FOUND, ERROR_PROC_NOT_FOUND},
        System::Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING},
        UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK,
    },
    core::GUID,
};

use super::powrprof::{Function, Library};

/// What a registration reports to, on Windows' callback thread.
pub(super) trait Sink: Send + Sync {
    /// The display is on or dimmed, or off.
    fn display(&self, on: bool);
    /// Windows refused to unregister, with the Win32 error: this sink stays
    /// referenced and may still be called.
    fn unregistration_failed(&self, code: u32);
}

/// `GUID_SESSION_DISPLAY_STATUS`. Windows does not deliver it to a service in
/// session 0, so the Agent registers for it.
const SESSION_DISPLAY_STATUS: GUID = GUID::from_u128(0x2B84C20E_AD23_4DDF_93DB_05FFBD7EFCA5);

/// The Windows callback signature.
type Callback = unsafe extern "system" fn(*const c_void, u32, *const c_void) -> u32;
type Register = unsafe extern "system" fn(*const GUID, u32, *mut c_void, *mut *mut c_void) -> u32;
type Unregister = unsafe extern "system" fn(*mut c_void) -> u32;

/// Display notification registration, behind a port. Production is `System`;
/// tests script it and never reach Windows.
pub(super) trait Notifications {
    /// Register `callback` with `context`: the handle, or the Win32 error.
    fn register(&self, callback: Callback, context: *mut c_void) -> Result<*mut c_void, u32>;
    /// Unregister `handle`: zero, or the Win32 error.
    fn unregister(&self, handle: *mut c_void) -> u32;
}

/// `PowerSettingRegisterNotification` and its unregistration, held with the
/// library that exports them.
pub(super) struct System {
    register: Register,
    unregister: Unregister,
    /// Released on drop only while no registration has succeeded.
    library: Cell<Option<Library>>,
}

impl System {
    /// Resolve both functions, or the Win32 error that names what is missing.
    pub(super) fn load() -> Result<Self, u32> {
        let library = Library::load().ok_or(ERROR_MOD_NOT_FOUND)?;
        let (Some(register), Some(unregister)) = (
            library.function(b"PowerSettingRegisterNotification\0"),
            library.function(b"PowerSettingUnregisterNotification\0"),
        ) else {
            return Err(ERROR_PROC_NOT_FOUND);
        };
        // SAFETY: both exports have exactly these documented signatures, and
        // the library that holds them is kept with them.
        let (register, unregister) = unsafe {
            (
                mem::transmute::<Function, Register>(register),
                mem::transmute::<Function, Unregister>(unregister),
            )
        };
        Ok(Self {
            register,
            unregister,
            library: Cell::new(Some(library)),
        })
    }
}

impl Notifications for System {
    fn register(&self, callback: Callback, context: *mut c_void) -> Result<*mut c_void, u32> {
        let recipient = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(callback),
            Context: context,
        };
        let mut handle = ptr::null_mut();
        // SAFETY: the GUID and `recipient` are valid for the call and
        // `handle` is owned.
        let code = unsafe {
            (self.register)(
                &SESSION_DISPLAY_STATUS,
                DEVICE_NOTIFY_CALLBACK,
                (&raw const recipient).cast_mut().cast(),
                &mut handle,
            )
        };
        if code != 0 {
            return Err(code);
        }
        // Windows may call back into powrprof from now on, even after a
        // failed unregistration, so the module stays loaded for the process.
        mem::forget(self.library.take());
        Ok(handle)
    }

    fn unregister(&self, handle: *mut c_void) -> u32 {
        // SAFETY: the handle came from a successful registration.
        unsafe { (self.unregister)(handle) }
    }
}

/// What Windows holds as the callback context: the sink while registered.
type Slot = Mutex<Option<Arc<dyn Sink>>>;

/// One display notification registration, released on drop.
pub(super) struct Registration<N: Notifications> {
    notifications: N,
    handle: *mut c_void,
    slot: &'static Slot,
}

impl<N: Notifications> Registration<N> {
    /// Register `sink` for display state changes, or the Win32 error.
    pub(super) fn register(notifications: N, sink: Arc<dyn Sink>) -> Result<Self, u32> {
        let slot: *mut Slot = Box::into_raw(Box::new(Mutex::new(Some(sink))));
        match notifications.register(callback, slot.cast()) {
            Ok(handle) => Ok(Self {
                notifications,
                handle,
                // SAFETY: Windows now holds the slot, which is never freed.
                slot: unsafe { &*slot },
            }),
            Err(code) => {
                // SAFETY: Windows refused the registration and holds no slot.
                drop(unsafe { Box::from_raw(slot) });
                Err(code)
            }
        }
    }
}

impl<N: Notifications> Drop for Registration<N> {
    fn drop(&mut self) {
        let code = self.notifications.unregister(self.handle);
        let sink = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if code == 0 { slot.take() } else { slot.clone() }
        };
        if let (Some(sink), true) = (sink, code != 0) {
            sink.unregistration_failed(code);
        }
    }
}

/// The latest state a registration delivered.
#[derive(Default)]
struct Latest(Mutex<Option<bool>>);

impl Latest {
    fn get(&self) -> Option<bool> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sink for Latest {
    fn display(&self, on: bool) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(on);
    }

    /// Only a process about to end drops its `SessionDisplay`.
    fn unregistration_failed(&self, _code: u32) {}
}

/// The session display state, read when it is needed (managed
/// `NativeSubscription` without a publisher).
pub(super) struct SessionDisplay<N: Notifications = System> {
    latest: Arc<Latest>,
    _registration: Registration<N>,
}

impl<N: Notifications> SessionDisplay<N> {
    /// Registers with Windows, or the Win32 error.
    pub(super) fn register(notifications: N) -> Result<Self, u32> {
        let latest = Arc::<Latest>::default();
        Ok(Self {
            _registration: Registration::register(notifications, latest.clone())?,
            latest,
        })
    }

    /// Managed `DisplayOn`: `None` until Windows delivers the first state,
    /// which is neither on nor off.
    pub(super) fn on(&self) -> Option<bool> {
        self.latest.get()
    }
}

/// `PBT_POWERSETTINGCHANGE`.
const POWER_SETTING_CHANGE: u32 = 0x8013;

/// `GUID` implements no equality in windows-sys.
fn same_guid(left: &GUID, right: &GUID) -> bool {
    (left.data1, left.data2, left.data3, left.data4)
        == (right.data1, right.data2, right.data3, right.data4)
}

/// The display state a notification carries (managed `TryReadPowerSettingDword`
/// and `ClassifyDisplayOn`): the setting must be the session display status
/// and carry a DWORD that names a display state.
///
/// # Safety
/// `setting` is null or a `POWERBROADCAST_SETTING` followed by its
/// `DataLength` bytes, as Windows passes it to a notification callback.
unsafe fn read_display(setting: *const c_void) -> Option<bool> {
    let setting = setting.cast::<POWERBROADCAST_SETTING>();
    if setting.is_null() {
        return None;
    }
    // SAFETY: by the caller's contract the header is readable; it may be
    // unaligned, so read the fields by value.
    let (guid, length) = unsafe {
        (
            (&raw const (*setting).PowerSetting).read_unaligned(),
            (&raw const (*setting).DataLength).read_unaligned(),
        )
    };
    if !same_guid(&guid, &SESSION_DISPLAY_STATUS) || length < 4 {
        return None;
    }
    // SAFETY: `length` bytes of data follow the header.
    let value = unsafe { (&raw const (*setting).Data).cast::<u32>().read_unaligned() };
    classify(value)
}

/// Managed `ClassifyDisplayOn` over a `GUID_SESSION_DISPLAY_STATUS` value:
/// off, on or dimmed; anything else is not a display state.
fn classify(value: u32) -> Option<bool> {
    match value {
        0 => Some(false),
        1 | 2 => Some(true),
        _ => None,
    }
}

unsafe extern "system" fn callback(
    context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    // SAFETY: the context is a slot `register` gave Windows, which is never freed.
    let slot = unsafe { &*context.cast::<Slot>() };
    // Never unwind into Windows.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if kind != POWER_SETTING_CHANGE {
            return;
        }
        // SAFETY: Windows passes a `POWERBROADCAST_SETTING` for this kind.
        let Some(on) = (unsafe { read_display(setting) }) else {
            return;
        };
        let sink = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(sink) = sink {
            sink.display(on);
        }
    }));
    0
}

#[cfg(test)]
mod tests;
