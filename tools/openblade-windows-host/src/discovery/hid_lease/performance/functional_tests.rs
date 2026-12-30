mod kept;
mod managed_replay;
mod reading;

use super::{functional::*, *};
use crate::discovery::{
    DiscoverySource, HostObservation, Interface, Inventory, Platform, RegistrySource, RegistryText,
    ScanState,
};
use openblade_domain::model::{self, ControlCollection, ModelContract, served};
use openblade_protocol::calculate_checksum;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::Ordering,
};

const ADMITTED: ReadAdmission = ReadAdmission {
    lifecycle: 1,
    generation: [9; 32],
};
const REJECTED: u8 = 5;
const BUSY: u8 = 1;

/// How one scripted collection answers a getter.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// Both selectors, with these mode and fan bytes.
    Selectors(u8, u8),
    /// The selectors under this profile byte.
    Profile(u8),
    /// This channel's selector to both getters.
    Channel(u8),
    /// A correlated reply with this status.
    Status(u8),
    /// A coherent reply that Windows returns under this report ID and length.
    Framed(u8, usize),
    /// A correlated reply of this many payload bytes.
    Length(usize),
    /// Windows accepts the getter and its reply never completes.
    Silence,
    /// Windows refuses the getter.
    Refused,
    /// The reply of the last getter that another collection left unanswered.
    Stale,
    /// `Laptop::script`'s reply to this request.
    Scripted,
}

struct Collection {
    path: &'static str,
    device: (u16, u16),
    /// What the devnode's hardware ID says, before anything is opened.
    hinted: (u16, u16),
    usage: Cell<Option<(u16, u16)>>,
    feature_bytes: u16,
    answer: Cell<Answer>,
    /// How long Windows takes to complete a getter's submission.
    accepted_after: Duration,
    /// How long it then takes to complete the read of its reply.
    replied_after: Duration,
    open_denied: bool,
    /// Descriptor reads that succeed with the first version, then the rest.
    stable_reads: usize,
    unreadable: bool,
    /// Retirement polls that still find an operation outstanding.
    draining: Cell<usize>,
    retirement_fails: bool,
    reads: Cell<usize>,
    /// The collection's version, before `stable_reads` changes it.
    version: Cell<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Host,
    Scan,
}

type Hook = Box<dyn Fn(&Laptop, &str)>;
type Edit = Box<dyn Fn(&mut Collection)>;

struct Laptop {
    contract: &'static ModelContract,
    product: RefCell<String>,
    collections: Vec<Collection>,
    /// Collections Windows lists now, by index.
    listed: RefCell<Vec<usize>>,
    scan: Cell<ScanState>,
    host_unavailable: Cell<bool>,
    /// The caller cancels while this source is being read.
    cancel_in: Cell<Option<Source>>,
    host_reads: Cell<usize>,
    scans: Cell<usize>,
    /// The scan, counted from 1, that takes this long, or 0 for every scan.
    stall: Cell<(usize, Duration)>,
    transactions: Transactions,
    /// Every ID sent, in order, with its collection.
    ids: RefCell<Vec<(usize, u8)>>,
    unanswered: RefCell<Option<Frame>>,
    /// Requests and their replies in the managed trace's notation, such as
    /// `0D/87 010100` and `010101`, `lost` or `!05`.
    script: RefCell<Vec<(String, String)>>,
    log: RefCell<Vec<String>>,
    /// Runs after each line is logged.
    hook: RefCell<Option<Hook>>,
    cancelled: AtomicBool,
    admitted: Cell<bool>,
}

/// Case names follow the managed trace (`discovery.txt`), and so does the log:
/// `cN open`, `cN G <class>/<command> <request> > <reply>` and `cN release`.
impl Laptop {
    fn new(contract: &'static ModelContract, answers: &[Answer]) -> Self {
        let device = (0x1532, contract.product_id);
        let collections = answers
            .iter()
            .enumerate()
            .map(|(index, answer)| Collection {
                // Windows does not list interfaces by path.
                path: ["zeta", "alpha", "mid", "beta"][index],
                device,
                hinted: device,
                usage: Cell::new(Some((1, 2))),
                feature_bytes: 91,
                answer: Cell::new(*answer),
                accepted_after: Duration::ZERO,
                replied_after: Duration::ZERO,
                open_denied: false,
                stable_reads: usize::MAX,
                unreadable: false,
                draining: Cell::new(0),
                retirement_fails: false,
                reads: Cell::new(0),
                version: Cell::new(0),
            })
            .collect::<Vec<_>>();
        Self {
            contract,
            product: RefCell::new(contract.product_name.into()),
            listed: RefCell::new((0..collections.len()).collect()),
            collections,
            scan: Cell::new(ScanState::Complete),
            host_unavailable: Cell::new(false),
            cancel_in: Cell::new(None),
            host_reads: Cell::new(0),
            scans: Cell::new(0),
            stall: Cell::default(),
            transactions: Transactions::new(),
            ids: RefCell::default(),
            unanswered: RefCell::default(),
            script: RefCell::default(),
            log: RefCell::default(),
            hook: RefCell::default(),
            cancelled: AtomicBool::new(false),
            admitted: Cell::new(true),
        }
    }

    fn with(mut self, index: usize, edit: impl FnOnce(&mut Collection)) -> Self {
        edit(&mut self.collections[index]);
        self
    }

    /// Runs `hook` once, right after the log line `at`.
    fn when(self, at: &'static str, hook: impl Fn(&Self) + 'static) -> Self {
        let ran = Cell::new(false);
        self.hook.replace(Some(Box::new(move |laptop: &Self, line| {
            if line == at && !ran.replace(true) {
                hook(laptop);
            }
        })));
        self
    }

    fn record(&self, line: String) {
        if let Some(hook) = self.hook.borrow().as_ref() {
            self.log.borrow_mut().push(line.clone());
            hook(self, &line);
        } else {
            self.log.borrow_mut().push(line);
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    fn limit(&self, time: Duration) -> Limit<'_> {
        Limit {
            deadline: Instant::now() + time,
            cancelled: &self.cancelled,
        }
    }

    async fn discover_within(
        self: &Rc<Self>,
        time: Duration,
    ) -> io::Result<Result<Found<'_, Rc<Self>, ReadAdmission>, Refusal>> {
        let limit = self.limit(time);
        let authorize = &mut || self.admitted.get().then_some(ADMITTED);
        match Candidates::admitted(self, &mut *authorize, ADMITTED, limit) {
            Ok(candidates) => discover(self, candidates, None, authorize, ADMITTED, limit).await,
            Err(refusal) => Ok(Err(refusal)),
        }
    }

