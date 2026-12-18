//! The legacy backend over Windows: managed `LegacyThxAudioNativeAdapter`
//! (the pinned VSSrv local server's two COM interfaces) and the exact
//! default output read.
//!
//! The adapter activates COM only inside the helper process, only for a
//! request admitted for an exact legacy model, and never in development:
//! tests drive [`super::Command`] through a scripted backend. Its interface
//! pointers are raw, so it is neither `Send` nor `Sync`: it stays on the
//! thread that initialized its apartment, which managed checks at runtime.
#![allow(unsafe_code)]

use super::super::super::{
    admission::{Profile, windows::Service},
    wire::Endpoint,
};
use super::output::{DefaultOutput, Devnodes, exact_default_output};
use super::server::{
    self, ComRegistry, INVALID_OPERATION, SERVER, SERVICE, SETTINGS_CLASS, SETTINGS_INTERFACE,
    ServiceStatus, Services, THX_CLASS, THX_INTERFACE,
};
use super::{Backend, Native, NativeState, hresult, parse_boolean, parse_output_device};
use crate::driver_trust::{
    package::{Machine as _, Registry},
    paths,
    windows::Machine,
};
use openblade_platform_windows::default_render_output;
use std::{
    ffi::{CString, c_char, c_void},
    fs::{File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_Get_DevNode_PropertyW, CM_Get_Parent, CM_Locate_DevNodeW, CR_SUCCESS,
            },
            Properties::DEVPKEY_Device_HardwareIds,
        },
        Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        Storage::FileSystem::FILE_SHARE_READ,
        System::{
            Com::{COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW,
            },
            Services::SERVICE_QUERY_STATUS,
        },
        UI::Shell::FOLDERID_System,
    },
    core::GUID,
};

/// Local server only, no custom `IMarshal`, no activate-as-activator.
const ACTIVATION_CONTEXT: u32 = 0x4 | 0x1000 | 0x8000;
/// `GetOutputDevice`'s fixed array width.
const OUTPUT_DEVICE: usize = 80;
/// The fixed notification buffer of a THX setter.
const NOTIFICATION: usize = 4096;
/// Managed `MaximumPropertyBytes`.
const MAXIMUM_PROPERTY: usize = 65_536;

type Raw = *mut c_void;
/// A vtable slot this adapter never calls, kept so later offsets match.
type Slot = *const c_void;

#[repr(C)]
struct UnknownVtable {
    query_interface: Slot,
    add_ref: Slot,
    release: unsafe extern "system" fn(Raw) -> u32,
}

/// `ILegacySettings` from VSSrv 2.6.5.0's embedded type library, through
/// `GetOutputDevice`.
#[repr(C)]
struct SettingsVtable {
    unknown: UnknownVtable,
    init: unsafe extern "system" fn(Raw, u32) -> i32,
    /// `GetProcessingState` through `SetOutputDeviceParams`.
    unused: [Slot; 9],
    get_output_device: unsafe extern "system" fn(Raw, *mut u16) -> i32,
}

/// `ILegacyThxSettings` from the same type library, through
/// `GetListeningMode`.
#[repr(C)]
struct ThxVtable {
    unknown: UnknownVtable,
    init: unsafe extern "system" fn(Raw, u32) -> i32,
    get_spatial_processing_state: unsafe extern "system" fn(Raw, *mut i32) -> i32,
    set_spatial_processing_state:
        unsafe extern "system" fn(Raw, *const c_char, i32, *mut u64, *mut u8) -> i32,
    /// `GetProcessingMode` through `ResetCurrentModeEQGains`.
    unused: [Slot; 7],
    get_listening_mode: unsafe extern "system" fn(Raw, *mut i32) -> i32,
}

/// One owned reference to an interface with vtable `T`.
struct Com<T> {
    raw: Raw,
    marker: std::marker::PhantomData<*const T>,
}

impl<T> Com<T> {
    fn table(&self) -> &T {
        // SAFETY: a live interface pointer begins with its vtable pointer.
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

/// This thread's multithreaded apartment, left on drop by this thread.
struct Apartment(std::marker::PhantomData<*const ()>);

impl Apartment {
    fn enter() -> Result<Self, &'static str> {
        // SAFETY: no reserved pointer; balanced by drop on success.
        hresult::check(unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) })?;
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful CoInitializeEx.
        unsafe { CoUninitialize() };
    }
}

fn guid(text: &str) -> GUID {
    GUID::from_u128(server::guid(text))
}

