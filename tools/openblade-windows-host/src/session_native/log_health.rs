//! The Agent's record in `%LOCALAPPDATA%\OpenBlade\Logs\health` that says
//! whether its diagnostic log could be written (managed `PersistentTraceLog`
//! `PersistHealth`). The Tray's diagnostics export reads it, and marks the log
//! writers incomplete when one of the expected records is missing.
//!
//! The record is written when the log opens or cannot be opened, and again after
//! each event the log could not keep, under the log's own lock. So an earlier
//! record never stands for an Agent without a log. It carries counts, times, this
//! build's version and fixed names: never an event, a path or a message. The
//! failures an earlier Agent counted, managed or native, are kept.
//!
//! Managed also takes a named mutex, because its processes share one file. Here
//! only a second Agent that is about to refuse its sign-in lease can write at
//! the same time. The file is replaced whole, so the worst case is one count.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::time::{self, Ticks};
use openblade_platform_windows::agent_diagnostics::{self, LogState, StoreObserver};

/// The component name the export expects of either Agent.
const COMPONENT: &str = "OpenBlade.SessionAgent";
const FILE: &str = "OpenBlade.SessionAgent.health.json";
/// Managed's bound on the file it reads back.
const MAXIMUM_LENGTH: u64 = 2 * 1024 * 1024;

/// Managed `DiagnosticLogWriterHealth`, which `System.Text.Json` binds by these
/// exact names.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
struct Record {
    component: String,
    failed_writes: u64,
    truncated_events: u64,
    #[serde(default)]
    last_failure: Option<Value>,
    #[serde(default)]
    health_persistence_failures: u64,
    #[serde(default)]
    updated_at: Value,
    #[serde(default)]
    process_id: u32,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    last_failure_at: Option<String>,
    #[serde(default)]
    last_failure_version: Option<String>,
}

/// Opens the Agent's log and keeps its record.
pub(crate) fn register() -> Option<agent_diagnostics::Registration> {
    agent_diagnostics::register(match LogHealth::current_user() {
        Ok(health) => observer(health),
        // The user's folder is unknown, so there is no log either.
        Err(_) => Box::new(|_| ()),
    })
}

fn observer(mut health: LogHealth) -> StoreObserver {
    Box::new(move |state| health.update(state))
}

/// One Agent's writer of its record.
struct LogHealth {
    path: PathBuf,
    process_id: u32,
    version: &'static str,
    /// Records this Agent could not write.
    unwritten: u64,
}

impl LogHealth {
    /// The record beside the log the Agent opened.
    fn current_user() -> io::Result<Self> {
        let logs = super::user_environment::local_app_data()?
            .join("OpenBlade")
            .join("Logs");
        Ok(Self::new(
            &logs,
            std::process::id(),
            env!("OPENBLADE_PRODUCT_VERSION"),
        ))
    }

    fn new(logs: &Path, process_id: u32, version: &'static str) -> Self {
        Self {
            path: logs.join("health").join(FILE),
            process_id,
            version,
            unwritten: 0,
        }
    }

    /// Best effort: a record that cannot be written is only counted, and the
    /// next one says so.
    fn update(&mut self, state: LogState<'_>) {
        if self.write(state, time::now()).is_err() {
            self.unwritten += 1;
        }
    }

