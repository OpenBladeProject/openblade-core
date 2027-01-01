//! The status files the current-user keyboard roles leave for the Tray
//! (managed `SnapTapStatusStore`, whose format `FunctionRowBackendStatusStore`
//! and `KeyboardDriverStatusStore` share): an envelope
//! `{"version":1,"status":{...}}` written as managed
//! `JsonSerializerDefaults.Web` writes `SnapTapRuntimeStatus`, replaced
//! atomically as `{name}-{session}.json` in the user's OpenBlade directory.
//!
//! The SnapTap roles write theirs through `snap_tap::status`, and the
//! Windows-hook function row its own through `function_row::status`.
//!
//! A failure's exception, message and related members are always null. The
//! managed vectors' `status` rows pin the exact bytes.
use std::{
    borrow::Cow,
    fmt::Write as _,
    fs, io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    ptr::null,
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, ReplaceFileW,
};

use super::time::Ticks;

/// Managed `SnapTapRuntimeState`, numbered as it serializes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum State {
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

/// A `DiagnosticFailure`. Every name is one of this binary's fixed names; a
/// failure read back from a status file (`decode`) owns its copies.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Failure {
    pub(super) component: Cow<'static, str>,
    pub(super) operation: Cow<'static, str>,
    pub(super) stage: Cow<'static, str>,
    pub(super) reason: Cow<'static, str>,
    pub(super) may_have_submitted: bool,
    pub(super) native_error_code: Option<u32>,
    pub(super) cause: Option<Box<Failure>>,
    pub(super) process_exit_code: Option<i32>,
    /// Managed `Context`: counts and condition names only, never a key.
    pub(super) context: Option<String>,
}

impl Failure {
    pub(super) fn new(
        component: &'static str,
        operation: &'static str,
        stage: &'static str,
        reason: &'static str,
        may_have_submitted: bool,
    ) -> Self {
        Self {
            component: Cow::Borrowed(component),
            operation: Cow::Borrowed(operation),
            stage: Cow::Borrowed(stage),
            reason: Cow::Borrowed(reason),
            may_have_submitted,
            native_error_code: None,
            cause: None,
            process_exit_code: None,
            context: None,
        }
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
        string(&failure.component),
        string(&failure.operation),
        string(&failure.stage),
        string(&failure.reason),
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

/// A JSON string as STJ writes this binary's text: fixed ASCII names and the
/// round-trip boot identity, none of which holds a character STJ's default
/// encoder escapes beyond these. The escape only keeps a future text from
/// breaking the document.
pub(super) fn string(value: &str) -> String {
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

/// The function-row status file (managed `FunctionRowBackendStatusStore`),
/// written by whichever backend the user selected.
pub(super) const FUNCTION_ROW: &str = "function-row-status";

/// One status file. Each write goes to a new file beside it, flushed through
/// to disk and then swapped in, as managed `SnapTapStatusStore.Write` does.
pub(super) struct StatusFile {
    path: PathBuf,
}

impl StatusFile {
    /// `{name}-{session}.json` (managed `GetDefaultPath`).
    pub(super) fn new(directory: &Path, name: &str, session: u32) -> Self {
        Self {
            path: directory.join(format!("{name}-{session}.json")),
        }
    }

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
            .and_then(|()| replace(&temporary, &self.path));
        // Nothing to remove after a successful swap.
        let _ = fs::remove_file(&temporary);
        result
    }
}

/// `FileMode.CreateNew`, `FileShare.None` and write-through, flushed to disk.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut file = create_new(path, false)?;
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

/// `FileMode.CreateNew` with write-through; `share_read` is `FileShare.Read`,
/// otherwise `FileShare.None`.
pub(super) fn create_new(path: &Path, share_read: bool) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(if share_read { FILE_SHARE_READ } else { 0 })
        .custom_flags(FILE_FLAG_WRITE_THROUGH)
        .open(path)
}

/// Managed `File.Replace` over an existing file, else a move.
#[allow(unsafe_code)]
pub(super) fn replace(temporary: &Path, destination: &Path) -> io::Result<()> {
    if fs::symlink_metadata(destination).is_err() {
        return fs::rename(temporary, destination);
    }
    let destination = wide(destination.as_os_str());
    let temporary = wide(temporary.as_os_str());
    // SAFETY: both names are NUL-terminated; no backup, no reserved arguments.
    let replaced = unsafe {
        ReplaceFileW(
            destination.as_ptr(),
            temporary.as_ptr(),
            null(),
            0,
            null(),
            null(),
        )
    };
    if replaced == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A NUL-terminated name for a Windows call.
pub(super) fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain([0]).collect()
}
