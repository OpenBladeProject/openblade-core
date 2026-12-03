//! The InpOut port over a scripted device, pinned to the managed vectors.
//! No test opens `\\.\inpoutx64` or issues an IOCTL.

use super::{
    Completion, DeviceIo, Issued, Latch, OpenFailure, PendingIo, Port, READ_BYTE, Request,
    WRITE_BYTE,
};
use crate::fan_stop_admission::vectors::{array, int, item, name, rows, text};
use core::time::Duration;
use openblade_domain::fan_stop::{
    journal::{PortResult, port_effect},
    mailbox::{MailboxField, Release},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use windows_sys::Win32::Foundation::{ERROR_INVALID_HANDLE, ERROR_IO_PENDING};

type Log = Rc<RefCell<Vec<String>>>;

const FIELDS: [MailboxField; 6] = [
    MailboxField::Bank,
    MailboxField::Register,
    MailboxField::Count,
    MailboxField::Command,
    MailboxField::Status,
    MailboxField::Data,
];

const BUDGET: Duration = Duration::from_millis(1500);

fn done(succeeded: bool, bytes_returned: u32, value: u8, native_error: u32) -> Completion {
    Completion {
        succeeded,
        bytes_returned,
        value,
        native_error,
    }
}

/// How the next issued request behaves.
enum Script {
    Done(Completion),
    Unsent(u32),
    /// Pending: the completion its first wait sees, then the one a wait
    /// after cancellation sees.
    Pending(Option<Completion>, Option<Completion>),
}

struct FakePending {
    log: Log,
    first: Option<Completion>,
    after_cancel: Option<Completion>,
    cancelled: bool,
}

impl PendingIo for FakePending {
    fn wait(&mut self, timeout: Duration) -> Option<Completion> {
        self.log
            .borrow_mut()
            .push(format!("wait {}", timeout.as_millis()));
        if self.cancelled {
            self.after_cancel.take()
        } else {
            self.first.take()
        }
    }

    fn cancel(&mut self) {
        self.log.borrow_mut().push("cancel".into());
        self.cancelled = true;
    }

    fn abandon(self) {
        self.log.borrow_mut().push("abandon".into());
    }
}

struct FakeDevice {
    log: Log,
    script: VecDeque<Script>,
    close: Result<(), u32>,
}

impl DeviceIo for FakeDevice {
    type Pending = FakePending;

    fn issue(&mut self, request: &Request) -> Issued<FakePending> {
        self.log.borrow_mut().push(format!(
            "issue {:08X} {} {}",
            request.code,
            hex(request.input()),
            request.reads
        ));
        match self.script.pop_front().expect("a scripted request") {
            Script::Done(completion) => Issued::Done(completion),
            Script::Unsent(error) => Issued::Unsent(error),
            Script::Pending(first, after_cancel) => Issued::Pending(FakePending {
                log: self.log.clone(),
                first,
                after_cancel,
                cancelled: false,
            }),
        }
    }

    fn close(self) -> Result<(), u32> {
        self.log.borrow_mut().push("close".into());
        self.close
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

type Pin = Rc<()>;

/// A latch of its own, so tests do not share the process exclusion.
fn latch() -> &'static Latch {
    Box::leak(Box::new(Latch::new()))
}

fn device(log: &Log, script: Vec<Script>, close: Result<(), u32>) -> FakeDevice {
    FakeDevice {
        log: log.clone(),
        script: script.into(),
        close,
    }
}

fn port(script: Vec<Script>, close: Result<(), u32>) -> (Port<FakeDevice, Pin>, Log, Pin) {
    let log = Log::default();
    let pin = Pin::default();
    let device = device(&log, script, close);
    let port = Port::open(latch(), &pin, || Ok(device)).expect("the scripted open succeeds");
    (port, log, pin)
}

fn entries(log: &Log) -> Vec<String> {
    log.borrow().clone()
}

fn result(succeeded: bool, bytes: u32, value: u8, error: i32, effect: i32) -> PortResult {
    PortResult {
        succeeded,
        bytes_returned: bytes,
        value,
        native_error: error,
        effect,
    }
}

// ------------------------------------------------------- managed vectors

#[test]
fn only_the_managed_mailbox_indices_are_selectable() {
    // Exhaustive: a new field fails to compile until it is listed, and
    // then fails here unless managed selects its index too.
    const fn position(field: MailboxField) -> usize {
        match field {
            MailboxField::Bank => 0,
            MailboxField::Register => 1,
            MailboxField::Count => 2,
            MailboxField::Command => 3,
            MailboxField::Status => 4,
            MailboxField::Data => 5,
        }
    }
    for (listed, field) in FIELDS.into_iter().enumerate() {
        assert_eq!(position(field), listed);
    }
    // Managed SelectIndex issues a call for exactly these indices; the
    // typed field is the whole address space here.
    let row = &rows("selectable")[0];
    let managed: Vec<i64> = array(row, "indices").unwrap().iter().map(item).collect();
    let typed: Vec<i64> = FIELDS
        .iter()
        .map(|field| i64::from(field.index()))
        .collect();
    assert_eq!(typed, managed);
}

fn request(row: &openblade_domain::profile_set::json::Json) -> Option<Request> {
    let argument = || u8::try_from(int(row, "argument")).unwrap();
    match text(row, "operation") {
        "select" => FIELDS
            .into_iter()
            .find(|field| field.index() == argument())
            .map(Request::select),
        "read" => Some(Request::read()),
        "write" => Some(Request::write(argument())),
        other => panic!("unknown operation {other}"),
    }
}

#[test]
fn requests_encode_the_reviewed_ioctls_as_managed() {
    for row in rows("requests") {
        let calls = array(&row, "calls").unwrap();
        let Some(request) = request(&row) else {
            // An index managed refuses has no typed field.
            assert!(calls.is_empty(), "{}", name(&row));
            continue;
        };
        let [call] = calls else {
            panic!("{} makes one call", name(&row));
        };
        let call = match call {
            openblade_domain::profile_set::json::Json::Array(call) => call,
            _ => panic!("{} has a malformed call", name(&row)),
        };
        assert_eq!(i64::from(request.code), item(&call[0]), "{}", name(&row));
        assert_eq!(
            hex(request.input()),
            call[1].text().unwrap(),
            "{}",
            name(&row)
        );
        // Managed passes a one-byte output buffer to a read only.
        assert_eq!(
            request.reads,
            call[2].integer(1, 1).is_some(),
            "{}",
            name(&row)
        );
        assert_eq!(!request.reads, call[2].is_null(), "{}", name(&row));
    }
}

#[test]
fn every_write_value_and_field_has_its_fixed_encoding() {
    for field in FIELDS {
        let select = Request::select(field);
        assert_eq!(
            (select.code, select.input()),
            (WRITE_BYTE, &[0x00, 0x03, field.index()][..])
        );
        assert!(!select.reads);
    }
    for value in 0..=u8::MAX {
        let write = Request::write(value);
        assert_eq!(
            (write.code, write.input()),
            (WRITE_BYTE, &[0x01, 0x03, value][..])
        );
        assert!(!write.reads);
    }
    let read = Request::read();
    assert_eq!((read.code, read.input()), (READ_BYTE, &[0x01, 0x03][..]));
    assert!(read.reads);
}

fn recorded(row: &openblade_domain::profile_set::json::Json) -> PortResult {
    let values: Vec<i64> = array(row, "result").unwrap().iter().map(item).collect();
    result(
        values[0] != 0,
        values[1] as u32,
        values[2] as u8,
        values[3] as i32,
        values[4] as i32,
    )
}

#[test]
fn completions_map_to_port_results_as_managed() {
    for row in rows("results") {
        let Some(request) = request(&row) else {
            continue;
        };
        let expected = recorded(&row);
        let observed = match array(&row, "native") {
            Some(native) => {
                let value = row
                    .member("value")
                    .map_or(0, |value| value.integer(0, 255).unwrap() as u8);
                let completion = done(
                    item(&native[0]) != 0,
                    item(&native[1]) as u32,
                    value,
                    item(&native[2]) as u32,
                );
                let (mut port, _, _) = port(vec![Script::Done(completion)], Ok(()));
                port.exchange(request, BUDGET)
            }
            // A disposed managed port is this port once an IOCTL is
            // unresolved: the handle is unusable and nothing is issued.
            None => {
                let (mut port, log, _) = port(vec![Script::Pending(None, None)], Ok(()));
                port.exchange(Request::read(), BUDGET);
                let issued = log.borrow().len();
                let observed = port.exchange(request, BUDGET);
                assert_eq!(log.borrow().len(), issued, "{}", name(&row));
                observed
            }
        };
        assert_eq!(observed, expected, "{}", name(&row));
    }
}

#[test]
fn close_evidence_maps_as_managed() {
    for row in rows("close") {
        let native = array(&row, "native").unwrap();
        let evidence: Vec<i64> = array(&row, "evidence").unwrap().iter().map(item).collect();
        let close = if item(&native[0]) != 0 {
            Ok(())
        } else {
            Err(item(&native[1]) as u32)
        };
        let (mut port, _, _) = port(Vec::new(), close);
        let expected = match evidence[..] {
            // So6120NativeCloseState.Closed and Failed.
            [1, _] => Release::Closed,
            [2, error] => Release::Failed {
                native_error: error as i32,
            },
            _ => panic!("{} has unknown evidence", name(&row)),
        };
        assert_eq!(port.release(), expected, "{}", name(&row));
    }
}

// ---------------------------------------------------------- bounded waits

#[test]
fn a_pending_request_completing_within_its_budget_is_not_cancelled() {
    let (mut port, log, _) = port(
        vec![Script::Pending(Some(done(true, 1, 0x5A, 0)), None)],
        Ok(()),
    );
    assert_eq!(
        port.exchange(Request::read(), BUDGET),
        result(true, 1, 0x5A, 0, port_effect::PERFORMED)
    );
    assert_eq!(entries(&log), ["issue 9C402004 0103 true", "wait 1500"]);
}

#[test]
fn a_late_request_is_cancelled_and_drained_then_reported_as_it_ended() {
    // Cancelled before it ran: the driver reports ERROR_OPERATION_ABORTED,
    // which managed's mapping cannot prove unperformed.
    let (mut port, log, _) = port(
        vec![
            Script::Pending(None, Some(done(false, 0, 0, 995))),
            Script::Pending(None, Some(done(true, 10, 0, 0))),
        ],
        Ok(()),
    );
    assert_eq!(
        port.exchange(Request::write(0xA1), BUDGET),
        result(false, 0, 0, 995, port_effect::MAY_HAVE_PERFORMED)
    );
    // Completed while it was being cancelled: it was performed.
    assert_eq!(
        port.exchange(Request::select(MailboxField::Command), BUDGET),
        result(true, 10, 0, 0, port_effect::PERFORMED)
    );
    let drain = "wait 250";
    assert_eq!(
        entries(&log),
        [
            "issue 9C402008 0103A1 false",
            "wait 1500",
            "cancel",
            drain,
            "issue 9C402008 000393 false",
            "wait 1500",
            "cancel",
            drain,
        ]
    );
    // Both ended: the port is still usable and releases cleanly.
    assert_eq!(port.release(), Release::Closed);
}

#[test]
fn an_undrained_request_fences_the_port_and_fails_its_release() {
    let (mut port, log, pin) = port(vec![Script::Pending(None, None)], Ok(()));
    assert_eq!(
        port.exchange(Request::write(0), BUDGET),
        result(
            false,
            0,
            0,
            ERROR_IO_PENDING as i32,
            port_effect::MAY_HAVE_PERFORMED
        )
    );
    // Every later call is refused unissued.
    for request in [
        Request::read(),
        Request::write(1),
        Request::select(MailboxField::Data),
    ] {
        assert_eq!(
            port.exchange(request, BUDGET),
            result(
                false,
                0,
                0,
                ERROR_INVALID_HANDLE as i32,
                port_effect::NOT_PERFORMED
            )
        );
    }
    // The handle still closes, but the release cannot claim the I/O ended,
    // so the pin stays held.
    assert_eq!(
        port.release(),
        Release::Failed {
            native_error: ERROR_IO_PENDING as i32
        }
    );
    let drain = "wait 250";
    assert_eq!(
        entries(&log),
        [
            "issue 9C402008 010300 false",
            "wait 1500",
            "cancel",
            drain,
            "abandon",
            "close",
        ]
    );
    drop(port);
    assert_eq!(Rc::strong_count(&pin), 2);
}

#[test]
fn an_unissued_request_is_not_performed() {
    let (mut port, _, _) = port(vec![Script::Unsent(8)], Ok(()));
    assert_eq!(
        port.exchange(Request::read(), BUDGET),
        result(false, 0, 0, 8, port_effect::NOT_PERFORMED)
    );
    // Nothing was in flight, so the port stays usable.
    assert_eq!(port.release(), Release::Closed);
}

#[test]
fn the_budget_reaches_the_wait_unchanged() {
    let (mut port, log, _) = port(
        vec![Script::Pending(Some(done(true, 10, 0, 0)), None)],
        Ok(()),
    );
    port.exchange(Request::write(7), Duration::from_millis(37));
    assert_eq!(entries(&log)[1], "wait 37");
}

// ------------------------------------------------------- pin and release

#[test]
fn the_pin_is_held_from_open_until_a_clean_release() {
    let (mut port, log, pin) = port(Vec::new(), Ok(()));
    assert_eq!(Rc::strong_count(&pin), 2);
    assert_eq!(port.release(), Release::Closed);
    assert_eq!(Rc::strong_count(&pin), 1);
    // Released once: a second release, and the drop, close nothing.
    assert_eq!(port.release(), Release::Closed);
    drop(port);
    assert_eq!(entries(&log), ["close"]);
}

#[test]
fn a_failed_close_keeps_the_pin_for_the_process() {
    let (mut port, _, pin) = port(Vec::new(), Err(6));
    assert_eq!(port.release(), Release::Failed { native_error: 6 });
    drop(port);
    assert_eq!(Rc::strong_count(&pin), 2);
}

#[test]
fn dropping_an_unreleased_port_closes_its_device_and_drops_its_pin() {
    let (port, log, pin) = port(Vec::new(), Ok(()));
    drop(port);
    assert_eq!(entries(&log), ["close"]);
    assert_eq!(Rc::strong_count(&pin), 1);
}

#[test]
fn a_failed_open_holds_nothing() {
    let (latch, pin) = (latch(), Pin::default());
    let opened = Port::<FakeDevice, Pin>::open(latch, &pin, || Err(2));
    assert!(matches!(
        opened,
        Err(OpenFailure::Device { native_error: 2 })
    ));
    assert_eq!(Rc::strong_count(&pin), 1);
    assert_eq!(
        OpenFailure::Device { native_error: 2 }.message(),
        "The fixed zero-access InpOut open failed."
    );
    // The exclusion was given back: the next open proceeds.
    let log = Log::default();
    assert!(Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Ok(())))).is_ok());
}

