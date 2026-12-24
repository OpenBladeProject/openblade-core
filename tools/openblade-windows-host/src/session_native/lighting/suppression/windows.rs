//! The Windows sources of the suppression role: the user's idle time
//! (managed `WindowsUserIdleTimeSource`) and the session display state
//! (managed `WindowsSessionDisplayStateSource`). Both belong to the signed-in
//! user's session, which is why this role runs in the Agent and not in the
//! Service (AGENTS.md architecture rule 2).
//!
//! The display notification comes from the System32 powrprof.dll at run time,
//! through the shared loader, as the session power relay's registration does,
//! and follows its lifetime rules: Windows holds a callback context that is
//! never freed, the context holds the feed only while registered, a
//! successful unregistration empties it, and once a registration succeeds the
//! library is never released.
#![allow(unsafe_code)]
use std::{
    cell::Cell,
    ffi::c_void,
    io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use openblade_platform_windows::agent_diagnostics::{
    Event, LightingSuppressionNotice as Notice, record,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_MOD_NOT_FOUND, ERROR_PROC_NOT_FOUND},
        System::{
            Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING},
            SystemInformation::GetTickCount64,
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK,
        },
    },
    core::GUID,
};

use super::{feed::Feed, policy::classify_display};
use crate::session_native::powrprof::{Function, Library};

/// Managed `Environment.TickCount64` truncated to the 32 bits
/// `GetLastInputInfo` reports: the time since the last input, across the
/// 49.7-day wrap of the counter.
pub(super) fn elapsed(now_tick: u32, last_input_tick: u32) -> Duration {
    Duration::from_millis(u64::from(now_tick.wrapping_sub(last_input_tick)))
}

/// The time since the user's last input in this session (managed
/// `GetIdleTime`). A failure carries the Win32 error.
pub(super) fn idle_time() -> io::Result<Duration> {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `input` is an owned LASTINPUTINFO with its size set.
    if unsafe { GetLastInputInfo(&mut input) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTickCount64 takes no arguments and has no preconditions.
    let now = unsafe { GetTickCount64() } as u32;
    Ok(elapsed(now, input.dwTime))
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

/// What Windows holds as the callback context: the feed while registered.
type Slot = Mutex<Option<Arc<Feed>>>;

/// One display notification registration, released on drop.
pub(super) struct Registration<N: Notifications = System> {
    notifications: N,
    handle: *mut c_void,
    slot: &'static Slot,
}

impl Registration {
    /// Register `feed` for display state changes, or the Win32 error.
    pub(super) fn register(feed: Arc<Feed>) -> Result<Self, u32> {
        Self::with(System::load()?, feed)
    }
}

impl<N: Notifications> Registration<N> {
    pub(super) fn with(notifications: N, feed: Arc<Feed>) -> Result<Self, u32> {
        let slot = Box::into_raw(Box::new(Mutex::new(Some(feed))));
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
        if code != 0 {
            record(Event::LightingSuppression(
                Notice::DisplayUnregistrationFailed(code),
            ));
            return;
        }
        let feed = self
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(feed);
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
    classify_display(value)
}

unsafe extern "system" fn callback(
    context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    // SAFETY: the context is a slot `with` gave Windows, which is never freed.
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
        let feed = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(feed) = feed {
            feed.display(on);
        }
    }));
    0
}

#[cfg(test)]
mod tests;
