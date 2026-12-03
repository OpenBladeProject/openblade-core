//! Scripted collections and interface lists only: no test enumerates or
//! opens a HID device.
use super::*;
use openblade_domain::fan_stop::admission::{SourceError, hid::HidProbe};
use openblade_platform_windows::control_hid::AccessFallbackFailed;
use std::cell::RefCell;

fn contract() -> &'static Contract {
    Contract::ALL
        .iter()
        .find(|contract| contract.model() == "RZ09-0581")
        .unwrap()
}

fn query() -> QueryReport {
    let mut report = [0; REPORT_LENGTH];
    report[1] = 1;
    report[6] = 0x07;
    report[7] = 0x8c;
    QueryReport(report)
}

fn control() -> HidDescriptor {
    let hid = openblade_domain::fan_stop::admission::hid::control_hid(contract());
    HidDescriptor {
        vendor_id: hid.vendor_id,
        product_id: hid.product_id,
        usage_page: hid.usage_page,
        usage: hid.usage,
        feature_report_byte_length: hid.feature_report_byte_length,
        version_number: 0x0200,
    }
}

fn reply(length: usize, id: u8) -> Result<(usize, [u8; FRAME]), Fault> {
    let mut frame = [7; FRAME];
    frame[0] = id;
    Ok((length, frame))
}

#[derive(Debug, Eq, PartialEq)]
enum Event {
    Describe,
    Set([u8; FRAME]),
    Get,
}

/// Answers `describe` from `descriptors` in turn, then the control identity.
struct Scripted {
    events: RefCell<Vec<Event>>,
    descriptors: RefCell<Vec<io::Result<HidDescriptor>>>,
    set: Result<(), Fault>,
    get: Result<(usize, [u8; FRAME]), Fault>,
}

impl Scripted {
    fn new() -> Self {
        Self {
            events: RefCell::new(Vec::new()),
            descriptors: RefCell::new(Vec::new()),
            set: Ok(()),
            get: reply(FRAME, 0),
        }
    }

    fn sent(&self) -> bool {
        self.events
            .borrow()
            .iter()
            .any(|event| matches!(event, Event::Set(_)))
    }

    fn got(&self) -> bool {
        self.events.borrow().contains(&Event::Get)
    }
}

impl Collection for Scripted {
    fn describe(&self) -> io::Result<HidDescriptor> {
        self.events.borrow_mut().push(Event::Describe);
        let mut descriptors = self.descriptors.borrow_mut();
        if descriptors.is_empty() {
            Ok(control())
        } else {
            descriptors.remove(0)
        }
    }

    fn set(&mut self, query: &QueryReport, until: Instant) -> Result<(), Fault> {
        assert!(until > Instant::now());
        self.events
            .borrow_mut()
            .push(Event::Set(query.feature_report()));
        self.set
    }

    fn get(&mut self, until: Instant) -> Result<(usize, [u8; FRAME]), Fault> {
        assert!(until > Instant::now());
        self.events.borrow_mut().push(Event::Get);
        self.get
    }
}

fn run(collection: &mut Scripted, admit: bool) -> Result<[u8; REPORT_LENGTH], ChannelFailure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    transact(collection, contract(), &query(), deadline, &mut || admit)
}

#[test]
fn the_query_is_sent_as_report_id_zero_then_its_ninety_bytes() {
    let frame = query().feature_report();
    assert_eq!(frame[0], 0);
    assert_eq!(&frame[1..], query().bytes());
}

#[test]
fn an_admitted_exchange_checks_the_collection_around_the_settle() {
    let mut collection = Scripted::new();
    assert_eq!(run(&mut collection, true), Ok([7; REPORT_LENGTH]));
    assert_eq!(
        collection.events.into_inner(),
        [
            Event::Describe,
            Event::Set(query().feature_report()),
            Event::Describe,
            Event::Get,
        ]
    );
}

