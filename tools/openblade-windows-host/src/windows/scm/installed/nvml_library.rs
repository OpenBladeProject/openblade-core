//! The one place the Service loads NVIDIA's user-mode `nvml.dll`, for the
//! GPU temperature reader and the GPU clock-offset backend.
//!
//! The library is `%windir%\System32\nvml.dll`, which the NVIDIA display
//! driver package installs (a DCH package copies its `nvml_loader.dll`
//! there). Before its code runs, [`Gate`] admits that exact file, each step
//! named as its refusal's stage:
//!
//! 1. `ServiceBinding`, `ServiceImage`: the display driver's kernel service
//!    (`nvlddmkm`) runs an image named `nvlddmkm.sys` directly in a package
//!    directory under `System32\DriverStore\FileRepository`.
//! 2. `Catalog`: that package directory has exactly one catalog.
//! 3. `LibraryTrust`: the library's embedded Authenticode signature is
//!    trusted under current Windows policy, and its signer, read from the
//!    successful provider state, is NVIDIA's code-signing identity
//!    (`driver_trust::matches_publisher_identity`). The file is opened
//!    denying writers and deletion (`driver_trust::windows::HeldFile`) and
//!    stays held until the module is mapped, as managed's THX adapter holds
//!    its verified file across `LoadLibraryExW`.
//! 4. `CatalogMembership`: the held library is a member of that catalog,
//!    trusted under the Microsoft Windows Hardware Compatibility Publisher
//!    (`driver_trust::windows::verify_catalog_members`): the file is one the
//!    active display driver package signed.
//! 5. `Load`: the held path is mapped by its full path with
//!    `LOAD_LIBRARY_SEARCH_SYSTEM32`, which applies to its dependencies, and
//!    the module's own path (`GetModuleFileNameW`) must be the held file's;
//!    another module is freed again.
//!
//! `driver_trust::package::capture` cannot bind this stack the way it binds
//! the Razer API driver: a DCH display service runs from the DriverStore,
//! not `System32\drivers`; the System32 library is a renamed package file
//! that capture's member set does not name; and NVIDIA's INF exceeds the INF
//! contract's inspection bound. The service image's package directory and
//! its catalog are the binding that applies.
//!
//! Nothing is allowlisted by hash, build, version or thumbprint: a driver
//! update that keeps the binding, the trust and the signer identity is
//! admitted. A refusal is final for that load: the caller sees no library
//! (`LIBRARY_NOT_FOUND`), so GPU temperature is null and clock offsets are
//! unavailable, as for a missing library. Nothing falls back to an unverified
//! load. A refusal is recorded once, with its stage and reason, into the
//! diagnostic history when the export is composed (`record_refusals`), until
//! it changes or a load is admitted.
//!
//! Verification runs once per load, never per read: a resolved library stays
//! loaded for its caller. A refusal of an unchanged library and service image
//! (`Stamp`) is reused for [`REFUSAL_LIFETIME`], so a caller that retries at
//! every sample repeats no WinVerifyTrust. The check runs on the caller's
//! own worker thread inside its `init`, so a slow first verification delays
//! only that sample or call, within its existing bound.
//!
//! The System32 library is NVIDIA's loader; it loads its implementation from
//! the display driver's package itself, as NVIDIA code. Once a function of
//! the library may have been called it stays loaded for the process: a worker
//! that Stop no longer waits for may still be inside a call.
// Its callers are the live GPU temperature reader and the clock-offset
// writer (`service-gpu-clock-tuning-v1`). The allowance is kept for the
// live readings alone so that every other composition, and every test
// build, may leave parts of it unused.
#![cfg_attr(any(test, not(feature = "service-live-readings-v1")), allow(dead_code))]
#![allow(unsafe_code)]

use crate::driver_trust::{
    Reject, error_message, matches_publisher_identity,
    package::{Registry, TRUST_LIFETIME},
    paths::{
        combine, ends_with_ci, eq_ci, file_name, full_path, parent, require_under, resolve_image,
    },
    reject,
};
use std::{
    ffi::CStr,
    io,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{FARPROC, HMODULE},
    System::LibraryLoader::GetProcAddress,
};

#[cfg(not(test))]
#[path = "nvml_library_windows.rs"]
mod windows;

/// `NVML_ERROR_LIBRARY_NOT_FOUND`: nvml.dll or one of the functions a caller
/// needs is missing, which managed sees as `DllNotFoundException` or
/// `EntryPointNotFoundException`. A refused library reports it too.
pub(super) const LIBRARY_NOT_FOUND: i32 = 12;

