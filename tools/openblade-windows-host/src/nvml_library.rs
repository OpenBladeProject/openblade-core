//! The one place a process loads NVIDIA's NVML: the Service, for its GPU
//! temperature reader and GPU clock-offset backend, and the Fan Stop
//! guardian, for its safety sampler's GPU temperature. Each compiles this
//! module into its own crate, so the test builds of both keep the stub of
//! `load` and never compile the Windows side.
//!
//! `%windir%\System32\nvml.dll` is not NVML: it is the display driver
//! package's `nvml_loader.dll`, a stub whose `nvmlInit_v2` loads
//! `<package>\nvml.dll` by path and forwards every export to it. Verifying
//! the stub would admit none of the code that runs. The gate never loads the
//! stub. It admits the package's implementation itself, the module
//! `nvidia-smi` loads, and resolves the exports from it. Each step is named
//! as its refusal's stage:
//!
//! 1. `ServiceBinding`, `ServiceImage`: the display driver's kernel service
//!    (`nvlddmkm`) runs an image named `nvlddmkm.sys` directly in a package
//!    directory under `System32\DriverStore\FileRepository`.
//! 2. `LibraryFile`: that package has `nvml.dll`.
//! 3. `DisplayAdapter`: every display adapter with NVIDIA's vendor ID reports
//!    that package as its driver store (D3DKMT `DRIVERSTOREPATH`, which the
//!    stub reads to choose its package), or none is present, where the stub
//!    falls back to the ImagePath as the gate does. A different package is
//!    refused (`PackageMismatch`).
//! 4. `Catalog`: the package has exactly one catalog.
//! 5. `LibraryTrust`: the library's embedded Authenticode signature is
//!    trusted under current Windows policy, and its signer, read from the
//!    successful provider state, is NVIDIA's code-signing identity
//!    (`driver_trust::matches_publisher_identity`). The file is opened
//!    denying writers and deletion (`driver_trust::windows::HeldFile`) and
//!    stays held until the module is mapped, as managed's THX adapter holds
//!    its verified file across `LoadLibraryExW`.
//! 6. `CatalogMembership`: the held handle's own hash is a member of that
//!    catalog, trusted under the Microsoft Windows Hardware Compatibility
//!    Publisher (`driver_trust::windows::verify_held_catalog_member`).
//! 7. `Load`: no module is already mapped from that path unless this gate
//!    admitted it (`GetModuleHandleExW`), since the loader would return such
//!    a module without mapping the held file. The held path is then mapped
//!    by its full path with `LOAD_LIBRARY_SEARCH_SYSTEM32`, which resolves
//!    its static imports (all System32). The modules NVML loads itself at
//!    run time (such as `nvapi64`, `nvcuda` or `nvldumd`) are NVIDIA's
//!    choice and are not verified here; the process-wide
//!    `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`
//!    (`loaded_origin.rs`) restricts such a load by bare name to System32,
//!    while a load by full path goes where NVML names. The module's own path
//!    (`GetModuleFileNameW`) must be the held file's, which detects only:
//!    the module's `DllMain` has run by then.
//! 8. `Resolve`: the caller's exports resolve from the admitted module.
//!
//! `driver_trust::package::capture` cannot bind this stack the way it binds
//! the Razer API driver: a DCH display service runs from the DriverStore,
//! not `System32\drivers`, and NVIDIA's INF exceeds the INF contract's
//! inspection bound. The service image's package directory, its catalog and
//! the adapter's driver store are the binding that applies.
//!
//! Managed's `[DllImport("nvml.dll")]` loads the System32 stub and lets it
//! choose. The native gate differs on purpose in three ways: it ignores
//! `NVML_LOADER_ALT_PATH`, which the stub passes to `LoadLibraryA` verbatim;
//! it refuses an adapter driver store that is not the service's package,
//! where the stub would load whichever the adapter names; and it neither
//! needs nor opens the System32 copy.
//!
//! Nothing is allowlisted by hash, build, version or thumbprint: a driver
//! update that keeps the binding, the trust and the signer identity is
//! admitted. A refusal is final for that load: the caller sees no library
//! (`LIBRARY_NOT_FOUND`), so GPU temperature is null and clock offsets are
//! unavailable, as for a missing library. Nothing falls back to an unverified
//! load. A refusal is recorded once, with its stage and reason, into the
//! sink the composition gives it (`record_refusals`): the Service's
//! diagnostic history, owned by the thermal runtime or, without it, by
//! `readiness`. It is recorded once until it changes or a load is admitted.
//!
//! Verification runs once per load, never per read: a resolved library stays
//! loaded for its caller. A refusal of an unchanged library and service image
//! (`Stamp`) is reused for [`REFUSAL_LIFETIME`], for the caller whose
//! exports did not resolve as for every caller after an admission refusal,
//! so a caller that retries at every sample repeats no WinVerifyTrust.
//! Verification, loading and resolution are serialized; the check runs on
//! the caller's own worker thread inside its `init`, so a slow first
//! verification delays only that sample or call, within its existing bound.
//!
//! Once a function of the library may have been called it stays loaded for
//! the process: a worker that Stop no longer waits for may still be inside a
//! call.
// Its callers are the GPU temperature reader (the Service's live readings
// and the Fan Stop guardian's sampler) and the clock-offset writer
// (`service-gpu-clock-tuning-v1`). The allowance is kept for the reader
// alone so that every other composition, and every test build, may leave
// parts of it unused.
#![cfg_attr(
    any(
        test,
        not(any(
            feature = "service-live-readings-v1",
            feature = "service-fan-stop-guardian-host-v1"
        ))
    ),
    allow(dead_code)
)]
#![allow(unsafe_code)]

