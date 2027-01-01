//! The managed-recorded rows (`snap-tap-driver-vectors.txt`, written by
//! `SnapTapDriverNativeVectorTests` from `RazerSnapTapDriverProtocol` and
//! `RazerSnapTapHookSession` over a scripted transport) replayed through the
//! codec, the session and a scripted device file. The Agent crate replays the
//! admission rows.
use std::collections::VecDeque;

use super::protocol::{self, HOOK_RECORD_LENGTH, HookRecord, Input, Purpose, Stroke};
use super::session::{Cause, HookSession, HookTable, Observer, RecordFailed, State};
use super::transport::{Checks, Error, Fault, Io, Transport};

const VECTORS: &str = include_str!(
    "../../../../../../tools/openblade-windows-host/tests/data/snap-tap-driver-vectors.txt"
);

fn rows(kind: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let prefix = format!("{kind}|");
    VECTORS
        .lines()
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| line.split('|').skip(1).collect())
}

fn purpose(name: &str) -> Purpose {
    match name {
        "SnapTap" => Purpose::SnapTap,
        "FunctionRow" => Purpose::FunctionRow,
        "Combined" => Purpose::Combined,
        other => panic!("{other}"),
    }
}

fn hex(text: &str) -> usize {
    usize::from_str_radix(text, 16).unwrap()
}

/// The recorder's record: its length and nonzero bytes.
fn record(text: &str) -> Vec<u8> {
    let mut parts = text.split(',');
    let mut bytes = vec![0; hex(parts.next().unwrap())];
    for part in parts {
        let (offset, value) = part.split_once('=').unwrap();
        bytes[hex(offset)] = hex(value) as u8;
    }
    bytes
}

fn text(record: &[u8]) -> String {
    let mut parts = vec![format!("{:X}", record.len())];
    for (offset, byte) in record.iter().enumerate().filter(|(_, byte)| **byte != 0) {
        parts.push(format!("{offset:X}={byte:02X}"));
    }
    parts.join(",")
}

#[test]
fn every_recorded_encoding_matches_managed() {
    let mut count = 0;
    for row in rows("scans") {
        let scans: Vec<String> = purpose(row[0])
            .scan_codes()
            .iter()
            .map(|scan| format!("{scan:02X}"))
            .collect();
        assert_eq!(scans.join(","), row[1]);
    }
    for row in rows("encode") {
        let (purpose, scan) = (purpose(row[1]), hex(row[2]) as u16);
        let encoded = match row[0] {
            "hook" => protocol::encode_hook(scan, purpose).map(|record| text(&record)),
            "clear" => protocol::encode_clear_hook(scan, purpose).map(|record| text(&record)),
            "down" | "up" => protocol::encode_output(
                Stroke {
                    scan,
                    down: row[0] == "down",
                },
                purpose,
            )
            .map(|record| text(&record)),
            other => panic!("{other}"),
        };
        assert_eq!(encoded.as_deref().unwrap_or("throw"), row[3], "{row:?}");
        count += 1;
    }
    assert_eq!(count, 180);
    for row in rows("index") {
        let index: u32 = row[0].parse().unwrap();
        assert_eq!(text(&protocol::encode_hook_index(index)), row[1]);
    }
    let enabled: Vec<_> = rows("enabled").collect();
    assert_eq!(enabled[0], ["1", &*text(&protocol::encode_hook_enabled())]);
}

/// The managed decoders take the buffer and the reported length; the
/// native ones take the reported bytes.
fn reported(buffer: &[u8], length: &str) -> Option<Vec<u8>> {
    buffer.get(..hex(length)).map(<[u8]>::to_vec)
}

