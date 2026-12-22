//! The layout of PawnIO setups before 2.1.0 (issue #1089), as managed
//! `ResolveLegacyDriverPath` and `InspectLegacy` admit it: an auto-start
//! kernel service whose image is exactly `%ProgramFiles%\PawnIO\PawnIO.sys`.
//!
//! PawnIO 2.0.x predates the `ROOT\PawnIO` device and the DriverStore
//! package but serves the same device and load/execute interface, so a
//! trusted shared copy is reused. Without a package catalog, the driver file
//! itself must carry a signature of the Microsoft Windows Hardware
//! Compatibility Publisher, as its primary or as a nested one. A present
//! `ROOT\PawnIO` device beside this service means two PawnIO installations
//! claim it, which is refused.

use super::{
    Configuration, Installation, KERNEL_DRIVER, Machine, RUNNING, Service, invalid_data,
    locate_present_devices,
};
use crate::driver_trust::paths::{combine, is_fully_qualified, resolve_image};
use openblade_domain::ordinal_case::same_ordinal_ignoring_case;
use std::io;

/// `SERVICE_AUTO_START`.
const AUTO_START: u32 = 2;

/// Managed `ResolveLegacyDriverPath`: the driver path of exactly this layout
/// under `program_files`, or None for any other configuration. An auto-start
/// kernel service whose image does not resolve at all is refused here.
pub(super) fn driver_path(
    configuration: &Configuration,
    windows: &str,
    program_files: &str,
) -> io::Result<Option<String>> {
    if configuration.service_type != KERNEL_DRIVER || configuration.start_type != AUTO_START {
        return Ok(None);
    }
    let path = resolve_image(&configuration.image_path, windows, false).map_err(invalid_data)?;
    let expected = combine(&combine(program_files, "PawnIO"), "PawnIO.sys");
    Ok(
        (is_fully_qualified(&expected) && same_ordinal_ignoring_case(&path, &expected))
            .then_some(expected),
    )
}

/// Managed `InspectLegacy`: the installation bound to `driver`, or the
/// reason it is refused. A stopped service is installed but not started; it
/// is never the residue of an uninstall.
pub(super) fn inspect<M: Machine>(
    machine: &M,
    service: &M::Service,
    driver: &str,
) -> io::Result<Installation> {
    if !machine.file_exists(driver) {
        return Err(invalid_data(format!(
            "The PawnIO service is registered, but its driver file is missing: {driver}. Uninstall or reinstall PawnIO, then run setup again."
        )));
    }
    let content_identity = machine.verify_embedded_signature(driver)?;
    let present = locate_present_devices(machine, &machine.instances()?)?.len();
    if present != 0 {
        return Err(invalid_data(format!(
            "PawnIO has both an older service and a Root\\PawnIO device (present: {present}). Uninstall PawnIO, restart Windows, then run setup again."
        )));
    }
    Ok(Installation {
        started: service.state()? == RUNNING,
        content_identity,
    })
}
