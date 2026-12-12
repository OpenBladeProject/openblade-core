//! The managed vectors for the guardian reservation store.
//!
//! `FanStopReservationNativeVectorsTests` records managed
//! `FanStopGuardianStore` over a temporary machine-data directory whose path
//! check fails where a row says. Here each row replays through the native
//! store over a memory file system with the same failures, and the tests
//! below cover the crash points between its durable steps.
#![cfg(feature = "fan-stop")]
use openblade_domain::fan_stop::guardian::{Refusal, Snapshot, status};
use openblade_domain::fan_stop::reservation::{
    self, Files, Inspect, OWNER_RESULT, OperationId, PENDING, Reservation, StartupDisposition,
};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;

const VECTORS: &str = include_str!(
    "../../../../tools/openblade-windows-host/tests/data/fan-stop-reservation-vectors.json"
);

/// Where a row's path check fails, as managed's injected `verifyPath`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fail {
    None,
    Parent,
    Store,
    Pending,
    Rename,
}

#[derive(Clone, Debug)]
enum Entry {
    File(Vec<u8>),
    Directory,
}

/// A store directory in memory: `None` until it is created.
struct Memory {
    fail: Fail,
    store: RefCell<Option<BTreeMap<String, Entry>>>,
}

impl Memory {
    fn new(fail: Fail) -> Self {
        Self {
            fail,
            store: RefCell::new(None),
        }
    }

    fn refused() -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, "refused by the vector")
    }

    fn insert(&self, name: &str, entry: Entry) {
        self.store
            .borrow_mut()
            .get_or_insert_with(BTreeMap::new)
            .insert(name.to_owned(), entry);
    }

    fn entries(&self) -> Vec<String> {
        self.store
            .borrow()
            .as_ref()
            .map(|store| store.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn find(&self, name: &str) -> Option<String> {
        self.store.borrow().as_ref().and_then(|store| {
            store
                .keys()
                .find(|key| key.eq_ignore_ascii_case(name))
                .cloned()
        })
    }
}

impl Inspect for Memory {
    fn verify_store(&self) -> io::Result<bool> {
        if self.fail == Fail::Parent {
            return Err(Self::refused());
        }
        let exists = self.store.borrow().is_some();
        if exists && self.fail == Fail::Store {
            return Err(Self::refused());
        }
        Ok(exists)
    }

    fn contains(&self, name: &str) -> io::Result<bool> {
        Ok(self.find(name).is_some())
    }
}

impl Files for Memory {
    fn create_store(&self) -> io::Result<()> {
        self.store.borrow_mut().get_or_insert_with(BTreeMap::new);
        match self.fail {
            Fail::Parent | Fail::Store => Err(Self::refused()),
            _ => Ok(()),
        }
    }

    fn create_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.find(name).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.insert(name, Entry::File(bytes.to_vec()));
        Ok(())
    }

    fn read(&self, name: &str, limit: usize) -> io::Result<Vec<u8>> {
        if self.fail == Fail::Pending && name == PENDING {
            return Err(Self::refused());
        }
        let key = self.find(name).ok_or(io::ErrorKind::NotFound)?;
        match &self.store.borrow().as_ref().expect("store")[&key] {
            Entry::File(bytes) => Ok(bytes[..bytes.len().min(limit + 1)].to_vec()),
            Entry::Directory => Err(io::ErrorKind::IsADirectory.into()),
        }
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if self.fail == Fail::Rename {
            return Err(Self::refused());
        }
        let source = self.find(from).ok_or(io::ErrorKind::NotFound)?;
        if self.find(to).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let mut store = self.store.borrow_mut();
        let store = store.as_mut().expect("store");
        let entry = store.remove(&source).expect("entry");
        store.insert(to.to_owned(), entry);
        Ok(())
    }

    fn read_owner_result(&self, operation: OperationId, limit: usize) -> io::Result<Vec<u8>> {
        self.read(&run_entry(operation), limit)
    }
}

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("vectors")
}