/// The NVIDIA display driver's kernel service.
const DISPLAY_SERVICE: &str = "nvlddmkm";
const LIBRARY: &str = "nvml.dll";
/// NVIDIA's code-signing identity, matched without its organizational unit.
const NVIDIA_PUBLISHER: &str =
    "CN=NVIDIA Corporation, O=NVIDIA Corporation, L=Santa Clara, S=California, C=US";
/// How long a refusal of an unchanged library and service image is reused,
/// as the package trust cache reuses a verified package.
const REFUSAL_LIFETIME: Duration = TRUST_LIFETIME;
/// Managed `DiagnosticTrace`'s category, under which managed traces a driver
/// package it could not verify.
const TRACE_CATEGORY: &str = "OpenBlade.DiagnosticTrace";

/// A loaded nvml.dll whose exports a caller is resolving.
pub(super) struct Module(HMODULE);

impl Module {
    /// The export `name`, or None.
    pub(super) fn symbol(&self, name: &CStr) -> FARPROC {
        // SAFETY: The module is loaded and the name is NUL-terminated.
        unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }
    }
}

/// nvml.dll from System32, admitted by the gate and resolved by `resolve`,
/// or None. A module whose resolution fails is unloaded again, since none of
/// its functions was called; a resolved one stays loaded for the process.
#[cfg(not(test))]
pub(super) fn load<T>(resolve: impl FnOnce(&Module) -> Option<T>) -> Option<T> {
    load_through(&GATE, &windows::Windows, Instant::now(), |module| {
        resolve(&Module(*module))
    })
}

/// Tests never load nvml.dll: `driver_trust::windows` is not compiled for
/// them, and the gate is tested through its `Machine`.
#[cfg(test)]
pub(super) fn load<T>(_: impl FnOnce(&Module) -> Option<T>) -> Option<T> {
    None
}

/// Records each new refusal into `sink` (category, message).
#[cfg(all(not(test), feature = "service-diagnostics-export-v1"))]
pub(super) fn record_refusals(sink: Sink) {
    GATE.record_into(sink);
}

/// The Service's one gate.
#[cfg(not(test))]
static GATE: Gate = Gate::new();

/// A diagnostics line's sink: its category and message.
pub(super) type Sink = Box<dyn Fn(&str, &str) + Send + Sync>;

/// Why the gate refused the library: the step it was at and the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) stage: &'static str,
    pub(super) reason: &'static str,
    pub(super) message: String,
}

fn refusal(stage: &'static str, reason: &'static str, message: &str) -> Refusal {
    Refusal {
        stage,
        reason,
        message: message.to_owned(),
    }
}

/// A validator's rejection at `stage`.
fn at(stage: &'static str) -> impl Fn(Reject) -> Refusal {
    move |rejected| Refusal {
        stage,
        reason: rejected.reason,
        message: rejected.message,
    }
}

/// A Windows read that failed at `stage`.
fn failed(stage: &'static str) -> impl Fn(io::Error) -> Refusal {
    move |error| refusal(stage, "InspectionFailed", &error_message(&error))
}

/// What tells a replaced file from an unchanged one without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) length: u64,
    pub(super) created: u64,
    pub(super) written: u64,
}

/// The Windows reads, checks and loader calls the gate makes
/// (`windows::Windows` in production).
pub(super) trait Machine {
    /// A verified library, held unchanged while it lives.
    type Hold;
    /// A loaded module.
    type Library;
    /// `Environment.GetFolderPath(SpecialFolder.Windows)`.
    fn windows(&self) -> io::Result<String>;
    /// One HKLM value in the 64-bit view.
    fn registry(&self, key: &str, name: &str) -> io::Result<Registry>;
    /// The file's stamp, or None when it is not a file.
    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>>;
    /// The names of the `.cat` files directly in `directory`.
    fn catalogs(&self, directory: &str) -> io::Result<Vec<String>>;
    /// `driver_trust::windows::hold_authenticode_file`.
    fn hold(&self, path: &str, publisher: &dyn Fn(&str) -> bool) -> Result<Self::Hold, Reject>;
    /// `driver_trust::windows::verify_catalog_members` of one member under
    /// the Microsoft Windows Hardware Compatibility Publisher.
    fn verify_catalog(&self, catalog: &str, member: &str) -> io::Result<()>;
    /// `LoadLibraryExW` of a full path with `LOAD_LIBRARY_SEARCH_SYSTEM32`.
    fn load(&self, path: &str) -> io::Result<Self::Library>;
    /// `GetModuleFileNameW` of a loaded module.
    fn module_path(&self, library: &Self::Library) -> io::Result<String>;
    /// `FreeLibrary` of a module none of whose functions was called.
    fn free(&self, library: Self::Library);
}

