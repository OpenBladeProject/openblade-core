//! Functional discovery of the laptop control collection on the 38
//! source-reviewed models, after managed `ExperimentalBladeFactory`.
//!
//! Their contract rows name no reviewed usage pair
//! (`ControlCollection::FunctionalProbe`), so the PnP hints of several
//! collections stay ambiguous. Managed asks each one the two 0D/82 selector
//! getters and takes the only one that answers both coherently. This module
//! does the same on the native Reader custody. RZ09-0581 and RZ09-0528 have a
//! reviewed usage pair and are refused here before any HID scan.
//!
//! **What it sends.** The two 0D/82 getters of
//! `openblade_protocol::thermal_selector` with the profile byte of the exact
//! model's row. `Probe` refuses every other report, a setter included, except
//! that the collection which answered both carries the getters of the ordinary
//! read (`read`).
//!
//! **Transaction IDs.** Canceling a probe or closing its handle does not drain
//! the device's reply mailbox, so an unanswered ID is never issued again
//! (`transactions`). Probes therefore share the process pool with the session
//! that is opened later: a separate pool would issue it the IDs whose replies
//! may still arrive. Three rules keep a silent candidate from harming that
//! session:
//!
//! - each candidate has its own Reader and its own pair of IDs from the
//!   model's range, so a late reply bears an ID no other request carries. It
//!   fails correlation wherever it is read;
//! - a candidate that does not answer the first getter is not sent the second.
//!   It costs one ID, and the unsent one returns to the pool with its
//!   retirement, before the next candidate is asked;
//! - probes draw only while less than half of the model's range is quarantined
//!   (`Transactions::reserve_probe_pair`). After that discovery refuses with
//!   `Exhausted` until the process restarts, and a session keeps the rest.
//!
//! **What it grants.** A `Found` collection is evidence and an open handle. The
//! installed read source keeps which collection it was (`kept`) and publishes
//! what the ordinary read of it established (`read`). No writer uses either,
//! and `model::served::NATIVE_SERVED` does not change with them.
use super::*;
use crate::discovery::{CandidateHint, DiscoverySource, Inventory, Model, ScanState, scan};
use openblade_domain::model::{self, ControlCollection, ModelContract};
use openblade_protocol::thermal_selector::{
    ThermalChannel, ThermalSelectorQuery, ThermalSelectorReply,
};
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::Ordering},
};

mod kept;
mod read;
pub(super) use kept::Kept;
pub(crate) use read::ReviewedQuery;
pub(super) use read::read;
#[cfg(test)]
#[allow(unused_imports)] // Only the Service's publication tests use it.
pub(crate) use read::reviewed_worker;

/// Managed `ExchangeTimeout`: from one getter's submission to its reply.
pub(super) const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(3);

/// What one host and HID scan may take of a discovery's limit: an eighth of the
/// ordinary 3 s. A job that reads a kept collection makes four scans, and five
/// in Custom, so it completes on a laptop as slow as this too.
const SCAN: Duration = Duration::from_millis(375);

/// The limit a discovery of `candidates` needs: a whole exchange for each one
/// that may stay silent, one settle, what is required before the last getter is
/// sent, and this host's `2n + 7` scans.
pub(super) fn needed(candidates: usize) -> Duration {
    let scans = u32::try_from(2 * candidates + 7).unwrap_or(u32::MAX);
    let candidates = u32::try_from(candidates).unwrap_or(u32::MAX);
    EXCHANGE_TIMEOUT
        .saturating_mul(candidates)
        .saturating_add(SETTLE + EXCHANGE)
        .saturating_add(SCAN.saturating_mul(scans))
}

/// Opens and describes candidate collections. A port opened here is retired
/// through `Port::poll_retirement` like every other.
pub(super) trait ProbeSource: DiscoverySource {
    type Port: Port;

