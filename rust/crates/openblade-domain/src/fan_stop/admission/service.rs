//! The Service owner's admission decisions: managed
//! `So6120ServiceModelAdmission` (`SelectFirmware`, `Assess`),
//! `So6120WindowsSupervisedMetadata.CaptureFirmwareForService`,
//! `FanStopModelContract.ForCurrentWindowsHost`, the refusals of
//! `So6120ServiceDutyPlatform.Acquire` and its per-command `Assess`.

use super::super::TICKS_PER_SECOND;
use super::super::contract::Contract;
use super::super::journal::Identity;
use super::capture::{Metadata, SmbiosSource, SmbiosUnavailable};
use super::host::{self, HostRead, HostSource};
use super::{driver, hid, smbios};
use std::string::{String, ToString};

/// Managed `So6120ServiceDutyPlatform.Assess`'s metadata age bound.
pub const MAXIMUM_METADATA_AGE: i64 = 5 * TICKS_PER_SECOND;

/// Managed `RequireAdmission`'s message for any assessment but a match.
pub const ADMISSION_REFUSED: &str = "Fresh service-owner admission refused.";

/// Managed `So6120AdmissionAssessment`, with its wire value. The attended
/// trial's caller-challenge result (8) is never a Service owner's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Assessment {
    InputsMatched = 0,
    StaleMetadata = 1,
    HostMismatch = 2,
    EcVersionMismatch = 3,
    HidIdentityUnavailable = 4,
    SessionOrPowerMismatch = 5,
    DriverMismatch = 6,
    ControllerDetected = 7,
    OpenBladeHandoffMissingOrMismatched = 9,
}

impl Assessment {
    pub const fn wire(self) -> i32 {
        self as i32
    }
}

// --------------------------------------------------------------- firmware

/// Why no reviewed contract could be selected, with managed's message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirmwareRefusal {
    /// The process is not x64 (`PlatformNotSupportedException`).
    PlatformNotSupported,
    /// No contract's exact host identity reads on this host.
    HostNotReviewed,
    /// The boot SMBIOS table could not be read.
    SmbiosUnavailable(SmbiosUnavailable),
    /// The firmware metadata is not this family's exact host.
    HostMismatch,
    /// No contract of the family has the reported EC version.
    NoFirmwareCandidate,
}

impl FirmwareRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::PlatformNotSupported => "Operation is not supported on this platform.".into(),
            Self::HostNotReviewed => {
                "No reviewed Fan Stop contract matches this exact host.".into()
            }
            Self::SmbiosUnavailable(unavailable) => std::format!(
                "The OS SMBIOS table is unavailable (error={}).",
                unavailable
                    .error
                    .map(|error| error.to_string())
                    .unwrap_or_default()
            ),
            Self::HostMismatch => "The firmware candidate does not match the exact host.".into(),
            Self::NoFirmwareCandidate => {
                "No reviewed Fan Stop firmware candidate matches the reported EC version.".into()
            }
        }
    }
}

/// Managed `So6120ServiceFirmwareMetadata`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FirmwareMetadata {
    pub process_x64: bool,
    pub host: HostRead,
    pub reported_ec_version: Option<(u16, u16)>,
}

/// Managed `ForCurrentWindowsHost`: the first contract, in catalog order,
/// whose exact host identity reads and matches. Its firmware is chosen
/// later; this names the model family.
pub fn current_host_contract(source: &dyn HostSource) -> Option<&'static Contract> {
    Contract::ALL.iter().find(|contract| {
        host::read_exact_identity(source, contract).is_ok_and(|evidence| evidence.matches(contract))
    })
}

