//! The SnapTap status files the Tray reads (managed `SnapTapStatusStore` and
//! `KeyboardDriverStatusStore`), in the shared format of `keyboard_status`:
//! which files each owner writes, the policy's states and failures in their
//! managed names, and reading back a status this binary wrote.
//!
//! - The Windows hook writes `snap-tap-status-{session}.json` with no driver
//!   model, never experimental and the backend `WindowsHook` (`StatusFile`).
//! - The Razer-driver owner writes the joint
//!   `keyboard-driver-status-{session}.json`, and the SnapTap and
//!   `function-row-status-{session}.json` files for the features it holds,
//!   the latter projected for the row (`DriverStatusFiles`).
//!
//! Only the Razer-driver worker sets a failure's context, of counts and
//! condition names.
use std::{borrow::Cow, io, path::Path};

use openblade_platform_windows::snap_tap::{
    Failure as PolicyFailure, Reason, Status as Policy, profile::PROFILES,
};
use serde_json::Value;

use super::time;
pub(in crate::session_native) use crate::session_native::keyboard_status::{
    Driver, Failure, State, Status, string,
};
use crate::session_native::{
    driver_journal::Features,
    keyboard_status::{FUNCTION_ROW, StatusFile},
};

impl State {
    /// Managed `SnapTapStatusStore.IsTerminalState`.
    pub(in crate::session_native) fn terminal(self) -> bool {
        matches!(
            self,
            Self::Failed
                | Self::Unavailable
                | Self::RecoveryRequired
                | Self::DriverMissing
                | Self::UnsupportedModel
                | Self::ManualDriverSetupRequired
        )
    }

    pub(super) fn of(policy: Policy) -> Self {
        match policy {
            Policy::Paused => Self::Paused,
            Policy::WaitingForRelease => Self::WaitingForRelease,
            Policy::Armed => Self::Armed,
            Policy::Active => Self::Active,
            Policy::Failed => Self::Failed,
            Policy::Off => Self::Off,
        }
    }
}

/// Managed `SnapTapDiagnosticFailure.Worker` and `.Coordinator`.
pub(in crate::session_native) const WORKER: &str = "SnapTapWorker";
pub(super) const COORDINATOR: &str = "SnapTapCoordinator";

impl Failure {
    /// The hook worker's failure, as managed `SnapTapWindowsHookLoop.Failure`.
    pub(super) fn worker(stage: &'static str, reason: &'static str, submitted: bool) -> Self {
        Self::new(WORKER, "WindowsHook", stage, reason, submitted)
    }

    pub(in crate::session_native) fn coordinator(
        operation: &'static str,
        stage: &'static str,
        reason: &'static str,
    ) -> Self {
        Self::new(COORDINATOR, operation, stage, reason, false)
    }

    /// The policy's failure as managed `InputState` records it.
    pub(super) fn policy(failure: PolicyFailure) -> Self {
        let stage = match failure.reason {
            Reason::OutputCountMismatch | Reason::OutputFailed => "SendInput",
            _ => "InputLoop",
        };
        Self::worker(stage, reason(failure.reason), failure.output_uncertain)
    }

    pub(in crate::session_native) fn with_cause(mut self, cause: Failure) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    pub(in crate::session_native) fn with_native_error(mut self, code: u32) -> Self {
        self.native_error_code = Some(code);
        self
    }

    pub(in crate::session_native) fn with_exit_code(mut self, code: i32) -> Self {
        self.process_exit_code = Some(code);
        self
    }

    pub(in crate::session_native) fn with_context(mut self, context: String) -> Self {
        self.context = Some(context);
        self
    }
}