    /// Opens `path` as managed's control opener does: read/write, or zero
    /// access when that is denied.
    fn open(&self, path: &str) -> io::Result<Self::Port>;
    /// The opened collection's own metadata. Fails once its removal was seen.
    fn describe(&self, port: &Self::Port) -> io::Result<Descriptor>;
}

/// Why discovery chose no collection. Nothing stays open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The host is not verified as one exact product, or that product has a
    /// reviewed usage pair instead of a functional probe.
    Host,
    /// The HID scan is incomplete, or an opened candidate cannot be described.
    Unreadable,
    /// No candidate answered (managed `NoRespondingInterface`).
    NoAnswer,
    /// More than one did (managed `MultipleRespondingInterfaces`).
    SeveralAnswers,
    /// The admission, the host, the candidates or an opened descriptor changed
    /// during discovery.
    Changed,
    /// Half of the model's IDs are quarantined, or no pair of them is free.
    Exhausted,
    Canceled,
    /// The limit ended first. A candidate's own timeout is only `NoAnswer`.
    TimedOut,
    /// The kept collection's path now opens another collection (`kept`).
    Replaced,
    /// The pause after an earlier attempt still runs (`kept`).
    Paused,
    /// The collection answered, but not with a state the model defines
    /// (`read`), as managed's content rejection.
    Rejected,
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::Interrupted => Self::Canceled,
            io::ErrorKind::TimedOut => Self::TimedOut,
            _ => Self::Changed,
        }
    }
}

/// The exact model and every interface of its device, from one complete scan,
/// in the order Windows lists them.
pub(super) struct Candidates {
    contract: &'static ModelContract,
    device: (u16, u16),
    hints: Vec<CandidateHint>,
    /// A getter that this job sent to one of them got no terminal reply, so the
    /// job may have cost an ID (`kept`). A rejection is such a reply.
    unanswered: AtomicBool,
}

impl Candidates {
    /// The candidates an admitted caller may ask, from one fresh scan.
    pub(super) fn admitted<A: ObservationProof>(
        source: &impl DiscoverySource,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<Arc<Self>, Refusal> {
        limit.check()?;
        verify_admission(authorize, admission)?;
        Self::fresh(source, limit.cancelled).map(Arc::new)
    }

    fn fresh(source: &impl DiscoverySource, cancelled: &AtomicBool) -> Result<Self, Refusal> {
        // The host first: nothing is scanned for another product.
        let inventory = Inventory::load().map_err(|_| Refusal::Host)?;
        let host = source.read_host(cancelled).map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                Refusal::Canceled
            } else {
                Refusal::Host
            }
        })?;
        let (_, models) = host.resolve(inventory);
        let functional = |row: &Model<'_>| {
            let device = row.device_id()?;
            let contract = model::find(row.model_number, device.1)?;
            (contract.control == ControlCollection::FunctionalProbe).then_some((contract, device))
        };
        if !models.rows.iter().any(|row| functional(row).is_some()) {
            return Err(Refusal::Host);
        }
        let scan = scan(source, inventory, cancelled).map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                Refusal::Canceled
            } else {
                Refusal::Unreadable
            }
        })?;
        if scan.state != ScanState::Complete {
            return Err(Refusal::Unreadable);
        }
        let (contract, device) = models
            .identify(&scan)
            .and_then(functional)
            .ok_or(Refusal::Host)?;
        // Managed has no usage filter, so a usage hint excludes nothing.
        let mut hints = scan
            .interfaces
            .into_values()
            .filter_map(|(position, path, facts)| {
                let facts = facts.filter(|facts| facts.device() == Some(device))?;
                Some((position, CandidateHint { path, facts }))
            })
            .collect::<Vec<_>>();
        hints.sort_by_key(|(position, _)| *position);
        Ok(Self {
            contract,
            device,
            hints: hints.into_iter().map(|(_, hint)| hint).collect(),
            unanswered: AtomicBool::new(false),
        })
    }

    /// Whether a fresh scan still finds the same host and interfaces: a removed,
    /// replaced or added collection refuses.
    fn unchanged(&self, source: &impl DiscoverySource, cancelled: &AtomicBool) -> io::Result<()> {
        match Self::fresh(source, cancelled) {
            Ok(fresh) if self.same(&fresh) => Ok(()),
            Err(Refusal::Canceled) => Err(io::ErrorKind::Interrupted.into()),
            _ => Err(blocked("HID candidates changed")),
        }
    }

    /// The same interfaces, in any order. A hint names its product, so another
    /// model's never match. Paths are unique within a scan.
    fn same(&self, other: &Self) -> bool {
        self.hints.len() == other.hints.len()
            && self.hints.iter().all(|hint| {
                other.hints.iter().any(|found| {
                    found.path.eq_ignore_ascii_case(&hint.path) && found.facts == hint.facts
                })
            })
    }

    /// Managed `IsCandidateDescriptor`.
    fn admits(&self, descriptor: Descriptor) -> bool {
        descriptor.device == self.device && usize::from(descriptor.feature_bytes) == FRAME_LENGTH
    }
}