/// The library and service image a refusal was for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    library: Stamp,
    image: String,
    image_stamp: Stamp,
}

struct Refused {
    key: Key,
    at: Instant,
    refusal: Refusal,
}

struct Trace {
    sink: Option<Sink>,
    last: Option<String>,
}

/// The admission of nvml.dll: the last refusal, reused while its files are
/// unchanged, and the diagnostics it records.
pub(super) struct Gate {
    refused: Mutex<Option<Refused>>,
    trace: Mutex<Trace>,
}

impl Gate {
    pub(super) const fn new() -> Self {
        Self {
            refused: Mutex::new(None),
            trace: Mutex::new(Trace {
                sink: None,
                last: None,
            }),
        }
    }

    /// Records each new refusal into `sink`, the next one included even if
    /// it repeats one refused before the sink was composed.
    #[cfg(any(test, feature = "service-diagnostics-export-v1"))]
    pub(super) fn record_into(&self, sink: Sink) {
        *self.trace.lock().unwrap_or_else(PoisonError::into_inner) = Trace {
            sink: Some(sink),
            last: None,
        };
    }

    /// The admitted, loaded library, or why it was refused. Each refusal is
    /// recorded once until it changes; an admitted load forgets it.
    pub(super) fn open<M: Machine>(
        &self,
        machine: &M,
        now: Instant,
    ) -> Result<M::Library, Refusal> {
        let opened = self.admit(machine, now);
        let mut trace = self.trace.lock().unwrap_or_else(PoisonError::into_inner);
        match &opened {
            Ok(_) => trace.last = None,
            Err(refusal) => {
                let line = format!(
                    "NVIDIA NVML ({LIBRARY}) was refused at {} ({}): {}",
                    refusal.stage, refusal.reason, refusal.message
                );
                if trace.last.as_ref() != Some(&line) {
                    if let Some(sink) = &trace.sink {
                        sink(TRACE_CATEGORY, &line);
                    }
                    trace.last = Some(line);
                }
            }
        }
        opened
    }

    fn admit<M: Machine>(&self, machine: &M, now: Instant) -> Result<M::Library, Refusal> {
        let windows = machine.windows().map_err(failed("LibraryFile"))?;
        let library =
            full_path(&combine(&combine(&windows, "System32"), LIBRARY)).ok_or_else(|| {
                refusal(
                    "LibraryFile",
                    "UnprotectedPath",
                    "The Windows directory is not a local drive path.",
                )
            })?;
        let library_stamp = machine
            .stamp(&library)
            .map_err(failed("LibraryFile"))?
            .ok_or_else(|| {
                refusal(
                    "LibraryFile",
                    "LibraryMissing",
                    "nvml.dll is not installed in System32.",
                )
            })?;
        let service_key = format!(r"SYSTEM\CurrentControlSet\Services\{DISPLAY_SERVICE}");
        match machine
            .registry(&service_key, "Type")
            .map_err(failed("ServiceBinding"))?
        {
            Registry::Number(1) => {}
            Registry::NoKey => {
                return Err(refusal(
                    "ServiceBinding",
                    "ServiceMissing",
                    "The NVIDIA display driver service is not installed.",
                ));
            }
            _ => {
                return Err(refusal(
                    "ServiceBinding",
                    "ServiceTypeMismatch",
                    "The NVIDIA display driver service is not a kernel driver.",
                ));
            }
        }
        let image_value = match machine
            .registry(&service_key, "ImagePath")
            .map_err(failed("ServiceImage"))?
        {
            Registry::Text(text) => Some(text),
            _ => None,
        };
        let image = package_image(image_value.as_deref(), &windows).map_err(at("ServiceImage"))?;
        let image_stamp = machine
            .stamp(&image)
            .map_err(failed("ServiceImage"))?
            .ok_or_else(|| {
                refusal(
                    "ServiceImage",
                    "ServiceImageNotFound",
                    "The NVIDIA display driver service image is missing.",
                )
            })?;
        let key = Key {
            library: library_stamp,
            image: image.to_uppercase(),
            image_stamp,
        };
        let locked = || self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(last) = locked().as_ref()
            && last.key == key
            && now.saturating_duration_since(last.at) < REFUSAL_LIFETIME
        {
            return Err(last.refusal.clone());
        }
        // Verification runs without the lock, as the package trust cache
        // verifies, so a caller the last refusal answers never waits behind
        // another thread's verification.
        let verified = verify_and_load(machine, &library, &image);
        *locked() = verified.as_ref().err().map(|refusal| Refused {
            key,
            at: now,
            refusal: refusal.clone(),
        });
        verified
    }
}