    async fn discover(self: &Rc<Self>) -> Result<Found<'_, Rc<Self>, ReadAdmission>, Refusal> {
        self.discover_within(Duration::from_secs(60)).await.unwrap()
    }

    /// Discovers, retires what was found, and returns the outcome.
    async fn outcome(self: &Rc<Self>) -> Result<(), Refusal> {
        match self.discover().await {
            Ok(found) => {
                assert!(std::ptr::eq(found.contract(), self.contract));
                found.retire().await.unwrap();
                Ok(())
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// How many discoveries end as `expected` before the IDs are exhausted.
    async fn discoveries(self: &Rc<Self>, expected: Result<(), Refusal>) -> usize {
        let mut count = 0;
        loop {
            match self.outcome().await {
                Err(Refusal::Exhausted) => return count,
                outcome => assert_eq!(outcome, expected),
            }
            count += 1;
        }
    }

    fn sent_ids(&self) -> Vec<u8> {
        self.ids.borrow().iter().map(|(_, id)| *id).collect()
    }

    /// The two getters of collection `index` with their replies, as traced.
    fn exchanges(&self, index: usize, replies: [&str; 2]) -> Vec<String> {
        let profile = self.contract.wire.query_profiles.selector;
        [1, 2]
            .into_iter()
            .zip(replies)
            .map(|(channel, reply)| {
                format!("c{index} G 0D/82 {profile:02X}{channel:02X}0000 > {reply}")
            })
            .collect()
    }

    fn answered(&self, index: usize) -> Vec<String> {
        let profile = self.contract.wire.query_profiles.selector;
        self.exchanges(
            index,
            [
                &format!("{profile:02X}010000"),
                &format!("{profile:02X}020000"),
            ],
        )
    }

    fn first(&self, index: usize, reply: &str) -> Vec<String> {
        self.exchanges(index, [reply, ""])[..1].to_vec()
    }
}

/// Every candidate opened is closed, and nothing is retired twice.
fn assert_closed(log: &[String]) {
    for index in 0..4 {
        let count = |event: &str| {
            log.iter()
                .filter(|line| **line == format!("c{index} {event}"))
                .count()
        };
        assert_eq!(count("open"), count("release"), "c{index}: {log:?}");
        assert_eq!(count("leaked"), 0, "c{index}: {log:?}");
    }
}

fn lines(parts: &[&[String]]) -> Vec<String> {
    parts.concat()
}

fn line(text: &str) -> Vec<String> {
    vec![text.into()]
}

fn probed() -> impl Iterator<Item = &'static ModelContract> {
    model::ALL
        .iter()
        .filter(|row| row.control == ControlCollection::FunctionalProbe)
}

/// Another catalogued laptop has the same Windows product name.
fn shares_name(contract: &ModelContract) -> bool {
    let inventory = Inventory::load().unwrap();
    let product = contract.product_id;
    let row = inventory
        .models
        .iter()
        .find(|row| row.device_id() == Some((0x1532, product)))
        .unwrap();
    inventory
        .shared_registry_product_names
        .contains(&row.windows_registry_product_name)
}

fn row(model: &str) -> &'static ModelContract {
    model::ALL.iter().find(|row| row.model == model).unwrap()
}

impl DiscoverySource for Rc<Laptop> {
    fn read_host(&self, cancelled: &AtomicBool) -> io::Result<HostObservation> {
        self.host_reads.set(self.host_reads.get() + 1);
        if self.cancel_in.get() == Some(Source::Host) {
            cancelled.store(true, Ordering::Relaxed);
        }
        check_cancelled(cancelled)?;
        if self.host_unavailable.get() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let source = RegistrySource {
            manufacturer: RegistryText::Present("Razer".into()),
            product_name: RegistryText::Present(self.product.borrow().clone()),
        };
        Ok(HostObservation {
            platform: Platform::Supported,
            bios: source.clone(),
            system_information: source,
            sku: RegistryText::Present("SYNTHETIC-VARIANT".into()),
            bios_version: RegistryText::Unavailable,
        })
    }

    fn scan_hid(
        &self,
        cancelled: &AtomicBool,
        mut visit: impl FnMut(Option<Interface>) -> io::Result<()>,
    ) -> io::Result<ScanState> {
        if self.cancel_in.get() == Some(Source::Scan) {
            cancelled.store(true, Ordering::Relaxed);
        }
        check_cancelled(cancelled)?;
        self.scans.set(self.scans.get() + 1);
        if let (scan, time) = self.stall.get()
            && [0, self.scans.get()].contains(&scan)
        {
            spend(time);
        }
        for index in self.listed.borrow().iter() {
            let collection = &self.collections[*index];
            let (vendor, product) = collection.hinted;
            let mut ids = vec![format!(r"HID\VID_{vendor:04X}&PID_{product:04X}&MI_00")];
            if let Some((page, usage)) = collection.usage.get() {
                ids.push(format!("HID_DEVICE_UP:{page:04X}_U:{usage:04X}"));
            }
            visit(Some(Interface {
                path: collection.path.into(),
                hardware_ids: Some(ids),
            }))?;
        }
        Ok(self.scan.get())
    }
}

impl ProbeSource for Rc<Laptop> {
    type Port = CollectionPort;

