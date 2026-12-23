//! The record against `firmware-query-vectors.json`, which
//! `NativeFirmwareQueryVectorTests` records from managed's session, recorder
//! and exporter, and against the Reader's own observations. The export's JSON
//! is compared in `diagnostic_export::firmware_queries`, from [`replay`].

use std::{
    collections::VecDeque,
    pin::pin,
    ptr,
    sync::atomic::Ordering,
    task::{Context, Waker},
    time::UNIX_EPOCH,
};

use openblade_domain::thermal_observation::ReadCustomLevels;
use openblade_protocol::custom_performance::StoredCustomLevel;
use serde_json::Value;

use super::super::{
    tests::{ADMITTED, Script},
    transactions::Transactions,
    *,
};
use super::{getters::find, *};

const VECTORS: &str = include_str!("../../../../../tests/data/firmware-query-vectors.json");
const TIME: Duration = Duration::from_secs(1);

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn record() -> &'static Record {
    Box::leak(Box::new(Record::new()))
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// The getter frame of a `CC/II` command.
fn getter_frame(transaction: u8, command: &str, request: &str) -> Frame {
    let (class, id) = command.split_once('/').unwrap();
    let report =
        RazerReport::create(transaction, bytes(class)[0], bytes(id)[0], &bytes(request)).unwrap();
    let mut frame = [0; FRAME_LENGTH];
    frame[1..].copy_from_slice(&report.encode());
    frame
}

/// Where a scripted exchange ends, by the vectors' name.
type Fault<'a> = Option<&'a str>;

/// One collection whose driver ends each exchange as the script says.
struct Driver<'a> {
    transactions: Transactions,
    cancelled: &'a AtomicBool,
    fault: Fault<'a>,
    reply: (usize, Frame),
    completion: Option<io::Result<(usize, Frame)>>,
    sent: Vec<Frame>,
    received: usize,
}

impl<'a> Driver<'a> {
    fn new(cancelled: &'a AtomicBool) -> Self {
        Self {
            transactions: Transactions::new(),
            cancelled,
            fault: None,
            reply: (FRAME_LENGTH, [0; FRAME_LENGTH]),
            completion: None,
            sent: Vec::new(),
            received: 0,
        }
    }

