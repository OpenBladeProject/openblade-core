//! The SnapTap status files the Tray reads (managed `SnapTapStatusStore` and
//! `KeyboardDriverStatusStore`): an envelope `{"version":1,"status":{...}}`
//! written as managed `JsonSerializerDefaults.Web` writes
//! `SnapTapRuntimeStatus`, replaced atomically.
//!
//! - The Windows hook writes `snap-tap-status-{session}.json` with no driver
//!   model, never experimental and the backend `WindowsHook` (`StatusFile`).
//! - The Razer-driver owner writes the joint
//!   `keyboard-driver-status-{session}.json`, and the SnapTap and
//!   `function-row-status-{session}.json` files for the features it holds,
//!   the latter projected for the row (`DriverStatusFiles`).
//!
//! A failure's exception, message and related members are always null;
//! only the Razer-driver worker sets a context, of counts and condition
//! names. The managed vectors' `status` rows pin the exact bytes.
use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
};

use openblade_platform_windows::snap_tap::{Failure as PolicyFailure, Reason, Status as Policy};

use super::time::Ticks;
use crate::session_native::driver_journal::Features;

/// Managed `SnapTapRuntimeState`, numbered as it serializes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_native) enum State {
    Off = 0,
    Starting = 1,
    WaitingForRelease = 2,
    Active = 3,
    Paused = 4,
    Failed = 5,
    Armed = 6,
    Unavailable = 7,
    RecoveryRequired = 8,
    // Published only by the Razer-driver owner, which no role runs yet.
    #[cfg_attr(not(test), allow(dead_code))]
    DriverMissing = 9,
    UnsupportedModel = 10,
    #[cfg_attr(not(test), allow(dead_code))]
    ManualDriverSetupRequired = 11,
    WaitingForFunctionKey = 12,
}

impl State {
    /// Managed `SnapTapStatusStore.IsTerminalState`.
    pub(super) fn terminal(self) -> bool {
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

/// A `DiagnosticFailure`. Every text member is one of this backend's fixed
/// names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_native) struct Failure {
    pub(in crate::session_native) component: &'static str,
    pub(in crate::session_native) operation: &'static str,
    pub(in crate::session_native) stage: &'static str,
    pub(in crate::session_native) reason: &'static str,
    pub(in crate::session_native) may_have_submitted: bool,
    pub(in crate::session_native) native_error_code: Option<u32>,
    pub(in crate::session_native) cause: Option<Box<Failure>>,
    pub(in crate::session_native) process_exit_code: Option<i32>,
    /// Managed `Context`: counts and condition names only, never a key.
    pub(in crate::session_native) context: Option<String>,
}

impl Failure {
    pub(in crate::session_native) fn new(
        component: &'static str,
        operation: &'static str,
        stage: &'static str,
        reason: &'static str,
        may_have_submitted: bool,
    ) -> Self {
        Self {
            component,
            operation,
            stage,
            reason,
            may_have_submitted,
            native_error_code: None,
            cause: None,
            process_exit_code: None,
            context: None,
        }
    }

    /// The hook worker's failure, as managed `SnapTapWindowsHookLoop.Failure`.
    pub(super) fn worker(stage: &'static str, reason: &'static str, submitted: bool) -> Self {
        Self::new(WORKER, "WindowsHook", stage, reason, submitted)
    }

    pub(super) fn coordinator(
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

    pub(super) fn with_exit_code(mut self, code: i32) -> Self {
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

/// A `SnapTapRuntimeStatus`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Status {
    pub(super) state: State,
    pub(super) updated_at: Ticks,
    pub(super) process_id: u32,
    pub(super) failure: Option<Failure>,
    /// The `RazerDriver` backend's members; none is the `WindowsHook` backend.
    pub(super) driver: Option<Driver>,
}

/// A Razer-driver status's own members.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Driver {
    /// The admitted profile's product name, once admission named one.
    pub(super) model: Option<&'static str>,
    /// The model's driver backend is not physically validated.
    pub(super) experimental: bool,
}

impl Status {
    /// Equal but for the update time (managed `status with { UpdatedAt }`).
    pub(super) fn same(&self, other: &Self) -> bool {
        self.state == other.state
            && self.process_id == other.process_id
            && self.failure == other.failure
            && self.driver == other.driver
    }

