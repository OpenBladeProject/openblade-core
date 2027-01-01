//! The legacy service's two COM interfaces as VSSrv 2.6.5.0's embedded type
//! library declares them (managed `ILegacySettings` and
//! `ILegacyThxSettings`), one owned interface reference, and managed
//! `LegacyThxAudioNativeAdapter`: its construction's order of checks,
//! activations and `Init` calls, its calls, and `Dispose`'s order.
//!
//! Nothing here calls Windows: an [`Activator`] supplies the registration
//! and service checks, the apartment and `CoCreateInstance`, so tests drive
//! the sequence, the interface calls and the release order over scripted
//! objects. [`Pinned`] is the production activator: the server checks over
//! a host's registry and service reads, and a [`Runtime`]'s two COM calls,
//! which are all the Windows backend supplies.
#![allow(unsafe_code)]

use super::server::{
    self, ComRegistry, INVALID_OPERATION, SERVER, SETTINGS_CLASS, SETTINGS_INTERFACE, Services,
    THX_CLASS, THX_INTERFACE, guid,
};
use super::{
    Native, NativeState, hresult, parse_boolean, parse_output_device, validate_mutation_result,
};
use crate::driver_trust::paths;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    marker::PhantomData,
};

/// `CLSCTX_LOCAL_SERVER | CLSCTX_NO_CUSTOM_MARSHAL | CLSCTX_DISABLE_AAA`:
/// local server only, no custom `IMarshal`, no activate-as-activator.
pub(crate) const ACTIVATION_CONTEXT: u32 = 0x4 | 0x1000 | 0x8000;
/// `GetOutputDevice`'s fixed array width.
const OUTPUT_DEVICE: usize = 80;
/// The fixed notification buffer of a THX setter.
const NOTIFICATION: usize = 4096;
/// What managed `Marshal.GetObjectForIUnknown` raises for a successful
/// activation that returned no object.
const NO_OBJECT: &str = "ArgumentNullException";

pub(crate) type Raw = *mut c_void;
/// A vtable slot this adapter never calls, kept so later offsets match.
pub(crate) type Slot = *const c_void;

#[repr(C)]
pub(crate) struct UnknownVtable {
    pub(crate) query_interface: Slot,
    pub(crate) add_ref: Slot,
    pub(crate) release: unsafe extern "system" fn(Raw) -> u32,
}

/// `ILegacySettings`, through `GetOutputDevice` (slot 13).
#[repr(C)]
pub(crate) struct SettingsVtable {
    pub(crate) unknown: UnknownVtable,
    pub(crate) init: unsafe extern "system" fn(Raw, u32) -> i32,
    /// `GetProcessingState` through `SetOutputDeviceParams`.
    pub(crate) unused: [Slot; 9],
    pub(crate) get_output_device: unsafe extern "system" fn(Raw, *mut u16) -> i32,
}

/// `ILegacyThxSettings`, through `GetListeningMode` (slot 13).
#[repr(C)]
pub(crate) struct ThxVtable {
    pub(crate) unknown: UnknownVtable,
    pub(crate) init: unsafe extern "system" fn(Raw, u32) -> i32,
    pub(crate) get_spatial_processing_state: unsafe extern "system" fn(Raw, *mut i32) -> i32,
    pub(crate) set_spatial_processing_state:
        unsafe extern "system" fn(Raw, *const c_char, i32, *mut u64, *mut u8) -> i32,
    /// `GetProcessingMode` through `ResetCurrentModeEQGains`.
    pub(crate) unused: [Slot; 7],
    pub(crate) get_listening_mode: unsafe extern "system" fn(Raw, *mut i32) -> i32,
}

/// One owned reference to a live interface with vtable `T`; never null.
pub(crate) struct Com<T> {
    raw: Raw,
    marker: PhantomData<*const T>,
}

impl<T> Com<T> {
    /// Own `raw`, or `None` for a null pointer, which owns nothing.
    ///
    /// # Safety
    ///
    /// A non-null `raw` is one reference the caller gives up to a live
    /// interface whose vtable has the layout `T`.
    pub(crate) unsafe fn adopt(raw: Raw) -> Option<Self> {
        // `then`, not `then_some`: a wrapper built for a null pointer would
        // release through it when dropped.
        (!raw.is_null()).then(|| Self {
            raw,
            marker: PhantomData,
        })
    }

