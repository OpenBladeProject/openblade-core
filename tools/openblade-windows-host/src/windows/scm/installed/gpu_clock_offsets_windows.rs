//! The seven NVML functions managed `NvidiaNvmlClockOffsetApi` imports,
//! loaded through the Service's one NVML loader (`nvml_library`, the display
//! driver package's implementation, never the System32 stub). Nothing here
//! runs in tests: every write test scripts [`Nvml`].
//!
//! The library is resolved when it loads, where managed's `DllImport` binds
//! each function on its first call. A missing library, or a missing session,
//! enumeration or name function, therefore fails `init` with
//! `NVML_ERROR_LIBRARY_NOT_FOUND` (12), and the controller's message names
//! that status where managed's carries the .NET load exception's text. The two
//! offset functions are optional, as managed meets their absence only when it
//! calls them: a missing one answers `NVML_ERROR_FUNCTION_NOT_FOUND` (13)
//! without a call. A missing getter is then the driver's refusal of offsets
//! (managed maps its `EntryPointNotFoundException` to 13), and a missing
//! setter fails the write and its restore and leaves the fresh readback to
//! judge it, as managed's `EntryPointNotFoundException` does, under the
//! status text where managed carries the exception's. Neither submits
//! anything. A failed load is retried by the next `init`, so
//! a driver installed while the Service runs is found. An unchanged library
//! that was refused or lacks a function is not verified or loaded again
//! until its refusal lifetime ends (`nvml_library::REFUSAL_LIFETIME`).
#![allow(unsafe_code)]

use super::{ClockOffset, FUNCTION_NOT_FOUND, NAME_CAPACITY, Nvml};
use crate::nvml_library::{self, LIBRARY_NOT_FOUND};
use std::ffi::c_void;

type Init = unsafe extern "C" fn() -> i32;
type Shutdown = unsafe extern "C" fn() -> i32;
type DeviceCount = unsafe extern "C" fn(*mut u32) -> i32;
type DeviceByIndex = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type DeviceName = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32;
type ClockOffsets = unsafe extern "C" fn(*mut c_void, *mut ClockOffset) -> i32;

struct Library {
    init: Init,
    shutdown: Shutdown,
    count: DeviceCount,
    device: DeviceByIndex,
    name: DeviceName,
    /// None when the library does not export it.
    get: Option<ClockOffsets>,
    set: Option<ClockOffsets>,
}

/// NVML, loaded by the first `init`. A failed load is retried by the next,
/// as managed's import is.
#[derive(Default)]
pub(in super::super) struct WindowsNvml {
    library: Option<Library>,
}

impl WindowsNvml {
    fn library(&self) -> Result<&Library, i32> {
        self.library.as_ref().ok_or(LIBRARY_NOT_FOUND)
    }
}

