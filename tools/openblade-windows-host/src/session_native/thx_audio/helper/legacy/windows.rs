//! The legacy backend over Windows: managed `LegacyThxAudioNativeAdapter`
//! (the pinned VSSrv local server's two COM interfaces) and the exact
//! default output read.
//!
//! The adapter activates COM only inside the helper process, only for a
//! request admitted for an exact legacy model, and never in development:
//! tests drive [`super::Command`] through a scripted backend and
//! [`super::com`] over scripted objects. Its interface pointers are raw, so
//! it is neither `Send` nor `Sync`: it stays on the thread that initialized
//! its apartment, which managed checks at runtime.
#![allow(unsafe_code)]

use super::super::super::{
    admission::{Profile, windows::Service},
    wire::Endpoint,
};
use super::com::{self, Activator, Interfaces, Raw};
use super::output::{DefaultOutput, Devnodes, exact_default_output};
use super::server::{
    self, ComRegistry, INVALID_OPERATION, SERVER, SERVICE, ServiceStatus, Services,
};
use super::{Backend, Native, NativeState, hresult};
use crate::driver_trust::{
    package::{Machine as _, Registry},
    paths,
    windows::Machine,
};
use openblade_platform_windows::default_render_output;
use std::{
    ffi::CString,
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

/// Managed `MaximumPropertyBytes`.
const MAXIMUM_PROPERTY: usize = 65_536;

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

/// Managed `LegacyThxAudioNativeAdapter`. Fields drop in managed
/// `Dispose`'s order: both interfaces, the apartment, then the server pin.
pub(crate) struct Adapter {
    interfaces: Interfaces,
    _activator: WindowsActivator,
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

/// The server checks, apartment and activation of [`com::connect`] for
/// the pinned server in System32.
struct WindowsActivator {
    system: String,
    server: String,
    apartment: Option<Apartment>,
}

// SAFETY: `CoCreateInstance` writes null or one reference to the requested
// interface, which the caller owns.
unsafe impl Activator for WindowsActivator {
    fn verify_registration(&self) -> Result<(), &'static str> {
        server::verify_registration(&Host, &self.system)
    }

    fn running_service(&self) -> Result<u32, &'static str> {
        server::running_service(&Host, &Host, &self.server)
    }

    fn enter_apartment(&mut self) -> Result<(), &'static str> {
        self.apartment = Some(Apartment::enter()?);
        Ok(())
    }

    fn create_instance(&mut self, class: u128, context: u32, interface: u128) -> (i32, Raw) {
        let mut raw = null_mut();
        // SAFETY: valid class and interface IDs; the output is writable.
        let status = unsafe {
            CoCreateInstance(
                &GUID::from_u128(class),
                null_mut(),
                context,
                &GUID::from_u128(interface),
                &mut raw,
            )
        };
        (status, raw)
    }
}

impl Adapter {
    /// Managed construction: the platform, the server pin, then
    /// [`com::connect`]. A fault leaves the apartment and the pin after
    /// releasing any interface.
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
        let originator = CString::new(format!("OpenBlade-{:032x}", originator_nonce()?))
            .map_err(|_| "ArgumentException")?;
        let mut activator = WindowsActivator {
            system,
            server,
            apartment: None,
        };
        let interfaces = com::connect(&mut activator, std::process::id())?;
        Ok(Self {
            interfaces,
            _activator: activator,
            _server_pin: pin,
            originator,
        })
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
        self.interfaces.read()
    }

    fn set_spatial(&mut self, enabled: bool) -> Result<(), &'static str> {
        self.interfaces.set_spatial(&self.originator, enabled)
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