fn activate<T>(class: &str, interface: &str) -> Result<Com<T>, &'static str> {
    let mut raw = null_mut();
    // SAFETY: fixed reviewed class and interface IDs; the output owns one
    // reference.
    let status = unsafe {
        CoCreateInstance(
            &guid(class),
            null_mut(),
            ACTIVATION_CONTEXT,
            &guid(interface),
            &mut raw,
        )
    };
    // Own a returned object at once, so a failed call that returned one
    // releases it.
    let owned = (!raw.is_null()).then_some(Com {
        raw,
        marker: std::marker::PhantomData,
    });
    hresult::check(status)?;
    owned.ok_or("NullReferenceException")
}

/// Managed `LegacyThxAudioNativeAdapter`. Fields drop in managed
/// `Dispose`'s order: both interfaces, the apartment, then the server pin.
pub(crate) struct Adapter {
    thx: Option<Com<ThxVtable>>,
    settings: Option<Com<SettingsVtable>>,
    apartment: Option<Apartment>,
    _server_pin: File,
    originator: CString,
}

/// The registry, service manager and process reads of the server checks.
struct Host;

fn registry_fault(error: &io::Error) -> &'static str {
    if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        "SecurityException"
    } else {
        "IOException"
    }
}

impl ComRegistry for Host {
    fn user_key_exists(&self, path: &str) -> Result<bool, &'static str> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut key: HKEY = null_mut();
        // SAFETY: the path is terminated and the output is writable.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut key,
            )
        };
        match status {
            ERROR_SUCCESS => {
                // SAFETY: the key was opened above.
                unsafe { RegCloseKey(key) };
                Ok(true)
            }
            ERROR_FILE_NOT_FOUND => Ok(false),
            error => Err(registry_fault(&io::Error::from_raw_os_error(error as i32))),
        }
    }

    fn machine(&self, path: &str, name: &str) -> Result<Registry, &'static str> {
        Machine
            .registry(path, name)
            .map_err(|error| registry_fault(&error))
    }
}

impl Services for Host {
    fn status(&self) -> Result<ServiceStatus, &'static str> {
        let manager = Service::manager().map_err(|_| INVALID_OPERATION)?;
        let service = manager
            .open(SERVICE, SERVICE_QUERY_STATUS)
            .ok()
            .flatten()
            .ok_or(INVALID_OPERATION)?;
        let status = service.process().map_err(|_| INVALID_OPERATION)?;
        Ok(ServiceStatus {
            state: status.dwCurrentState,
            kind: status.dwServiceType,
            process_id: status.dwProcessId,
        })
    }

    fn process_image(&self, process_id: u32) -> Option<String> {
        super::super::super::admission::windows::image_of(process_id)
    }
}

impl Adapter {
    /// Managed construction: the server pin and registration, the
    /// apartment, the running service, then each activation and `Init`
    /// between rechecks of the registration and the service's process.
    fn connect() -> Result<Self, &'static str> {
        if !cfg!(target_pointer_width = "64") {
            return Err("PlatformNotSupportedException");
        }
        let system = crate::service_install_identity::known_folder(&FOLDERID_System)
            .map_err(|_| "IOException")?
            .into_os_string()
            .into_string()
            .map_err(|_| "IOException")?;
        let server = paths::combine(&system, SERVER);
        let pin = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&server)
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => "FileNotFoundException",
                io::ErrorKind::PermissionDenied => "UnauthorizedAccessException",
                _ => "IOException",
            })?;
        let mut adapter = Self {
            thx: None,
            settings: None,
            apartment: None,
            _server_pin: pin,
            originator: CString::new(format!("OpenBlade-{:032x}", originator_nonce()?))
                .map_err(|_| "ArgumentException")?,
        };
        let process = std::process::id();
        server::verify_registration(&Host, &system)?;
        adapter.apartment = Some(Apartment::enter()?);
        let service = server::running_service(&Host, &Host, &server)?;
        let recheck = || -> Result<(), &'static str> {
            server::verify_registration(&Host, &system)?;
            if server::running_service(&Host, &Host, &server)? != service {
                return Err(INVALID_OPERATION);
            }
            Ok(())
        };
        let settings = adapter
            .settings
            .insert(activate(SETTINGS_CLASS, SETTINGS_INTERFACE)?);
        recheck()?;
        // SAFETY: a live interface of the reviewed layout.
        hresult::check(unsafe { (settings.table().init)(settings.raw, process) })?;
        // COM can still race a service exit: recheck immediately before the
        // second activation.
        recheck()?;
        let thx = adapter.thx.insert(activate(THX_CLASS, THX_INTERFACE)?);
        recheck()?;
        // SAFETY: as above.
        hresult::check(unsafe { (thx.table().init)(thx.raw, process) })?;
        Ok(adapter)
    }

    fn interfaces(&self) -> (&Com<SettingsVtable>, &Com<ThxVtable>) {
        match (&self.settings, &self.thx) {
            (Some(settings), Some(thx)) => (settings, thx),
            _ => unreachable!("a connected adapter holds both interfaces"),
        }
    }
}