#[test]
fn the_exclusion_and_pin_are_taken_before_the_device_opens() {
    let (latch, pin) = (latch(), Pin::default());
    let held = Rc::clone(&pin);
    let port = Port::<FakeDevice, Pin>::open(latch, &pin, || {
        // The port's own hold exists before the open runs.
        assert_eq!(Rc::strong_count(&held), 3);
        assert!(latch.take().is_none());
        Ok(device(&Log::default(), Vec::new(), Ok(())))
    });
    assert!(port.is_ok());
}

// --------------------------------------------------- process exclusion

#[test]
fn a_second_port_is_refused_while_one_is_open() {
    let (latch, pin, log) = (latch(), Pin::default(), Log::default());
    let mut first = Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Ok(())))).unwrap();
    let second = Port::<FakeDevice, Pin>::open(latch, &pin, || panic!("no second device opens"));
    assert!(matches!(second, Err(OpenFailure::OwnerActive)));
    assert_eq!(
        OpenFailure::OwnerActive.message(),
        "An SO6120 owner is already active."
    );
    assert_eq!(Rc::strong_count(&pin), 2);
    // A clean release gives the exclusion back.
    assert_eq!(first.release(), Release::Closed);
    assert!(Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Ok(())))).is_ok());
}

#[test]
fn a_dropped_port_gives_the_exclusion_back() {
    let (latch, pin, log) = (latch(), Pin::default(), Log::default());
    drop(Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Ok(())))).unwrap());
    assert!(Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Ok(())))).is_ok());
}

