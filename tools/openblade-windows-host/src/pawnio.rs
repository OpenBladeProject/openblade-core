//! Managed `PawnIoRuntimeAdmission` (`src/OpenBlade.Platform`): the
//! read-only admission of the installed PawnIO kernel service and its signed
//! PnP package, which the CPU temperature helper needs.
//!
//! Every step only reads: the SCM is opened for Connect and the service for
//! QueryConfig and QueryStatus, the registry for Read, and the device nodes
//! are located and their status queried. Nothing is provisioned, started,
//! repaired or removed. The checks, in managed's order:
//!
//! 1. The `PawnIO` service. When it does not exist, an uninstall
//!    registration or a present `ROOT\PawnIO` device is a partial
//!    installation, refused; otherwise PawnIO is absent.
//!    An existing service with the layout of PawnIO setups before 2.1.0 is
//!    admitted by `legacy` instead of the steps below.
//! 2. Its configuration: a demand-start kernel driver whose image resolves
//!    to `PawnIO.sys` in a `pawnio.inf_amd64_*` package directly under
//!    `%windir%\System32\DriverStore\FileRepository`.
//! 3. The package catalog `PawnIO.cat` beside it: WinVerifyTrust under the
//!    Microsoft Windows Hardware Compatibility Publisher, and the driver as
//!    its member.
//! 4. Its device: exactly one `ROOT\PawnIO` instance that
//!    `CM_Locate_DevNodeW` locates as present (a disconnected registration
//!    is not counted, and only `CR_NO_SUCH_DEVNODE` proves absence), bound
//!    to the `PawnIO` service with the `Root\PawnIO` hardware ID, whose
//!    status query succeeds. A stopped service whose device and uninstall
//!    registration are both gone is the residue a vendor uninstall leaves:
//!    PawnIO is absent. Any other missing device is refused.
//! 5. The service must be running.
//!
//! Managed runs these checks inside the helper, on its first request. A
//! native process that launches the helper, the Service for its live
//! readings or the Fan Stop guardian for its safety sampler, also runs them
//! before each launch ([`admission`]), and the helper still runs its own.
//! Each of the two compiles this module into its own crate, and no test
//! build of either compiles the Windows machine (`windows`), so no test can
//! query the SCM, the registry or a device node, however it names it. The
//! driver's file version is managed provenance only and is not read here.

use crate::driver_trust::paths::{
    combine, file_name, full_path, is_fully_qualified, parent, resolve_image,
};
use openblade_domain::ordinal_case::{
    same_ordinal_ignoring_case, starts_with_ordinal_ignoring_case,
};
use std::io;

mod legacy;
#[cfg(windows)]
mod registry;
// Tests reach the admission through their own `Machine`: the Windows one
// does not exist for them.
#[cfg(all(windows, not(test)))]
mod windows;
#[cfg(all(windows, not(test)))]
pub(crate) use windows::Windows;

/// The kernel service and the device's service binding.
pub(crate) const SERVICE: &str = "PawnIO";
/// The device instances' registry parent, under HKLM.
#[cfg_attr(test, allow(dead_code))] // Read by the Windows machine alone.
pub(crate) const DEVICES: &str = r"SYSTEM\CurrentControlSet\Enum\ROOT\PawnIO";
/// The vendor installer's uninstall registration, under HKLM.
#[cfg_attr(test, allow(dead_code))] // Read by the Windows machine alone.
pub(crate) const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";
/// The device's reviewed hardware ID.
const HARDWARE_ID: &str = r"Root\PawnIO";
/// `SERVICE_KERNEL_DRIVER`.
const KERNEL_DRIVER: u32 = 1;
/// `SERVICE_DEMAND_START`.
const DEMAND_START: u32 = 3;
/// `SERVICE_STOPPED`.
const STOPPED: u32 = 1;
/// `SERVICE_RUNNING`.
const RUNNING: u32 = 4;
/// `CR_SUCCESS`.
const CR_SUCCESS: u32 = 0;
/// `CR_NO_SUCH_DEVNODE`: the one locate result that proves absence.
const CR_NO_SUCH_DEVNODE: u32 = 0x0D;

/// The service configuration members admission reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Configuration {
    pub(crate) service_type: u32,
    pub(crate) start_type: u32,
    pub(crate) image_path: String,
}

/// One device instance's binding values: `Service` (a string) and
/// `HardwareID` (a multi-string), each None when absent or of another type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Binding {
    pub(crate) service: Option<String>,
    pub(crate) hardware_ids: Option<Vec<String>>,
}

/// The opened `PawnIO` service.
pub(crate) trait Service {
    fn configuration(&self) -> io::Result<Configuration>;
    /// `QueryServiceStatus`'s current state.
    fn state(&self) -> io::Result<u32>;
}

