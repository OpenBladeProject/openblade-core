//! The Windows side of the NVML gate: the package reads and trust checks of
//! `driver_trust::windows`, the display adapters' driver stores from D3DKMT,
//! a stamp and directory listing over the file system, and the loader
//! calls. Only `load` and `free` change the process.

use super::{Machine, Stamp};
use crate::driver_trust::{
    MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER, Reject,
    package::{Machine as _, Registry},
    paths::MAXIMUM_PATH,
    windows::{self as trust, HeldFile},
};
use openblade_domain::ordinal_case::ends_with_ordinal_ignoring_case;
use std::{
    ffi::c_void,
    io,
    mem::{offset_of, size_of},
    os::windows::fs::MetadataExt,
    ptr::null_mut,
};
use windows_sys::{
    Wdk::Graphics::Direct3D::{
        D3DDDI_QUERYREGISTRY_DRIVERSTOREPATH, D3DDDI_QUERYREGISTRY_INFO,
        D3DDDI_QUERYREGISTRY_STATUS_SUCCESS, D3DKMT_ADAPTERINFO, D3DKMT_CLOSEADAPTER,
        D3DKMT_ENUMADAPTERS2, D3DKMT_QUERY_DEVICE_IDS, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter,
        D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, KMTQAITYPE_PHYSICALADAPTERDEVICEIDS,
        KMTQAITYPE_QUERYREGISTRY, KMTQUERYADAPTERINFOTYPE,
    },
    Win32::{
        Foundation::{ERROR_MOD_NOT_FOUND, FreeLibrary, HMODULE},
        System::LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
            LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
    },
};

/// The most directory entries a package listing reads.
const MAXIMUM_ENTRIES: usize = 16_384;
/// `GetModuleFileNameW`'s buffer, in UTF-16 units.
const MODULE_PATH: usize = 32_768;
/// The most adapters an enumeration reads.
const MAXIMUM_ADAPTERS: u32 = 256;
/// A driver store path's bound, in UTF-16 units with its terminator. The
/// gate refuses any longer path (`paths::MAXIMUM_PATH`), so a store that
/// does not fit reports `BUFFER_OVERFLOW` and is refused here instead. One
/// fixed-size query keeps the call to the shape observed on this host;
/// sizing it from a header-only query first would add a second call whose
/// overflow reply has never been exercised.
const STORE_PATH: usize = MAXIMUM_PATH + 1;
/// The PCI vendor ID of NVIDIA's display adapters.
const NVIDIA_VENDOR: u32 = 0x10DE;

/// The production reads and loader calls.
pub(super) struct Windows;

/// An NTSTATUS failure of `call`.
fn status(call: &str, status: i32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{call} failed (0x{:08X}).",
            status as u32
        )))
    }
}

/// The adapters an enumeration opened, closed when dropped.
struct Adapters(Vec<D3DKMT_ADAPTERINFO>);

impl Drop for Adapters {
    fn drop(&mut self) {
        for adapter in &self.0 {
            let close = D3DKMT_CLOSEADAPTER {
                hAdapter: adapter.hAdapter,
            };
            // SAFETY: The enumeration opened this handle and nothing else
            // closes it.
            unsafe { D3DKMTCloseAdapter(&close) };
        }
    }
}

/// `D3DKMTQueryAdapterInfo` of `kind` into `data`.
fn query(
    adapter: u32,
    kind: KMTQUERYADAPTERINFOTYPE,
    data: *mut c_void,
    size: usize,
) -> io::Result<()> {
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: data,
        PrivateDriverDataSize: size as u32,
    };
    // SAFETY: The data is writable for `size` bytes and its layout is the
    // one `kind` names.
    status("D3DKMTQueryAdapterInfo", unsafe {
        D3DKMTQueryAdapterInfo(&mut query)
    })
}

/// The adapter's unexpanded driver store path.
fn driver_store(adapter: u32) -> io::Result<String> {
    let offset = offset_of!(D3DDDI_QUERYREGISTRY_INFO, Anonymous);
    let size = offset + STORE_PATH * 2;
    // An 8-byte aligned buffer the header and the path fit in.
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<D3DDDI_QUERYREGISTRY_INFO>();
    // SAFETY: The buffer is aligned, zeroed and large enough for the header.
    unsafe { (*info).QueryType = D3DDDI_QUERYREGISTRY_DRIVERSTOREPATH };
    query(adapter, KMTQAITYPE_QUERYREGISTRY, info.cast(), size)?;
    // SAFETY: The query wrote the header in place.
    let (state, length) = unsafe { ((*info).Status, (*info).OutputValueSize as usize) };
    if state != D3DDDI_QUERYREGISTRY_STATUS_SUCCESS || length > STORE_PATH * 2 || length % 2 != 0 {
        return Err(io::Error::other(
            "The display adapter driver store path is unavailable.",
        ));
    }
    // SAFETY: The output string starts at the union and spans `length`
    // bytes inside the buffer.
    let units = unsafe {
        std::slice::from_raw_parts(
            buffer.as_ptr().cast::<u8>().add(offset).cast::<u16>(),
            length / 2,
        )
    };
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16(&units[..end])
        .map_err(|_| io::Error::other("The display adapter driver store path is not valid UTF-16."))
}

