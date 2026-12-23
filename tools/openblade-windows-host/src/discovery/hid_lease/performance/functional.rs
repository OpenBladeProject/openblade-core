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
//! **What it sends.** The two getters of `openblade_protocol::thermal_selector`
//! with the profile byte of the exact model's row, and nothing else: `Probe`
//! refuses every other report, a setter included.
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
//! **What it grants.** A `Found` collection is evidence and an open handle. No
//! worker, Service status, capability or writer reads it, and
//! `model::served::NATIVE_SERVED` does not change with it.
use super::*;
use crate::discovery::{CandidateHint, DiscoverySource, Inventory, Model, ScanState, scan};
use openblade_domain::model::{self, ControlCollection, ModelContract};
use openblade_protocol::thermal_selector::{ThermalChannel, ThermalSelectorQuery};
use std::{collections::VecDeque, rc::Rc};

/// Managed `ExchangeTimeout`: from one getter's submission to its reply.
pub(super) const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(3);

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
    /// The caller's time ended, or this host's own checks used up an exchange
    /// before its reply was requested. A candidate's own timeout is only
    /// `NoAnswer`.
    TimedOut,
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
struct Candidates {
    contract: &'static ModelContract,
    device: (u16, u16),
    hints: Vec<CandidateHint>,
}