    fn open(&self, path: &str) -> io::Result<CollectionPort> {
        let index = self
            .collections
            .iter()
            .position(|collection| collection.path == path)
            .unwrap();
        if self.collections[index].open_denied {
            self.record(format!("c{index} open denied"));
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.record(format!("c{index} open"));
        Ok(CollectionPort {
            laptop: Rc::clone(self),
            index,
            request: None,
            pending: None,
            ready: Instant::now(),
            canceled: false,
            retired: false,
        })
    }

    fn describe(&self, port: &CollectionPort) -> io::Result<Descriptor> {
        let collection = &self.collections[port.index];
        if collection.unreadable {
            return Err(io::ErrorKind::NotFound.into());
        }
        let read = collection.reads.replace(collection.reads.get() + 1);
        Ok(Descriptor {
            device: collection.device,
            usage: (0xff00, 1),
            feature_bytes: collection.feature_bytes,
            version: collection.version.get() + u16::from(read >= collection.stable_reads),
        })
    }
}

struct CollectionPort {
    laptop: Rc<Laptop>,
    index: usize,
    request: Option<Frame>,
    /// `Some(None)` is an operation that never completes by itself.
    pending: Option<Option<(usize, Frame)>>,
    ready: Instant,
    canceled: bool,
    retired: bool,
}

/// The correlated reply to `request` with `payload`, as the device frames it.
fn reply(request: &Frame, status: u8, payload: &[u8]) -> Frame {
    let mut envelope = RazerReport::create(request[2], request[7], request[8], payload)
        .unwrap()
        .encode();
    envelope[0] = status;
    envelope[88] = calculate_checksum(&envelope).unwrap();
    let mut frame = [0; FRAME_LENGTH];
    frame[1..].copy_from_slice(&envelope);
    frame
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

impl CollectionPort {
    fn trace(&self, request: &Frame, result: &str) {
        let (class, command) = (request[7], request[8]);
        let arguments = hex(&request[9..9 + usize::from(request[6])]);
        self.laptop.record(format!(
            "c{} G {class:02X}/{command:02X} {arguments} > {result}",
            self.index
        ));
    }
}

impl Port for CollectionPort {
    fn transactions(&self) -> &Transactions {
        &self.laptop.transactions
    }

    fn verify(&mut self, _: Limit<'_>) -> io::Result<()> {
        panic!("a candidate has no reviewed usage pair to verify")
    }

    fn submit(&mut self, transfer: Transfer, _: Limit<'_>) -> io::Result<()> {
        assert!(!self.retired && !self.canceled && self.pending.is_none());
        let answer = self.laptop.collections[self.index].answer.get();
        let request = match transfer {
            Transfer::SendGetter(frame) => {
                self.laptop.ids.borrow_mut().push((self.index, frame[2]));
                if matches!(answer, Answer::Refused) {
                    self.trace(&frame, "refused");
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                self.request = Some(frame);
                self.pending = Some(Some((0, frame)));
                self.ready = Instant::now() + self.laptop.collections[self.index].accepted_after;
                return Ok(());
            }
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(_) => panic!("a probe sent a setter"),
            Transfer::ReceiveReply => {
                self.ready = Instant::now() + self.laptop.collections[self.index].replied_after;
                self.request.take().expect("a getter was sent")
            }
        };
        let [profile, channel] = [request[9], request[10]];
        let good = |payload: &[u8]| reply(&request, 2, payload);
        let frame = match answer {
            Answer::Selectors(mode, fan) => good(&[profile, channel, mode, fan]),
            Answer::Profile(other) => good(&[other, channel, 0, 0]),
            Answer::Channel(named) => good(&[profile, named, 0, 0]),
            Answer::Status(status) => reply(&request, status, &[profile, channel, 0, 0]),
            Answer::Length(length) => reply(&request, 2, &[profile, channel, 0, 0, 0][..length]),
            Answer::Framed(prefix, length) => {
                let mut frame = good(&[profile, channel, 0, 0]);
                frame[0] = prefix;
                self.trace(&request, "framed");
                self.pending = Some(Some((length, frame)));
                return Ok(());
            }
            Answer::Silence => {
                self.laptop
                    .unanswered
                    .replace(Some(good(&[profile, channel, 0, 0])));
                self.pending = Some(None);
                self.trace(&request, "lost");
                return Ok(());
            }
            Answer::Refused => unreachable!(),
            Answer::Stale => self.laptop.unanswered.borrow().unwrap(),
            Answer::Scripted => {
                let arguments = &request[9..9 + usize::from(request[6])];
                let asked = format!("{:02X}/{:02X} {}", request[7], request[8], hex(arguments));
                let script = self.laptop.script.borrow();
                let Some((_, answer)) = script.iter().find(|(request, _)| *request == asked) else {
                    panic!("an unscripted getter: {asked}");
                };
                match answer.as_str() {
                    "lost" => {
                        self.pending = Some(None);
                        self.trace(&request, "lost");
                        return Ok(());
                    }
                    refused if refused.starts_with('!') => {
                        let status = u8::from_str_radix(&refused[1..], 16).unwrap();
                        reply(&request, status, arguments)
                    }
                    payload => good(&unhex(payload)),
                }
            }
        };
        self.pending = Some(Some((90 + usize::from(channel & 1), frame)));
        if frame[1] == 2 {
            self.trace(&request, &hex(&frame[9..9 + usize::from(frame[6])]));
        } else {
            self.trace(&request, &format!("!{:02X}", frame[1]));
        }
        Ok(())
    }

    fn poll(&mut self) -> Option<io::Result<(usize, Frame)>> {
        if Instant::now() < self.ready {
            return None;
        }
        let completion = (*self.pending.as_ref()?)?;
        self.pending = None;
        Some(Ok(completion))
    }

    fn cancel(&mut self) {
        self.canceled = true;
    }

    fn poll_retirement(&mut self) -> io::Result<bool> {
        assert!(!self.retired, "retired twice");
        // Cancellation completes an outstanding operation.
        if self.pending.is_some() && !self.canceled {
            return Ok(false);
        }
        let collection = &self.laptop.collections[self.index];
        if let Some(left) = collection.draining.get().checked_sub(1) {
            collection.draining.set(left);
            return Ok(false);
        }
        if collection.retirement_fails {
            return Err(io::ErrorKind::Other.into());
        }
        self.retired = true;
        self.laptop.record(format!("c{} release", self.index));
        Ok(true)
    }
}

impl Drop for CollectionPort {
    fn drop(&mut self) {
        if !self.retired {
            self.laptop.record(format!("c{} leaked", self.index));
        }
    }
}

/// Lets the paused clock run on inside a synchronous scan.
fn spend(time: Duration) {
    let mut advance = std::pin::pin!(tokio::time::advance(time));
    let _ = advance
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
}

const COHERENT: Answer = Answer::Selectors(0, 0);

#[tokio::test(start_paused = true)]
async fn every_functional_model_finds_its_one_collection_with_managed_getters() {
    assert_eq!(probed().count(), 38);
    for contract in probed() {
        // A mode this release does not know still identifies the collection,
        // and the two channels need not agree.
        for (mode, fan) in [(0, 0), (0x5A, 0x7F)] {
            let laptop = Rc::new(Laptop::new(contract, &[Answer::Selectors(mode, fan)]));
            let found = laptop.discover().await.unwrap();
            assert!(std::ptr::eq(found.contract(), contract));
            assert_eq!(found.descriptor().device, (0x1532, contract.product_id));
            let profile = contract.wire.query_profiles.selector;
            let replies =
                [1, 2].map(|channel| format!("{profile:02X}{channel:02X}{mode:02X}{fan:02X}"));
            let exchanges = laptop.exchanges(0, [&replies[0], &replies[1]]);
            assert_eq!(laptop.log(), lines(&[&line("c0 open"), &exchanges]));
            found.retire().await.unwrap();
            assert_eq!(laptop.log().last().unwrap(), "c0 release");
            assert_eq!(*laptop.ids.borrow(), [(0, 1), (0, 2)]);
        }
    }
}

/// The profile byte of the request is per model, and so is whether the reply
/// must repeat it: 029F, 029D and 02A0 accept another profile.
#[tokio::test(start_paused = true)]
async fn the_reply_profile_is_checked_on_the_twenty_models_managed_checks() {
    let mut unchecked = Vec::new();
    for contract in probed() {
        let profile = contract.wire.query_profiles.selector;
        let other = 1 - profile;
        let laptop = Rc::new(Laptop::new(contract, &[Answer::Profile(other)]));
        let outcome = laptop.outcome().await;
        // Both getters go out before the first reply is judged.
        let replies = [1, 2].map(|channel| format!("{other:02X}{channel:02X}0000"));
        assert_eq!(
            laptop.log(),
            lines(&[
                &line("c0 open"),
                &laptop.exchanges(0, [&replies[0], &replies[1]]),
                &line("c0 release"),
            ])
        );
        if outcome.is_ok() {
            assert_eq!(profile, 0);
            unchecked.push(contract.product_id);
        } else {
            assert_eq!((outcome, profile), (Err(Refusal::NoAnswer), 1));
        }
    }
    unchecked.sort_unstable();
    assert_eq!(unchecked, [0x029D, 0x029F, 0x02A0]);
}

#[tokio::test(start_paused = true)]
async fn the_answering_collection_is_chosen_and_every_other_one_is_closed() {
    for contract in probed() {
        let no = Answer::Status(REJECTED);
        let new = |answers: &[Answer]| Rc::new(Laptop::new(contract, answers));

        let laptop = new(&[no, COHERENT]);
        assert_eq!(laptop.outcome().await, Ok(()));
        assert_eq!(
            laptop.log(),
            lines(&[
                &line("c0 open"),
                &line("c1 open"),
                &laptop.first(0, "!05"),
                &line("c0 release"),
                &laptop.answered(1),
                &line("c1 release"),
            ])
        );

        // The first answer does not end discovery.
        let laptop = new(&[COHERENT, no]);
        assert_eq!(laptop.outcome().await, Ok(()));
        assert_eq!(
            laptop.log(),
            lines(&[
                &line("c0 open"),
                &line("c1 open"),
                &laptop.answered(0),
                &laptop.first(1, "!05"),
                &line("c1 release"),
                &line("c0 release"),
            ])
        );

        let laptop = new(&[COHERENT, COHERENT]);
        assert_eq!(laptop.outcome().await, Err(Refusal::SeveralAnswers));
        assert_eq!(
            laptop.log(),
            lines(&[
                &line("c0 open"),
                &line("c1 open"),
                &laptop.answered(0),
                &laptop.answered(1),
                &line("c1 release"),
                &line("c0 release"),
            ])
        );

        let laptop = new(&[no, no, no]);
        assert_eq!(laptop.outcome().await, Err(Refusal::NoAnswer));
        assert_eq!(
            laptop.log(),
            lines(&[
                &line("c0 open"),
                &line("c1 open"),
                &line("c2 open"),
                &laptop.first(0, "!05"),
                &line("c0 release"),
                &laptop.first(1, "!05"),
                &line("c1 release"),
                &laptop.first(2, "!05"),
                &line("c2 release"),
            ])
        );

        // Without its USB product, a laptop whose name others carry is not
        // identified at all.
        let laptop = new(&[]);
        let refusal = if shares_name(contract) {
            Refusal::Host
        } else {
            Refusal::NoAnswer
        };
        assert_eq!(laptop.outcome().await, Err(refusal));
        assert!(laptop.log().is_empty());
    }
}

/// Three collections: a third one after two answers is still asked and
/// closed, as managed does.
#[tokio::test(start_paused = true)]
async fn two_answers_refuse_wherever_the_other_collections_are() {
    for answers in [
        [COHERENT, COHERENT, Answer::Silence],
        [COHERENT, Answer::Silence, COHERENT],
        [Answer::Silence, COHERENT, COHERENT],
        [COHERENT, COHERENT, COHERENT],
    ] {
        let laptop = Rc::new(Laptop::new(row("RZ09-0484"), &answers));
        assert_eq!(laptop.outcome().await, Err(Refusal::SeveralAnswers));
        assert_closed(&laptop.log());
        for index in 0..3 {
            assert!(laptop.ids.borrow().iter().any(|(asked, _)| *asked == index));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn each_faulty_exchange_ends_that_candidate_and_no_other() {
    for contract in probed() {
        let profile = contract.wire.query_profiles.selector;
        for (answer, traced) in [
            (Answer::Silence, "lost".to_owned()),
            (Answer::Refused, "refused".into()),
            (Answer::Status(BUSY), "!01".into()),
            (Answer::Status(REJECTED), "!05".into()),
            (Answer::Framed(1, 91), "framed".into()),
            (Answer::Framed(0, 89), "framed".into()),
            (Answer::Framed(0, 0), "framed".into()),
            (Answer::Length(3), format!("{profile:02X}0100")),
            (Answer::Length(5), format!("{profile:02X}01000000")),
        ] {
            let alone = Rc::new(Laptop::new(contract, &[answer]));
            let started = Instant::now();
            assert_eq!(alone.outcome().await, Err(Refusal::NoAnswer), "{answer:?}");
            // Managed's exchange timeout, not the caller's minute.
            let elapsed = started.elapsed();
            if matches!(answer, Answer::Silence) {
                assert!(elapsed >= EXCHANGE_TIMEOUT && elapsed < EXCHANGE_TIMEOUT + SETTLE);
            } else {
                assert!(elapsed < Duration::from_millis(100), "{answer:?}");
            }
            assert_eq!(
                alone.log(),
                lines(&[
                    &line("c0 open"),
                    &alone.first(0, &traced),
                    &line("c0 release")
                ])
            );

            let beside = Rc::new(Laptop::new(contract, &[answer, COHERENT]));
            assert_eq!(beside.outcome().await, Ok(()), "{answer:?}");
            assert_closed(&beside.log());
        }

        // Managed judges the selectors only after both getters.
        // Either one alone is refused.
        for channel in [1, 2] {
            let laptop = Rc::new(Laptop::new(contract, &[Answer::Channel(channel)]));
            assert_eq!(laptop.outcome().await, Err(Refusal::NoAnswer));
            let reply = format!("{profile:02X}{channel:02X}0000");
            assert_eq!(
                laptop.log(),
                lines(&[
                    &line("c0 open"),
                    &laptop.exchanges(0, [&reply, &reply]),
                    &line("c0 release"),
                ])
            );
        }
    }
}

/// The PnP hint decides what is opened, the opened descriptor what is asked.
/// The usage of neither excludes a collection.
#[tokio::test(start_paused = true)]
async fn only_the_exact_device_with_the_control_report_length_is_asked() {
    for contract in probed() {
        let foreign = [
            (0x1533, contract.product_id),
            // No laptop's product, so it cannot make a shared name ambiguous.
            (0x1532, contract.product_id ^ 0x8000),
        ];
        for device in foreign {
            let hinted = Rc::new(
                Laptop::new(contract, &[COHERENT, COHERENT]).with(0, |c| c.hinted = device),
            );
            assert_eq!(hinted.outcome().await, Ok(()));
            assert_eq!(
                hinted.log(),
                lines(&[&line("c1 open"), &hinted.answered(1), &line("c1 release")])
            );
        }
        let edits: [Edit; 4] = [
            Box::new(move |c| c.device = foreign[0]),
            Box::new(move |c| c.device = foreign[1]),
            Box::new(|c| c.feature_bytes = 90),
            Box::new(|c| c.feature_bytes = 92),
        ];
        for edit in edits {
            let opened = Rc::new(Laptop::new(contract, &[COHERENT, COHERENT]).with(0, edit));
            assert_eq!(opened.outcome().await, Ok(()));
            // Closed before the next one opens, and never asked.
            assert_eq!(
                opened.log(),
                lines(&[
                    &line("c0 open"),
                    &line("c0 release"),
                    &line("c1 open"),
                    &opened.answered(1),
                    &line("c1 release"),
                ])
            );
        }
        for usage in [None, Some((0x000c, 1)), Some((1, 6))] {
            let laptop =
                Rc::new(Laptop::new(contract, &[COHERENT]).with(0, |c| c.usage = Cell::new(usage)));
            assert_eq!(laptop.outcome().await, Ok(()));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_collection_that_cannot_be_opened_is_skipped() {
    let contract = row("RZ09-0508");
    let laptop =
        Rc::new(Laptop::new(contract, &[COHERENT, COHERENT]).with(0, |c| c.open_denied = true));
    assert_eq!(laptop.outcome().await, Ok(()));
    assert_eq!(
        laptop.log(),
        lines(&[
            &line("c0 open denied"),
            &line("c1 open"),
            &laptop.answered(1),
            &line("c1 release"),
        ])
    );
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT]).with(0, |c| c.open_denied = true));
    assert_eq!(laptop.outcome().await, Err(Refusal::NoAnswer));
    assert_eq!(laptop.log(), ["c0 open denied"]);
}

/// The reviewed usage pair stays the only way to RZ09-0581 and RZ09-0528, and
/// no other product is even scanned.
#[tokio::test(start_paused = true)]
async fn a_host_without_a_functional_probe_is_refused_before_any_scan() {
    let reviewed = model::ALL
        .iter()
        .filter(|row| row.control != ControlCollection::FunctionalProbe)
        .collect::<Vec<_>>();
    assert_eq!(reviewed.len(), 2);
    for contract in reviewed {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        assert_eq!(laptop.outcome().await, Err(Refusal::Host));
        assert_eq!((laptop.host_reads.get(), laptop.scans.get()), (1, 0));
        assert!(laptop.log().is_empty());
    }
    for product in ["", "Blade 14 - RZ09-0508 ", "RZ09-0508", "Blade 99"] {
        let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
        laptop.product.replace(product.into());
        assert_eq!(laptop.outcome().await, Err(Refusal::Host));
        assert_eq!(laptop.scans.get(), 0);
    }
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
    laptop.host_unavailable.set(true);
    assert_eq!(laptop.outcome().await, Err(Refusal::Host));
    assert_eq!(laptop.scans.get(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_incomplete_scan_or_unreadable_candidate_refuses_unasked() {
    let contract = row("RZ09-0508");
    for state in [ScanState::Incomplete, ScanState::Unavailable] {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        laptop.scan.set(state);
        assert_eq!(laptop.outcome().await, Err(Refusal::Unreadable));
        assert!(laptop.log().is_empty());
    }
    let laptop = Rc::new(
        Laptop::new(contract, &[COHERENT, COHERENT, COHERENT]).with(1, |c| c.unreadable = true),
    );
    assert_eq!(laptop.outcome().await, Err(Refusal::Unreadable));
    assert_eq!(
        laptop.log(),
        ["c0 open", "c1 open", "c0 release", "c1 release"]
    );
}

/// A collection whose descriptor changes after its first read is not asked.
#[tokio::test(start_paused = true)]
async fn a_changed_descriptor_refuses() {
    for contract in probed() {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]).with(0, |c| c.stable_reads = 1));
        assert_eq!(laptop.outcome().await, Err(Refusal::Changed));
        assert_eq!(laptop.log(), ["c0 open", "c0 release"]);
    }
    // At every later check of the one candidate too: before the first getter,
    // before and after each reply, and before it is chosen. The next read
    // finds nothing left to check.
    let contract = row("RZ09-0508");
    let mut sent = Vec::new();
    for stable in 1..=6 {
        let laptop =
            Rc::new(Laptop::new(contract, &[COHERENT]).with(0, |c| c.stable_reads = stable));
        assert_eq!(laptop.outcome().await, Err(Refusal::Changed), "{stable}");
        assert_closed(&laptop.log());
        sent.push(laptop.ids.borrow().len());
    }
    assert_eq!(sent, [0, 1, 1, 2, 2, 2]);
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT]).with(0, |c| c.stable_reads = 7));
    assert_eq!(laptop.outcome().await, Ok(()));
}

/// Silence after a change could come from the change, so nothing is chosen.
#[tokio::test(start_paused = true)]
async fn a_collection_that_disappears_appears_or_is_replaced_refuses() {
    let contract = row("RZ09-0508");
    let changes: [fn(&Laptop); 4] = [
        |laptop| {
            laptop.listed.replace(vec![1]);
        },
        |laptop| {
            laptop.listed.replace(vec![0]);
        },
        |laptop| {
            laptop.listed.replace(vec![0, 1, 2]);
        },
        |laptop| {
            laptop.listed.replace(vec![0, 2]);
        },
    ];
    for change in changes {
        for at in [
            "c1 open",
            "c0 G 0D/82 01010000 > !05",
            "c0 release",
            "c1 G 0D/82 01020000 > 01020000",
        ] {
            let laptop = Laptop::new(contract, &[Answer::Status(REJECTED), COHERENT, COHERENT])
                .when(at, change);
            laptop.listed.replace(vec![0, 1]);
            let laptop = Rc::new(laptop);
            assert_eq!(laptop.outcome().await, Err(Refusal::Changed), "{at}");
            assert_closed(&laptop.log());
        }
    }
    // The same path with other PnP facts is a replacement too.
    let laptop = Rc::new(
        Laptop::new(contract, &[COHERENT]).when("c0 open", |laptop| {
            laptop.collections[0].usage.set(Some((1, 6)));
        }),
    );
    assert_eq!(laptop.outcome().await, Err(Refusal::Changed));
    // The order Windows lists them in is not part of their identity: it
    // does not refuse.
    let laptop = Rc::new(
        Laptop::new(contract, &[Answer::Status(REJECTED), COHERENT]).when("c1 open", |laptop| {
            laptop.listed.replace(vec![1, 0]);
        }),
    );
    assert_eq!(laptop.outcome().await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn another_host_or_a_failed_scan_during_discovery_refuses() {
    let changes: [fn(&Laptop); 4] = [
        |laptop| {
            laptop.product.replace("Blade 18 - RZ09-0509".into());
        },
        |laptop| {
            laptop.product.replace("Blade 16 - RZ09-0581".into());
        },
        |laptop| laptop.host_unavailable.set(true),
        |laptop| laptop.scan.set(ScanState::Incomplete),
    ];
    for change in changes {
        for at in ["c0 open", "c0 G 0D/82 01020000 > 01020000"] {
            let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]).when(at, change));
            assert_eq!(laptop.outcome().await, Err(Refusal::Changed), "{at}");
            assert_closed(&laptop.log());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_admission_ends_discovery_and_sends_nothing_more() {
    let contract = row("RZ09-0508");
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
    laptop.admitted.set(false);
    assert_eq!(laptop.outcome().await, Err(Refusal::Changed));
    assert_eq!((laptop.host_reads.get(), laptop.scans.get()), (0, 0));

    for (at, sent) in [
        ("c0 open", 0),
        ("c0 G 0D/82 01010000 > lost", 1),
        ("c0 release", 1),
        ("c1 G 0D/82 01010000 > 01010000", 2),
        ("c1 G 0D/82 01020000 > 01020000", 3),
    ] {
        let laptop = Rc::new(
            Laptop::new(contract, &[Answer::Silence, COHERENT])
                .when(at, |laptop| laptop.admitted.set(false)),
        );
        assert_eq!(laptop.outcome().await, Err(Refusal::Changed), "{at}");
        assert_eq!(laptop.ids.borrow().len(), sent, "{at}");
        assert_closed(&laptop.log());
    }
    // A lost admission opens no further candidate.
    let laptop = Rc::new(
        Laptop::new(contract, &[COHERENT, COHERENT])
            .when("c0 open", |laptop| laptop.admitted.set(false)),
    );
    assert_eq!(laptop.outcome().await, Err(Refusal::Changed));
    assert_eq!(laptop.log(), ["c0 open", "c0 release"]);
}

/// The last candidate's silence is no verdict when a change came with it: no
/// later candidate's check would notice.
#[tokio::test(start_paused = true)]
async fn a_change_during_the_last_failed_exchange_refuses_as_changed() {
    let contract = row("RZ09-0508");
    let changes: [fn(&Laptop); 4] = [
        |laptop| laptop.admitted.set(false),
        |laptop| laptop.listed.borrow_mut().clear(),
        |laptop| {
            laptop.product.replace("Blade 16 - RZ09-0581".into());
        },
        |laptop| laptop.scan.set(ScanState::Incomplete),
    ];
    for change in changes {
        for (answers, at) in [
            (&[Answer::Silence][..], "c0 G 0D/82 01010000 > lost"),
            (&[Answer::Status(REJECTED)], "c0 G 0D/82 01010000 > !05"),
            // One or two answers before it.
            (&[COHERENT, Answer::Silence], "c1 G 0D/82 01010000 > lost"),
            (
                &[COHERENT, COHERENT, Answer::Silence],
                "c2 G 0D/82 01010000 > lost",
            ),
        ] {
            let laptop = Rc::new(Laptop::new(contract, answers).when(at, change));
            assert_eq!(laptop.outcome().await, Err(Refusal::Changed), "{at}");
            assert_closed(&laptop.log());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancellation_closes_every_candidate() {
    let cancel = |laptop: &Laptop| laptop.cancelled.store(true, Ordering::Relaxed);
    for contract in probed() {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        cancel(&laptop);
        assert_eq!(laptop.outcome().await, Err(Refusal::Canceled));
        assert_eq!((laptop.host_reads.get(), laptop.scans.get()), (0, 0));

        // During the first probe: the second getter is never sent, and the
        // other candidate closes unasked.
        let profile = contract.wire.query_profiles.selector;
        let at: &'static str = if profile == 0 {
            "c0 G 0D/82 00010000 > lost"
        } else {
            "c0 G 0D/82 01010000 > lost"
        };
        let laptop = Rc::new(Laptop::new(contract, &[Answer::Silence, COHERENT]).when(at, cancel));
        let started = Instant::now();
        assert_eq!(laptop.outcome().await, Err(Refusal::Canceled));
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(laptop.log()[2..], [at, "c0 release", "c1 release"]);
    }
    for at in ["c0 open", "c0 release", "c1 G 0D/82 01020000 > 01020000"] {
        let laptop = Rc::new(
            Laptop::new(row("RZ09-0508"), &[Answer::Status(REJECTED), COHERENT]).when(at, cancel),
        );
        assert_eq!(laptop.outcome().await, Err(Refusal::Canceled), "{at}");
        assert_closed(&laptop.log());
    }
    // No further candidate is opened.
    let laptop =
        Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT, COHERENT]).when("c0 open", cancel));
    assert_eq!(laptop.outcome().await, Err(Refusal::Canceled));
    assert_eq!(laptop.log(), ["c0 open", "c0 release"]);
    // Two answers do not hide it.
    let laptop = Rc::new(
        Laptop::new(row("RZ09-0508"), &[COHERENT, COHERENT, Answer::Silence])
            .when("c2 G 0D/82 01010000 > lost", cancel),
    );
    assert_eq!(laptop.outcome().await, Err(Refusal::Canceled));
    assert_closed(&laptop.log());
    // While the host or the interfaces are read, first and at a later check.
    for source in [Source::Host, Source::Scan] {
        let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
        laptop.cancel_in.set(Some(source));
        assert_eq!(laptop.outcome().await, Err(Refusal::Canceled), "{source:?}");
        let laptop = Rc::new(
            Laptop::new(row("RZ09-0508"), &[COHERENT])
                .when("c0 open", move |laptop| laptop.cancel_in.set(Some(source))),
        );
        assert_eq!(laptop.outcome().await, Err(Refusal::Canceled), "{source:?}");
        assert_eq!(laptop.log(), ["c0 open", "c0 release"]);
    }
    // After the last candidate stayed silent, it is still a cancellation.
    let laptop = Rc::new(
        Laptop::new(row("RZ09-0508"), &[Answer::Status(REJECTED)]).when("c0 release", cancel),
    );
    assert_eq!(laptop.outcome().await, Err(Refusal::Canceled));
}

/// The caller's deadline is not a candidate's silence, and no getter is sent
/// that it leaves no time for.
#[tokio::test(start_paused = true)]
async fn the_callers_deadline_ends_discovery_as_a_timeout() {
    let contract = row("RZ09-0508");
    // Another candidate waits, or it was the last one.
    for answers in [&[Answer::Silence, COHERENT][..], &[Answer::Silence]] {
        let laptop = Rc::new(Laptop::new(contract, answers));
        let refusal = laptop.discover_within(Duration::from_secs(1)).await;
        assert_eq!(refusal.unwrap().err(), Some(Refusal::TimedOut));
        assert_eq!(*laptop.ids.borrow(), [(0, 1)]);
        assert_closed(&laptop.log());
    }

    for (time, sent) in [
        (Duration::ZERO, 0),
        (EXCHANGE - Duration::from_millis(1), 0),
        // The first exchange waits `SETTLE`, which leaves too little.
        (EXCHANGE, 1),
        (EXCHANGE + SETTLE - Duration::from_millis(1), 1),
    ] {
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        let refusal = laptop.discover_within(time).await;
        assert_eq!(refusal.unwrap().err(), Some(Refusal::TimedOut), "{time:?}");
        assert_eq!(laptop.ids.borrow().len(), sent, "{time:?}");
        assert_closed(&laptop.log());
    }
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
    let found = laptop.discover_within(EXCHANGE + SETTLE).await.unwrap();
    found.ok().unwrap().retire().await.unwrap();
}

/// Discovery's own scan between a getter and its reply is this host's time. The
/// candidate keeps the whole of managed's 3 s, and no more than that.
#[tokio::test(start_paused = true)]
async fn a_scan_takes_nothing_from_a_candidates_time_to_answer() {
    let contract = row("RZ09-0508");
    let stalled = |answers: &[Answer], scan, time, replied_after| {
        let mut laptop = Laptop::new(contract, answers);
        for collection in &mut laptop.collections {
            collection.replied_after = replied_after;
        }
        laptop.stall.set((scan, time));
        Rc::new(laptop)
    };
    // Scan 1 lists the candidates, 2 precedes the first getter, 3 and 5 stand
    // between a getter and its reply, 4 and 6 follow a reply, 7 ends it.
    let in_time = EXCHANGE_TIMEOUT - SETTLE - POLL;
    for scan in 1..=7 {
        for time in [
            Duration::ZERO,
            EXCHANGE_TIMEOUT - SETTLE,
            EXCHANGE_TIMEOUT * 2,
        ] {
            for (replied_after, expected) in [
                (Duration::ZERO, Ok(())),
                (in_time, Ok(())),
                (EXCHANGE_TIMEOUT - SETTLE + POLL, Err(Refusal::NoAnswer)),
            ] {
                let laptop = stalled(&[COHERENT], scan, time, replied_after);
                let outcome = laptop.outcome().await;
                assert_eq!(outcome, expected, "{scan} {time:?} {replied_after:?}");
                assert_closed(&laptop.log());
            }
        }
    }
    // It hides no second answer: 8 stands between that one's first getter and
    // its reply.
    let laptop = stalled(&[COHERENT, COHERENT], 8, EXCHANGE_TIMEOUT, in_time);
    assert_eq!(laptop.outcome().await, Err(Refusal::SeveralAnswers));
    assert_closed(&laptop.log());

    // The caller's limit still ends the exchange that the scan ran into.
    let laptop = stalled(
        &[COHERENT],
        3,
        Duration::from_secs(4),
        Duration::from_secs(2),
    );
    let started = Instant::now();
    let refusal = laptop.discover_within(Duration::from_secs(5)).await;
    assert_eq!(refusal.unwrap().err(), Some(Refusal::TimedOut));
    assert!(started.elapsed() <= Duration::from_secs(5) + POLL);
    assert_closed(&laptop.log());

    // A getter that Windows completes too late is the candidate's own time,
    // also when it only leaves too little to settle.
    for (accepted_after, expected) in [
        (EXCHANGE_TIMEOUT - SETTLE - POLL, Ok(())),
        (EXCHANGE_TIMEOUT - SETTLE / 2, Err(Refusal::NoAnswer)),
        (EXCHANGE_TIMEOUT, Err(Refusal::NoAnswer)),
    ] {
        let laptop = Laptop::new(contract, &[COHERENT]).with(0, |collection| {
            collection.accepted_after = accepted_after;
        });
        let laptop = Rc::new(laptop);
        assert_eq!(laptop.outcome().await, expected, "{accepted_after:?}");
        assert_closed(&laptop.log());
    }
}

/// A candidate drains before the next getter, and an unconfirmed retirement
/// is an error, which keeps the worker's process-wide guard.
#[tokio::test(start_paused = true)]
async fn retirement_is_confirmed_or_discovery_fails() {
    let contract = row("RZ09-0508");
    let laptop = Rc::new(
        Laptop::new(contract, &[Answer::Silence, COHERENT]).with(0, |c| c.draining = Cell::new(9)),
    );
    let started = Instant::now();
    assert_eq!(laptop.outcome().await, Ok(()));
    assert!(started.elapsed() >= EXCHANGE_TIMEOUT + POLL * 9);
    assert_eq!(
        laptop.log(),
        lines(&[
            &line("c0 open"),
            &line("c1 open"),
            &laptop.first(0, "lost"),
            &line("c0 release"),
            &laptop.answered(1),
            &line("c1 release"),
        ])
    );

    // A failure at any point still retires the others and asks no more.
    for (answers, failing, sent) in [
        ([Answer::Silence, COHERENT, COHERENT], 0, 1),
        ([COHERENT, Answer::Silence, COHERENT], 1, 3),
        ([COHERENT, COHERENT, Answer::Silence], 1, 4),
        ([COHERENT, COHERENT, Answer::Silence], 0, 5),
    ] {
        let laptop =
            Rc::new(Laptop::new(contract, &answers).with(failing, |c| c.retirement_fails = true));
        let result = laptop.discover_within(Duration::from_secs(60)).await;
        assert!(result.is_err(), "{answers:?}");
        assert_eq!(laptop.ids.borrow().len(), sent, "{answers:?}");
        // An unconfirmed retirement frees neither of its IDs, sent or not.
        if sent == 1 {
            assert_eq!(laptop.transactions.free(), 254 - 2);
        }
        let log = laptop.log();
        for index in 0..3 {
            let end = if index == failing {
                "leaked"
            } else {
                "release"
            };
            let ends = |end: &str| log.contains(&format!("c{index} {end}"));
            assert!(ends(end) && ends("release") != ends("leaked"), "{log:?}");
        }
    }
    // The rest are closed after a failed one, whichever refusal came first.
    let laptop = Laptop::new(contract, &[COHERENT, COHERENT, COHERENT])
        .with(0, |c| c.retirement_fails = true)
        .with(2, |c| c.unreadable = true);
    let laptop = Rc::new(laptop);
    let result = laptop.discover_within(Duration::from_secs(60)).await;
    assert!(result.is_err());
    assert_eq!(laptop.log()[3..], ["c0 leaked", "c1 release", "c2 release"]);
    // A foreign descriptor's too.
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT, COHERENT]).with(0, |c| {
        c.feature_bytes = 90;
        c.retirement_fails = true;
    }));
    let result = laptop.discover_within(Duration::from_secs(60)).await;
    assert!(result.is_err());
    assert_eq!(laptop.log(), ["c0 open", "c0 leaked"]);
}

/// A silent candidate costs the one ID it was sent. That ID is never issued
/// again, its late reply answers no later getter, and the unsent partner is
/// free before the next candidate is asked.
#[tokio::test(start_paused = true)]
async fn a_silent_candidate_leaves_the_opened_session_its_own_ids() {
    for contract in probed() {
        for (answer, lost) in [
            (Answer::Silence, 1),
            (Answer::Refused, 1),
            (Answer::Status(BUSY), 1),
            // A completed rejection is that getter's one reply.
            (Answer::Status(REJECTED), 0),
        ] {
            let laptop = Rc::new(Laptop::new(contract, &[answer, COHERENT]));
            let found = laptop.discover().await.unwrap();
            // ID 2 was drawn beside 1, never sent, and stays in the round.
            assert_eq!(*laptop.ids.borrow(), [(0, 1), (1, 3), (1, 4)]);
            found.retire().await.unwrap();
            let pool = &laptop.transactions;
            // 4 waits for a newer answer to its command, as for every reader.
            assert_eq!(pool.free(), 254 - 1 - lost, "{answer:?}");
            let mut issued = Vec::new();
            while let Some(pair) = pool.reserve_pair() {
                for id in pair {
                    assert!(pool.sent(id));
                    issued.push(id);
                }
            }
            assert!(issued.contains(&2));
            assert_eq!(issued.contains(&1), lost == 0, "{answer:?}");
        }

        // The late reply of the silent candidate, read by the next one.
        let laptop = Rc::new(Laptop::new(contract, &[Answer::Silence, Answer::Stale]));
        assert_eq!(laptop.outcome().await, Err(Refusal::NoAnswer));
        assert_eq!(*laptop.ids.borrow(), [(0, 1), (1, 3)]);
    }
}

/// However often discovery runs beside a collection that never answers, it
/// stops while half of the model's IDs are left for a session.
#[tokio::test(start_paused = true)]
async fn repeated_silence_never_takes_the_sessions_half_of_the_ids() {
    // Every model counts to one of these two.
    assert!(probed().all(|row| [0x1F, 0xFF].contains(&row.wire.last_transaction)));
    for (model, last, burned) in [("RZ09-0508", 0x1F, 15), ("RZ09-0483", 254, 127)] {
        let contract = row(model);
        assert_eq!(contract.wire.last_transaction.min(254), last);
        let laptop = Rc::new(Laptop::new(contract, &[Answer::Silence]));
        assert_eq!(laptop.discoveries(Err(Refusal::NoAnswer)).await, burned);
        assert_closed(&laptop.log());
        let mut ids = laptop.sent_ids();
        assert_eq!(ids.len(), burned);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), burned, "an unanswered ID was issued again");
        assert!(ids.iter().all(|id| (1..=last).contains(id)));
        // At least half of the range is left, and nothing beyond it is used.
        assert!((usize::from(last) - burned) * 2 >= usize::from(last));
        assert_eq!(laptop.transactions.free(), 254 - burned);
    }
}