/// Managed `CaptureFirmwareForService`: the family's exact host, and the
/// boot SMBIOS EC version only when that host matches. No HID, driver or
/// EC access.
pub fn capture_firmware(
    family: &Contract,
    process_x64: bool,
    host_source: &dyn HostSource,
    smbios_source: &dyn SmbiosSource,
) -> Result<FirmwareMetadata, FirmwareRefusal> {
    if !process_x64 {
        return Err(FirmwareRefusal::PlatformNotSupported);
    }
    let host = host::read_exact_identity(host_source, family);
    let reported_ec_version = if matches_host(family, &host) {
        let raw = smbios_source
            .raw_table()
            .map_err(FirmwareRefusal::SmbiosUnavailable)?;
        smbios::reported_ec_version(&raw)
    } else {
        None
    };
    Ok(FirmwareMetadata {
        process_x64,
        host,
        reported_ec_version,
    })
}

/// Managed `FanStopModelContract.MatchesHost`.
pub fn matches_host(contract: &Contract, host: &HostRead) -> bool {
    host.as_ref()
        .is_ok_and(|evidence| evidence.matches(contract))
}

/// Managed `SelectFirmware`: the family's one contract for the reported EC
/// version, on its exact x64 host.
pub fn select_firmware(
    family: &Contract,
    metadata: &FirmwareMetadata,
) -> Result<&'static Contract, FirmwareRefusal> {
    if !metadata.process_x64 || !matches_host(family, &metadata.host) {
        return Err(FirmwareRefusal::HostMismatch);
    }
    metadata
        .reported_ec_version
        .and_then(|version| Contract::for_firmware(family.model(), version))
        .ok_or(FirmwareRefusal::NoFirmwareCandidate)
}

/// The guardian's firmware preflight (`Program.cs`): the host's family,
/// then its firmware candidate.
pub fn admit_firmware(
    process_x64: bool,
    host_source: &dyn HostSource,
    smbios_source: &dyn SmbiosSource,
) -> Result<&'static Contract, FirmwareRefusal> {
    let family = current_host_contract(host_source).ok_or(FirmwareRefusal::HostNotReviewed)?;
    select_firmware(
        family,
        &capture_firmware(family, process_x64, host_source, smbios_source)?,
    )
}

// ------------------------------------------------------------------ owner

/// The owner a capture is assessed for: the selected contract, the run's
/// journal identity and the Service that delegated it.
#[derive(Clone, Copy, Debug)]
pub struct Owner<'a> {
    pub contract: &'static Contract,
    pub identity: &'a Identity,
    pub service_pid: i32,
    pub service_start_utc_ticks: i64,
}

/// Managed `So6120ServiceModelAdmission.Assess`: the journal, then the
/// exact host, EC version and HID.
pub fn assess_model(owner: &Owner<'_>, metadata: &Metadata) -> Assessment {
    let contract = owner.contract;
    if !owner.identity.matches_service(
        &contract.evidence(),
        owner.service_pid,
        owner.service_start_utc_ticks,
    ) {
        Assessment::OpenBladeHandoffMissingOrMismatched
    } else if !metadata.host.matches(contract) {
        Assessment::HostMismatch
    } else if metadata.reported_ec_version != Some(contract.ec_version()) {
        Assessment::EcVersionMismatch
    } else if !hid::candidates_admitted(contract, &metadata.hid) {
        Assessment::HidIdentityUnavailable
    } else {
        Assessment::InputsMatched
    }
}

/// The handoff questions `Assess` asks last, only when everything else holds.
pub trait Handoff {
    /// The Service still delegates this run (its reservation is unchanged).
    fn ownership_still_delegated(&mut self) -> bool;
    /// The original Service process is still running: same PID, session 0
    /// and start time.
    fn original_service_running(&mut self) -> bool;
}

/// Managed `ServiceControllerStatus.Stopped` and `StopPending`.
const SERVICE_STOPPED: u32 = 1;
const SERVICE_STOP_PENDING: u32 = 3;

