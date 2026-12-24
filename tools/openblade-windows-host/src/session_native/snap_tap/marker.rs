//! The Windows-hook ownership marker (managed
//! `SnapTapWindowsOwnershipJournal`): one durable record per hook lifetime in
//! `%LOCALAPPDATA%\OpenBlade\snaptap-windows-ownership.json`, never per
//! keystroke.
//!
//! - The marker is created only after every other start gate passed, with
//!   create-new and write-through, so it never replaces unresolved evidence.
//! - A clean retirement deletes it after checking it is still this
//!   lifetime's marker. Any other end keeps it, and latches it when this
//!   process still runs: the native member `Latched` then tells an unclean end
//!   from an Agent that ended abruptly. Nothing is released by that difference:
//!   both stay until Windows restarts, as managed's do.
//! - A kept marker refuses the next start (`WindowsOwnershipRecoveryRequired`)
//!   until it provably comes from an earlier Windows boot (`can_discard`).
//!
//! The file is the managed record as `System.Text.Json` writes and reads it
//! with default options: PascalCase members matched with case, unknown
//! members ignored, the last of repeated members standing, a missing member
//! at its default, and JSON that does not bind, including comments and
//! trailing commas, an error. The managed vectors' `marker` rows pin
//! `can_discard` and the binding. A `HelperStartedAt` without an offset binds
//! as local time in managed and is an error here; an error refuses, as
//! managed's observation failure does. Managed ignores `Latched`. An empty or
//! partial marker refuses in every boot, as in managed, which discards only one
//! it can read; the latch is therefore swapped in whole.
use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde_json::Value;

use super::{
    status::{Failure, WORKER},
    time::{self, Ticks},
};
use crate::session_native::{absence, keyboard_status};

pub(super) const FILE: &str = "snaptap-windows-ownership.json";
/// Managed `MaximumLength`.
const MAXIMUM_LENGTH: u64 = 16_384;
/// The latched marker, until it replaces the lifetime's own.
const LATCHED: &str = "snaptap-windows-ownership.latched.json";
/// Managed's supervisor tries its journal latch three times.
const LATCH_ATTEMPTS: u32 = 3;
const LATCH_RETRY: Duration = Duration::from_millis(20);

/// Managed `Marker`. `None` text members are JSON `null` or missing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Marker {
    pub(super) version: i32,
    pub(super) boot_identity: Option<String>,
    pub(super) helper_process_id: i32,
    pub(super) helper_started_at: Ticks,
    pub(super) helper_version: Option<String>,
    pub(super) executable_path_hash: Option<String>,
    /// Native: the lifetime ended uncleanly while its process lived.
    pub(super) latched: bool,
}

/// JSON that does not bind to `Marker`: managed `JsonException`.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct Unbound;

impl Marker {
    /// `JsonSerializer.Deserialize<Marker>`; `Ok(None)` is JSON `null`.
    pub(super) fn bind(bytes: &[u8]) -> Result<Option<Self>, Unbound> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| Unbound)?;
        let members = match value {
            Value::Null => return Ok(None),
            Value::Object(members) => members,
            _ => return Err(Unbound),
        };
        let integer = |name: &str| match members.get(name) {
            None => Ok(0),
            Some(Value::Number(number)) => number
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or(Unbound),
            Some(_) => Err(Unbound),
        };
        let text = |name: &str| match members.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(Unbound),
        };
        let started = match members.get("HelperStartedAt") {
            // `default(DateTimeOffset)`.
            None => Ticks(0),
            Some(Value::String(text)) => time::parse_offset(text).ok_or(Unbound)?,
            Some(_) => return Err(Unbound),
        };
        Ok(Some(Self {
            version: integer("Version")?,
            boot_identity: text("BootIdentity")?,
            helper_process_id: integer("HelperProcessId")?,
            helper_started_at: started,
            helper_version: text("HelperVersion")?,
            executable_path_hash: text("ExecutablePathHash")?,
            latched: !matches!(members.get("Latched"), None | Some(Value::Bool(false))),
        }))
    }

    /// `JsonSerializer.Serialize(marker)`, with `Latched` only when it is set.
    pub(super) fn encode(&self) -> String {
        let text = |value: &Option<String>| match value {
            Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "null".into()),
            None => "null".into(),
        };
        format!(
            r#"{{"Version":{},"BootIdentity":{},"HelperProcessId":{},"HelperStartedAt":"{}","HelperVersion":{},"ExecutablePathHash":{}{}}}"#,
            self.version,
            text(&self.boot_identity),
            self.helper_process_id,
            self.helper_started_at.offset_text(),
            text(&self.helper_version),
            text(&self.executable_path_hash),
            if self.latched {
                r#","Latched":true"#
            } else {
                ""
            },
        )
    }
}