/// Only unanswered IDs count against the probes' half. What an open session
/// was answered or still holds returns to the round, so it does not refuse a
/// discovery while a pair is free, and no probe is issued it.
#[tokio::test(start_paused = true)]
async fn a_sessions_answered_and_held_ids_do_not_refuse_discovery() {
    let contract = row("RZ09-0508");
    // The session keeps `answered` IDs of the range, and holds `held`.
    let laptop = |answers: &[Answer], answered: u8, held: u8| {
        let laptop = Laptop::new(contract, answers);
        let pool = &laptop.transactions;
        let ids = (0..(answered + held).div_ceil(2))
            .flat_map(|_| pool.reserve_pair().unwrap())
            .collect::<Vec<_>>();
        for id in ids {
            if id <= answered {
                assert!(pool.sent(id));
                pool.answered(id, 0x07, id);
            } else if id > answered + held {
                pool.release(id);
            }
        }
        Rc::new(laptop)
    };
    for (answered, held) in [(15, 0), (0, 15), (20, 9)] {
        let laptop = laptop(&[COHERENT], answered, held);
        assert_eq!(laptop.outcome().await, Ok(()), "{answered} {held}");
        assert!(laptop.sent_ids().iter().all(|id| *id > answered + held));
    }
    // Silence is still stopped at its half, wherever the session stands.
    let quiet = laptop(&[Answer::Silence], 8, 6);
    assert_eq!(quiet.discoveries(Err(Refusal::NoAnswer)).await, 15);
    assert!(quiet.sent_ids().iter().all(|id| *id > 14));
    // One free ID is not a pair.
    let full = laptop(&[COHERENT], 20, 10);
    assert_eq!(full.outcome().await, Err(Refusal::Exhausted));
    assert_eq!(full.log(), ["c0 open", "c0 release"]);
    assert!(full.sent_ids().is_empty());
}