use crate::driver_trust::{
    Reject, error_message, matches_publisher_identity,
    package::{Registry, TRUST_LIFETIME},
    paths::{combine, file_name, full_path, parent, require_under, resolve_image},
    reject,
};
use openblade_domain::ordinal_case::{
    ends_with_ordinal_ignoring_case, fold_ordinal_case, same_ordinal_ignoring_case,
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
mod windows;

/// `NVML_ERROR_LIBRARY_NOT_FOUND`: nvml.dll or one of the functions a caller
/// needs is missing, which managed sees as `DllNotFoundException` or
/// `EntryPointNotFoundException`. A refused library reports it too.
pub(crate) const LIBRARY_NOT_FOUND: i32 = 12;

/// The NVIDIA display driver's kernel service.
const DISPLAY_SERVICE: &str = "nvlddmkm";
/// NVML's implementation in the display driver package.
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
pub(crate) struct Module(HMODULE);

impl Module {
    /// The export `name`, or None.
    pub(crate) fn symbol(&self, name: &CStr) -> FARPROC {
        // SAFETY: The module is loaded and the name is NUL-terminated.
        unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }
    }
}

/// The display driver package's nvml.dll, admitted by the gate and resolved
/// by `resolve` for `caller` (named in a refusal), or None. A module whose
/// resolution fails is unloaded again, since none of its functions was
/// called; a resolved one stays loaded for the process.
#[cfg(not(test))]
pub(crate) fn load<T>(
    caller: &'static str,
    resolve: impl FnOnce(&Module) -> Option<T>,
) -> Option<T> {
    GATE.open(&windows::Windows, Instant::now(), caller, |module| {
        resolve(&Module(*module))
    })
    .ok()
}

/// Tests never load nvml.dll: `driver_trust::windows` is not compiled for
/// them, and the gate is tested through its `Machine`. This holds in each
/// crate that compiles the module, since each compiles its own copy.
#[cfg(test)]
pub(crate) fn load<T>(_: &'static str, _: impl FnOnce(&Module) -> Option<T>) -> Option<T> {
    None
}

/// Records each new refusal into `sink` (category, message).
#[cfg(all(not(test), feature = "service-diagnostics-export-v1"))]
pub(crate) fn record_refusals(sink: Sink) {
    GATE.record_into(sink);
}

/// The process's one gate.
#[cfg(not(test))]
static GATE: Gate = Gate::new();