    fn cancel_caller(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Moves the paused clock past every deadline, now.
fn expire() {
    let advance = pin!(tokio::time::advance(TIME * 2));
    let _ = advance.poll(&mut Context::from_waker(Waker::noop()));
}

impl Port for Driver<'_> {
    fn transactions(&self) -> &Transactions {
        &self.transactions
    }

    fn verify(&mut self, _: Limit<'_>) -> io::Result<()> {
        Ok(())
    }

    fn submit(&mut self, transfer: Transfer, _: Limit<'_>) -> io::Result<()> {
        let completion = match transfer {
            Transfer::ReceiveReply => {
                self.received += 1;
                match self.fault {
                    Some("GetPortRefused") => return Err(blocked("firmware HID lease retired")),
                    Some("GetPortLimited") => return Err(io::ErrorKind::Interrupted.into()),
                    Some("GetPortExpired") => {
                        expire();
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    Some("GetAborted") => return Err(io::Error::from_raw_os_error(995)),
                    Some("GetRefused") => return Err(io::Error::from_raw_os_error(31)),
                    Some("GetFailed" | "GetFailedCanceled") => {
                        Some(Err(io::Error::from_raw_os_error(1167)))
                    }
                    Some("GetPendingCanceled" | "GetPendingTimeout") => None,
                    _ => Some(Ok(self.reply)),
                }
            }
            Transfer::SendGetter(frame) => {
                self.sent.push(frame);
                match self.fault {
                    Some("SetRefused") => return Err(io::Error::from_raw_os_error(31)),
                    Some("SetPortRefused") => return Err(blocked("firmware HID lease retired")),
                    Some("SetPortLimited") => return Err(io::ErrorKind::Interrupted.into()),
                    Some("SetPortExpired") => {
                        expire();
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    Some("SetTimedOut") => return Err(io::Error::from_raw_os_error(121)),
                    Some("SetFailed" | "SetFailedCanceled") => {
                        Some(Err(io::Error::from_raw_os_error(1167)))
                    }
                    Some("SetPendingCanceled" | "SetPendingTimeout") => None,
                    _ => Some(Ok((FRAME_LENGTH, frame))),
                }
            }
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(frame) => Some(Ok((FRAME_LENGTH, frame))),
        };
        self.completion = completion;
        Ok(())
    }

    fn poll(&mut self) -> Option<io::Result<(usize, Frame)>> {
        match self.fault {
            Some("SetPendingCanceled" | "SetFailedCanceled") => self.cancel_caller(),
            Some("GetPendingCanceled" | "GetFailedCanceled" | "ReceivedCanceled")
                if self.received == 1 =>
            {
                self.cancel_caller();
            }
            Some("ReceivedTimeout") if self.received == 1 => expire(),
            _ => {}
        }
        self.completion.take()
    }

    fn cancel(&mut self) {}

    fn poll_retirement(&mut self) -> io::Result<bool> {
        Ok(true)
    }
}

/// One exchange as every Reader query makes it: SET, settle, GET.
async fn exchange(
    reader: &mut Reader<Driver<'_>>,
    transfer: Transfer,
    cancelled: &AtomicBool,
) -> Option<(usize, Frame)> {
    let fault = reader.port.fault;
    let limit = Limit {
        deadline: Instant::now() + TIME,
        cancelled,
    };
    match fault {
        Some("UnsentCanceled") => cancelled.store(true, Ordering::Release),
        Some("UnsentTimeout") => expire(),
        _ => {}
    }
    let mut attempt = Attempt {
        reader,
        completed: false,
    };
    attempt.transfer(transfer, limit).await.ok()?;
    match fault {
        Some("SettleCanceled") => cancelled.store(true, Ordering::Release),
        Some("SettleTimeout") => expire(),
        _ => {}
    }
    limit.wait(SETTLE).await.ok()?;
    let reply = attempt.transfer(Transfer::ReceiveReply, limit).await.ok()?;
    attempt.completed = true;
    Some(reply)
}

pub(crate) struct Replayed {
    pub(crate) name: String,
    pub(crate) record: &'static Record,
    /// The record's entries, at managed's times.
    pub(crate) entries: Vec<Entry>,
    /// Managed's `firmware-queries.json`.
    pub(crate) expect: String,
}

/// Every script of the vectors, replayed through the Reader's own transfers:
/// a session is one Reader.
pub(crate) fn replay() -> Vec<Replayed> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async {
            let mut replayed = Vec::new();
            for script in vectors()["scripts"].as_array().unwrap() {
                replayed.push(replay_script(script).await);
            }
            replayed
        })
}

async fn replay_script(script: &Value) -> Replayed {
    let name = script["name"].as_str().unwrap();
    let record = record();
    let mut times = Vec::new();
    for session in script["sessions"].as_array().unwrap() {
        let cancelled = AtomicBool::new(false);
        let mut reader = Reader::new(Driver::new(&cancelled), ADMITTED);
        reader.queries = QueryLog::on(record);
        for step in session.as_array().unwrap() {
            match step["reject"].as_str() {
                Some("ThermalPair") => reader.queries.reject_thermal_pair(),
                Some("CustomLevels") => {
                    reader
                        .queries
                        .check_custom_levels(ReadCustomLevels::rz09_0581(
                            StoredCustomLevel::High,
                            StoredCustomLevel::High,
                        ))
                }
                Some("Logo") => reader.queries.reject_logo(),
                Some(other) => panic!("{name}: unknown rejection {other}"),
                None => {
                    times.push(step["at"].as_u64().unwrap());
                    replay_exchange(&mut reader, step, &cancelled, name).await;
                }
            }
        }
        reader.retire(None).await.unwrap();
    }

    let at = |observation: &mut Observation| {
        let ticks = times[observation.id as usize - 1];
        observation.at = UNIX_EPOCH + Duration::from_nanos(ticks * 100);
    };
    let mut entries = record.snapshot();
    for entry in &mut entries {
        at(&mut entry.latest);
        for failure in [
            &mut entry.first_failure,
            &mut entry.last_failure,
            &mut entry.last_response_failure,
        ] {
            failure.iter_mut().for_each(at);
        }
    }
    Replayed {
        name: name.to_owned(),
        record,
        entries,
        expect: script["expect"].as_str().unwrap().to_owned(),
    }
}

async fn replay_exchange(
    reader: &mut Reader<Driver<'_>>,
    step: &Value,
    cancelled: &AtomicBool,
    name: &str,
) {
    let frame = getter_frame(
        step["transaction"].as_u64().unwrap() as u8,
        step["command"].as_str().unwrap(),
        step["request"].as_str().unwrap(),
    );
    // The fault's name is one of the static ones the Driver matches.
    let fault = step["fault"]
        .as_str()
        .map(|fault| &*Box::leak(fault.to_owned().into_boxed_str()));
    if let Some(reply) = step["reply"].as_str() {
        reader.port.reply = (
            step["length"].as_u64().unwrap() as usize,
            bytes(reply).try_into().unwrap(),
        );
    }
    reader.port.fault = fault;
    reader.port.received = 0;
    let sent = reader.port.sent.len();
    let reply = exchange(reader, Transfer::SendGetter(frame), cancelled).await;

    // The exchange itself is what the Reader returns without a record.
    let unsent = matches!(fault, Some("UnsentCanceled" | "UnsentTimeout"));
    let stopped = unsent || fault.is_some_and(|fault| fault.starts_with("Set"));
    assert_eq!(
        reader.port.sent.len() - sent,
        usize::from(!unsent),
        "{name}"
    );
    assert_eq!(reader.port.received, usize::from(!stopped), "{name}");
    assert!(unsent || reader.port.sent.last() == Some(&frame), "{name}");
    let expected = fault.is_none().then_some(reader.port.reply);
    assert_eq!(reply, expected, "{name}");
    assert_eq!(reader.poisoned, fault.is_some(), "{name}");
}

#[test]
fn every_script_ends_as_managed_recorded_it() {
    let scripts = replay();
    assert!(scripts.len() > 30);
    for script in scripts {
        let expect: Value = serde_json::from_str(&script.expect).unwrap();
        let expect = expect.as_array().unwrap();
        assert_eq!(script.entries.len(), expect.len(), "{}", script.name);
        for (entry, expect) in script.entries.iter().zip(expect) {
            assert_eq!(entry.observations, expect["observationCount"]);
            assert_eq!(entry.failures, expect["failureCount"], "{}", script.name);
            assert_eq!(
                format!("{:?}", entry.latest.outcome),
                expect["latest"]["outcome"].as_str().unwrap(),
                "{}",
                script.name
            );
        }
    }
}

// Managed's own `CanRecord` verdict on every getter native sends, the 00/82
// serial number query it does not, and setters. A refused command's exchange
// leaves no trace, whatever its reply holds.
#[tokio::test(start_paused = true)]
async fn only_what_managed_records_is_recorded() {
    let vectors = vectors();
    let mut recorded = Vec::new();
    for row in vectors["catalog"].as_array().unwrap() {
        let command = row["command"].as_str().unwrap();
        let request = row["request"].as_str().unwrap();
        let frame = getter_frame(1, command, request);
        let accepted = row["recorded"].as_bool().unwrap();
        assert_eq!(find(&frame).is_some(), accepted, "{command} {request}");

        let record = record();
        let cancelled = AtomicBool::new(false);
        let mut reader = Reader::new(Driver::new(&cancelled), ADMITTED);
        reader.queries = QueryLog::on(record);
        let mut reply = frame;
        reply[1] = 2;
        reply[9..].fill(b'7');
        reader.port.reply.1 = reply;
        let exchanged = exchange(&mut reader, Transfer::SendGetter(frame), &cancelled).await;
        assert!(exchanged.is_some());
        assert_eq!(record.snapshot().len(), usize::from(accepted), "{command}");
        if accepted {
            recorded.push((bytes(&command.replace('/', "")), bytes(request)));
        }
    }

    // The catalog is exactly those, in managed's order.
    let catalog: Vec<_> = GETTERS
        .iter()
        .map(|getter| (vec![getter.class, getter.command], getter.request.to_vec()))
        .collect();
    assert_eq!(catalog, recorded);
    assert!(catalog.is_sorted());
}

// A cataloged command with another selector or length is another request.
#[test]
fn a_getter_is_found_only_by_its_exact_request() {
    for getter in &GETTERS {
        let mut frame = getter_frame(1, "00/00", "");
        (frame[6], frame[7], frame[8]) = (getter.request.len() as u8, getter.class, getter.command);
        frame[9..9 + getter.request.len()].copy_from_slice(getter.request);
        assert!(find(&frame).is_some());
        for (at, value) in [(6, 80), (6, 255), (6, 5), (7, 0x7F), (8, 0x01), (9, 0x7F)] {
            let mut other = frame;
            other[at] = value;
            assert_eq!(find(&other), None);
        }
    }
}

#[test]
fn a_thermal_reply_is_judged_by_the_managed_vocabulary() {
    let vectors = vectors();
    let accepted: Vec<_> = vectors["thermalStates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|state| bytes(state.as_str().unwrap()))
        .collect();
    for channel in [1, 2] {
        let request = format!("01{channel:02X}0000");
        let sent = getter_frame(9, "0D/82", &request);
        let getter = &GETTERS[find(&sent).unwrap()];
        for state in 0..=u16::MAX {
            let [mode, fan] = state.to_be_bytes();
            let reply = |channel: u8| {
                let mut reply =
                    getter_frame(9, "0D/82", &format!("01{channel:02X}{mode:02X}{fan:02X}"));
                reply[1] = 2;
                getter.judge(&sent, FRAME_LENGTH, &reply).outcome
            };
            let expected = if accepted.contains(&vec![mode, fan]) {
                Outcome::Succeeded
            } else {
                Outcome::ExchangeFailed
            };
            assert_eq!(reply(channel), expected, "{channel} {state:04X}");
            // The other channel's reply is never this one's.
            assert_eq!(reply(3 - channel), Outcome::ExchangeFailed);
        }
    }
}

async fn observe(
    port: Script,
    record: &'static Record,
    authorize: Authorize<'_>,
) -> (Option<ObservedPerformance>, Vec<Frame>, bool) {
    let cancelled = AtomicBool::new(false);
    let limit = Limit {
        deadline: Instant::now() + TIME,
        cancelled: &cancelled,
    };
    let mut reader = Reader::new(port, ADMITTED);
    reader.queries = QueryLog::on(record);
    let observed = reader.observe(authorize, limit).await;
    let poisoned = reader.poisoned;
    reader.retire(None).await.unwrap();
    (observed, reader.port.sent().to_vec(), poisoned)
}

fn outcomes(record: &Record) -> Vec<(u8, u64, u64, Outcome)> {
    record
        .snapshot()
        .iter()
        .map(|entry| {
            (
                entry.command,
                entry.observations,
                entry.failures,
                entry.latest.outcome,
            )
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn an_observation_rejects_a_pair_that_disagrees_and_records_unoffered_custom_levels() {
    let record = record();
    let (observed, ..) = observe(Script::pair([0, 2]), record, &mut || Some(ADMITTED)).await;
    assert_eq!(observed, None);
    let rejected = (0x82, 1, 1, Outcome::ContentRejected);
    assert_eq!(outcomes(record), [rejected; 2]);

    // The pair names a mode the reading refuses, in agreement.
    let record = self::record();
    let (observed, ..) = observe(Script::pair([8, 8]), record, &mut || Some(ADMITTED)).await;
    assert_eq!(observed, None);
    assert_eq!(outcomes(record), [(0x82, 1, 1, Outcome::ExchangeFailed); 2]);

    // Every stored pair is confirmed; the record names those the model does
    // not offer, as managed `RetainQueryFailure` does.
    for (cpu, gpu) in (0..=4).flat_map(|cpu| (0..=2).map(move |gpu| (cpu, gpu))) {
        let record = self::record();
        let port = Script::custom(0, &[1, 1, cpu], &[1, 2, gpu], 1);
        let (observed, ..) = observe(port, record, &mut || Some(ADMITTED)).await;
        let unoffered = cpu > 2 || (cpu, gpu) == (2, 2);
        assert_eq!(
            observed.unwrap().holds_unoffered_custom(),
            unoffered,
            "{cpu} {gpu}"
        );
        let (failures, outcome) = if unoffered {
            (1, Outcome::ModelAdmissionRejected)
        } else {
            (0, Outcome::Succeeded)
        };
        let pair = (0x82, 1, 0, Outcome::Succeeded);
        let level = (0x87, 1, failures, outcome);
        assert_eq!(outcomes(record), [pair, pair, level, level]);
    }
}

// Losing the record changes no exchange, and a failure still seals.
#[tokio::test(start_paused = true)]
#[allow(clippy::await_holding_lock)] // The held lock is the fault under test.
async fn a_held_or_poisoned_record_never_changes_an_observation() {
    for selectors in [[0, 0], [0, 2]] {
        let port = || Script::pair(selectors);
        let recorded = observe(port(), record(), &mut || Some(ADMITTED)).await;

        let held = record();
        let guard = held.0.lock().unwrap();
        let unrecorded = observe(port(), held, &mut || Some(ADMITTED)).await;
        drop(guard);
        assert_eq!(unrecorded, recorded);
        assert!(held.snapshot().is_empty());

        let poisoned = record();
        std::thread::spawn(|| {
            let _guard = poisoned.0.lock().unwrap();
            panic!("poisons the record");
        })
        .join()
        .unwrap_err();
        assert_eq!(
            observe(port(), poisoned, &mut || Some(ADMITTED)).await,
            recorded
        );
        assert_eq!(poisoned.snapshot().len(), 2);
    }
}

// Losing only a reply's observation must not reject an older one.
#[tokio::test(start_paused = true)]
async fn a_rejection_needs_this_readers_own_latest_observations() {
    let record = record();
    let state = [1, 1, 0, 0];
    let ended = Ended {
        outcome: Outcome::Succeeded,
        fault: None,
        payload: Payload::new(&state),
    };
    let getters: Vec<_> = (0..GETTERS.len())
        .filter(|&getter| GETTERS[getter].command == 0x82 && GETTERS[getter].class == 0x0D)
        .collect();
    let ids: Vec<_> = getters
        .iter()
        .map(|&getter| record.add(getter, ended, UNIX_EPOCH))
        .collect();
    let latest = [(getters[0], ids[0]), (getters[1], ids[1])];
    for replies in [
        [(getters[0], None), latest[1]],
        [latest[0], (getters[1], ids[0])],
        [latest[0], (0, ids[1])],
    ] {
        record.reject(&replies, Outcome::ContentRejected);
        assert_eq!(outcomes(record), [(0x82, 1, 0, Outcome::Succeeded); 2]);
    }
    record.reject(&latest, Outcome::ContentRejected);
    assert_eq!(
        outcomes(record),
        [(0x82, 1, 1, Outcome::ContentRejected); 2]
    );
}

// Native rechecks its admission between the SET and the GET, which managed
// does not: the getter is recorded as canceled while the reply was awaited.
#[tokio::test(start_paused = true)]
async fn a_refused_checkpoint_ends_the_exchange_it_interrupts() {
    let record = record();
    // Two checks a checkpoint: the first two precede the SET.
    let mut checks = VecDeque::from([Some(ADMITTED); 4]);
    let (observed, sent, poisoned) = observe(Script::pair([0, 0]), record, &mut || {
        checks.pop_front().flatten()
    })
    .await;
    assert_eq!((observed, sent.len(), poisoned), (None, 1, true));
    let entries = record.snapshot();
    let [entry] = entries.as_slice() else {
        panic!("one exchange began");
    };
    assert_eq!((entry.observations, entry.failures), (1, 1));
    assert_eq!(
        entry.latest.fault.unwrap(),
        super::Fault {
            kind: FailureKind::Canceled,
            phase: Some(Phase::SetCompletion),
            validation: None,
            win32_error: Some(0),
            transferred: Some(0),
            status: None,
        }
    );

    // A getter refused before its SET is never handed to the transfer, so
    // unlike managed it has no entry (docs/windows-rust-development-service.md).
    let record = self::record();
    let (_, sent, _) = observe(Script::pair([0, 0]), record, &mut || None).await;
    assert!(sent.is_empty() && record.snapshot().is_empty());
}

// The port's own refusal has no Win32 code, so it submitted nothing. Its limit
// is the exchange's, so refusing for it gives the exchange up where it stood.
// The driver's refusal keeps its code, also one std reads as a timeout.
#[tokio::test(start_paused = true)]
async fn a_refused_submission_is_recorded_by_who_refused_it() {
    use FailureKind::{Canceled, NativeIoFailure, Timeout};
    use Phase::{GetCompletion, GetSubmit, SetCompletion, SetSubmit};
    let sent = Some(FRAME_LENGTH);
    for (fault, kind, phase, win32_error, transferred) in [
        (
            "SetPortRefused",
            NativeIoFailure,
            Some(SetSubmit),
            None,
            None,
        ),
        ("SetPortLimited", Canceled, None, None, None),
        ("SetPortExpired", Timeout, None, None, None),
        (
            "SetTimedOut",
            NativeIoFailure,
            Some(SetCompletion),
            Some(121),
            Some(0),
        ),
        (
            "GetPortRefused",
            NativeIoFailure,
            Some(GetSubmit),
            None,
            None,
        ),
        (
            "GetPortLimited",
            Canceled,
            Some(SetCompletion),
            Some(0),
            sent,
        ),
        (
            "GetPortExpired",
            Timeout,
            Some(SetCompletion),
            Some(0),
            sent,
        ),
        (
            "GetAborted",
            NativeIoFailure,
            Some(GetCompletion),
            Some(995),
            Some(0),
        ),
    ] {
        let record = record();
        let cancelled = AtomicBool::new(false);
        let mut reader = Reader::new(Driver::new(&cancelled), ADMITTED);
        reader.queries = QueryLog::on(record);
        reader.port.fault = Some(fault);
        let frame = getter_frame(1, "07/92", "00");
        let reply = exchange(&mut reader, Transfer::SendGetter(frame), &cancelled).await;
        assert!(reply.is_none() && reader.poisoned, "{fault}");
        let expected = super::Fault {
            kind,
            phase,
            validation: None,
            win32_error,
            transferred,
            status: None,
        };
        assert_eq!(record.snapshot()[0].latest.fault, Some(expected), "{fault}");
    }
}

// A setter's exchange has no entry, and its reply is no getter's.
#[cfg(feature = "service-thermal-mutation-v1")]
#[tokio::test(start_paused = true)]
async fn a_mutation_is_never_recorded() {
    let record = record();
    let cancelled = AtomicBool::new(false);
    let mut reader = Reader::new(Driver::new(&cancelled), ADMITTED);
    reader.queries = QueryLog::on(record);
    // Even one that carries a cataloged getter's bytes.
    let frame = getter_frame(1, "07/92", "00");
    let reply = exchange(&mut reader, Transfer::SendMutation(frame), &cancelled).await;
    assert!(reply.is_some());
    assert!(record.snapshot().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_reader_records_in_the_process_record() {
    let cancelled = AtomicBool::new(false);
    let reader = Reader::new(Driver::new(&cancelled), ADMITTED);
    assert!(ptr::eq(reader.queries.record, &PROCESS));
}