#[test]
fn every_recorded_hook_and_notification_decodes_as_managed() {
    let purposes = [Purpose::SnapTap, Purpose::FunctionRow, Purpose::Combined];
    let mut count = 0;
    for row in rows("hook") {
        let buffer = record(row[1]);
        let bytes = reported(&buffer, row[2]);
        let hook = bytes.as_deref().and_then(protocol::decode_hook);
        let decoded = hook.map_or("none".to_owned(), |hook| {
            format!("{}:{:02X}", hook.hook_type, hook.scan)
        });
        let flags = hook.map_or("-".to_owned(), |hook| {
            purposes
                .map(|purpose| {
                    format!(
                        "{}{}",
                        u8::from(hook.is_purpose(purpose)),
                        u8::from(hook.is_owned(purpose))
                    )
                })
                .join(",")
        });
        assert_eq!([decoded, flags], [row[3], row[4]], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 26);
    count = 0;
    for row in rows("input") {
        let buffer = record(row[2]);
        let bytes = reported(&buffer, row[3]);
        let input = bytes.map_or(Input::Malformed, |bytes| {
            protocol::decode_input(&bytes, purpose(row[1]))
        });
        let decoded = match input {
            Input::Decoded(stroke) => {
                format!("Decoded:{:02X}:{}", stroke.scan, u8::from(stroke.down))
            }
            Input::Ignored => "Ignored".to_owned(),
            Input::Malformed => "Malformed".to_owned(),
        };
        assert_eq!(decoded, row[4], "{} {}", row[0], row[1]);
        count += 1;
    }
    assert_eq!(count, 72);
}

/// The recorder's scripted transport.
struct Scripted {
    table: Vec<HookRecord>,
    script: Vec<&'static str>,
    purpose: Purpose,
    calls: Vec<String>,
    reads: usize,
    sets: usize,
}

fn mouse(scan: u16) -> HookRecord {
    let mut record = [0; HOOK_RECORD_LENGTH];
    record[4] = 2;
    record[10..12].copy_from_slice(&scan.to_le_bytes());
    record
}

fn baseline(spec: &str) -> Vec<HookRecord> {
    let mut records = Vec::new();
    for token in spec.split(',').filter(|token| !token.is_empty()) {
        let value = &token[1..];
        match &token[..1] {
            "n" => {
                records.extend((0..value.parse::<u16>().unwrap()).map(|index| mouse(0x100 + index)))
            }
            "m" => records.push(mouse(hex(value) as u16)),
            "k" => {
                let mut record = [0; HOOK_RECORD_LENGTH];
                record[4] = 1;
                record[10..12].copy_from_slice(&(hex(value) as u16).to_le_bytes());
                record[12] = 1;
                records.push(record);
            }
            "o" => {
                records.push(protocol::encode_hook(hex(value) as u16, Purpose::Combined).unwrap())
            }
            other => panic!("{other}"),
        }
    }
    records
}

impl Scripted {
    fn has(&self, token: &str) -> bool {
        self.script.contains(&token)
    }

    fn call(&mut self, call: String) -> Result<(), Error> {
        self.calls.push(call);
        if self.has(&format!("fail{}", self.calls.len())) {
            return Err(Error::Io(Fault::Win32(1117)));
        }
        Ok(())
    }
}

impl HookTable for Scripted {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        self.reads += 1;
        if self.has(&format!("add{}", self.reads)) {
            self.table.push(mouse(0x10));
        }
        if self.has(&format!("drop{}", self.reads)) {
            self.table.remove(0);
        }
        self.call("read".to_owned())?;
        Ok(self.table.clone())
    }

    fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error> {
        self.sets += 1;
        if self.has(&format!("defer-set{}", self.sets)) {
            self.calls.push("defer".to_owned());
            return Err(Error::Io(Fault::Deferred));
        }
        let hook = protocol::decode_hook(record).unwrap();
        assert!(hook.is_owned(self.purpose));
        if !self.has("ignore-set") {
            self.table.push(*record);
            if self.has("duplicate-set") {
                self.table.push(*record);
            }
        }
        self.call(format!("set:{:02X}", hook.scan))
    }

    fn enable(&mut self) -> Result<(), Error> {
        if self.has("defer-enable") {
            self.calls.push("defer".to_owned());
            return Err(Error::Io(Fault::Deferred));
        }
        self.call("enable".to_owned())
    }

    fn close_subscription(&mut self) -> Result<(), Error> {
        self.calls.push("close".to_owned());
        if self.has("close-fails") {
            return Err(Error::Io(Fault::Win32(6)));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Log {
    stages: Vec<&'static str>,
    records: Vec<String>,
    stop_before: Option<usize>,
    record_fails: Option<usize>,
    sets: usize,
}

impl Observer for Log {
    fn record_ownership(&mut self, owned: &[HookRecord]) -> Result<(), RecordFailed> {
        self.records.push(owned.len().to_string());
        if self.record_fails == Some(owned.len()) {
            return Err(RecordFailed);
        }
        Ok(())
    }

    fn report_stage(&mut self, stage: &'static str) {
        self.stages.push(stage);
    }

    fn should_stop(&mut self) -> bool {
        self.sets += 1;
        self.stop_before == Some(self.sets)
    }
}

fn state(state: State) -> &'static str {
    match state {
        State::Created => "Created",
        State::Starting => "Starting",
        State::Active => "Active",
        State::Stopping => "Stopping",
        State::Stopped => "Stopped",
        State::Faulted => "Faulted",
    }
}

fn bit(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

#[test]
fn every_recorded_session_runs_in_the_managed_order() {
    let mut count = 0;
    for row in rows("session") {
        let purpose = purpose(row[1]);
        let script: Vec<&str> = row[3]
            .split(' ')
            .filter(|token| !token.is_empty())
            .collect();
        let mut table = Scripted {
            table: baseline(row[2]),
            script: script.clone(),
            purpose,
            calls: Vec::new(),
            reads: 0,
            sets: 0,
        };
        let mut log = Log {
            stop_before: script
                .iter()
                .find_map(|token| token.strip_prefix("stop-before"))
                .map(|number| number.parse().unwrap()),
            record_fails: script
                .iter()
                .find_map(|token| token.strip_prefix("record-fails"))
                .map(|number| number.parse().unwrap()),
            ..Log::default()
        };
        let mut session = HookSession::new(purpose);
        let mut stop_first = String::new();
        if table.has("stop-first") {
            let stopped = session.stop(&mut table);
            stop_first = format!("{}:{}:", bit(stopped), state(session.state()));
        }
        let mut started = session.start(&mut table, || Ok(()), &mut log);
        if table.has("start-twice") {
            started = session.start(&mut table, || Ok(()), &mut log) && started;
        }
        let failure = session.failure().cloned();
        let owned: Vec<String> = session
            .owned()
            .iter()
            .map(|record| format!("{:02X}", protocol::decode_hook(record).unwrap().scan))
            .collect();
        let start = [
            format!("{stop_first}{}", bit(started)),
            state(session.state()).to_owned(),
            failure
                .as_ref()
                .map_or("-", |failure| failure.stage)
                .to_owned(),
            failure
                .as_ref()
                .map_or("-", |failure| failure.reason)
                .to_owned(),
            bit(failure
                .as_ref()
                .is_some_and(|failure| failure.may_have_submitted))
            .to_owned(),
            bit(session.subscription_deferred()).to_owned(),
            owned.join(","),
        ];
        let stopped = session.stop(&mut table);
        let after = session.failure().map_or("-".to_owned(), |failure| {
            format!(
                "{}:{}:{}:{}",
                failure.stage,
                failure.reason,
                bit(failure.may_have_submitted),
                failure
                    .previous
                    .as_ref()
                    .map_or("-", |previous| previous.stage)
            )
        });
        let mut actual = vec![
            table.calls.join(","),
            log.stages.join(","),
            log.records.join(","),
        ];
        actual.extend(start);
        actual.extend([
            bit(stopped).to_owned(),
            state(session.state()).to_owned(),
            bit(session.subscription_closed()).to_owned(),
            after,
        ]);
        assert_eq!(actual, row[4..], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 37);
}

#[test]
fn a_gate_that_cannot_be_entered_fails_before_any_request() {
    let mut table = Scripted {
        table: Vec::new(),
        script: Vec::new(),
        purpose: Purpose::SnapTap,
        calls: Vec::new(),
        reads: 0,
        sets: 0,
    };
    let mut session = HookSession::new(Purpose::SnapTap);
    let mut log = Log::default();
    assert!(!session.start(&mut table, || Err::<(), ()>(()), &mut log));
    let failure = session.failure().unwrap();
    assert_eq!(
        (
            failure.stage,
            failure.reason,
            failure.cause,
            failure.may_have_submitted
        ),
        ("BaselineRead", "DriverRequestFailed", Cause::Gate, false)
    );
    assert!(table.calls.is_empty() && log.stages.is_empty());
    // The gate is held for the whole setup and released after it.
    let held = std::cell::Cell::new(false);
    struct Gate<'a>(&'a std::cell::Cell<bool>);
    impl Drop for Gate<'_> {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }
    struct Watch<'a>(&'a std::cell::Cell<bool>, Vec<bool>);
    impl Observer for Watch<'_> {
        fn report_stage(&mut self, _: &'static str) {
            self.1.push(self.0.get());
        }
    }
    let mut watch = Watch(&held, Vec::new());
    let mut session = HookSession::new(Purpose::SnapTap);
    assert!(session.start(
        &mut table,
        || {
            held.set(true);
            Ok(Gate(&held))
        },
        &mut watch,
    ));
    assert!(watch.1.iter().all(|held| *held) && !watch.1.is_empty());
    assert!(!held.get());
}

/// A request as the device file saw it: code, input, output length,
/// read-only, the check's answer and the timeout.
type Request = (u32, Vec<u8>, usize, bool, Option<bool>, u32);

/// A device file answering each request from a script.
#[derive(Default)]
struct Device {
    answers: VecDeque<Result<Option<Vec<u8>>, Fault>>,
    requests: Vec<Request>,
    closed: usize,
}

impl Io for Device {
    fn request(
        &mut self,
        code: u32,
        input: &[u8],
        output: usize,
        timeout_ms: u32,
        read_only: bool,
        can_submit: Option<&mut dyn FnMut() -> bool>,
    ) -> Result<Option<Vec<u8>>, Fault> {
        let checked = can_submit.map(|check| check());
        self.requests
            .push((code, input.to_vec(), output, read_only, checked, timeout_ms));
        if checked == Some(false) {
            return Err(Fault::Deferred);
        }
        self.answers.pop_front().unwrap_or(Ok(Some(Vec::new())))
    }

    fn close(&mut self) -> Result<(), Fault> {
        self.closed += 1;
        Ok(())
    }
}

fn transport(
    purpose: Purpose,
    answers: Vec<Result<Option<Vec<u8>>, Fault>>,
    checks: Checks,
) -> Transport<Device> {
    Transport::new(
        Device {
            answers: answers.into(),
            ..Device::default()
        },
        purpose,
        checks,
    )
}

#[test]
fn the_hook_table_is_read_until_the_terminal_error() {
    let a = protocol::encode_hook(0x1E, Purpose::SnapTap).unwrap();
    let mut table = transport(
        Purpose::SnapTap,
        vec![
            Ok(Some(a.to_vec())),
            Ok(Some(mouse(1).to_vec())),
            Err(Fault::Win32(31)),
        ],
        Checks::default(),
    );
    assert_eq!(table.read_hooks(), Ok(vec![a, mouse(1)]));
    let requests = &table.io_requests();
    assert_eq!(requests.len(), 3);
    for (index, request) in requests.iter().enumerate() {
        assert_eq!(
            (
                request.0,
                &request.1[..],
                request.2,
                request.3,
                request.4,
                request.5
            ),
            (
                protocol::ENUM_INPUT_HOOK,
                &(index as u32).to_le_bytes()[..],
                0x124,
                true,
                None,
                250
            )
        );
    }
    for answers in [
        vec![Err(Fault::Win32(5))],
        vec![Ok(None)],
        vec![Ok(Some(vec![0; 0x123]))],
        vec![Err(Fault::TimedOut)],
    ] {
        let expected = match answers[0] {
            Err(fault) => Error::Io(fault),
            _ => Error::InvalidData,
        };
        assert_eq!(
            transport(Purpose::SnapTap, answers, Checks::default()).read_hooks(),
            Err(expected)
        );
    }
    // A table that never ends is refused at the bound.
    let endless = vec![Ok(Some(mouse(1).to_vec())); 257];
    let mut table = transport(Purpose::SnapTap, endless, Checks::default());
    assert_eq!(table.read_hooks(), Err(Error::InvalidData));
    assert_eq!(table.io_requests().len(), 256);
}

#[test]
fn mutations_send_only_the_fixed_records_through_their_checks() {
    let a = protocol::encode_hook(0x1E, Purpose::SnapTap).unwrap();
    let mut released = a;
    released[12] = 1;
    let row = protocol::encode_hook(0x3B, Purpose::FunctionRow).unwrap();
    let mut table = transport(Purpose::SnapTap, Vec::new(), Checks::default());
    assert_eq!(table.set_hook(&released), Err(Error::NotAdmitted));
    assert_eq!(table.set_hook(&row), Err(Error::NotAdmitted));
    assert_eq!(table.set_hook(&a), Ok(()));
    let clear = protocol::encode_clear_hook(0x20, Purpose::SnapTap).unwrap();
    assert_eq!(
        table.clear_hook(&protocol::encode_clear_hook(0x3B, Purpose::FunctionRow).unwrap()),
        Err(Error::NotAdmitted)
    );
    assert_eq!(table.clear_hook(&clear), Ok(()));
    // Without an enable or output check nothing is submitted.
    assert_eq!(table.enable(), Err(Error::Io(Fault::Deferred)));
    let down = Stroke {
        scan: 0x20,
        down: true,
    };
    assert_eq!(table.send(down, None), Err(Error::Io(Fault::Deferred)));
    assert_eq!(
        table.send(
            Stroke {
                scan: 0x3B,
                down: true
            },
            Some(&mut || true)
        ),
        Err(Error::NotAdmitted)
    );
    assert_eq!(table.send(down, Some(&mut || true)), Ok(()));
    // Managed's mutation timeout.
    let requests = table.io_requests();
    assert!(requests.iter().all(|request| request.5 == 250));
    let sent: Vec<_> = requests
        .iter()
        .map(|request| (request.0, request.1.clone(), request.3, request.4))
        .collect();
    assert_eq!(
        sent,
        [
            (protocol::SET_INPUT_HOOK, a.to_vec(), false, None),
            (protocol::CLEAR_INPUT_HOOK, clear.to_vec(), false, None),
            (
                protocol::ENABLE_INPUT_HOOK,
                vec![1, 0, 0, 0],
                false,
                Some(false)
            ),
            (
                protocol::SEND_INPUT,
                protocol::encode_output(down, Purpose::SnapTap)
                    .unwrap()
                    .to_vec(),
                false,
                Some(false)
            ),
            (
                protocol::SEND_INPUT,
                protocol::encode_output(down, Purpose::SnapTap)
                    .unwrap()
                    .to_vec(),
                false,
                Some(true)
            ),
        ]
    );
    // The configured checks run immediately before each submission.
    let mut table = transport(
        Purpose::SnapTap,
        Vec::new(),
        Checks {
            enable: Some(Box::new(|| true)),
            output: Some(Box::new(|| true)),
            set_hook: Some(Box::new(|| false)),
        },
    );
    assert_eq!(table.set_hook(&a), Err(Error::Io(Fault::Deferred)));
    assert_eq!(table.enable(), Ok(()));
    assert_eq!(table.send(down, None), Ok(()));
    assert_eq!(
        table.send(down, Some(&mut || false)),
        Err(Error::Io(Fault::Deferred))
    );
    assert_eq!(table.close_subscription(), Ok(()));
    assert_eq!(table.io_closed(), 1);
}

#[test]
fn a_notification_is_read_within_its_subscription() {
    let mut notification = vec![0; 0x130];
    notification[8] = 2;
    notification[16] = 1;
    notification[22] = 0x1E;
    let mut released = notification.clone();
    released[24] = 1;
    let mut other_kind = notification.clone();
    other_kind[8] = 1;
    let mut row = notification.clone();
    row[22] = 0x3B;
    let mut table = transport(
        Purpose::SnapTap,
        vec![
            Ok(Some(notification)),
            Ok(Some(released)),
            Ok(None),
            Ok(Some(other_kind)),
            Ok(Some(row)),
        ],
        Checks::default(),
    );
    assert_eq!(
        table.try_read(),
        Ok(Some(Stroke {
            scan: 0x1E,
            down: true
        }))
    );
    assert_eq!(
        table.try_read(),
        Ok(Some(Stroke {
            scan: 0x1E,
            down: false
        }))
    );
    assert_eq!(table.try_read(), Ok(None));
    assert_eq!(table.try_read(), Ok(None));
    assert_eq!(table.try_read(), Err(Error::InvalidData));
    let first = &table.io_requests()[0];
    assert_eq!(
        (first.0, first.1.len(), first.2, first.3, first.5),
        (protocol::NOTIFICATION, 0, 0x130, true, 10)
    );
}

impl Transport<Device> {
    fn io_requests(&self) -> Vec<Request> {
        self.io().requests.clone()
    }

    fn io_closed(&self) -> usize {
        self.io().closed
    }
}

#[test]
fn every_request_code_and_length_is_managed() {
    let native = [
        ("NotificationIoControlCode", protocol::NOTIFICATION as usize),
        ("SendInputIoControlCode", protocol::SEND_INPUT as usize),
        (
            "SetInputHookIoControlCode",
            protocol::SET_INPUT_HOOK as usize,
        ),
        (
            "ClearInputHookIoControlCode",
            protocol::CLEAR_INPUT_HOOK as usize,
        ),
        (
            "EnumInputHookIoControlCode",
            protocol::ENUM_INPUT_HOOK as usize,
        ),
        (
            "EnableInputHookIoControlCode",
            protocol::ENABLE_INPUT_HOOK as usize,
        ),
        ("HookIndexLength", protocol::HOOK_INDEX_LENGTH),
        ("OutputLength", protocol::OUTPUT_LENGTH),
        ("ClearHookLength", protocol::CLEAR_HOOK_LENGTH),
        ("HookRecordLength", protocol::HOOK_RECORD_LENGTH),
        ("NotificationLength", protocol::NOTIFICATION_LENGTH),
        (
            "EnumTerminalWin32ErrorCode",
            protocol::ENUM_TERMINAL_ERROR as usize,
        ),
        ("MaximumHookEnumerationCount", protocol::MAXIMUM_HOOKS),
    ];
    let recorded: Vec<(&str, usize)> = rows("constant").map(|row| (row[0], hex(row[1]))).collect();
    assert_eq!(recorded, native);
}

type Set = Box<dyn FnMut(&mut Vec<HookRecord>, &HookRecord) -> Result<(), Error>>;

/// A hook table whose sets answer `set` and whose closes fail; reads return
/// the table.
struct Table {
    records: Vec<HookRecord>,
    set: Set,
    closes: usize,
}

impl HookTable for Table {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        Ok(self.records.clone())
    }

    fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error> {
        (self.set)(&mut self.records, record)
    }

    fn enable(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn close_subscription(&mut self) -> Result<(), Error> {
        self.closes += 1;
        Err(Error::Io(Fault::Win32(6)))
    }
}

fn table(
    set: impl FnMut(&mut Vec<HookRecord>, &HookRecord) -> Result<(), Error> + 'static,
) -> Table {
    Table {
        records: Vec::new(),
        set: Box::new(set),
        closes: 0,
    }
}

/// Only a refusal before submission defers; a changed admission, like any
/// other transport failure, leaves the set uncertain.
#[test]
fn only_a_deferred_set_is_known_unsubmitted() {
    for (fault, deferred) in [
        (Fault::Deferred, true),
        (Fault::AdmissionChanged, false),
        (Fault::TimedOut, false),
        (Fault::Win32(5), false),
    ] {
        let mut table = table(move |_, _| Err(Error::Io(fault)));
        let mut session = HookSession::new(Purpose::SnapTap);
        assert!(!session.start(&mut table, || Ok(()), &mut Log::default()));
        let failure = session.failure().unwrap();
        assert_eq!(
            (
                session.subscription_deferred(),
                failure.may_have_submitted,
                failure.cause
            ),
            (deferred, !deferred, Cause::Transport(Error::Io(fault))),
            "{fault:?}"
        );
    }
}

/// A readback with one purpose record more than the session set refuses,
/// even when every expected record appears exactly once.
#[test]
fn an_extra_purpose_record_at_readback_is_a_mismatch() {
    let mut table = table(|records, record| {
        records.push(*record);
        records.push(protocol::encode_hook(0x20, Purpose::SnapTap).unwrap());
        Ok(())
    });
    let mut session = HookSession::new(Purpose::SnapTap);
    assert!(!session.start(&mut table, || Ok(()), &mut Log::default()));
    let failure = session.failure().unwrap();
    assert_eq!(
        (failure.stage, failure.cause, failure.may_have_submitted),
        ("HookReadback", Cause::OwnershipMismatch, true)
    );
    // Refused at the first readback: nothing is owned and nothing more set.
    assert!(session.owned().is_empty());
    assert_eq!(table.records.len(), 2);
}

/// A failed close is attempted once: a second stop neither closes again nor
/// replaces the failure.
#[test]
fn a_failed_close_is_never_retried() {
    let mut table = table(|records, record| {
        records.push(*record);
        Ok(())
    });
    let mut session = HookSession::new(Purpose::SnapTap);
    assert!(session.start(&mut table, || Ok(()), &mut Log::default()));
    assert!(!session.stop(&mut table));
    let failure = session.failure().cloned();
    assert_eq!(session.state(), State::Faulted);
    assert!(!session.stop(&mut table));
    assert_eq!(table.closes, 1);
    assert_eq!(session.failure().cloned(), failure);
    assert!(!session.subscription_closed());
}

/// Managed `OwnershipEvidenceWriteFailurePreventsSubscriptionAndFurtherHookWrites`:
/// the confirmed hook stays owned, nothing more is set and nothing enabled.
#[test]
fn a_failed_ownership_record_ends_setup_as_uncertain() {
    let mut table = table(|records, record| {
        records.push(*record);
        Ok(())
    });
    let mut session = HookSession::new(Purpose::Combined);
    let mut log = Log {
        record_fails: Some(1),
        ..Log::default()
    };
    assert!(!session.start(&mut table, || Ok(()), &mut log));
    let failure = session.failure().unwrap();
    assert_eq!(
        (failure.cause, failure.may_have_submitted),
        (Cause::OwnershipRecord, true)
    );
    assert!(!session.subscription_deferred());
    assert_eq!((session.owned().len(), table.records.len()), (1, 1));
    assert_eq!(log.stages.last(), Some(&"OwnershipRecord"));
}