    /// The envelope managed `SnapTapStatusStore.Write` serializes.
    pub(super) fn encode(&self) -> String {
        let mut text = String::with_capacity(256);
        let (model, experimental) = self
            .driver
            .map_or((None, false), |driver| (driver.model, driver.experimental));
        let _ = write!(
            text,
            r#"{{"version":1,"status":{{"state":{},"updatedAt":"{}","processId":{},"driverModel":{},"experimentalDriver":{experimental},"failure":"#,
            self.state as i32,
            self.updated_at.offset_text(),
            self.process_id,
            model.map_or_else(|| "null".to_owned(), string),
        );
        encode_failure(&mut text, self.failure.as_ref());
        let _ = write!(
            text,
            r#","backend":"{}"}}}}"#,
            if self.driver.is_some() {
                "RazerDriver"
            } else {
                "WindowsHook"
            }
        );
        text
    }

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

fn encode_failure(text: &mut String, failure: Option<&Failure>) {
    let Some(failure) = failure else {
        text.push_str("null");
        return;
    };
    let number = |value: Option<String>| value.unwrap_or_else(|| "null".into());
    let _ = write!(
        text,
        r#"{{"component":{},"operation":{},"stage":{},"reason":{},"mayHaveSubmitted":{},"exceptionType":null,"hResult":null,"nativeErrorCode":{},"cause":"#,
        string(failure.component),
        string(failure.operation),
        string(failure.stage),
        string(failure.reason),
        failure.may_have_submitted,
        // Managed `int?`: a Win32 error code above `int.MaxValue` wraps.
        number(
            failure
                .native_error_code
                .map(|code| (code as i32).to_string())
        ),
    );
    encode_failure(text, failure.cause.as_deref());
    let _ = write!(
        text,
        r#","processExitCode":{},"message":null,"stackTrace":null,"context":{},"related":null,"detailsTruncated":false}}"#,
        number(failure.process_exit_code.map(|code| code.to_string())),
        failure
            .context
            .as_deref()
            .map_or_else(|| "null".to_owned(), string),
    );
}

/// A JSON string. The names are fixed ASCII identifiers; the escape only
/// keeps a future name from breaking the document.
fn string(value: &str) -> String {
    let mut text = String::with_capacity(value.len() + 2);
    text.push('"');
    for character in value.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            character if character < ' ' || !character.is_ascii() => {
                let mut units = [0; 2];
                for unit in character.encode_utf16(&mut units) {
                    let _ = write!(text, "\\u{unit:04X}");
                }
            }
            character => text.push(character),
        }
    }
    text.push('"');
    text
}

/// The status file. Each write goes to a new file beside it, flushed through
/// to disk and then swapped in, as managed `SnapTapStatusStore.Write` does.
pub(super) struct StatusFile {
    path: PathBuf,
}

impl StatusFile {
    pub(super) fn new(directory: &Path, session: u32) -> Self {
        Self::named(directory, "snap-tap-status", session)
    }

    fn named(directory: &Path, name: &str, session: u32) -> Self {
        Self {
            path: directory.join(format!("{name}-{session}.json")),
        }
    }

    #[cfg(test)]
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn write(&self, status: &Status) -> io::Result<()> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        fs::create_dir_all(directory)?;
        let temporary = directory.join(format!(".snap-tap-{}.tmp", unique()));
        let result = write_new(&temporary, status.encode().as_bytes())
            .and_then(|()| super::system::replace(&temporary, &self.path));
        // Nothing to remove after a successful swap.
        let _ = fs::remove_file(&temporary);
        result
    }
}

/// The Razer-driver owner's status files (managed
/// `KeyboardDriverStatusStore.Write`): the joint file always, then the
/// SnapTap file and the projected function-row file for the features its
/// one subscription holds. The first failed write ends the update, as the
/// managed exception does.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct DriverStatusFiles {
    joint: StatusFile,
    snap_tap: StatusFile,
    function_row: StatusFile,
}

#[cfg_attr(not(test), allow(dead_code))]
impl DriverStatusFiles {
    pub(super) fn new(directory: &Path, session: u32) -> Self {
        Self {
            joint: StatusFile::named(directory, "keyboard-driver-status", session),
            snap_tap: StatusFile::new(directory, session),
            function_row: StatusFile::named(directory, "function-row-status", session),
        }
    }

    /// Managed forces the `RazerDriver` backend: a status without the
    /// driver's members is written with none. Features beyond SnapTap and the
    /// function row write nothing (managed `Validate`).
    pub(super) fn write(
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

/// `FileMode.CreateNew`, `FileShare.None` and write-through, flushed to disk.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut file = super::system::create_new(path, false)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A name no other write uses: the process id, the time and a per-process
/// counter (managed uses a new GUID).
fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    format!(
        "{:x}-{time:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Relaxed)
    )
}