/// The numbers `docs/windows-native-model-contracts.md` gives the Service:
/// each discovery costs one ID per candidate that does not answer, and it
/// needs an exchange timeout for each silent one.
#[tokio::test(start_paused = true)]
async fn a_discovery_costs_one_id_and_one_timeout_per_silent_candidate() {
    let contract = row("RZ09-0508");
    for (silent, discoveries) in [(1, 14), (2, 7), (3, 4)] {
        let mut answers = vec![Answer::Silence; silent];
        answers.push(COHERENT);
        let laptop = Rc::new(Laptop::new(contract, &answers));
        let found = laptop.discover().await.unwrap();
        found.retire().await.unwrap();
        // The other missing ID waits for a newer answer to its command.
        assert_eq!(laptop.transactions.free(), 254 - 1 - silent);
        assert_eq!(laptop.discoveries(Ok(())).await, discoveries - 1);

        // The answering one, asked last, settles once and then still needs
        // time for a whole exchange.
        let enough = EXCHANGE_TIMEOUT * u32::try_from(silent).unwrap() + SETTLE + EXCHANGE;
        for (time, expected) in [
            (enough, None),
            (enough - Duration::from_millis(1), Some(Refusal::TimedOut)),
        ] {
            let laptop = Rc::new(Laptop::new(contract, &answers));
            let result = laptop.discover_within(time).await.unwrap();
            let refusal = match result {
                Ok(found) => {
                    found.retire().await.unwrap();
                    None
                }
                Err(refusal) => Some(refusal),
            };
            assert_eq!(refusal, expected, "{silent} {time:?}");
        }
        // Asked first, it needs no more.
        answers.rotate_right(1);
        let laptop = Rc::new(Laptop::new(contract, &answers));
        let found = laptop.discover_within(enough).await.unwrap();
        found.ok().unwrap().retire().await.unwrap();
        // Two scans for each silent candidate and seven for the rest.
        assert_eq!(laptop.scans.get(), 2 * silent + 7);
    }
}