/// A diagnostics line's sink: its category and message.
pub(crate) type Sink = Box<dyn Fn(&str, &str) + Send + Sync>;

/// Why the gate refused the library: the step it was at and the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) stage: &'static str,
    pub(crate) reason: &'static str,
    pub(crate) message: String,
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
pub(crate) struct Stamp {
    pub(crate) length: u64,
    pub(crate) created: u64,
    pub(crate) written: u64,
}

/// The Windows reads, checks and loader calls the gate makes
/// (`windows::Windows` in production).
pub(crate) trait Machine {
    /// A verified library, held unchanged while it lives.
    type Hold;
    /// A loaded module.
    type Library;
    /// `Environment.GetFolderPath(SpecialFolder.Windows)`.
    fn windows(&self) -> io::Result<String>;
    /// One HKLM value in the 64-bit view.
    fn registry(&self, key: &str, name: &str) -> io::Result<Registry>;
    /// The unexpanded D3DKMT `DRIVERSTOREPATH` of each display adapter whose
    /// vendor ID is NVIDIA's. Read-only: it loads no driver code.
    fn adapter_packages(&self) -> io::Result<Vec<String>>;
    /// The file's stamp, or None when it is not a file.
    fn stamp(&self, path: &str) -> io::Result<Option<Stamp>>;
    /// The names of the `.cat` files directly in `directory`.
    fn catalogs(&self, directory: &str) -> io::Result<Vec<String>>;
    /// `driver_trust::windows::hold_signed_file`: the file held, with the
    /// subject of its verified signer.
    fn hold(&self, path: &str) -> Result<(Self::Hold, String), Reject>;
    /// `driver_trust::windows::verify_held_catalog_member` of the held
    /// file under the Microsoft Windows Hardware Compatibility Publisher.
    fn verify_catalog(&self, catalog: &str, member: &Self::Hold) -> io::Result<()>;
    /// `GetModuleHandleExW` without a reference: the address of a module
    /// already mapped from the full `path`, or None.
    fn mapped(&self, path: &str) -> io::Result<Option<usize>>;
    /// `LoadLibraryExW` of a full path with `LOAD_LIBRARY_SEARCH_SYSTEM32`.
    fn load(&self, path: &str) -> io::Result<Self::Library>;
    /// A loaded module's address, as `mapped` reports it.
    fn address(&self, library: &Self::Library) -> usize;
    /// `GetModuleFileNameW` of a loaded module.
    fn module_path(&self, library: &Self::Library) -> io::Result<String>;
    /// `FreeLibrary` of a module none of whose functions was called.
    fn free(&self, library: Self::Library);
}

/// The library and service image a refusal was for. The image is keyed as
/// the gate compares paths, ignoring case as managed `OrdinalIgnoreCase` does.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    library: Stamp,
    image: String,
    image_stamp: Stamp,
}

struct Refused {
    /// None for an admission refusal, which answers every caller; the
    /// caller whose exports did not resolve otherwise.
    caller: Option<&'static str>,
    key: Key,
    at: Instant,
    refusal: Refusal,
}

struct Trace {
    sink: Option<Sink>,
    last: Option<String>,
}

/// The admission of nvml.dll: the refusals reused while their files are
/// unchanged, the modules it admitted, and the diagnostics it records.
pub(crate) struct Gate {
    /// At most one admission refusal and one resolution refusal per caller,
    /// all for one key.
    refused: Mutex<Vec<Refused>>,
    /// The addresses of the modules this gate mapped that stay loaded: kept
    /// by a caller for the process, or still mapped after a free. Its lock
    /// serializes verification, loading and resolution.
    admitted: Mutex<Vec<usize>>,
    trace: Mutex<Trace>,
}

impl Gate {
    pub(crate) const fn new() -> Self {
        Self {
            refused: Mutex::new(Vec::new()),
            admitted: Mutex::new(Vec::new()),
            trace: Mutex::new(Trace {
                sink: None,
                last: None,
            }),
        }
    }