/// The getters of the ordinary read beside 0D/82: the stored Custom levels,
/// and the Power Mode Control byte that holds the maximum-fans bit.
const LEVEL: (u8, u8) = (CLASS, 0x87);
const POWER_MODE_CONTROL: (u8, u8) = (0x07, 0x8f);

/// One opened candidate. It carries the 0D/82 getter, the two getters above
/// once it answered that one coherently, and no other report.
struct Probe<'s, S: ProbeSource> {
    source: &'s S,
    candidates: Arc<Candidates>,
    /// Which of the candidates this is.
    index: usize,
    /// Pinned from the opened handle. `None` leaves nothing to verify, so
    /// nothing is sent.
    descriptor: Option<Descriptor>,
    /// Both selector replies of a collection that answered coherently.
    selectors: Option<[ThermalSelectorReply; 2]>,
    /// How long the last scan took, as the measure of the next one.
    scan: Duration,
    port: S::Port,
}

impl<S: ProbeSource> Probe<'_, S> {
    /// The handle is present and still shows its pinned descriptor.
    fn same_handle(&self) -> io::Result<()> {
        if Some(self.source.describe(&self.port)?) != self.descriptor {
            return Err(blocked("opened HID candidate metadata changed"));
        }
        Ok(())
    }
}

impl<S: ProbeSource> Port for Probe<'_, S> {
    fn transactions(&self) -> &Transactions {
        self.port.transactions()
    }

    /// The handle still shows its pinned descriptor, and the candidates are
    /// unchanged.
    fn verify(&mut self, limit: Limit<'_>) -> io::Result<()> {
        self.same_handle()?;
        let started = Instant::now();
        let unchanged = self.candidates.unchanged(self.source, limit.cancelled);
        self.scan = started.elapsed();
        unchanged
    }

    fn submit(&mut self, transfer: Transfer, limit: Limit<'_>) -> io::Result<()> {
        let admitted = match &transfer {
            // Report ID, then the envelope with its class at 6 and command at 7.
            Transfer::SendGetter(frame) => match (frame[7], frame[8]) {
                (CLASS, GET_THERMAL) => true,
                LEVEL | POWER_MODE_CONTROL => self.selectors.is_some(),
                _ => false,
            },
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(_) => false,
            Transfer::ReceiveReply => true,
        };
        if !admitted {
            return Err(blocked(
                "a functional probe sends its reviewed getters only",
            ));
        }
        self.port.submit(transfer, limit)
    }

    fn poll(&mut self) -> Option<io::Result<(usize, Frame)>> {
        self.port.poll()
    }

    fn cancel(&mut self) {
        self.port.cancel();
    }

    fn poll_retirement(&mut self) -> io::Result<bool> {
        self.port.poll_retirement()
    }
}