/// The process pool's round can start anywhere. A probe's IDs still stay in
/// the model's range.
#[test]
fn probe_ids_stay_in_the_model_range_wherever_the_round_starts() {
    let mut starts = [0; 0x20];
    for seed in 0..254 {
        let pool = Transactions::seeded(seed);
        let [first, second] = pool.reserve_probe_pair(0x1F).unwrap();
        assert!((1..=0x1F).contains(&first) && (1..=0x1F).contains(&second));
        assert_ne!(first, second);
        starts[usize::from(first)] += 1;
        // The full range keeps its round.
        let full = Transactions::seeded(seed);
        assert_eq!(
            full.reserve_probe_pair(0xFF),
            Transactions::seeded(seed).reserve_pair()
        );
    }
    // No start is likelier, so two processes rarely issue the same IDs.
    assert!(starts[1..].iter().all(|count| (8..=9).contains(count)));
    // Nor do IDs beyond it count: a probe never draws them.
    let pool = Transactions::starting_at(0x20);
    for _ in 0..8 {
        assert!(pool.reserve_pair().unwrap().iter().all(|id| pool.sent(*id)));
    }
    assert_eq!(pool.reserve_probe_pair(0x1F), Some([17, 18]));
    let pool = Transactions::new();
    pool.poison();
    assert_eq!(pool.reserve_probe_pair(0x1F), None);
}