#[test]
fn a_refused_admission_or_a_foreign_collection_sends_nothing() {
    let mut collection = Scripted::new();
    assert_eq!(run(&mut collection, false), Err(OPEN_FAILED));
    assert!(!collection.sent());

    let foreign = [
        Err(io::Error::other("removed")),
        Ok(HidDescriptor {
            usage: 6,
            ..control()
        }),
        Ok(HidDescriptor {
            feature_report_byte_length: 65,
            ..control()
        }),
        Ok(HidDescriptor {
            product_id: control().product_id ^ 1,
            ..control()
        }),
    ];
    for descriptor in foreign {
        let mut collection = Scripted::new();
        collection.descriptors = RefCell::new(vec![descriptor]);
        assert_eq!(run(&mut collection, true), Err(OPEN_FAILED));
        assert!(!collection.sent());
    }
}

#[test]
fn a_collection_that_changes_after_the_set_is_not_read() {
    let mut collection = Scripted::new();
    collection.descriptors = RefCell::new(vec![
        Ok(control()),
        Err(io::Error::other("opened HID removal was observed")),
    ]);
    assert_eq!(run(&mut collection, true), Err(READ_FAILED));
    assert!(collection.sent() && !collection.got());
}

#[test]
fn a_failed_or_late_report_names_its_failure() {
    for (fault, failure) in [(Fault::Failed, READ_FAILED), (Fault::TimedOut, TIMED_OUT)] {
        let mut collection = Scripted {
            set: Err(fault),
            ..Scripted::new()
        };
        assert_eq!(run(&mut collection, true), Err(failure.clone()));
        assert!(!collection.got());

        let mut collection = Scripted {
            get: Err(fault),
            ..Scripted::new()
        };
        assert_eq!(run(&mut collection, true), Err(failure));
    }
}

#[test]
fn an_exchange_past_its_deadline_before_the_set_issues_nothing() {
    let mut collection = Scripted::new();
    let deadline = Instant::now() + Duration::from_millis(1);
    let mut admit = || {
        std::thread::sleep(Duration::from_millis(5));
        true
    };
    // The deadline passes during admission. The scripted set and get
    // assert a future deadline, so issuing either would panic.
    let result = transact(&mut collection, contract(), &query(), deadline, &mut admit);
    assert_eq!(result, Err(TIMED_OUT));
    assert_eq!(collection.events.into_inner(), [Event::Describe]);
}

#[test]
fn an_exchange_past_its_deadline_after_the_set_does_not_read() {
    for phase in [Phase::Set, Phase::Recheck] {
        let mut collection = Scripted::new();
        let deadline = Instant::now() + LATE / 2;
        let result = transact(
            &mut Late {
                collection: &mut collection,
                phase,
            },
            contract(),
            &query(),
            deadline,
            &mut || true,
        );
        assert_eq!(result, Err(TIMED_OUT), "{phase:?}");
        assert_eq!(
            collection.events.into_inner(),
            [
                Event::Describe,
                Event::Set(query().feature_report()),
                Event::Describe
            ][..if phase == Phase::Set { 2 } else { 3 }],
            "{phase:?}"
        );
    }
}

/// How long a [`Late`] collection's slow phase takes.
const LATE: Duration = Duration::from_millis(400);

/// Where a [`Late`] collection outlasts the exchange's deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    /// The set completes after it.
    Set,
    /// The identity check after the settle does.
    Recheck,
}

/// A scripted collection with one phase that takes [`LATE`].
struct Late<'a> {
    collection: &'a mut Scripted,
    phase: Phase,
}

impl Collection for Late<'_> {
    fn describe(&self) -> io::Result<HidDescriptor> {
        let described = self.collection.describe();
        let sent = self.collection.sent();
        if self.phase == Phase::Recheck && sent {
            std::thread::sleep(LATE);
        }
        described
    }

    fn set(&mut self, query: &QueryReport, until: Instant) -> Result<(), Fault> {
        let set = self.collection.set(query, until);
        if self.phase == Phase::Set {
            std::thread::sleep(LATE);
        }
        set
    }

    fn get(&mut self, until: Instant) -> Result<(usize, [u8; FRAME]), Fault> {
        self.collection.get(until)
    }
}