#[test]
fn a_failed_release_keeps_the_exclusion_for_the_process() {
    let (latch, pin, log) = (latch(), Pin::default(), Log::default());
    let mut port = Port::open(latch, &pin, || Ok(device(&log, Vec::new(), Err(6)))).unwrap();
    assert_eq!(port.release(), Release::Failed { native_error: 6 });
    // Released again, and dropped, it still reports the failure.
    assert_eq!(port.release(), Release::Failed { native_error: 6 });
    drop(port);
    let next = Port::<FakeDevice, Pin>::open(latch, &pin, || panic!("no device opens"));
    assert!(matches!(next, Err(OpenFailure::OwnerActive)));
    assert_eq!(entries(&log), ["close"]);
}

#[test]
fn dropping_an_unresolved_port_keeps_the_exclusion_for_the_process() {
    let (latch, pin, log) = (latch(), Pin::default(), Log::default());
    let mut port = Port::open(latch, &pin, || {
        Ok(device(&log, vec![Script::Pending(None, None)], Ok(())))
    })
    .unwrap();
    port.exchange(Request::read(), BUDGET);
    drop(port);
    let next = Port::<FakeDevice, Pin>::open(latch, &pin, || panic!("no device opens"));
    assert!(matches!(next, Err(OpenFailure::OwnerActive)));
    assert_eq!(Rc::strong_count(&pin), 2);
}