fn rows<'a>(root: &'a Value, section: &str) -> &'a Vec<Value> {
    root[section].as_array().expect(section)
}

fn object(value: &Value) -> &Map<String, Value> {
    value.as_object().expect("object")
}

fn int(value: &Value) -> i64 {
    value.as_i64().expect("integer")
}

fn fail(row: &Value) -> Fail {
    match row.get("failPath").and_then(Value::as_str) {
        None => Fail::None,
        Some("parent") => Fail::Parent,
        Some("store") => Fail::Store,
        Some("pending") => Fail::Pending,
        Some(other) => panic!("unknown failPath {other}"),
    }
}

fn operation(value: &Value) -> OperationId {
    OperationId::parse(value.as_str().expect("operation")).expect("guid")
}

/// The recorder's camelCase settings, merged over the defaults.
fn settings(value: Option<&Value>) -> FanStopSettings {
    let mut settings = FanStopSettings::default();
    for (name, value) in value.map(object).into_iter().flatten() {
        let number = || i32::try_from(int(value)).expect("i32");
        match name.as_str() {
            "endMode" => settings.end_mode = number(),
            "cpuLimitCelsius" => settings.cpu_limit_celsius = number(),
            "gpuLimitCelsius" => settings.gpu_limit_celsius = number(),
            "cpuImmediateCutoffCelsius" => settings.cpu_immediate_cutoff_celsius = number(),
            "gpuImmediateCutoffCelsius" => settings.gpu_immediate_cutoff_celsius = number(),
            "secondsAboveLimit" => settings.seconds_above_limit = number(),
            "automaticEnabled" => settings.automatic_enabled = value.as_bool().expect("flag"),
            "automaticCpuBelowCelsius" => settings.automatic_cpu_below_celsius = number(),
            "automaticGpuBelowCelsius" => settings.automatic_gpu_below_celsius = number(),
            "secondsBelowLimits" => settings.seconds_below_limits = number(),
            other => panic!("unknown settings member {other}"),
        }
    }
    settings
}

fn reservation_from(value: &Value) -> Reservation {
    Reservation {
        operation_id: operation(&value["operationId"]),
        service_pid: i32::try_from(int(&value["servicePid"])).expect("pid"),
        service_start_utc_ticks: int(&value["serviceStartUtcTicks"]),
        settings: settings(value.get("settings")),
    }
}

/// The recorder's camelCase form of what a read returned.
fn encoded(reservation: &Reservation) -> Value {
    let s = &reservation.settings;
    json!({
        "operationId": reservation.operation_id.hyphenated(),
        "servicePid": reservation.service_pid,
        "serviceStartUtcTicks": reservation.service_start_utc_ticks,
        "settings": {
            "endMode": s.end_mode,
            "cpuLimitCelsius": s.cpu_limit_celsius,
            "gpuLimitCelsius": s.gpu_limit_celsius,
            "cpuImmediateCutoffCelsius": s.cpu_immediate_cutoff_celsius,
            "gpuImmediateCutoffCelsius": s.gpu_immediate_cutoff_celsius,
            "secondsAboveLimit": s.seconds_above_limit,
            "automaticEnabled": s.automatic_enabled,
            "automaticCpuBelowCelsius": s.automatic_cpu_below_celsius,
            "automaticGpuBelowCelsius": s.automatic_gpu_below_celsius,
            "secondsBelowLimits": s.seconds_below_limits,
        },
    })
}

fn disposition(files: &Memory) -> i64 {
    i64::from(reservation::inspect_startup(files).wire())
}

