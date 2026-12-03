//! Managed `So6120WindowsSupervisedMetadata.Capture` for the Service owner
//! (`CaptureForService`): one metadata snapshot, read stage by stage.
//!
//! The stages run in managed's order: Platform (Windows, x64 process),
//! Host, Smbios, Hid, ConsoleAndPower, Driver, Controllers. The first stage
//! whose read fails ends the capture and names itself. A malformed SMBIOS
//! table is not a failure: its EC version is absent, and assessment refuses
//! it as a mismatch.

use super::super::contract::Contract;
use super::super::reservation::OperationId;
use super::super::sampler::SessionMetadata;
use super::driver::{self, DriverMetadata, DriverSource, HeldDriver};
use super::hid::{self, HidCandidate, HidSource};
use super::host::{self, Evidence, FailureDetail, HostSource};
use super::{SourceError, smbios};
use std::string::String;
use std::vec::Vec;

/// Managed `So6120MetadataStage`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Stage {
    Platform = 0,
    Host = 1,
    Smbios = 2,
    Hid = 3,
    ConsoleAndPower = 4,
    Driver = 5,
    Controllers = 6,
}

impl Stage {
    pub const fn wire(self) -> i32 {
        self as i32
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Platform => "Platform",
            Self::Host => "Host",
            Self::Smbios => "Smbios",
            Self::Hid => "Hid",
            Self::ConsoleAndPower => "ConsoleAndPower",
            Self::Driver => "Driver",
            Self::Controllers => "Controllers",
        }
    }

    /// Whether a pinned owner reads this stage again before every command.
    /// Only the boot SMBIOS table is reused; the Driver stage reads afresh
    /// but takes the length from the held pin and keeps its digest.
    pub const fn fresh_per_submission(self) -> bool {
        !matches!(self, Self::Smbios)
    }
}

/// Why the raw SMBIOS table could not be read: managed records the Win32
/// error when the size query returned zero or the read came back short, and
/// none for an out-of-range size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SmbiosUnavailable {
    pub error: Option<i32>,
}

/// The Smbios stage's read: the boot's raw `RSMB` table, whose reported
/// size already satisfied [`smbios::table_size_admitted`].
pub trait SmbiosSource {
    fn raw_table(&self) -> Result<Vec<u8>, SmbiosUnavailable>;
}

/// The ConsoleAndPower stage's read: `Environment.UserInteractive`, the
/// process session, `WTSGetActiveConsoleSessionId` and the AC line status.
pub trait SessionSource {
    fn session(&self) -> Result<SessionMetadata, SourceError>;
}

/// The Controllers stage's metadata (managed `ReadControllerMetadata`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Controllers {
    /// Competing Razer controller processes and running services.
    pub detected: Vec<String>,
    /// The OpenBlade service's `ServiceControllerStatus`, when registered.
    pub open_blade_status: Option<u32>,
    /// Processes named `OpenBlade.Service`.
    pub writer_pids: Vec<i32>,
}

/// The Controllers stage's read.
pub trait ControllerSource {
    fn controllers(&self) -> Result<Controllers, SourceError>;
}

/// Every source one capture reads, and its clock (monotonic 100 ns ticks).
pub struct Sources<'a> {
    pub windows: bool,
    pub process_x64: bool,
    pub clock: &'a dyn Fn() -> i64,
    pub host: &'a dyn HostSource,
    pub smbios: &'a dyn SmbiosSource,
    pub hid: &'a dyn HidSource,
    pub session: &'a dyn SessionSource,
    pub driver: &'a dyn DriverSource,
    pub controllers: &'a dyn ControllerSource,
}

/// What a pinned owner reuses: its held driver file and the boot EC
/// version its first admission matched.
#[derive(Clone, Copy)]
pub struct Reused<'a> {
    pub pin: &'a dyn HeldDriver,
    pub boot_ec_version: (u16, u16),
}

/// Managed `So6120AdmissionStamp`, without its clock. Managed `Assess` also
/// requires `ReferenceEquals(stamp.Clock, clock)`; here that is the caller's
/// contract (slice 5): capture and [`super::service::assess`] must use the
/// same monotonic clock, or the freshness bounds compare unrelated ticks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pub run_id: OperationId,
    pub console_session: u32,
    pub timestamp: i64,
}

/// Managed `So6120SupervisedMetadata`: a complete snapshot. Its process
/// architecture is x64 and its host identity admitted, or capture would
/// have failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Metadata {
    pub stamp: Stamp,
    pub started: i64,
    pub host: Evidence,
    pub reported_ec_version: Option<(u16, u16)>,
    pub hid: Vec<HidCandidate>,
    pub session: SessionMetadata,
    pub driver: DriverMetadata,
    pub controllers: Controllers,
}

/// Managed `So6120MetadataRead` without metadata: the failed stage, the
/// read's error code and, for the Host stage, its refusal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CaptureFailure {
    pub stage: Stage,
    pub error: Option<i32>,
    pub host: Option<FailureDetail>,
}

impl CaptureFailure {
    /// Managed `ReadMetadata`'s exception message.
    pub fn message(&self) -> String {
        std::format!(
            "Service owner metadata unavailable ({}).",
            self.stage.name()
        )
    }
}

/// Reads one snapshot for `contract`'s owner. Without `reused`, the SMBIOS
/// table is read and the driver file hashed; with it, neither is.
pub fn capture(
    run_id: OperationId,
    contract: &Contract,
    sources: &Sources<'_>,
    reused: Option<Reused<'_>>,
) -> Result<Metadata, CaptureFailure> {
    let failed = |stage, error: SourceError| CaptureFailure {
        stage,
        error: Some(error.code),
        host: None,
    };
    if !sources.windows || !sources.process_x64 {
        return Err(CaptureFailure {
            stage: Stage::Platform,
            error: None,
            host: None,
        });
    }
    let started = (sources.clock)();
    let host =
        host::read_exact_identity(sources.host, contract).map_err(|detail| CaptureFailure {
            stage: Stage::Host,
            error: None,
            host: Some(detail),
        })?;
    let reported_ec_version = match reused {
        Some(reused) => Some(reused.boot_ec_version),
        None => {
            let raw = sources
                .smbios
                .raw_table()
                .map_err(|unavailable| CaptureFailure {
                    stage: Stage::Smbios,
                    error: unavailable.error,
                    host: None,
                })?;
            smbios::reported_ec_version(&raw)
        }
    };
    let hid =
        hid::read_candidates(sources.hid, contract).map_err(|error| failed(Stage::Hid, error))?;
    let session = sources
        .session
        .session()
        .map_err(|error| failed(Stage::ConsoleAndPower, error))?;
    let driver = driver::read_metadata(sources.driver, reused.map(|reused| reused.pin))
        .map_err(|error| failed(Stage::Driver, error))?;
    let controllers = sources
        .controllers
        .controllers()
        .map_err(|error| failed(Stage::Controllers, error))?;
    Ok(Metadata {
        stamp: Stamp {
            run_id,
            console_session: session.console_session,
            timestamp: (sources.clock)(),
        },
        started,
        host,
        reported_ec_version,
        hid,
        session,
        driver,
        controllers,
    })
}