/// The Windows reads admission makes, injectable so tests never call Windows.
pub(crate) trait Machine {
    type Service: Service;
    /// `%windir%`.
    fn windows(&self) -> io::Result<String>;
    /// `%ProgramFiles%`.
    fn program_files(&self) -> io::Result<String>;
    /// The `PawnIO` service, or None when it does not exist
    /// (`ERROR_SERVICE_DOES_NOT_EXIST`).
    fn service(&self) -> io::Result<Option<Self::Service>>;
    /// Whether `UNINSTALL` exists.
    fn uninstall_registered(&self) -> io::Result<bool>;
    /// The subkey names of `DEVICES`, none when it does not exist.
    fn instances(&self) -> io::Result<Vec<String>>;
    /// `CM_Locate_DevNodeW(id, CM_LOCATE_DEVNODE_NORMAL)`: its result and,
    /// on success, the device node.
    fn locate(&self, id: &str) -> (u32, u32);
    /// The binding of the instance `DEVICES\<instance>`, or None when its
    /// key does not exist.
    fn binding(&self, instance: &str) -> io::Result<Option<Binding>>;
    /// `CM_Get_DevNode_Status`'s result.
    fn device_status(&self, node: u32) -> u32;
    /// Managed `WindowsDriverApiTrust.VerifyCatalogMembers(catalog,
    /// [driver], [Microsoft Windows Hardware Compatibility Publisher])`:
    /// the observed content identity.
    fn verify_catalog(&self, catalog: &str, driver: &str) -> io::Result<String>;
    /// Managed `File.Exists`: a file, not a directory; any failure is false.
    fn file_exists(&self, path: &str) -> bool;
    /// Managed `WindowsDriverApiTrust.VerifyEmbeddedSignature(driver,
    /// [Microsoft Windows Hardware Compatibility Publisher])`: the observed
    /// content identity.
    fn verify_embedded_signature(&self, driver: &str) -> io::Result<String>;
}