/// Managed `CanDiscard`: a well-formed marker from a strictly earlier boot,
/// whose helper started in that boot and before the current one, and not in
/// the future.
pub(super) fn can_discard(marker: Option<&Marker>, current_boot: &str, now: Ticks) -> bool {
    let Some(marker) = marker else {
        return false;
    };
    let version = marker.helper_version.as_deref().unwrap_or("");
    let hash = marker.executable_path_hash.as_deref().unwrap_or("");
    let (Some(previous), Some(current)) = (
        time::parse_boot(marker.boot_identity.as_deref(), now),
        time::parse_boot(Some(current_boot), now),
    ) else {
        return false;
    };
    marker.version == 1
        && marker.helper_process_id > 0
        && !version.chars().all(char::is_whitespace)
        && version.encode_utf16().count() <= 128
        && hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && current > previous
        && current > marker.helper_started_at
        && marker.helper_started_at >= previous
        && marker.helper_started_at <= now.plus(Ticks::MINUTE)
}

/// What the marker's writer records about itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Helper {
    pub(super) process_id: u32,
    pub(super) started_at: Ticks,
    pub(super) version: String,
    /// Uppercase SHA-256 hex of the executable's full path in UTF-8.
    pub(super) path_hash: String,
}

/// The marker file in the per-user OpenBlade directory.
pub(in crate::session_native) struct MarkerFile {
    path: PathBuf,
}

/// This lifetime's marker, released only by `complete_cleanly`. Dropping it
/// keeps the file, as managed's explicit lease does, and latches it.
pub(super) struct Lease {
    path: PathBuf,
    marker: Marker,
}

impl MarkerFile {
    pub(in crate::session_native) fn new(directory: &Path) -> Self {
        Self {
            path: directory.join(FILE),
        }
    }

    /// Managed `TryAcquire`: reconcile a prior marker, then create this one.
    /// `boot` is read at most once.
    #[allow(clippy::result_large_err)] // A cold, terminal refusal: boxing only moves it.
    pub(super) fn acquire(
        &self,
        boot: impl FnOnce() -> Option<String>,
        helper: &Helper,
        now: Ticks,
    ) -> Result<Lease, Failure> {
        let mut boot = Some(boot);
        let mut cached = None;
        let mut read_boot = || {
            if let Some(read) = boot.take() {
                cached = read();
            }
            cached.clone()
        };
        self.reconcile_prior(&mut read_boot, now)?;
        let boot = read_boot()
            .filter(|boot| time::parse_boot(Some(boot), now).is_some())
            .ok_or_else(|| failure("WindowsBootIdentityUnavailable"))?;
        let marker = Marker {
            version: 1,
            boot_identity: Some(boot),
            helper_process_id: i32::try_from(helper.process_id)
                .map_err(|_| failure("WindowsOwnershipJournalCreateFailed"))?,
            helper_started_at: helper.started_at,
            helper_version: Some(helper.version.clone()),
            executable_path_hash: Some(helper.path_hash.clone()),
            latched: false,
        };
        self.create(&marker)
            .map_err(|_| failure("WindowsOwnershipJournalCreateFailed"))?;
        Ok(Lease {
            path: self.path.clone(),
            marker,
        })
    }

    /// Managed `SnapTapWindowsOwnershipJournal.ReconcilePrior` as the
    /// Razer-driver helper runs it before it may own A/D. `boot` is read
    /// at most once.
    #[allow(clippy::result_large_err)] // A cold, terminal refusal: boxing only moves it.
    #[cfg_attr(not(feature = "agent-snap-tap-driver-v1"), allow(dead_code))]
    pub(in crate::session_native) fn reconcile(
        &self,
        boot: impl FnOnce() -> Option<String>,
        now: Ticks,
    ) -> Result<(), Failure> {
        let mut boot = Some(boot);
        self.reconcile_prior(&mut || boot.take().and_then(|read| read()), now)
    }