    fn table(&self) -> &T {
        // SAFETY: `adopt` admits only a live interface of the layout `T`,
        // which this reference keeps alive.
        unsafe { &**self.raw.cast::<*const T>() }
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // SAFETY: every interface begins with IUnknown, and this is the one
        // reference this wrapper owns.
        unsafe { ((**self.raw.cast::<*const UnknownVtable>()).release)(self.raw) };
    }
}

/// Managed `CoInitializeEx(0, 0)`: `COINIT_MULTITHREADED`.
pub(crate) const MULTITHREADED: u32 = 0;

/// What managed construction asks of Windows.
///
/// # Safety
///
/// `create_instance` returns either a null pointer or one reference the
/// caller then owns to a live instance of `interface`.
pub(crate) unsafe trait Activator {
    /// This thread's apartment, left when dropped.
    type Apartment;
    /// Managed `CheckRegistration`.
    fn verify_registration(&self) -> Result<(), &'static str>;
    /// Managed `RequireRunningService`: the service's process ID.
    fn running_service(&self) -> Result<u32, &'static str>;
    /// `CoInitializeEx` with `concurrency`.
    fn enter_apartment(&mut self, concurrency: u32) -> Result<Self::Apartment, &'static str>;
    /// `CoCreateInstance`: its HRESULT and the pointer it wrote.
    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw);
}

/// The two COM calls of construction, which only Windows supplies.
///
/// # Safety
///
/// As [`Activator::create_instance`].
pub(crate) unsafe trait Runtime {
    /// This thread's apartment, left when dropped.
    type Apartment;
    /// `CoInitializeEx` with `concurrency`.
    fn enter_apartment(&mut self, concurrency: u32) -> Result<Self::Apartment, &'static str>;
    /// `CoCreateInstance`: its HRESULT and the pointer it wrote.
    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw);
}

/// The production activator: managed's checks of the pinned server in
/// `system` over `host`, and `runtime`'s COM calls.
pub(crate) struct Pinned<H, R> {
    host: H,
    runtime: R,
    system: String,
    server: String,
}

impl<H, R> Pinned<H, R> {
    pub(crate) fn new(host: H, runtime: R, system: String) -> Self {
        let server = paths::combine(&system, SERVER);
        Self {
            host,
            runtime,
            system,
            server,
        }
    }

    /// The server's path, which the caller pins before construction.
    pub(crate) fn server(&self) -> &str {
        &self.server
    }
}

// SAFETY: the `Runtime` contract.
unsafe impl<H: ComRegistry + Services, R: Runtime> Activator for Pinned<H, R> {
    type Apartment = R::Apartment;

    fn verify_registration(&self) -> Result<(), &'static str> {
        server::verify_registration(&self.host, &self.system)
    }

    fn running_service(&self) -> Result<u32, &'static str> {
        server::running_service(&self.host, &self.host, &self.server)
    }

    fn enter_apartment(&mut self, concurrency: u32) -> Result<R::Apartment, &'static str> {
        self.runtime.enter_apartment(concurrency)
    }

    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw) {
        self.runtime.create_instance(class, context, interface)
    }
}

/// The connected interfaces. `thx` drops first, as managed `Dispose`
/// releases it first.
struct Interfaces {
    thx: Com<ThxVtable>,
    settings: Com<SettingsVtable>,
}

/// Managed `LegacyThxAudioNativeAdapter` once constructed. Fields drop in
/// managed `Dispose`'s order: both interfaces, the apartment, then the
/// server pin `P`.
pub(crate) struct Adapter<A: Activator, P> {
    interfaces: Interfaces,
    _apartment: A::Apartment,
    _activator: A,
    _server_pin: P,
    originator: CString,
}

impl<A: Activator, P> Adapter<A, P> {
    /// Managed construction after the platform check and the server pin,
    /// with the setter's `originator`. A fault releases whatever was
    /// activated, then leaves the apartment, then drops the pin.
    pub(crate) fn connect(
        mut activator: A,
        server_pin: P,
        originator: CString,
        process_id: u32,
    ) -> Result<Self, &'static str> {
        let (apartment, interfaces) = construct(&mut activator, process_id)?;
        Ok(Self {
            interfaces,
            _apartment: apartment,
            _activator: activator,
            _server_pin: server_pin,
            originator,
        })
    }
}