// ------------------------------------------------------- public surface

/// The port module exposes only the mailbox constructor, the opaque port
/// type its mailbox names, and the open failure. A generic port or IOCTL
/// entry point would have to be added here.
#[test]
fn the_port_exposes_no_byte_channel() {
    let public: Vec<&str> = [
        include_str!("../fan_stop_port.rs"),
        include_str!("native.rs"),
    ]
    .iter()
    .flat_map(|source| source.lines())
    .map(str::trim_start)
    .filter(|line| line.starts_with("pub ") || line.starts_with("pub("))
    .collect();
    assert_eq!(
        public,
        [
            "pub enum OpenFailure {",
            "pub const fn message(&self) -> &'static str {",
            "pub struct InpOutPort(Port<native::Device, Arc<PinnedDriver>>);",
            "pub fn open_mailbox(",
            "pub(super) struct Device(OwnedHandle);",
            "pub(super) fn open() -> Result<Self, u32> {",
            "pub(super) struct Pending {",
        ]
    );
}

/// `open_mailbox` cannot run here, since it opens the device; its source
/// shows it takes the one process latch, which no other code creates.
#[test]
fn the_mailbox_takes_the_process_latch() {
    let source = include_str!("../fan_stop_port.rs");
    assert_eq!(source.matches("Latch::new()").count(), 1);
    assert!(source.contains("static OWNER: Latch = Latch::new();"));
    assert_eq!(source.matches("&OWNER").count(), 1);
    assert!(source.contains("let port = Port::open(&OWNER, pin, native::Device::open)?;"));
}