/// The managed reason name of a policy reason.
pub(super) fn reason(reason: Reason) -> &'static str {
    match reason {
        Reason::UnsupportedModel => "UnsupportedModel",
        Reason::InactiveConsoleSession => "InactiveConsoleSession",
        Reason::IncompleteControllerObservation => "IncompleteControllerObservation",
        Reason::CompetingController => "CompetingController",
        Reason::KeyboardSpeedUnavailable => "KeyboardSpeedUnavailable",
        Reason::DriverOwnershipRecoveryRequired => "DriverOwnershipRecoveryRequired",
        Reason::WindowsOwnershipRecoveryRequired => "WindowsOwnershipRecoveryRequired",
        Reason::AdmissionExpired => "AdmissionExpired",
        Reason::ForegroundOrLayoutChanged => "ForegroundOrLayoutChanged",
        Reason::HeldOutputUncertain => "HeldOutputUncertain",
        Reason::OutputAdmissionRejected => "OutputAdmissionRejected",
        Reason::OutputCountMismatch => "OutputCountMismatch",
        Reason::OutputFailed => "OutputFailed",
        // Native only: a panic in the hook callback.
        Reason::HookCallbackFailed => "HookCallbackFailed",
        // Managed `WindowsHookFailed`, with the native operation as its cause.
        Reason::HookLoopFailed => "WindowsHookFailed",
        Reason::StatusWriteFailed => "StatusWriteFailed",
    }
}

impl Status {
    /// Managed `KeyboardDriverStatusStore.ProjectFunctionRow`: the row is
    /// experimental, and waits for the Fn key until its state is known.
    pub(super) fn function_row(&self, function_key_known: bool) -> Self {
        let state = match self.state {
            State::Armed | State::Active if !function_key_known => State::WaitingForFunctionKey,
            state => state,
        };
        Self {
            state,
            driver: Some(Driver {
                experimental: true,
                ..self.driver.unwrap_or_default()
            }),
            ..self.clone()
        }
    }
}

impl State {
    /// The state a status file numbers, if it is one.
    pub(in crate::session_native) fn number(value: i64) -> Option<Self> {
        Some(match value {
            0 => Self::Off,
            1 => Self::Starting,
            2 => Self::WaitingForRelease,
            3 => Self::Active,
            4 => Self::Paused,
            5 => Self::Failed,
            6 => Self::Armed,
            7 => Self::Unavailable,
            8 => Self::RecoveryRequired,
            9 => Self::DriverMissing,
            10 => Self::UnsupportedModel,
            11 => Self::ManualDriverSetupRequired,
            12 => Self::WaitingForFunctionKey,
            _ => return None,
        })
    }
}

impl Status {
    /// Reads back a status this binary wrote (managed
    /// `KeyboardDriverStatusStore.Read` of its own worker's file). Only
    /// `encode`'s shape reads: a member this binary always writes as null,
    /// such as an exception type, a driver model outside the exact profiles,
    /// or any other document reads as no status, which the readers treat as
    /// a lost one.
    pub(in crate::session_native) fn decode(bytes: &[u8]) -> Option<Self> {
        let root: Value = serde_json::from_slice(bytes).ok()?;
        let root = root.as_object()?;
        if root.get("version")?.as_i64()? != 1 {
            return None;
        }
        let status = root.get("status")?.as_object()?;
        let driver = match status.get("backend")?.as_str()? {
            "WindowsHook" => None,
            "RazerDriver" => Some(Driver {
                model: match status.get("driverModel")? {
                    Value::Null => None,
                    Value::String(name) => Some(
                        PROFILES
                            .iter()
                            .find(|profile| profile.product_name == name)?
                            .product_name,
                    ),
                    _ => return None,
                },
                experimental: status.get("experimentalDriver")?.as_bool()?,
            }),
            _ => return None,
        };
        Some(Self {
            state: State::number(status.get("state")?.as_i64()?)?,
            updated_at: time::parse_offset(status.get("updatedAt")?.as_str()?)?,
            process_id: u32::try_from(status.get("processId")?.as_i64()?).ok()?,
            failure: decode_failure(status.get("failure")?, 0)?,
            driver,
        })
    }
}

/// Managed `DiagnosticFailure.MaximumDepth`.
const MAXIMUM_DEPTH: usize = 16;
/// Managed `DiagnosticFailure.MaximumTokenLength`, the longest name.
const MAXIMUM_TOKEN_LENGTH: usize = 96;
/// Managed `LimitDetails`' context budget (`MaximumMessageCharacters`).
/// This binary writes fixed names and counts, far below it; a longer one is
/// not its document.
const MAXIMUM_CONTEXT_CHARACTERS: usize = 8192;

