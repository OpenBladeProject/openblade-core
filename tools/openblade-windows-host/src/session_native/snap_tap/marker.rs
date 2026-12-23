//! The Windows-hook ownership marker (managed
//! `SnapTapWindowsOwnershipJournal`): one durable record per hook lifetime in
//! `%LOCALAPPDATA%\OpenBlade\snaptap-windows-ownership.json`, never per
//! keystroke.
//!
//! - The marker is created only after every other start gate passed, with
//!   create-new and write-through, so it never replaces unresolved evidence.
//! - A clean retirement deletes it after checking it is still this
//!   lifetime's marker. Any other end keeps it.
//! - A kept marker refuses the next start (`WindowsOwnershipRecoveryRequired`)
//!   until it provably comes from an earlier Windows boot (`can_discard`), or
//!   its owner process is proven gone (`settle_ended_owner`).
//!
//! The second release is native only. The hook runs in the Agent, and it is
//! removed with that process, so an owner that ended without a word left no
//! hook. Its marker of this boot goes once every key and button reads up on
//! the desktop that has the user's input. Nothing is sent and no output is
//! repeated. The owner is known by its exact creation time, which a reused id
//! or a clock change cannot match. A lifetime that ended uncleanly inside a
//! living Agent latches its marker, so a later Agent restart does not pass for
//! such an owner: it stays until Windows restarts, as managed's does. A marker
//! without a creation time, such as managed's, is never released this way.
//!
//! The file is the managed record as `System.Text.Json` writes and reads it
//! with default options: PascalCase members matched with case, unknown
//! members ignored, the last of repeated members standing, a missing member
//! at its default, and JSON that does not bind, including comments and
//! trailing commas, an error. The managed vectors' `marker` rows pin
//! `can_discard` and the binding. A `HelperStartedAt` without an offset binds
//! as local time in managed and is an error here; an error refuses, as
//! managed's observation failure does. `OwnerCreatedAt` and `Latched` are native
//! members, which managed ignores; an unreadable one keeps the marker.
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
use crate::session_native::{
    absence,
    live_process::{Observed, proven_gone},
};

pub(super) const FILE: &str = "snaptap-windows-ownership.json";
/// Managed `MaximumLength`.
const MAXIMUM_LENGTH: u64 = 16_384;
/// How often a settlement reads the inputs again, as the hook's own timer is
/// not running yet.
const RELEASE_POLL: Duration = Duration::from_millis(50);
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
    /// Native: when the owner process was created.
    pub(super) owner_created_at: Option<Ticks>,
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
            owner_created_at: members
                .get("OwnerCreatedAt")
                .and_then(Value::as_str)
                .and_then(time::parse_offset),
            latched: !matches!(members.get("Latched"), None | Some(Value::Bool(false))),
        }))
    }

    /// `JsonSerializer.Serialize(marker)`, then the native members.
    pub(super) fn encode(&self) -> String {
        let text = |value: &Option<String>| match value {
            Some(value) => serde_json::to_string(value).unwrap_or_else(|_| "null".into()),
            None => "null".into(),
        };
        let created = self.owner_created_at.map(Ticks::offset_text);
        format!(
            r#"{{"Version":{},"BootIdentity":{},"HelperProcessId":{},"HelperStartedAt":"{}","HelperVersion":{},"ExecutablePathHash":{},"OwnerCreatedAt":{},"Latched":{}}}"#,
            self.version,
            text(&self.boot_identity),
            self.helper_process_id,
            self.helper_started_at.offset_text(),
            text(&self.helper_version),
            text(&self.executable_path_hash),
            text(&created),
            self.latched,
        )
    }
}

/// The marker's boot when it is well formed: its helper started in that boot
/// and not in the future.
fn marker_boot(marker: &Marker, now: Ticks) -> Option<Ticks> {
    let version = marker.helper_version.as_deref().unwrap_or("");
    let hash = marker.executable_path_hash.as_deref().unwrap_or("");
    let boot = time::parse_boot(marker.boot_identity.as_deref(), now)?;
    (marker.version == 1
        && marker.helper_process_id > 0
        && !version.chars().all(char::is_whitespace)
        && version.encode_utf16().count() <= 128
        && hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && marker.helper_started_at >= boot
        && marker.helper_started_at <= now.plus(Ticks::MINUTE))
    .then_some(boot)
}