    /// Managed `ReconcilePrior`: no marker, or one `can_discard` deletes.
    #[allow(clippy::result_large_err)] // A cold, terminal refusal: boxing only moves it.
    fn reconcile_prior(
        &self,
        boot: &mut impl FnMut() -> Option<String>,
        now: Ticks,
    ) -> Result<(), Failure> {
        let previous = match read(&self.path) {
            Ok(previous) => previous,
            Err(Read::Missing) => return Ok(()),
            Err(Read::Failed) => return Err(failure("WindowsOwnershipObservationFailed")),
        };
        // Managed's boot read throws inside the same observation.
        let current = boot().ok_or_else(|| failure("WindowsOwnershipObservationFailed"))?;
        if !can_discard(previous.as_ref(), &current, now) {
            return Err(failure("WindowsOwnershipRecoveryRequired"));
        }
        fs::remove_file(&self.path).map_err(|_| failure("WindowsOwnershipObservationFailed"))
    }

    fn create(&self, marker: &Marker) -> io::Result<()> {
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        let mut file = keyboard_status::create_new(&self.path, true)?;
        file.write_all(marker.encode().as_bytes())?;
        file.sync_all()
    }
}

impl Drop for Lease {
    /// The lifetime ended without `complete_cleanly` releasing the marker. A
    /// process that ends abruptly never gets here.
    fn drop(&mut self) {
        for attempt in 0..LATCH_ATTEMPTS {
            if attempt > 0 {
                thread::sleep(LATCH_RETRY);
            }
            match read(&self.path) {
                Ok(Some(marker)) if marker == self.marker => {}
                Err(Read::Failed) => continue,
                Ok(_) | Err(Read::Missing) => return,
            }
            if self.latch().is_ok() {
                return;
            }
        }
    }
}

impl Lease {
    /// Swap in this marker, latched. A failure or a kill at any point leaves a
    /// marker that reads, since an empty or partial one would refuse every
    /// later start, across restarts too.
    fn latch(&self) -> io::Result<()> {
        let latched = Marker {
            latched: true,
            ..self.marker.clone()
        };
        let temporary = self.path.with_file_name(LATCHED);
        let result = keyboard_status::create_new(&temporary, false)
            .and_then(|mut file| {
                file.write_all(latched.encode().as_bytes())?;
                file.sync_all()
            })
            // Unlike `ReplaceFileW`, a rename never loses the marker.
            .and_then(|()| fs::rename(&temporary, &self.path));
        if result.is_err() {
            // Also one left by a process that ended before it swapped its own in.
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    /// Managed `CompleteCleanly`: delete the marker only if it is unchanged.
    #[allow(clippy::result_large_err)] // A cold, terminal refusal: boxing only moves it.
    pub(super) fn complete_cleanly(self) -> Result<(), Failure> {
        match read(&self.path) {
            Ok(Some(marker)) if marker == self.marker => fs::remove_file(&self.path)
                .map_err(|_| failure("WindowsOwnershipJournalCleanupFailed")),
            Ok(_) => Err(failure("WindowsOwnershipMarkerChanged")),
            Err(_) => Err(failure("WindowsOwnershipJournalCleanupFailed")),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Read {
    Missing,
    Failed,
}

/// Managed `Read`: bounded, and an error for anything that does not bind.
fn read(path: &Path) -> Result<Option<Marker>, Read> {
    let file = opened(fs::File::open(path))?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_LENGTH + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Read::Failed)?;
    if bytes.len() as u64 > MAXIMUM_LENGTH {
        return Err(Read::Failed);
    }
    Marker::bind(&bytes).map_err(|Unbound| Read::Failed)
}

/// The marker's open: missing only when the file or its directory is, as
/// managed catches `FileNotFound` and `DirectoryNotFound`; any other failure,
/// an unreachable share or drive included, is an observation failure.
fn opened<T>(opening: io::Result<T>) -> Result<T, Read> {
    opening.map_err(|error| {
        if absence::is_missing(&error) {
            Read::Missing
        } else {
            Read::Failed
        }
    })
}

/// Managed `SnapTapWindowsOwnershipJournal.Failure`.
fn failure(reason: &'static str) -> Failure {
    Failure::new(
        WORKER,
        "WindowsOwnershipJournal",
        "OwnershipJournal",
        reason,
        true,
    )
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::{Read, opened};

    #[test]
    fn only_a_missing_file_or_directory_is_an_absent_marker() {
        for code in [2, 3] {
            let opening: io::Result<()> = Err(io::Error::from_raw_os_error(code));
            assert_eq!(opened(opening), Err(Read::Missing), "{code}");
        }
        // ERROR_INVALID_DRIVE, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME and
        // ERROR_ACCESS_DENIED.
        for code in [15, 53, 67, 5] {
            let opening: io::Result<()> = Err(io::Error::from_raw_os_error(code));
            assert_eq!(opened(opening), Err(Read::Failed), "{code}");
        }
        assert_eq!(opened(Ok(())), Ok(()));
    }
}