    /// Records each new refusal into `sink`, the next one included even if
    /// it repeats one refused before the sink was composed.
    #[cfg(any(test, feature = "service-diagnostics-export-v1"))]
    pub(crate) fn record_into(&self, sink: Sink) {
        *self.trace.lock().unwrap_or_else(PoisonError::into_inner) = Trace {
            sink: Some(sink),
            last: None,
        };
    }

    /// The admitted library resolved by `resolve` for `caller`, or why it
    /// was refused. Each refusal is recorded once until it changes; an
    /// admitted load forgets it.
    pub(crate) fn open<M: Machine, T>(
        &self,
        machine: &M,
        now: Instant,
        caller: &'static str,
        resolve: impl FnOnce(&M::Library) -> Option<T>,
    ) -> Result<T, Refusal> {
        let opened = self.admit(machine, now, caller, resolve);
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

    fn admit<M: Machine, T>(
        &self,
        machine: &M,
        now: Instant,
        caller: &'static str,
        resolve: impl FnOnce(&M::Library) -> Option<T>,
    ) -> Result<T, Refusal> {
        let windows = machine.windows().map_err(failed("ServiceBinding"))?;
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
        let package = parent(&image).expect("a package image has a directory");
        let library = combine(package, LIBRARY);
        let library_stamp = machine
            .stamp(&library)
            .map_err(failed("LibraryFile"))?
            .ok_or_else(|| {
                refusal(
                    "LibraryFile",
                    "LibraryMissing",
                    "nvml.dll is not in the NVIDIA display driver package.",
                )
            })?;
        let key = Key {
            library: library_stamp,
            image: image.chars().map(fold_ordinal_case).collect(),
            image_stamp,
        };
        if let Some(refusal) = self.cached(&key, caller, now) {
            return Err(refusal);
        }
        // A caller the last refusal answers never waits behind another
        // thread's verification; one that verifies waits, and then reuses
        // the refusal that verification stored.
        let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(refusal) = self.cached(&key, caller, now) {
            return Err(refusal);
        }
        let module = match verify_and_load(machine, &windows, package, &library, &admitted) {
            Ok(module) => module,
            Err(refusal) => {
                self.store(None, key, now, &refusal);
                return Err(refusal);
            }
        };
        self.forget(&key, caller);
        let address = machine.address(&module);
        let mut remember = |address| {
            if !admitted.contains(&address) {
                admitted.push(address);
            }
        };
        match resolve(&module) {
            Some(resolved) => {
                remember(address);
                Ok(resolved)
            }
            None => {
                machine.free(module);
                // A module that stays mapped after the free (pinned, or
                // referenced elsewhere) is still the file this gate mapped,
                // so a later load must not refuse it as unverified.
                if let Ok(Some(mapped)) = machine.mapped(&library)
                    && mapped == address
                {
                    remember(address);
                }
                let refused = Refusal {
                    stage: "Resolve",
                    reason: "ExportMissing",
                    message: format!("nvml.dll lacks a function the {caller} needs."),
                };
                self.store(Some(caller), key, now, &refused);
                Err(refused)
            }
        }
    }

    /// The live refusal of `key` that answers `caller`: an admission
    /// refusal, else the caller's own.
    fn cached(&self, key: &Key, caller: &'static str, now: Instant) -> Option<Refusal> {
        let refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let live = |entry: &&Refused| {
            entry.key == *key && now.saturating_duration_since(entry.at) < REFUSAL_LIFETIME
        };
        refused
            .iter()
            .filter(live)
            .find(|entry| entry.caller.is_none())
            .or_else(|| {
                refused
                    .iter()
                    .filter(live)
                    .find(|entry| entry.caller == Some(caller))
            })
            .map(|entry| entry.refusal.clone())
    }

    /// Keeps `refusal` for `caller` (None: every caller) in place of any
    /// earlier one it supersedes.
    fn store(&self, caller: Option<&'static str>, key: Key, now: Instant, refusal: &Refusal) {
        let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        refused
            .retain(|entry| entry.key == key && entry.caller.is_some() && entry.caller != caller);
        refused.push(Refused {
            caller,
            key,
            at: now,
            refusal: refusal.clone(),
        });
    }

    /// An admission of `key` for `caller`: its admission refusal and the
    /// caller's own no longer apply.
    fn forget(&self, key: &Key, caller: &'static str) {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|entry| {
                entry.key == *key && entry.caller.is_some() && entry.caller != Some(caller)
            });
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
    if !same_ordinal_ignoring_case(file_name(&path), &format!("{DISPLAY_SERVICE}.sys")) {
        return Err(reject(
            "ServiceImageNameMismatch",
            "The service image is not the NVIDIA display driver.",
        ));
    }
    let in_package = parent(&path)
        .and_then(parent)
        .zip(full_path(&repository))
        .is_some_and(|(above, repository)| same_ordinal_ignoring_case(above, &repository));
    if !in_package {
        return Err(reject(
            "ServiceImageOutsidePackage",
            "The NVIDIA display driver image is not in a driver-store package.",
        ));
    }
    Ok(path)
}