/// The display service's unexpanded ImagePath, resolved as managed's
/// `WindowsDriverServiceImagePath.Resolve`: an image named `nvlddmkm.sys`
/// directly in one package directory of the DriverStore.
fn package_image(value: Option<&str>, windows: &str) -> Result<String, Reject> {
    let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
        return Err(reject(
            "ServiceImageMissing",
            "The NVIDIA display driver service image is unavailable.",
        ));
    };
    let path = resolve_image(value.trim(), windows, true)
        .map_err(|message| reject("ServiceImagePathAmbiguous", message))?;
    let repository = combine(
        &combine(&combine(windows, "System32"), "DriverStore"),
        "FileRepository",
    );
    require_under(&path, &repository)?;
    let path = full_path(&path).expect("a path under the driver store is a drive path");
    if !eq_ci(file_name(&path), &format!("{DISPLAY_SERVICE}.sys")) {
        return Err(reject(
            "ServiceImageNameMismatch",
            "The service image is not the NVIDIA display driver.",
        ));
    }
    let in_package = parent(&path)
        .and_then(parent)
        .zip(full_path(&repository))
        .is_some_and(|(above, repository)| eq_ci(above, &repository));
    if !in_package {
        return Err(reject(
            "ServiceImageOutsidePackage",
            "The NVIDIA display driver image is not in a driver-store package.",
        ));
    }
    Ok(path)
}

/// The catalog, trust, membership and load steps for `library`, whose
/// display service runs `image`.
fn verify_and_load<M: Machine>(
    machine: &M,
    library: &str,
    image: &str,
) -> Result<M::Library, Refusal> {
    let directory = parent(image).expect("a package image has a directory");
    let catalogs = machine.catalogs(directory).map_err(failed("Catalog"))?;
    let [catalog] = catalogs.as_slice() else {
        return Err(refusal(
            "Catalog",
            "CatalogMissingOrAmbiguous",
            "The NVIDIA display driver package catalog is ambiguous or missing.",
        ));
    };
    if file_name(catalog) != catalog || !ends_with_ci(catalog, ".cat") {
        return Err(refusal(
            "Catalog",
            "InvalidPackageFileName",
            "Invalid installed package filename.",
        ));
    }
    let catalog = combine(directory, catalog);
    let held = machine
        .hold(library, &|subject| {
            matches_publisher_identity(subject, NVIDIA_PUBLISHER)
        })
        .map_err(at("LibraryTrust"))?;
    machine.verify_catalog(&catalog, library).map_err(|error| {
        refusal(
            "CatalogMembership",
            "CatalogMemberUntrusted",
            &error_message(&error),
        )
    })?;
    let module = machine
        .load(library)
        .map_err(|error| refusal("Load", "LoadFailed", &error_message(&error)))?;
    let loaded = machine.module_path(&module);
    // The loader has mapped the held file, or the path check below refuses
    // the module it returned instead.
    drop(held);
    match loaded {
        Ok(path) if eq_ci(&path, library) => Ok(module),
        loaded => {
            machine.free(module);
            Err(match loaded {
                Ok(_) => refusal(
                    "Load",
                    "LoadedModuleMismatch",
                    "The loaded nvml.dll is not the verified System32 file.",
                ),
                Err(error) => refusal("Load", "LoadedModuleUnknown", &error_message(&error)),
            })
        }
    }
}

/// The admitted library, resolved by `resolve`, or None. A refused library
/// is never loaded, and a resolution that fails frees the module.
fn load_through<M: Machine, T>(
    gate: &Gate,
    machine: &M,
    now: Instant,
    resolve: impl FnOnce(&M::Library) -> Option<T>,
) -> Option<T> {
    let module = gate.open(machine, now).ok()?;
    let resolved = resolve(&module);
    if resolved.is_none() {
        machine.free(module);
    }
    resolved
}

#[cfg(test)]
#[path = "nvml_library_tests.rs"]
mod tests;