#[test]
fn startup_matches_managed_inspect_startup() {
    let root = vectors();
    let startup = rows(&root, "startup");
    assert_eq!(startup.len(), 10);
    for row in startup {
        let files = Memory::new(fail(row));
        for entry in row
            .get("entries")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let directory = entry["directory"].as_bool().expect("directory");
            let name = entry["name"].as_str().expect("name");
            files.insert(
                name,
                if directory {
                    Entry::Directory
                } else {
                    Entry::File(b"{}".to_vec())
                },
            );
        }
        assert_eq!(
            disposition(&files),
            int(&row["disposition"]),
            "{}",
            row["name"]
        );
    }
}

#[test]
fn reservations_encode_to_managed_bytes() {
    let root = vectors();
    let encode = rows(&root, "encode");
    assert_eq!(encode.len(), 2);
    for row in encode {
        let files = Memory::new(Fail::None);
        reservation::reserve(&files, &reservation_from(&row["reservation"])).expect("reserve");
        let bytes = files
            .read(PENDING, reservation::MAXIMUM_BYTES)
            .expect("pending");
        assert_eq!(
            std::str::from_utf8(&bytes).expect("utf-8"),
            row["text"].as_str().expect("text"),
            "{}",
            row["name"]
        );
    }
}

#[test]
fn reservations_decode_as_managed_reads_them() {
    let root = vectors();
    let decode = rows(&root, "decode");
    assert!(decode.len() >= 40, "{}", decode.len());
    for row in decode {
        let text = row["text"].as_str().expect("text");
        let read = Reservation::decode(text.as_bytes(), operation(&row["operation"]))
            .map(|value| encoded(&value))
            .unwrap_or(Value::Null);
        assert_eq!(read, row["read"], "{}", row["name"]);
    }
}

#[test]
fn transitions_match_managed_store() {
    let root = vectors();
    let transitions = rows(&root, "transitions");
    assert_eq!(transitions.len(), 4);
    for row in transitions {
        let files = Memory::new(fail(row));
        let mut observed = Vec::new();
        for step in row["steps"].as_array().expect("steps") {
            let (kind, value) = object(step).iter().next().expect("step");
            let accepted = match kind.as_str() {
                "reserve" => reservation::reserve(&files, &reservation_from(value)).is_ok(),
                "read" => reservation::read_reservation(&files, operation(value)).is_ok(),
                "finish" => reservation::finish(&files, operation(value)).is_ok(),
                "abandon" => reservation::abandon_before_launch(&files, operation(value)).is_ok(),
                other => panic!("unknown step {other}"),
            };
            observed.push(json!({
                "accepted": accepted,
                "disposition": disposition(&files),
                "entries": files.entries(),
            }));
        }
        assert_eq!(Value::Array(observed), row["expect"], "{}", row["name"]);
    }
}

fn sample() -> Reservation {
    Reservation {
        operation_id: OperationId::parse("0f8fad5b-d9cb-469f-a165-70867728950e").expect("guid"),
        service_pid: 123,
        service_start_utc_ticks: 456,
        settings: FanStopSettings::default(),
    }
}

/// Before the reservation is durable nothing can have been launched: a
/// Service that stops after creating the store, before `pending.json`, starts
/// Clear and can reserve again.
#[test]
fn a_crash_before_the_reservation_leaves_startup_clear() {
    let files = Memory::new(Fail::None);
    files.create_store().expect("store");
    assert_eq!(
        reservation::inspect_startup(&files),
        StartupDisposition::Clear
    );
    reservation::reserve(&files, &sample()).expect("reserve");
}

/// Once `pending.json` exists the guardian may have started, whether or not
/// it was launched or finished: the next Service starts Unresolved, refuses
/// another reservation and still reads the earlier one.
#[test]
fn a_crash_after_the_reservation_leaves_startup_unresolved() {
    let files = Memory::new(Fail::None);
    reservation::reserve(&files, &sample()).expect("reserve");
    assert_eq!(
        reservation::inspect_startup(&files),
        StartupDisposition::Unresolved
    );
    assert!(reservation::reserve(&files, &sample()).is_err());
    assert_eq!(
        reservation::read_reservation(&files, sample().operation_id).expect("read"),
        sample()
    );
}