/// Whatever is handed to a candidate, only the 0D/82 getter leaves.
#[tokio::test(start_paused = true)]
async fn a_candidate_carries_no_other_report() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
    let mut found = laptop.discover().await.unwrap();
    let sent = laptop.ids.borrow().len();
    let frame = |class, command| {
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(
            &RazerReport::create(9, class, command, &[1, 1, 2, 0])
                .unwrap()
                .encode(),
        );
        frame
    };
    for (class, command) in [
        (0x0D, 0x02),
        (0x0D, 0x01),
        (0x07, 0x82),
        (0x0D, 0x83),
        (0x0D, 0x81),
        (0x0D, 0x07),
        (0x07, 0x92),
        (0x07, 0x0F),
    ] {
        let refused = found.submit_for_tests(
            Transfer::SendGetter(frame(class, command)),
            laptop.limit(EXCHANGE),
        );
        assert!(refused.is_err(), "{class:02X}/{command:02X}");
    }
    #[cfg(feature = "service-thermal-mutation-v1")]
    for command in [0x02, 0x82] {
        let refused = found.submit_for_tests(
            Transfer::SendMutation(frame(0x0D, command)),
            laptop.limit(EXCHANGE),
        );
        assert!(refused.is_err());
    }
    assert_eq!(laptop.ids.borrow().len(), sent);
    let getter = Transfer::SendGetter(frame(0x0D, 0x82));
    found
        .submit_for_tests(getter, laptop.limit(EXCHANGE))
        .unwrap();
    assert_eq!(laptop.ids.borrow().len(), sent + 1);
    found.retire().await.unwrap();

    // The getters of the ordinary read need the collection's own coherent
    // answer, and go to it alone.
    for getter in [(0x0D, 0x87), (0x07, 0x8F)] {
        for answered in [false, true] {
            let mut found = laptop.discover().await.unwrap();
            if !answered {
                found.forget_answer_for_tests();
            }
            let sent = found.submit_for_tests(
                Transfer::SendGetter(frame(getter.0, getter.1)),
                laptop.limit(EXCHANGE),
            );
            assert_eq!(sent.is_ok(), answered);
            found.retire().await.unwrap();
        }
    }

    // No file builds a report or names a setter.
    for source in [
        include_str!("functional.rs"),
        include_str!("functional/read.rs"),
        include_str!("windows/functional.rs"),
    ] {
        for name in [
            "RazerReport",
            "encode_report",
            "SendMutation",
            "setter(",
            "mutation::",
        ] {
            let code = source
                .lines()
                .filter(|line| !line.contains("Transfer::SendMutation(_) =>"));
            assert!(!code.into_iter().any(|line| line.contains(name)), "{name}");
        }
    }
}

/// Finding a collection admits nothing: no functional model is served.
#[test]
fn no_model_found_this_way_is_served() {
    for contract in probed() {
        assert!(
            served::NATIVE_SERVED
                .iter()
                .all(|entry| entry.model != contract.model)
        );
    }
    assert_eq!(served::NATIVE_SERVED.len(), 1);
}