#[test]
fn a_reply_needs_report_id_zero_at_a_driver_reported_length() {
    for (length, id, accepted) in [
        (FRAME, 0, true),
        (REPORT_LENGTH, 0, true),
        (REPORT_LENGTH - 1, 0, false),
        (0, 0, false),
        (FRAME, 1, false),
    ] {
        let mut collection = Scripted {
            get: reply(length, id),
            ..Scripted::new()
        };
        let expected = if accepted {
            Ok([7; REPORT_LENGTH])
        } else {
            Err(READ_FAILED)
        };
        assert_eq!(run(&mut collection, true), expected, "{length} {id}");
    }
}

/// Present interface paths and their zero-access probes.
struct Interfaces(Result<Vec<(String, HidProbe)>, SourceError>);

impl HidSource for Interfaces {
    fn present_paths(&self) -> Result<Vec<String>, SourceError> {
        self.0
            .clone()
            .map(|rows| rows.into_iter().map(|(path, _)| path).collect())
    }

    fn probe(&self, path: &str) -> Result<HidProbe, SourceError> {
        let rows = self.0.as_ref().expect("probed after a listing");
        Ok(rows.iter().find(|(row, _)| row == path).unwrap().1)
    }
}

fn path(collection: &str) -> String {
    format!(
        r"\\?\hid#vid_{:04x}&pid_{:04x}&{collection}#7&0&0000#{{4d1e55b2-f16f-11cf-88cb-001111000030}}",
        contract().vendor_id(),
        contract().product_id()
    )
}

fn identity(usage: u16) -> HidProbe {
    let control = control();
    HidProbe::Identity(HidIdentity {
        vendor_id: control.vendor_id,
        product_id: control.product_id,
        usage_page: 1,
        usage,
        feature_report_byte_length: if usage == 2 { 91 } else { 0 },
        version_number: 0x0200,
    })
}

#[test]
fn the_exchange_opens_only_the_one_admitted_control_collection() {
    let interfaces = Interfaces(Ok(vec![
        (path("mi_00"), identity(6)),
        (path("mi_02&col01"), identity(2)),
        (r"\\?\hid#vid_046d&pid_c52b#1".to_owned(), identity(2)),
    ]));
    assert_eq!(select(&interfaces, contract()), Some(path("mi_02&col01")));

    let refused = [
        Interfaces(Err(SourceError::IO)),
        Interfaces(Ok(Vec::new())),
        // Two control collections.
        Interfaces(Ok(vec![
            (path("mi_02&col01"), identity(2)),
            (path("mi_02&col02"), identity(2)),
        ])),
        // An interface whose identity could not be read.
        Interfaces(Ok(vec![
            (path("mi_02&col01"), identity(2)),
            (path("mi_00"), HidProbe::OpenFailed(5)),
        ])),
        // No control collection.
        Interfaces(Ok(vec![(path("mi_00"), identity(6))])),
    ];
    for interfaces in refused {
        assert_eq!(select(&interfaces, contract()), None);
    }
}

/// Opens one scripted collection, recording each request; closing keeps
/// the collection's events.
struct Opens {
    collection: Option<io::Result<(Scripted, HidOpened)>>,
    requests: Vec<(String, HidAccess)>,
    closed: Vec<Vec<Event>>,
}

impl Opens {
    /// A read/write open of `collection`.
    fn returning(collection: io::Result<Scripted>) -> Self {
        Self::opened_as(collection, HidOpened::ReadWrite)
    }

    fn opened_as(collection: io::Result<Scripted>, opened: HidOpened) -> Self {
        Self {
            collection: Some(collection.map(|collection| (collection, opened))),
            requests: Vec::new(),
            closed: Vec::new(),
        }
    }
}