impl Machine for Windows {
    type Hold = HeldFile;
    type Library = HMODULE;

    fn windows(&self) -> io::Result<String> {
        trust::Machine.windows()
    }

    fn registry(&self, key: &str, name: &str) -> io::Result<Registry> {
        trust::Machine.registry(key, name)
    }

    fn adapter_packages(&self) -> io::Result<Vec<String>> {
        let mut enumeration = D3DKMT_ENUMADAPTERS2 {
            NumAdapters: 0,
            pAdapters: null_mut(),
        };
        // SAFETY: A null adapter array asks only for the count.
        status("D3DKMTEnumAdapters2", unsafe {
            D3DKMTEnumAdapters2(&mut enumeration)
        })?;
        if enumeration.NumAdapters > MAXIMUM_ADAPTERS {
            return Err(io::Error::other(
                "The display adapters exceed the inspection bound.",
            ));
        }
        let mut adapters = vec![D3DKMT_ADAPTERINFO::default(); enumeration.NumAdapters as usize];
        enumeration.pAdapters = adapters.as_mut_ptr();
        // SAFETY: The array holds the advertised count.
        status("D3DKMTEnumAdapters2", unsafe {
            D3DKMTEnumAdapters2(&mut enumeration)
        })?;
        adapters.truncate((enumeration.NumAdapters as usize).min(adapters.len()));
        let adapters = Adapters(adapters);
        let mut packages = Vec::new();
        for adapter in &adapters.0 {
            // An adapter whose vendor cannot be read may be NVIDIA's, so it
            // refuses the load rather than being skipped: skipping it could
            // hide an NVIDIA adapter that runs another package. The refusal
            // is visible (`DisplayAdapter`) and reused only for its lifetime.
            let mut ids = D3DKMT_QUERY_DEVICE_IDS::default();
            query(
                adapter.hAdapter,
                KMTQAITYPE_PHYSICALADAPTERDEVICEIDS,
                (&raw mut ids).cast(),
                size_of::<D3DKMT_QUERY_DEVICE_IDS>(),
            )?;
            if ids.DeviceIds.VendorID == NVIDIA_VENDOR {
                packages.push(driver_store(adapter.hAdapter)?);
            }
        }
        Ok(packages)
    }

    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>> {
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => Ok(Some(Stamp {
                length: metadata.file_size(),
                created: metadata.creation_time(),
                written: metadata.last_write_time(),
            })),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn catalogs(&self, directory: &str) -> io::Result<Vec<String>> {
        let mut catalogs = Vec::new();
        for (index, entry) in std::fs::read_dir(directory)?.enumerate() {
            if index >= MAXIMUM_ENTRIES {
                return Err(io::Error::other(
                    "The driver package directory exceeds the inspection bound.",
                ));
            }
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            // A name that is not valid Unicode is no catalog the gate can
            // name; it still counts towards an ambiguous package.
            let name = entry.file_name().to_string_lossy().into_owned();
            if ends_with_ordinal_ignoring_case(&name, ".cat") {
                catalogs.push(name);
            }
        }
        Ok(catalogs)
    }

    fn hold(&self, path: &str) -> Result<(HeldFile, String), Reject> {
        trust::hold_signed_file(path)
    }

    fn verify_catalog(&self, catalog: &str, member: &HeldFile) -> io::Result<()> {
        trust::verify_held_catalog_member(
            catalog,
            member,
            &[MICROSOFT_HARDWARE_COMPATIBILITY_PUBLISHER],
        )
    }

    fn mapped(&self, path: &str) -> io::Result<Option<usize>> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut module = null_mut();
        // SAFETY: A terminated full path; the flag takes no reference.
        if unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                path.as_ptr(),
                &mut module,
            )
        } != 0
        {
            return Ok(Some(module as usize));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_MOD_NOT_FOUND as i32) {
            Ok(None)
        } else {
            Err(error)
        }
    }

    fn load(&self, path: &str) -> io::Result<HMODULE> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: A terminated full path. LOAD_LIBRARY_SEARCH_SYSTEM32
        // searches only System32 for the library's dependencies.
        let module =
            unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(module)
        }
    }

    fn address(&self, library: &HMODULE) -> usize {
        *library as usize
    }

    fn module_path(&self, library: &HMODULE) -> io::Result<String> {
        let mut buffer = vec![0u16; MODULE_PATH];
        // SAFETY: The module is loaded and the buffer has the advertised
        // capacity.
        let length =
            unsafe { GetModuleFileNameW(*library, buffer.as_mut_ptr(), buffer.len() as u32) }
                as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length >= buffer.len() {
            return Err(io::Error::other("The loaded module path is too long."));
        }
        Ok(String::from_utf16_lossy(&buffer[..length]))
    }

    fn free(&self, library: HMODULE) {
        // SAFETY: The load took this reference. Only the module's DllMain
        // has run; no function a caller resolved has been called.
        unsafe { FreeLibrary(library) };
    }
}