/// Managed `Guid.NewGuid`'s randomness for the setter's originator.
fn originator_nonce() -> Result<u128, &'static str> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 16];
    // SAFETY: the buffer is writable for its length.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err("CryptographicException");
    }
    Ok(u128::from_le_bytes(bytes))
}

impl Native for Adapter {
    fn read(&mut self) -> Result<NativeState, &'static str> {
        let (settings, thx) = self.interfaces();
        let mut output = [0u16; OUTPUT_DEVICE];
        let mut spatial = 0;
        let mut headphones = 0;
        // SAFETY: live interfaces of the reviewed layout; each output is
        // writable for its declared width.
        unsafe {
            hresult::check((settings.table().get_output_device)(
                settings.raw,
                output.as_mut_ptr(),
            ))?;
            hresult::check((thx.table().get_spatial_processing_state)(
                thx.raw,
                &mut spatial,
            ))?;
            hresult::check((thx.table().get_listening_mode)(thx.raw, &mut headphones))?;
        }
        Ok(NativeState {
            output_device_id: parse_output_device(&output)?,
            spatial_enabled: parse_boolean(spatial)?,
            listening_mode_is_headphones: parse_boolean(headphones)?,
        })
    }

    fn set_spatial(&mut self, enabled: bool) -> Result<(), &'static str> {
        let (_, thx) = self.interfaces();
        let mut notification = vec![0u8; NOTIFICATION];
        let mut size = 0u64;
        // SAFETY: a live interface of the reviewed layout, a terminated ANSI
        // originator and a notification buffer of the fixed width.
        let result = unsafe {
            (thx.table().set_spatial_processing_state)(
                thx.raw,
                self.originator.as_ptr(),
                i32::from(enabled),
                &mut size,
                notification.as_mut_ptr(),
            )
        };
        super::validate_mutation_result(result, size)
    }
}

/// The configuration manager over the present device tree.
struct Configuration;

impl Devnodes for Configuration {
    fn locate(&self, instance_id: &str) -> Option<u32> {
        let instance: Vec<u16> = instance_id.encode_utf16().chain([0]).collect();
        let mut node = 0;
        // SAFETY: the instance ID is terminated and the output is writable.
        (unsafe { CM_Locate_DevNodeW(&mut node, instance.as_ptr(), 0) } == CR_SUCCESS)
            .then_some(node)
    }

    fn parent(&self, node: u32) -> Option<u32> {
        let mut parent = 0;
        // SAFETY: the output is writable.
        (unsafe { CM_Get_Parent(&mut parent, node, 0) } == CR_SUCCESS).then_some(parent)
    }

    fn hardware_ids(&self, node: u32) -> Result<(u32, Vec<u8>), u32> {
        let mut buffer = vec![0u8; MAXIMUM_PROPERTY];
        let mut length = buffer.len() as u32;
        let mut kind = 0;
        // SAFETY: the buffer has the advertised capacity.
        let status = unsafe {
            CM_Get_DevNode_PropertyW(
                node,
                &DEVPKEY_Device_HardwareIds,
                &mut kind,
                buffer.as_mut_ptr(),
                &mut length,
                0,
            )
        };
        if status != CR_SUCCESS {
            return Err(status);
        }
        // A length past the buffer is malformed, as managed's parser
        // rejects it: an empty value fails the same check.
        buffer.truncate(if length as usize <= MAXIMUM_PROPERTY {
            length as usize
        } else {
            0
        });
        Ok((kind, buffer))
    }
}

/// The production legacy backend of the helper process.
pub(crate) struct WindowsBackend;

impl Backend for WindowsBackend {
    type Native = Adapter;

    fn connect(&mut self) -> Result<Adapter, &'static str> {
        Adapter::connect()
    }

    fn default_output(
        &mut self,
        profile: &'static Profile,
        endpoint: Endpoint,
    ) -> Result<Option<String>, &'static str> {
        let output = default_render_output::read().map(|output| DefaultOutput {
            id: output.id,
            form_factor: output.form_factor,
        });
        exact_default_output(output, profile, endpoint, &Configuration)
    }
}