impl Opener for Opens {
    type Opened = Scripted;

    fn open(&mut self, path: &str, access: HidAccess) -> io::Result<(Scripted, HidOpened)> {
        self.requests.push((path.to_owned(), access));
        self.collection.take().expect("one open per exchange")
    }

    fn close(&mut self, opened: Scripted) {
        self.closed.push(opened.events.into_inner());
    }
}

fn one_control() -> Interfaces {
    Interfaces(Ok(vec![
        (path("mi_00"), identity(6)),
        (path("mi_02&col01"), identity(2)),
    ]))
}

fn exchange(opens: &mut Opens, admit: bool) -> Result<[u8; REPORT_LENGTH], ChannelFailure> {
    let deadline = Instant::now() + Duration::from_secs(5);
    exchange_through(
        opens,
        &one_control(),
        contract(),
        &query(),
        deadline,
        &mut || admit,
    )
}

#[test]
fn the_exchange_asks_for_managed_control_access_and_admits_what_it_opens() {
    // A zero-access handle after a denied read/write open is described,
    // admitted and closed exactly as a read/write one.
    for (opened, classification) in [
        (HidOpened::ReadWrite, "Ready"),
        (HidOpened::AccessFallback, "ReadyWithAccessFallback"),
    ] {
        let mut opens = Opens::opened_as(Ok(Scripted::new()), opened);
        assert_eq!(exchange(&mut opens, true), Ok([7; REPORT_LENGTH]));
        assert_eq!(
            opens.requests,
            [(path("mi_02&col01"), HidAccess::ReadWriteOrMetadata)]
        );
        assert_eq!(
            opens.closed,
            [vec![
                Event::Describe,
                Event::Set(query().feature_report()),
                Event::Describe,
                Event::Get,
            ]]
        );

        // A refused admission or a foreign collection sends nothing, is
        // closed all the same, and names the open it held (managed's
        // probe classification).
        let refused = ChannelFailure {
            detail: Some(format!("control HID opened as {classification}")),
            ..OPEN_FAILED
        };
        let mut opens = Opens::opened_as(Ok(Scripted::new()), opened);
        assert_eq!(exchange(&mut opens, false), Err(refused.clone()));
        assert_eq!(opens.closed, [vec![Event::Describe]]);

        let foreign = Scripted::new();
        foreign.descriptors.borrow_mut().push(Ok(HidDescriptor {
            usage: 6,
            ..control()
        }));
        let mut opens = Opens::opened_as(Ok(foreign), opened);
        assert_eq!(exchange(&mut opens, true), Err(refused));
        assert_eq!(opens.closed, [vec![Event::Describe]]);
    }
}

#[test]
fn a_failed_open_or_selection_sends_nothing() {
    // A failed open names its error: after a denied read/write open, both.
    let both = AccessFallbackFailed {
        read_write: io::Error::from_raw_os_error(5),
        metadata: io::Error::from_raw_os_error(2),
    };
    let detail = format!("control HID open failed: {both}");
    let mut opens = Opens::returning(Err(io::Error::new(io::ErrorKind::NotFound, both)));
    let failure = exchange(&mut opens, true).unwrap_err();
    assert_eq!(
        failure,
        ChannelFailure {
            detail: Some(detail.clone()),
            ..OPEN_FAILED
        }
    );
    for error in [5, 2] {
        assert!(
            detail.contains(&io::Error::from_raw_os_error(error).to_string()),
            "{detail}"
        );
    }
    assert_eq!(opens.requests.len(), 1);
    assert!(opens.closed.is_empty());

    let mut opens = Opens::returning(Ok(Scripted::new()));
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = exchange_through(
        &mut opens,
        &Interfaces(Err(SourceError::IO)),
        contract(),
        &query(),
        deadline,
        &mut || true,
    );
    assert_eq!(result, Err(OPEN_FAILED));
    assert!(opens.requests.is_empty() && opens.closed.is_empty());
}