impl Candidates {
    fn fresh(source: &impl DiscoverySource, cancelled: &AtomicBool) -> Result<Self, Refusal> {
        // The host first: nothing is scanned for another product.
        let inventory: Inventory<'static> = Inventory::load().map_err(|_| Refusal::Host)?;
        let host = source.read_host(cancelled).map_err(|error| {
            if error.kind() == io::ErrorKind::Interrupted {
                Refusal::Canceled
            } else {
                Refusal::Host
            }
        })?;
        let (_, models) = host.resolve(&inventory);
        let functional = |row: &Model<'_>| {
            let device = row.device_id()?;
            let contract = model::find(row.model_number, device.1)?;
            (contract.control == ControlCollection::FunctionalProbe).then_some((contract, device))
        };
        if !models.rows.iter().any(|row| functional(row).is_some()) {
            return Err(Refusal::Host);
        }
        let scan = scan(source, &inventory, cancelled).map_err(|error| {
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

/// One opened candidate. It carries the 0D/82 getter and no other report.
struct Probe<'s, S: ProbeSource> {
    source: &'s S,
    candidates: Rc<Candidates>,
    /// Pinned from the opened handle. `None` leaves nothing to verify, so
    /// nothing is sent.
    descriptor: Option<Descriptor>,
    port: S::Port,
}

impl<S: ProbeSource> Port for Probe<'_, S> {
    fn transactions(&self) -> &Transactions {
        self.port.transactions()
    }

    /// The handle still shows its pinned descriptor, and the candidates are
    /// unchanged.
    fn verify(&mut self, limit: Limit<'_>) -> io::Result<()> {
        if Some(self.source.describe(&self.port)?) != self.descriptor {
            return Err(blocked("opened HID candidate metadata changed"));
        }
        self.candidates.unchanged(self.source, limit.cancelled)
    }

    fn submit(&mut self, transfer: Transfer, limit: Limit<'_>) -> io::Result<()> {
        let admitted = match &transfer {
            // Report ID, then the envelope with its class at 6 and command at 7.
            Transfer::SendGetter(frame) => (frame[7], frame[8]) == (CLASS, GET_THERMAL),
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(_) => false,
            Transfer::ReceiveReply => true,
        };
        if !admitted {
            return Err(blocked("a functional probe sends the 0D/82 getter only"));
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

    /// Closes the collection. An error leaves its retirement unconfirmed.
    pub(super) async fn retire(mut self) -> io::Result<()> {
        self.reader.retire(None).await
    }
}

/// Finds the control collection of the exact host. Call it on the owned
/// firmware thread under the process-wide `OCCUPIED` guard, and run it to
/// completion: a dropped discovery leaves its handles open, as a dropped
/// `Found` does.
///
/// An error means that a candidate's retirement is unconfirmed, so the caller
/// must keep that guard, as for every other firmware job. Every candidate that
/// is not chosen was retired in every other case.
pub(super) async fn discover<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    authorize: Authorize<'_, A>,
    admission: A,
    limit: Limit<'_>,
) -> io::Result<Result<Found<'s, S, A>, Refusal>> {
    let mut opened = VecDeque::new();
    let mut chosen = None;
    let result = select(
        source,
        authorize,
        admission,
        limit,
        &mut opened,
        &mut chosen,
    )
    .await;
    let mut result = match (result, chosen.take()) {
        (Ok(contract), Some(reader)) => return Ok(Ok(Found { contract, reader })),
        (Err(stop), reader) => {
            opened.extend(reader);
            stop
        }
        (Ok(_), None) => Stop::Refused(Refusal::NoAnswer),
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

/// Opens every candidate, then asks each in turn. A candidate leaves `opened`
/// when it answers first (`chosen`) or once it is retired.
async fn select<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    authorize: Authorize<'_, A>,
    admission: A,
    limit: Limit<'_>,
    opened: &mut VecDeque<Reader<Probe<'s, S>, A>>,
    chosen: &mut Option<Reader<Probe<'s, S>, A>>,
) -> Result<&'static ModelContract, Stop> {
    limit.check()?;
    verify_admission(&mut *authorize, admission)?;
    let candidates = Rc::new(Candidates::fresh(source, limit.cancelled)?);
    for hint in &candidates.hints {
        limit.check()?;
        verify_admission(&mut *authorize, admission)?;
        // Managed skips a collection it cannot open.
        let Ok(port) = source.open(&hint.path) else {
            continue;
        };
        let mut reader = Reader::new(
            Probe {
                source,
                candidates: Rc::clone(&candidates),
                descriptor: None,
                port,
            },
            admission,
        );
        let described = source.describe(&reader.port.port);
        match described {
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
        let answered = ask(reader, candidates.contract, &mut *authorize, limit).await?;
        let reader = opened.pop_front().expect("the candidate just asked");
        if answered && chosen.is_none() {
            *chosen = Some(reader);
        } else {
            several |= answered;
            close(reader).await?;
        }
    }
    // The caller's own end is not a candidate's silence.
    limit.check()?;
    let Some(reader) = chosen.as_mut().filter(|_| !several) else {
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
    Ok(candidates.contract)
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
    contract: &ModelContract,
    authorize: Authorize<'_, A>,
    limit: Limit<'_>,
) -> Result<bool, Refusal> {
    let admission = reader.admission;
    let mut attempt = Attempt {
        reader,
        completed: false,
    };
    let answered = attempt
        .ask_selectors(contract, authorize, admission, limit)
        .await?;
    attempt.completed = answered;
    Ok(answered)
}

impl<S: ProbeSource, A: ObservationProof> Attempt<'_, Probe<'_, S>, A> {
    async fn ask_selectors(
        &mut self,
        contract: &ModelContract,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<bool, Refusal> {
        self.checkpoint(authorize, admission, limit)?;
        let wire = &contract.wire;
        let transactions = self
            .reader
            .port
            .transactions()
            .reserve_probe_pair(wire.last_transaction)
            .ok_or(Refusal::Exhausted)?;
        self.reader.held.extend(transactions);
        let mut coherent = true;
        for (transaction, channel) in transactions
            .into_iter()
            .zip([ThermalChannel::First, ThermalChannel::Second])
        {
            let now = Instant::now();
            // A getter the caller has no time for would cost its ID.
            if limit.deadline.saturating_duration_since(now) < EXCHANGE {
                return Err(Refusal::TimedOut);
            }
            let exchange = Limit {
                deadline: limit.deadline.min(now + EXCHANGE_TIMEOUT),
                ..limit
            };
            let query = ThermalSelectorQuery::new(
                transaction,
                wire.query_profiles.selector,
                wire.query_profiles.selector_echo,
                channel,
            );
            let mut frame = [0; FRAME_LENGTH];
            frame[1..].copy_from_slice(&query.request().encode());
            let sent = self.transfer(Transfer::SendGetter(frame), exchange).await;
            if sent.is_err() {
                return Ok(false);
            }
            // The candidate accepted the getter, so an exchange that ends
            // before its reply was requested is no silence of its own: the
            // checkpoint's scan ran into it. That refuses the discovery. A
            // late request would pass managed's limit, and a skipped one
            // could hide a second answer.
            exchange.wait(SETTLE).await?;
            self.checkpoint(authorize, admission, limit)?;
            exchange.check()?;
            let Ok((length, frame)) = self.transfer(Transfer::ReceiveReply, exchange).await else {
                return Ok(false);
            };
            let reply =
                report_id_zero_reply(length, &frame).and_then(|_| query.decode(&frame[1..]).ok());
            let Some(reply) = reply else {
                return Ok(false);
            };
            // Managed sends both getters before it judges either selector.
            coherent &= query.accepts(reply);
            self.checkpoint(authorize, admission, limit)?;
        }
        Ok(coherent)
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
}