/// Managed `CanDiscard`: a well-formed marker from a strictly earlier boot,
/// whose helper started in that boot and before the current one, and not in
/// the future.
pub(super) fn can_discard(marker: Option<&Marker>, current_boot: &str, now: Ticks) -> bool {
    let Some(marker) = marker else {
        return false;
    };
    let (Some(previous), Some(current)) = (
        marker_boot(marker, now),
        time::parse_boot(Some(current_boot), now),
    ) else {
        return false;
    };
    current > previous && current > marker.helper_started_at
}

/// A well-formed marker of this boot, not latched, whose owner process is
/// proven gone.
fn owner_ended(
    marker: &Marker,
    current_boot: &str,
    now: Ticks,
    observe: impl FnOnce(i32) -> Observed,
) -> bool {
    !marker.latched
        && marker.boot_identity.as_deref() == Some(current_boot)
        && marker_boot(marker, now).is_some()
        && marker
            .owner_created_at
            .is_some_and(|created| proven_gone(observe(marker.helper_process_id), created))
}

/// What `settle_ended_owner` reads and waits on.
pub(in crate::session_native) trait Settling {
    fn process(&self, id: i32) -> Observed;
    /// Every key and button is up on the desktop that has the user's input.
    fn inputs_released(&self) -> bool;
    fn stop_requested(&self) -> bool;
    /// The owner is gone, but an input is not released yet. Called once.
    fn waiting(&mut self);
}

/// What the marker's writer records about itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Helper {
    pub(super) process_id: u32,
    pub(super) started_at: Ticks,
    pub(super) version: String,
    /// Uppercase SHA-256 hex of the executable's full path in UTF-8.
    pub(super) path_hash: String,
    /// When this process was created; without it the marker of a crash stays.
    pub(super) created_at: Option<Ticks>,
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
            owner_created_at: helper.created_at,
            latched: false,
        };
        self.create(&marker)
            .map_err(|_| failure("WindowsOwnershipJournalCreateFailed"))?;
        Ok(Lease {
            path: self.path.clone(),
            marker,
        })
    }

    /// Release the marker an ended owner left in this boot. The caller holds
    /// the SnapTap mutexes, so no other owner starts meanwhile. A marker whose
    /// owner may live, or that is latched, stays for `acquire` or `reconcile`
    /// to refuse. While an input is down this waits, with no limit but the
    /// stop: nothing is hooked, so every key passes. False when it stopped.
    pub(in crate::session_native) fn settle_ended_owner(
        &self,
        boot: Option<&str>,
        now: Ticks,
        settling: &mut impl Settling,
    ) -> bool {
        let Some(boot) = boot else {
            return true;
        };
        let ended = |settling: &dyn Fn(i32) -> Observed| match read(&self.path) {
            Ok(Some(marker)) if owner_ended(&marker, boot, now, settling) => Some(marker),
            _ => None,
        };
        let Some(marker) = ended(&|id| settling.process(id)) else {
            return true;
        };
        let mut waiting = false;
        while !settling.inputs_released() {
            if !std::mem::replace(&mut waiting, true) {
                settling.waiting();
            }
            if settling.stop_requested() {
                return false;
            }
            thread::sleep(RELEASE_POLL);
        }
        // Judged again: only the marker that was waited for goes. A failed
        // deletion leaves it to be refused.
        if ended(&|id| settling.process(id)) == Some(marker) {
            let _ = fs::remove_file(&self.path);
        }
        true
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
        let mut file = crate::session_native::keyboard_status::create_new(&self.path, true)?;
        file.write_all(marker.encode().as_bytes())?;
        file.sync_all()
    }
}

impl Drop for Lease {
    /// The lifetime ended without `complete_cleanly` releasing the marker:
    /// latch it, if it is still this lifetime's. A process that ends abruptly
    /// never gets here. A write cut short leaves a marker that does not read,
    /// which refuses too.
    fn drop(&mut self) {
        let latched = Marker {
            latched: true,
            ..self.marker.clone()
        };
        for attempt in 0..LATCH_ATTEMPTS {
            if attempt > 0 {
                thread::sleep(LATCH_RETRY);
            }
            match read(&self.path) {
                Ok(Some(marker)) if marker == self.marker => {}
                Err(Read::Failed) => continue,
                Ok(_) | Err(Read::Missing) => return,
            }
            let written = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&self.path)
                .and_then(|mut file| {
                    file.write_all(latched.encode().as_bytes())?;
                    file.sync_all()
                });
            if written.is_ok() {
                return;
            }
        }
    }
}

impl Lease {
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