/// The one collection that answered, still open on the Reader that asked it.
/// Dropping it closes nothing and reports nothing: its handle, removal watch
/// and any outstanding operation stay for the life of the process. `retire` it
/// before the `OCCUPIED` guard is released.
#[must_use = "a dropped collection stays open: retire it"]
pub(super) struct Found<'s, S: ProbeSource, A: ObservationProof> {
    contract: &'static ModelContract,
    reader: Reader<Probe<'s, S>, A>,
}

impl<S: ProbeSource, A: ObservationProof> Found<'_, S, A> {
    pub(super) fn contract(&self) -> &'static ModelContract {
        self.contract
    }

    pub(super) fn descriptor(&self) -> Descriptor {
        self.reader
            .port
            .descriptor
            .expect("an answering candidate was described")
    }

    /// What identifies this collection when it is opened again.
    fn choice(&self) -> Choice {
        let probe = &self.reader.port;
        Choice {
            path: probe.candidates.hints[probe.index].path.clone(),
            descriptor: self.descriptor(),
        }
    }

    /// Closes the collection. An error leaves its retirement unconfirmed.
    pub(super) async fn retire(mut self) -> io::Result<()> {
        self.reader.retire(None).await
    }
}

/// The collection an earlier discovery chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    path: String,
    descriptor: Descriptor,
}

/// Finds the control collection among `candidates`, or asks only `chosen`, the
/// one an earlier discovery of the same candidates chose. That one's getters
/// are a session's, so they draw from the model's whole range. Call it on the
/// owned firmware thread under the process-wide `OCCUPIED` guard, and run it
/// to completion: a dropped discovery leaves its handles open, as a dropped
/// `Found` does.
///
/// An error means that a candidate's retirement is unconfirmed, so the caller
/// must keep that guard, as for every other firmware job. Every candidate that
/// is not chosen was retired in every other case.
pub(super) async fn discover<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    candidates: Arc<Candidates>,
    chosen: Option<&Choice>,
    authorize: Authorize<'_, A>,
    admission: A,
    limit: Limit<'_>,
) -> io::Result<Result<Found<'s, S, A>, Refusal>> {
    let contract = candidates.contract;
    let mut opened = VecDeque::new();
    let mut answered = None;
    let result = select(
        source,
        &candidates,
        chosen,
        authorize,
        admission,
        limit,
        &mut opened,
        &mut answered,
    )
    .await;
    let mut result = match (result, answered.take()) {
        (Ok(()), Some(reader)) => return Ok(Ok(Found { contract, reader })),
        (Err(stop), reader) => {
            opened.extend(reader);
            stop
        }
        (Ok(()), None) => Stop::Refused(Refusal::NoAnswer),
    };
    // Each one is retired even after another's retirement failed.
    for mut reader in opened {
        if let Err(error) = reader.retire(None).await {
            result = Stop::Unconfirmed(error);
        }
    }
    match result {
        Stop::Refused(refusal) => Ok(Err(refusal)),
        Stop::Unconfirmed(error) => Err(error),
    }
}

enum Stop {
    Refused(Refusal),
    Unconfirmed(io::Error),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Refused(error.into())
    }
}