fn status(status: i32) -> Result<(), i32> {
    if status == super::SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

impl Nvml for WindowsNvml {
    fn init(&mut self) -> i32 {
        if self.library.is_none() {
            self.library = load();
        }
        match &self.library {
            // SAFETY: The resolved nvmlInit_v2 takes no arguments.
            Some(library) => unsafe { (library.init)() },
            None => LIBRARY_NOT_FOUND,
        }
    }

    fn shutdown(&mut self) -> i32 {
        match &self.library {
            // SAFETY: The resolved nvmlShutdown takes no arguments.
            Some(library) => unsafe { (library.shutdown)() },
            None => LIBRARY_NOT_FOUND,
        }
    }

    fn device_count(&mut self) -> Result<u32, i32> {
        let library = self.library()?;
        let mut count = 0;
        // SAFETY: The output is a writable unsigned int.
        status(unsafe { (library.count)(&mut count) })?;
        Ok(count)
    }

    fn device(&mut self, index: u32) -> Result<usize, i32> {
        let library = self.library()?;
        let mut device = std::ptr::null_mut();
        // SAFETY: The output is a writable nvmlDevice_t.
        status(unsafe { (library.device)(index, &mut device) })?;
        Ok(device as usize)
    }

    fn name(&mut self, device: usize, name: &mut [u8; NAME_CAPACITY]) -> i32 {
        match self.library() {
            // SAFETY: The device is the handle NVML returned in this session
            // and the buffer has the advertised capacity.
            Ok(library) => unsafe {
                (library.name)(
                    device as *mut c_void,
                    name.as_mut_ptr(),
                    NAME_CAPACITY as u32,
                )
            },
            Err(status) => status,
        }
    }

    fn clock_offsets(&mut self, device: usize, info: &mut ClockOffset) -> i32 {
        match self.library().map(|library| library.get) {
            // SAFETY: The device is the handle NVML returned in this session
            // and the structure is a versioned nvmlClockOffset_v1_t.
            Ok(Some(get)) => unsafe { get(device as *mut c_void, info) },
            Ok(None) => FUNCTION_NOT_FOUND,
            Err(status) => status,
        }
    }

    fn set_clock_offsets(&mut self, device: usize, info: &mut ClockOffset) -> i32 {
        match self.library().map(|library| library.set) {
            // SAFETY: As `clock_offsets`.
            Ok(Some(set)) => unsafe { set(device as *mut c_void, info) },
            Ok(None) => FUNCTION_NOT_FOUND,
            Err(status) => status,
        }
    }
}

/// The display driver package's nvml.dll with its five required functions
/// and whichever offset functions it exports, or None.
fn load() -> Option<Library> {
    nvml_library::load("GPU clock-offset backend", |module| {
        let (init, shutdown, count, device, name) = (
            module.symbol(c"nvmlInit_v2")?,
            module.symbol(c"nvmlShutdown")?,
            module.symbol(c"nvmlDeviceGetCount_v2")?,
            module.symbol(c"nvmlDeviceGetHandleByIndex_v2")?,
            module.symbol(c"nvmlDeviceGetName")?,
        );
        let (get, set) = (
            module.symbol(c"nvmlDeviceGetClockOffsets"),
            module.symbol(c"nvmlDeviceSetClockOffsets"),
        );
        type Export = unsafe extern "system" fn() -> isize;
        // SAFETY: Each export has the NVML signature named by its type, in
        // the C calling convention of the x64 Windows ABI.
        unsafe {
            Some(Library {
                init: std::mem::transmute::<Export, Init>(init),
                shutdown: std::mem::transmute::<Export, Shutdown>(shutdown),
                count: std::mem::transmute::<Export, DeviceCount>(count),
                device: std::mem::transmute::<Export, DeviceByIndex>(device),
                name: std::mem::transmute::<Export, DeviceName>(name),
                get: get.map(|get| std::mem::transmute::<Export, ClockOffsets>(get)),
                set: set.map(|set| std::mem::transmute::<Export, ClockOffsets>(set)),
            })
        }
    })
}

/// Managed `WindowsGpuActivitySource.IsActiveAsync` over one fresh WDDM
/// GPU-engine counter query: the first read primes it and is ignored, and
/// the read after 150 ms decides. A process other than System (PID 4) above
/// 0.1 % of an NVIDIA engine is a workload; System's copy-engine entries are
/// paging at the adapter's own power transitions. None when the query cannot
/// be opened or read. It opens no GPU device and calls no NVIDIA API. The
/// GPU temperature reader keeps its own copy of this rule
/// (`gpu_temperature::workload`), which only `service-live-readings-v1`
/// compiles.
pub(in super::super) fn activity() -> super::Activity {
    use openblade_platform_windows::gpu_apps::NvidiaActivityQuery;
    Box::new(|| {
        let mut query = NvidiaActivityQuery::open().ok()?;
        let _ = query.read();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let processes = query.read().ok()?;
        Some(
            processes
                .iter()
                .any(|(pid, percent)| *pid != 4 && *percent > 0.1),
        )
    })
}