/// One failure of `encode_failure`'s shape: `None` refuses the document,
/// `Some(None)` is JSON null.
fn decode_failure(value: &Value, depth: usize) -> Option<Option<Failure>> {
    let failure = match value {
        Value::Null => return Some(None),
        Value::Object(failure) if depth < MAXIMUM_DEPTH => failure,
        _ => return None,
    };
    let name = |member: &str| -> Option<Cow<'static, str>> {
        let name = failure.get(member)?.as_str()?;
        (name.len() <= MAXIMUM_TOKEN_LENGTH).then(|| Cow::Owned(name.to_owned()))
    };
    let null = |member: &str| failure.get(member).is_some_and(Value::is_null);
    let integer = |member: &str| -> Option<Option<i32>> {
        match failure.get(member)? {
            Value::Null => Some(None),
            value => i32::try_from(value.as_i64()?).ok().map(Some),
        }
    };
    if ![
        "exceptionType",
        "hResult",
        "message",
        "stackTrace",
        "related",
    ]
    .into_iter()
    .all(null)
        || failure.get("detailsTruncated")?.as_bool()?
    {
        return None;
    }
    Some(Some(Failure {
        component: name("component")?,
        operation: name("operation")?,
        stage: name("stage")?,
        reason: name("reason")?,
        may_have_submitted: failure.get("mayHaveSubmitted")?.as_bool()?,
        // The writer's `int?` of a Win32 code.
        native_error_code: integer("nativeErrorCode")?.map(|code| code as u32),
        cause: decode_failure(failure.get("cause")?, depth + 1)?.map(Box::new),
        process_exit_code: integer("processExitCode")?,
        context: match failure.get("context")? {
            Value::Null => None,
            Value::String(context) if context.chars().count() <= MAXIMUM_CONTEXT_CHARACTERS => {
                Some(context.clone())
            }
            _ => return None,
        },
    }))
}

/// The SnapTap status file (managed `SnapTapStatusStore.GetDefaultPath`).
pub(super) fn snap_tap_file(directory: &Path, session: u32) -> StatusFile {
    StatusFile::new(directory, "snap-tap-status", session)
}

/// The Razer-driver owner's status files (managed
/// `KeyboardDriverStatusStore.Write`): the joint file always, then the
/// SnapTap file and the projected function-row file for the features its
/// one subscription holds. The first failed write ends the update, as the
/// managed exception does.
pub(in crate::session_native) struct DriverStatusFiles {
    joint: StatusFile,
    snap_tap: StatusFile,
    function_row: StatusFile,
}

#[cfg_attr(not(test), allow(dead_code))]
impl DriverStatusFiles {
    pub(in crate::session_native) fn new(directory: &Path, session: u32) -> Self {
        Self {
            joint: StatusFile::new(directory, JOINT, session),
            snap_tap: snap_tap_file(directory, session),
            function_row: StatusFile::new(directory, FUNCTION_ROW, session),
        }
    }

    /// Managed forces the `RazerDriver` backend: a status without the
    /// driver's members is written with none. Features beyond SnapTap and the
    /// function row write nothing (managed `Validate`).
    pub(in crate::session_native) fn write(
        &self,
        status: &Status,
        features: Features,
        function_key_known: bool,
    ) -> io::Result<()> {
        if features.0 & !Features::BOTH.0 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "undefined keyboard-driver features",
            ));
        }
        let status = Status {
            driver: Some(status.driver.unwrap_or_default()),
            ..status.clone()
        };
        self.joint.write(&status)?;
        if features.intersects(Features::SNAP_TAP) {
            self.snap_tap.write(&status)?;
        }
        if features.intersects(Features::FUNCTION_ROW) {
            self.function_row
                .write(&status.function_row(function_key_known))?;
        }
        Ok(())
    }
}

// The Razer-driver helper and the Agent coordinator write these.
#[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
impl DriverStatusFiles {
    /// Managed `FunctionRowBackendStatusStore.Write` alone, as
    /// `AdmitFeatures` writes the row's `UnsupportedModel`.
    pub(in crate::session_native) fn write_function_row(&self, status: &Status) -> io::Result<()> {
        self.function_row.write(status)
    }

    /// The joint file (managed `KeyboardDriverStatusStore.GetDefaultPath`).
    pub(in crate::session_native) fn joint_path(&self) -> &Path {
        self.joint.path()
    }
}

/// The joint status file's name in the OpenBlade directory.
#[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
pub(in crate::session_native) fn joint_name(session: u32) -> String {
    format!("{JOINT}-{session}.json")
}

const JOINT: &str = "keyboard-driver-status";