/// Opens every candidate, or only the one `chosen` before, then asks each in
/// turn. A candidate leaves `opened` when it answers first (`answered`) or
/// once it is retired.
#[allow(clippy::too_many_arguments)] // The two out slots survive an early end.
async fn select<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    candidates: &Arc<Candidates>,
    chosen: Option<&Choice>,
    authorize: Authorize<'_, A>,
    admission: A,
    limit: Limit<'_>,
    opened: &mut VecDeque<Reader<Probe<'s, S>, A>>,
    answered: &mut Option<Reader<Probe<'s, S>, A>>,
) -> Result<(), Stop> {
    for (index, hint) in candidates.hints.iter().enumerate() {
        if chosen.is_some_and(|chosen| !chosen.path.eq_ignore_ascii_case(&hint.path)) {
            continue;
        }
        limit.check()?;
        verify_admission(&mut *authorize, admission)?;
        // Managed skips a collection it cannot open.
        let Ok(port) = source.open(&hint.path) else {
            continue;
        };
        let mut reader = Reader::new(
            Probe {
                source,
                candidates: Arc::clone(candidates),
                index,
                descriptor: None,
                selectors: None,
                scan: Duration::ZERO,
                port,
            },
            admission,
        );
        let described = source.describe(&reader.port.port);
        match described {
            Ok(descriptor) if chosen.is_some_and(|chosen| chosen.descriptor != descriptor) => {
                close(reader).await?;
                return Err(Refusal::Replaced.into());
            }
            Ok(descriptor) if candidates.admits(descriptor) => {
                reader.port.descriptor = Some(descriptor);
                opened.push_back(reader);
            }
            Ok(_) => close(reader).await?,
            // Managed's failed identity read ends its discovery too.
            Err(_) => {
                opened.push_back(reader);
                return Err(Refusal::Unreadable.into());
            }
        }
    }

    let mut several = false;
    while let Some(reader) = opened.front_mut() {
        let coherent = ask(reader, chosen.is_some(), &mut *authorize, limit).await?;
        let reader = opened.pop_front().expect("the candidate just asked");
        if coherent && answered.is_none() {
            *answered = Some(reader);
        } else {
            several |= coherent;
            close(reader).await?;
        }
    }
    // The caller's own end is not a candidate's silence.
    limit.check()?;
    let Some(reader) = answered.as_mut().filter(|_| !several) else {
        // Nor is it one when a change ended the last candidate's exchange.
        verify_admission(authorize, admission)?;
        candidates.unchanged(source, limit.cancelled)?;
        return Err(if several {
            Refusal::SeveralAnswers
        } else {
            Refusal::NoAnswer
        }
        .into());
    };
    // The other candidates' probes took time since this one's last check.
    let mut attempt = Attempt {
        reader,
        completed: false,
    };
    attempt.checkpoint(authorize, admission, limit)?;
    attempt.completed = true;
    Ok(())
}

async fn close<P: Port, A: ObservationProof>(mut reader: Reader<P, A>) -> Result<(), Stop> {
    reader.retire(None).await.map_err(Stop::Unconfirmed)
}

/// Whether this candidate answers both selector getters coherently. A
/// candidate that does not is sealed. A refusal ends the whole discovery:
/// after a lost check, silence would not show that the candidate is another
/// collection.
async fn ask<S: ProbeSource, A: ObservationProof>(
    reader: &mut Reader<Probe<'_, S>, A>,
    session: bool,
    authorize: Authorize<'_, A>,
    limit: Limit<'_>,
) -> Result<bool, Refusal> {
    let admission = reader.admission;
    let mut attempt = Attempt {
        reader,
        completed: false,
    };
    let answered = attempt
        .ask_selectors(session, authorize, admission, limit)
        .await?;
    attempt.completed = answered;
    Ok(answered)
}