/// A torn `pending.json` stays Unresolved: its name decides, and its content
/// can be neither read nor finished.
#[test]
fn a_torn_reservation_stays_unresolved() {
    let files = Memory::new(Fail::None);
    let bytes = sample().encode();
    files.insert(PENDING, Entry::File(bytes[..bytes.len() / 2].to_vec()));
    assert_eq!(
        reservation::inspect_startup(&files),
        StartupDisposition::Unresolved
    );
    assert!(reservation::read_reservation(&files, sample().operation_id).is_err());
    assert!(reservation::finish(&files, sample().operation_id).is_err());
    assert_eq!(files.entries(), [PENDING]);
}

/// A receipt rename that fails, after the guardian ran and its result was
/// read back, keeps the reservation pending rather than clearing it.
#[test]
fn a_failed_receipt_keeps_the_reservation_unresolved() {
    let mut files = Memory::new(Fail::None);
    reservation::reserve(&files, &sample()).expect("reserve");
    files.fail = Fail::Rename;
    assert!(reservation::finish(&files, sample().operation_id).is_err());
    assert!(reservation::abandon_before_launch(&files, sample().operation_id).is_err());
    assert_eq!(
        reservation::inspect_startup(&files),
        StartupDisposition::Unresolved
    );
    assert_eq!(files.entries(), [PENDING]);
}

/// The read is bounded: a reader asked for the limit returns at most one
/// byte more, and the decoder refuses anything past the limit.
#[test]
fn oversized_reservations_are_refused() {
    let files = Memory::new(Fail::None);
    let mut bytes = sample().encode();
    bytes.resize(reservation::MAXIMUM_BYTES + 100, b' ');
    files.insert(PENDING, Entry::File(bytes));
    assert!(reservation::read_reservation(&files, sample().operation_id).is_err());
}

/// The owner result's entry in the memory store: its run root and name.
fn run_entry(operation: OperationId) -> String {
    format!(r"{}\{OWNER_RESULT}", operation.compact())
}

/// Managed `ReadOwnerResult`: the run's durable terminal status as the
/// Service compares it with the live one, through the stream codec that
/// skips a byte order mark, refusing another operation, a claimed exit, an
/// empty or oversized file and text the codec cannot read.
#[test]
fn owner_results_read_back_as_the_service_compares_them() {
    let operation = OperationId::parse("6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10").unwrap();
    let other = OperationId::parse("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
    let completed = status::completed(operation, 5, true, EndReason::CallerRequest, None);
    let files = Memory::new(Fail::None);
    let missing = reservation::read_owner_result(&files, operation).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);

    let write = |bytes: Vec<u8>| files.insert(&run_entry(operation), Entry::File(bytes));
    write(completed.encode());
    assert_eq!(
        reservation::read_owner_result(&files, operation).unwrap(),
        completed
    );
    write([b"\xEF\xBB\xBF".as_slice(), &completed.encode()].concat());
    assert_eq!(
        reservation::read_owner_result(&files, operation).unwrap(),
        completed
    );

    let refusal = |bytes: Vec<u8>| {
        write(bytes);
        let error = reservation::read_owner_result(&files, operation).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<Refusal>())
            .copied()
    };
    let exited = Snapshot {
        owner_exited: true,
        ..completed.clone()
    };
    assert_eq!(refusal(exited.encode()), Some(Refusal::Invalid));
    assert_eq!(refusal(b"{".to_vec()), Some(Refusal::Malformed));
    assert_eq!(refusal(b"null".to_vec()), Some(Refusal::Invalid));
    assert_eq!(refusal(Vec::new()), None, "an empty file");
    assert_eq!(refusal(vec![b' '; 8193]), None, "an oversized file");
    let foreign = Snapshot {
        operation: other,
        ..completed.clone()
    };
    assert_eq!(refusal(foreign.encode()), None, "another operation");
}