/// The adapter, catalog, trust, membership and load steps for `library`
/// in the display service's `package`. `admitted` names the modules this
/// gate admitted before.
fn verify_and_load<M: Machine>(
    machine: &M,
    windows: &str,
    package: &str,
    library: &str,
    admitted: &[usize],
) -> Result<M::Library, Refusal> {
    let mismatch = || {
        refusal(
            "DisplayAdapter",
            "PackageMismatch",
            "An NVIDIA display adapter runs a driver package other than the display service's.",
        )
    };
    for value in machine
        .adapter_packages()
        .map_err(failed("DisplayAdapter"))?
    {
        let store = resolve_image(value.trim(), windows, false).map_err(|_| mismatch())?;
        // A directory path may end in a separator; the package does not.
        let store = store.trim_end_matches(['\\', '/']);
        if !full_path(store).is_some_and(|store| same_ordinal_ignoring_case(&store, package)) {
            return Err(mismatch());
        }
    }
    let catalogs = machine.catalogs(package).map_err(failed("Catalog"))?;
    let [catalog] = catalogs.as_slice() else {
        return Err(refusal(
            "Catalog",
            "CatalogMissingOrAmbiguous",
            "The NVIDIA display driver package catalog is ambiguous or missing.",
        ));
    };
    if file_name(catalog) != catalog || !ends_with_ordinal_ignoring_case(catalog, ".cat") {
        return Err(refusal(
            "Catalog",
            "InvalidPackageFileName",
            "Invalid installed package filename.",
        ));
    }
    let catalog = combine(package, catalog);
    let (held, signer) = machine.hold(library).map_err(at("LibraryTrust"))?;
    if !matches_publisher_identity(&signer, NVIDIA_PUBLISHER) {
        return Err(refusal(
            "LibraryTrust",
            "PublisherMismatch",
            "The verified nvml.dll publisher is not NVIDIA.",
        ));
    }
    machine.verify_catalog(&catalog, &held).map_err(|error| {
        refusal(
            "CatalogMembership",
            "CatalogMemberUntrusted",
            &error_message(&error),
        )
    })?;
    // The loader returns a module already mapped from this path without
    // mapping the held file, so only one this gate admitted is reused.
    if let Some(address) = machine.mapped(library).map_err(failed("Load"))?
        && !admitted.contains(&address)
    {
        return Err(refusal(
            "Load",
            "ModuleAlreadyLoaded",
            "An nvml.dll the Service did not verify is already loaded.",
        ));
    }
    let module = machine
        .load(library)
        .map_err(|error| refusal("Load", "LoadFailed", &error_message(&error)))?;
    let loaded = machine.module_path(&module);
    // The loader has mapped the held file, or the path check below detects
    // the module it returned instead.
    drop(held);
    match loaded {
        Ok(path) if same_ordinal_ignoring_case(&path, library) => Ok(module),
        loaded => {
            machine.free(module);
            Err(match loaded {
                Ok(_) => refusal(
                    "Load",
                    "LoadedModuleMismatch",
                    "The loaded nvml.dll is not the verified package file.",
                ),
                Err(error) => refusal("Load", "LoadedModuleUnknown", &error_message(&error)),
            })
        }
    }
}

#[cfg(test)]
mod tests;