impl<S: ProbeSource, A: ObservationProof> Attempt<'_, Probe<'_, S>, A> {
    async fn ask_selectors(
        &mut self,
        session: bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<bool, Refusal> {
        self.checkpoint(authorize, admission, limit)?;
        let wire = &self.reader.port.candidates.contract.wire;
        let pool = self.reader.port.transactions();
        let transactions = if session {
            pool.reserve_session_pair(wire.last_transaction)
        } else {
            pool.reserve_probe_pair(wire.last_transaction)
        }
        .ok_or(Refusal::Exhausted)?;
        self.reader.held.extend(transactions);
        let mut coherent = true;
        let mut replies = Vec::with_capacity(2);
        for (transaction, channel) in transactions
            .into_iter()
            .zip([ThermalChannel::First, ThermalChannel::Second])
        {
            let query = ThermalSelectorQuery::new(
                transaction,
                wire.query_profiles.selector,
                wire.query_profiles.selector_echo,
                channel,
            );
            let reply = self
                .ask_getter(
                    query.request().encode(),
                    |reply| query.decode(reply).ok(),
                    session,
                    &mut *authorize,
                    admission,
                    limit,
                )
                .await?;
            let Some(reply) = reply else {
                return Ok(false);
            };
            // Managed sends both getters before it judges either selector.
            coherent &= query.accepts(reply);
            replies.push(reply);
        }
        if coherent {
            self.reader.port.selectors = replies.try_into().ok();
        }
        Ok(coherent)
    }

    /// One getter and what `decode` reads in its reply, or `None` when the
    /// collection gave no reply it accepts within managed's own limit. Call it
    /// after a checkpoint; it ends with the check that the next getter needs.
    async fn ask_getter<T>(
        &mut self,
        request: [u8; REPORT_LENGTH],
        decode: impl FnOnce(&[u8]) -> Option<T>,
        session: bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<Option<T>, Refusal> {
        // A getter the caller has no time for would cost its ID. A discovery
        // scans in the exchange and after it. A session still needs the scan
        // that ends it.
        let scans = if session { 1 } else { 2 };
        let time = EXCHANGE.saturating_add(self.reader.port.scan.saturating_mul(scans));
        if limit.deadline.saturating_duration_since(Instant::now()) < time {
            return Err(Refusal::TimedOut);
        }
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(&request);
        let reply = self
            .getter_reply(frame, session, &mut *authorize, admission, limit)
            .await;
        let terminal = matches!(&reply, Ok(Some((length, reply)))
            if transactions::terminal_reply(&frame, *length, reply).is_some());
        if !terminal {
            let candidates = &self.reader.port.candidates;
            candidates.unanswered.store(true, Ordering::Relaxed);
        }
        let reply = reply?.and_then(|(length, reply)| {
            report_id_zero_reply(length, &reply)?;
            decode(&reply[1..])
        });
        if reply.is_some() {
            self.check(session, authorize, admission, limit)?;
        }
        Ok(reply)
    }

    /// Whatever Windows returned for the getter in `frame`, or `None` without a
    /// reply in time.
    async fn getter_reply(
        &mut self,
        frame: Frame,
        session: bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<Option<(usize, Frame)>, Refusal> {
        let mut exchange = Limit {
            deadline: limit.deadline.min(Instant::now() + EXCHANGE_TIMEOUT),
            ..limit
        };
        let sent = self.transfer(Transfer::SendGetter(frame), exchange).await;
        if sent.is_err() {
            return Ok(None);
        }
        // Nothing of this host's has run in the exchange yet, so its end
        // in the settle is the candidate's, as in managed.
        if exchange.wait(SETTLE).await.is_err() {
            return Ok(None);
        }
        // The check is this host's time, not the candidate's: the reply keeps
        // the whole of managed's limit, within the caller's.
        let check = Instant::now();
        self.check(session, authorize, admission, limit)?;
        exchange.deadline = limit.deadline.min(exchange.deadline + check.elapsed());
        Ok(self.transfer(Transfer::ReceiveReply, exchange).await.ok())
    }

    /// The check beside each getter. A discovery scans the candidates every
    /// time, since a change could hide a second answer. A session has one open
    /// handle, which names the same collection until it is closed. It checks
    /// the admission and that handle, and scans before its first getter, after
    /// the selectors and after the levels (`checkpoint`). So it publishes
    /// nothing after the candidates changed.
    fn check(
        &mut self,
        session: bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> io::Result<()> {
        if !session {
            return self.checkpoint(authorize, admission, limit);
        }
        limit.check()?;
        verify_admission(authorize, admission)?;
        self.reader.port.same_handle()
    }
}

#[cfg(test)]
impl<S: ProbeSource, A: ObservationProof> Found<'_, S, A> {
    pub(super) fn submit_for_tests(
        &mut self,
        transfer: Transfer,
        limit: Limit<'_>,
    ) -> io::Result<()> {
        self.reader.port.submit(transfer, limit)
    }

    pub(super) fn forget_answer_for_tests(&mut self) {
        self.reader.port.selectors = None;
    }
}