impl<A: Activator, P> Native for Adapter<A, P> {
    fn read(&mut self) -> Result<NativeState, &'static str> {
        self.interfaces.read()
    }

    fn set_spatial(&mut self, enabled: bool) -> Result<(), &'static str> {
        self.interfaces.set_spatial(&self.originator, enabled)
    }
}

/// Managed construction's checks and COM calls: the registration, the
/// apartment, the running service, then each activation and `Init` between
/// rechecks of the registration and the service's process. A fault
/// releases whatever was activated before it leaves the apartment.
fn construct<A: Activator>(
    activator: &mut A,
    process_id: u32,
) -> Result<(A::Apartment, Interfaces), &'static str> {
    activator.verify_registration()?;
    let apartment = activator.enter_apartment(MULTITHREADED)?;
    let service = activator.running_service()?;
    let settings = activate::<SettingsVtable>(activator, SETTINGS_CLASS, SETTINGS_INTERFACE)?;
    recheck(activator, service)?;
    // SAFETY: a live interface of the reviewed layout.
    hresult::check(unsafe { (settings.table().init)(settings.raw, process_id) })?;
    // COM can still race a service exit: recheck immediately before the
    // second activation.
    recheck(activator, service)?;
    let thx = activate::<ThxVtable>(activator, THX_CLASS, THX_INTERFACE)?;
    recheck(activator, service)?;
    // SAFETY: as above.
    hresult::check(unsafe { (thx.table().init)(thx.raw, process_id) })?;
    Ok((apartment, Interfaces { thx, settings }))
}

fn recheck(activator: &impl Activator, service: u32) -> Result<(), &'static str> {
    activator.verify_registration()?;
    if activator.running_service()? != service {
        return Err(INVALID_OPERATION);
    }
    Ok(())
}

/// Managed `Activate`: the HRESULT first, owning a returned object at once
/// so a failed call that still returned one releases it.
fn activate<T>(
    activator: &mut impl Activator,
    class: &str,
    interface: &str,
) -> Result<Com<T>, &'static str> {
    let (status, raw) = activator.create_instance(guid(class), ACTIVATION_CONTEXT, guid(interface));
    // SAFETY: the `Activator` contract; `T` is the reviewed layout of
    // `interface`.
    let owned = unsafe { Com::adopt(raw) };
    hresult::check(status)?;
    owned.ok_or(NO_OBJECT)
}

impl Interfaces {
    /// Managed `Read`.
    fn read(&self) -> Result<NativeState, &'static str> {
        let mut output = [0u16; OUTPUT_DEVICE];
        let mut spatial = 0;
        let mut headphones = 0;
        // SAFETY: live interfaces of the reviewed layout; each output is
        // writable for its declared width.
        unsafe {
            hresult::check((self.settings.table().get_output_device)(
                self.settings.raw,
                output.as_mut_ptr(),
            ))?;
            hresult::check((self.thx.table().get_spatial_processing_state)(
                self.thx.raw,
                &mut spatial,
            ))?;
            hresult::check((self.thx.table().get_listening_mode)(
                self.thx.raw,
                &mut headphones,
            ))?;
        }
        Ok(NativeState {
            output_device_id: parse_output_device(&output)?,
            spatial_enabled: parse_boolean(spatial)?,
            listening_mode_is_headphones: parse_boolean(headphones)?,
        })
    }

    /// Managed `SetSpatial`: the switch as an int32 BOOL, with this
    /// adapter's originator and a notification buffer of the fixed width.
    fn set_spatial(&self, originator: &CStr, enabled: bool) -> Result<(), &'static str> {
        let mut notification = vec![0u8; NOTIFICATION];
        let mut size = 0u64;
        // SAFETY: a live interface of the reviewed layout, a terminated ANSI
        // originator and a notification buffer of the fixed width.
        let result = unsafe {
            (self.thx.table().set_spatial_processing_state)(
                self.thx.raw,
                originator.as_ptr(),
                i32::from(enabled),
                &mut size,
                notification.as_mut_ptr(),
            )
        };
        validate_mutation_result(result, size)
    }
}

#[cfg(test)]
mod tests;