/// Managed `So6120ServiceDutyPlatform.Assess`, before each command: an
/// unresolved power read, stale metadata, the model, the non-interactive
/// service session, the driver, competing controllers, then the handoff.
/// `now` must come from the clock the capture used (see
/// [`super::capture::Stamp`]).
pub fn assess(
    owner: &Owner<'_>,
    now: i64,
    power_unresolved: bool,
    metadata: &Metadata,
    handoff: &mut dyn Handoff,
) -> Assessment {
    if power_unresolved {
        return Assessment::SessionOrPowerMismatch;
    }
    if metadata.stamp.run_id != owner.identity.owner.operation_id
        || metadata.started < 0
        || metadata.started > metadata.stamp.timestamp
        || metadata.stamp.timestamp > now
        || now - metadata.started > MAXIMUM_METADATA_AGE
    {
        return Assessment::StaleMetadata;
    }
    let model = assess_model(owner, metadata);
    if model != Assessment::InputsMatched {
        return model;
    }
    if metadata.session.process_session != 0 || metadata.session.interactive {
        return Assessment::SessionOrPowerMismatch;
    }
    if !driver::matches_driver(&metadata.driver) {
        return Assessment::DriverMismatch;
    }
    if !metadata.controllers.detected.is_empty() {
        return Assessment::ControllerDetected;
    }
    let writers = &metadata.controllers.writer_pids;
    if !handoff.ownership_still_delegated()
        || writers.iter().any(|&pid| pid != owner.service_pid)
        || !original_service_or_exited(metadata, handoff)
    {
        return Assessment::OpenBladeHandoffMissingOrMismatched;
    }
    Assessment::InputsMatched
}

/// Managed `OriginalServiceOrExited`: with no OpenBlade writer the service
/// must be stopped or stopping; otherwise the one writer is the original.
fn original_service_or_exited(metadata: &Metadata, handoff: &mut dyn Handoff) -> bool {
    let controllers = &metadata.controllers;
    if controllers.writer_pids.is_empty() {
        matches!(
            controllers.open_blade_status,
            Some(SERVICE_STOPPED | SERVICE_STOP_PENDING)
        )
    } else {
        controllers.writer_pids.len() == 1 && handoff.original_service_running()
    }
}

// -------------------------------------------------------- initial refusal

/// Managed `So6120ServiceInitialAdmissionDiagnostics.Refusal`.
pub fn initial_refusal(stage: &str, detail: &str) -> String {
    std::format!("Initial command-free Stop admission refused (stage={stage}; {detail}).")
}

/// Managed `ServiceControllerStatus` names; an empty name for no status.
fn status_name(status: Option<u32>) -> String {
    match status {
        None => String::new(),
        Some(1) => "Stopped".into(),
        Some(2) => "StartPending".into(),
        Some(3) => "StopPending".into(),
        Some(4) => "Running".into(),
        Some(5) => "ContinuePending".into(),
        Some(6) => "PausePending".into(),
        Some(7) => "Paused".into(),
        Some(other) => other.to_string(),
    }
}

/// `Acquire`'s command-free refusals after the first admitted capture, in
/// order: the active console session (bound to the capture's own console),
/// the running OpenBlade service, and that service as the only writer.
pub fn acquire_refusal(metadata: &Metadata, service_pid: i32) -> Option<String> {
    let bound = metadata.stamp.console_session;
    let controllers = &metadata.controllers;
    if !metadata.session.active(bound) {
        Some(initial_refusal(
            "ActiveConsoleSession",
            &std::format!(
                "consoleSession={}; boundSession={bound}",
                metadata.session.console_session
            ),
        ))
    } else if controllers.open_blade_status != Some(4) {
        Some(initial_refusal(
            "ServiceRunning",
            &std::format!(
                "serviceStatus={}",
                status_name(controllers.open_blade_status)
            ),
        ))
    } else if controllers.writer_pids != [service_pid] {
        Some(initial_refusal(
            "ServiceWriterOwnership",
            &std::format!(
                "writerCount={}; originalWriterPresent={}",
                controllers.writer_pids.len(),
                if controllers.writer_pids.contains(&service_pid) {
                    "True"
                } else {
                    "False"
                }
            ),
        ))
    } else {
        None
    }
}