    fn write(&self, state: LogState<'_>, now: Ticks) -> io::Result<()> {
        // Managed's stages.
        let failure = match state {
            LogState::Opened => None,
            LogState::NotOpened(error) => Some(("Initialize", error)),
            LogState::NotKept(error) => Some(("Append", error)),
        };
        let mut record = self.read()?.unwrap_or(Record {
            component: COMPONENT.into(),
            failed_writes: 0,
            truncated_events: 0,
            last_failure: None,
            health_persistence_failures: 0,
            updated_at: Value::Null,
            process_id: 0,
            version: None,
            last_failure_at: None,
            last_failure_version: None,
        });
        let now = now.offset_text();
        if let Some((stage, error)) = failure {
            record.failed_writes = record.failed_writes.saturating_add(1);
            record.last_failure = Some(json!({
                "Component": "Diagnostics",
                "Operation": "PersistentLog",
                "Stage": stage,
                "Reason": "LogWriteFailed",
                "MayHaveSubmitted": false,
                "NativeErrorCode": error.raw_os_error(),
            }));
            record.last_failure_at = Some(now.clone());
            record.last_failure_version = Some(self.version.into());
        }
        record.health_persistence_failures = self.unwritten;
        record.updated_at = now.into();
        record.process_id = self.process_id;
        record.version = Some(self.version.into());

        let directory = self.path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(directory)?;
        // Not a name the export reads.
        let temporary = directory.join(format!("{FILE}.{}.tmp", self.process_id));
        let result = fs::write(&temporary, serde_json::to_vec(&record)?)
            .and_then(|()| fs::rename(&temporary, &self.path));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    /// The record an earlier Agent left. One that is not this component's, or
    /// cannot be read, is left as it is for the export to report, as managed
    /// leaves it.
    fn read(&self) -> io::Result<Option<Record>> {
        use io::Read as _;
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAXIMUM_LENGTH + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAXIMUM_LENGTH {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let record: Record = serde_json::from_slice(&bytes)?;
        if record.component != COMPONENT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_native::tests::Scratch;

    /// What the C# export test reads (`SaveAsync_IncludesTheNativeAgentsLogHealth`).
    const RECORD: &str = include_str!("../../tests/fixtures/session-agent-log-health.json");

    /// A Nightly's, the longest form a build states.
    const VERSION: &str = "0.93.3-nightly.126+01234567";

    fn at(text: &str) -> Ticks {
        time::parse_round_trip_utc(text).unwrap()
    }

    fn agent(scratch: &Scratch) -> (LogHealth, PathBuf) {
        let health = LogHealth::new(scratch.path(), 4321, VERSION);
        let path = health.path.clone();
        (health, path)
    }

    fn record(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn an_agent_whose_log_opened_leaves_a_record_without_a_failure() {
        let scratch = Scratch::new("log-health");
        let (health, path) = agent(&scratch);
        health
            .write(LogState::Opened, at("2026-12-23T10:00:00.0000000Z"))
            .unwrap();
        assert!(path.ends_with(r"health\OpenBlade.SessionAgent.health.json"));
        assert_eq!(
            record(&path),
            json!({
                "Component": "OpenBlade.SessionAgent",
                "FailedWrites": 0,
                "TruncatedEvents": 0,
                "LastFailure": null,
                "HealthPersistenceFailures": 0,
                "UpdatedAt": "2026-12-23T10:00:00+00:00",
                "ProcessId": 4321,
                "Version": VERSION,
                "LastFailureAt": null,
                "LastFailureVersion": null,
            })
        );
        // Nothing else is left beside it.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    /// A managed Agent's record keeps its counts and last failure when a native
    /// one starts, and a new failure replaces only the last one.
    #[test]
    fn earlier_failures_are_kept_and_a_new_one_is_added() {
        let scratch = Scratch::new("log-health");
        let (mut health, path) = agent(&scratch);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let managed = json!({
            "Component": "OpenBlade.SessionAgent",
            "FailedWrites": 2,
            "TruncatedEvents": 3,
            "LastFailure": {
                "Component": "Diagnostics", "Operation": "PersistentLog", "Stage": "Append",
                "Reason": "LogWriteFailed", "MayHaveSubmitted": false,
                "ExceptionType": "TimeoutException", "Message": "Timed out."
            },
            "HealthPersistenceFailures": 5,
            "UpdatedAt": "2026-12-01T08:00:00.1234567+00:00",
            "ProcessId": 99,
            "Version": "0.42.2",
            "LastFailureAt": "2026-12-01T08:00:00+00:00",
            "LastFailureVersion": "0.42.2"
        });
        fs::write(&path, serde_json::to_vec(&managed).unwrap()).unwrap();
        health
            .write(LogState::Opened, at("2026-12-23T10:00:00.0000000Z"))
            .unwrap();
        let started = record(&path);
        for member in [
            "FailedWrites",
            "TruncatedEvents",
            "LastFailure",
            "LastFailureAt",
        ] {
            assert_eq!(started[member], managed[member], "{member}");
        }
        assert_eq!(started["LastFailureVersion"], "0.42.2");
        assert_eq!(started["Version"], VERSION);
        assert_eq!(started["ProcessId"], 4321);
        // The count of unwritten records is the running Agent's own.
        assert_eq!(started["HealthPersistenceFailures"], 0);

        health.unwritten = 1;
        health
            .write(
                LogState::NotKept(&io::Error::from_raw_os_error(112)),
                at("2026-12-23T10:05:00.5000000Z"),
            )
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), RECORD.trim_end());
    }

    #[test]
    fn a_failure_records_its_error_code_and_nothing_else_of_it() {
        let scratch = Scratch::new("log-health");
        let (health, path) = agent(&scratch);
        let named = io::Error::other(r"C:\Users\someone\report.xml");
        health
            .write(
                LogState::NotKept(&named),
                at("2026-12-23T10:00:00.0000000Z"),
            )
            .unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("someone"));
        assert_eq!(record(&path)["LastFailure"]["NativeErrorCode"], Value::Null);
        assert_eq!(record(&path)["FailedWrites"], 1);
    }

    /// What `register` hands to the log. A healthy record of an earlier Agent
    /// does not stand for one that has no log.
    #[test]
    fn the_observer_replaces_a_healthy_record_when_the_log_does_not_open() {
        let scratch = Scratch::new("log-health");
        let (health, path) = agent(&scratch);
        let mut observer = observer(health);
        observer(LogState::Opened);
        assert_eq!(record(&path)["FailedWrites"], 0);
        observer(LogState::NotOpened(&io::Error::from_raw_os_error(5)));
        let replaced = record(&path);
        assert_eq!(replaced["FailedWrites"], 1);
        assert_eq!(replaced["LastFailure"]["Stage"], "Initialize");
        assert_eq!(replaced["LastFailure"]["NativeErrorCode"], 5);
        assert_eq!(replaced["LastFailureVersion"], VERSION);
        observer(LogState::NotKept(&io::Error::from_raw_os_error(112)));
        assert_eq!(record(&path)["FailedWrites"], 2);
        assert_eq!(record(&path)["LastFailure"]["Stage"], "Append");
    }

    #[test]
    fn a_record_that_is_not_the_agents_is_left_alone_and_counted() {
        for foreign in [
            &b"{bad"[..],
            br#"{"Component":"OpenBlade.Tray","FailedWrites":0,"TruncatedEvents":0}"#,
            br#"{"Component":"OpenBlade.SessionAgent","FailedWrites":-1,"TruncatedEvents":0}"#,
        ] {
            let scratch = Scratch::new("log-health");
            let (mut health, path) = agent(&scratch);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, foreign).unwrap();
            health.update(LogState::Opened);
            assert_eq!(fs::read(&path).unwrap(), foreign);
            assert_eq!(health.unwritten, 1);
            // The next record that can be written says so.
            fs::remove_file(&path).unwrap();
            health.update(LogState::Opened);
            assert_eq!(record(&path)["HealthPersistenceFailures"], 1);
        }
    }
}