/// An admitted installation (managed `PawnIoInstallation`, without its
/// file version).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Installation {
    pub(crate) started: bool,
    pub(crate) content_identity: String,
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn refused(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// The check a launcher of the CPU temperature helper runs before every
/// launch: `verify_available` on `machine`, afresh each time. A refusal
/// launches nothing.
pub(crate) fn admission(machine: impl Machine) -> impl Fn() -> io::Result<()> {
    move || verify_available(&machine).map(drop)
}

/// Managed `VerifyAvailable`: an installed, trusted and started PawnIO, or
/// the reason it is not.
pub(crate) fn verify_available(machine: &impl Machine) -> io::Result<Installation> {
    let installation = inspect(machine)?.ok_or_else(|| refused("PawnIO is not installed."))?;
    if !installation.started {
        return Err(refused(
            "The trusted PawnIO device is not started; a restart may be required.",
        ));
    }
    Ok(installation)
}

/// Managed `Inspect`: the installation, None when PawnIO is absent, or the
/// reason a present installation is refused.
pub(crate) fn inspect(machine: &impl Machine) -> io::Result<Option<Installation>> {
    let Some(service) = machine.service()? else {
        // A partial vendor installation must not look absent.
        let registered = machine.uninstall_registered()?;
        verify_no_installation(machine, registered, &machine.instances()?)?;
        return Ok(None);
    };
    let configuration = service.configuration()?;
    let windows = machine.windows()?;
    // Managed reads an unavailable folder as empty, which no layout matches.
    let program_files = machine.program_files().unwrap_or_default();
    if let Some(driver) = legacy::driver_path(&configuration, &windows, &program_files)? {
        return legacy::inspect(machine, &service, &driver).map(Some);
    }
    if configuration.service_type != KERNEL_DRIVER || configuration.start_type != DEMAND_START {
        return Err(invalid_data(
            "PawnIO is not the expected demand-start kernel service.",
        ));
    }
    let driver = normalize_driver_path(&configuration.image_path, &windows)?;
    let catalog = combine(
        parent(&driver).expect("a DriverStore package file has a parent"),
        "PawnIO.cat",
    );
    let content_identity = machine.verify_catalog(&catalog, &driver)?;
    let state = service.state()?;
    if !inspect_device(machine, state)? {
        // Issue #969: the vendor uninstall left only its stopped service and
        // DriverStore package. PawnIO is absent.
        return Ok(None);
    }
    Ok(Some(Installation {
        started: state == RUNNING,
        content_identity,
    }))
}

/// Managed `NormalizeDriverPath`: the image, resolved without process
/// environment variables, as `PawnIO.sys` in a `pawnio.inf_amd64_*` package
/// directly under the DriverStore's FileRepository.
pub(crate) fn normalize_driver_path(image_path: &str, windows: &str) -> io::Result<String> {
    let path = resolve_image(image_path, windows, false).map_err(invalid_data)?;
    let root = format!(
        "{}\\",
        combine(
            &combine(&combine(windows, "System32"), "DriverStore"),
            "FileRepository"
        )
    );
    let normalized = full_path(&path).is_some_and(|full| same_ordinal_ignoring_case(&full, &path));
    if !is_fully_qualified(&path)
        || !normalized
        || !starts_with_ordinal_ignoring_case(&path, &root)
        || !same_ordinal_ignoring_case(file_name(&path), "PawnIO.sys")
    {
        return Err(invalid_data(
            "PawnIO must bind the signed package in the Windows DriverStore.",
        ));
    }
    let package = parent(&path).unwrap_or_default();
    let store = parent(package).map(|store| format!("{store}\\"));
    if !store.is_some_and(|store| same_ordinal_ignoring_case(&store, &root))
        || !starts_with_ordinal_ignoring_case(file_name(package), "pawnio.inf_amd64_")
    {
        return Err(invalid_data(
            "PawnIO has an unexpected driver package identity.",
        ));
    }
    Ok(path)
}

/// Managed `InspectDevice(serviceState)`: false for the orphaned residue,
/// true for one admitted present device.
fn inspect_device(machine: &impl Machine, state: u32) -> io::Result<bool> {
    let instances = machine.instances()?;
    if is_orphaned_service_residue(machine, state, &instances)? {
        return Ok(false);
    }
    let (selected, node) = select_present_device(machine, &instances)?;
    let binding = machine
        .binding(&selected)?
        .ok_or_else(|| invalid_data("The PawnIO device registration disappeared."))?;
    let bound = binding
        .service
        .as_deref()
        .is_some_and(|service| same_ordinal_ignoring_case(service, SERVICE))
        && binding.hardware_ids.as_deref().is_some_and(|ids| {
            ids.iter()
                .any(|id| same_ordinal_ignoring_case(id, HARDWARE_ID))
        });
    if !bound {
        return Err(invalid_data(
            "The PawnIO device is not bound to its reviewed service and hardware ID.",
        ));
    }
    let result = machine.device_status(node);
    if result != CR_SUCCESS {
        return Err(invalid_data(format!(
            "PawnIO device status is unavailable (ConfigManager {result})."
        )));
    }
    Ok(true)
}

/// Managed `IsOrphanedServiceResidue`: a stopped service whose device and
/// uninstall registration are both gone. A live device is never residue,
/// and a running or registered installation without its device is refused.
fn is_orphaned_service_residue(
    machine: &impl Machine,
    state: u32,
    instances: &[String],
) -> io::Result<bool> {
    if !locate_present_devices(machine, instances)?.is_empty() {
        return Ok(false);
    }
    let registered = machine.uninstall_registered()?;
    if state != STOPPED {
        return Err(refused(format!(
            "PawnIO service is active without its Root\\PawnIO device (state {state}). Restart Windows, then run setup again."
        )));
    }
    if registered {
        return Err(refused(
            "PawnIO is registered but its Root\\PawnIO device is missing. Repair or reinstall PawnIO, then run setup again.",
        ));
    }
    Ok(true)
}

/// Managed `VerifyNoInstallation`: disconnected registry residue alone is
/// not an installation; a registration or a present device is.
fn verify_no_installation(
    machine: &impl Machine,
    registered: bool,
    instances: &[String],
) -> io::Result<()> {
    if registered || !locate_present_devices(machine, instances)?.is_empty() {
        return Err(refused(
            "PawnIO registration exists without its kernel service. Preserve it for repair.",
        ));
    }
    Ok(())
}

/// Managed `SelectPresentDevice`: exactly one present instance.
fn select_present_device(
    machine: &impl Machine,
    instances: &[String],
) -> io::Result<(String, u32)> {
    let mut present = locate_present_devices(machine, instances)?;
    if present.len() != 1 {
        return Err(invalid_data(format!(
            "PawnIO must have one independently present Root\\PawnIO device (present: {}; registered: {}).",
            present.len(),
            instances.len()
        )));
    }
    Ok(present.remove(0))
}

/// Managed `LocatePresentDevices`: the instances `CM_Locate_DevNodeW`
/// locates without the phantom flag. Only `CR_NO_SUCH_DEVNODE` skips one;
/// any other failure is refused.
fn locate_present_devices(
    machine: &impl Machine,
    instances: &[String],
) -> io::Result<Vec<(String, u32)>> {
    let mut present = Vec::new();
    for instance in instances {
        let (result, node) = machine.locate(&format!("ROOT\\PawnIO\\{instance}"));
        match result {
            CR_SUCCESS => present.push((instance.clone(), node)),
            CR_NO_SUCH_DEVNODE => {}
            other => {
                return Err(invalid_data(format!(
                    "PawnIO device presence is unavailable (ConfigManager {other})."
                )));
            }
        }
    }
    Ok(present)
}

#[cfg(test)]
mod tests;
