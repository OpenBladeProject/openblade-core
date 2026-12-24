//! The read-only battery and laptop-control getters the observation job sends:
//! managed `ReadFullDeviceObservationAsync`'s 07/92 charge policy and 07/8F
//! temporary full charge (`ReadStateAsync`), then its 0F/98 startup animation,
//! 02/86 function-key primary and 00/88 gaming mode reads, in that order. The
//! codecs are the ones the write recipes read back with
//! (`openblade_protocol::{battery, laptop_control}`). No setter is built or
//! named here.
//!
//! They need no admission of their own: a Reader exists only for the exact
//! RZ09-0581 (`reviewed_selection`), whose getters these are. They follow
//! every other query of the job, so nothing else waits for them, and share one
//! budget ending `QUERY_RESERVE` before the job deadline. Each failure is
//! that getter's alone where it can be: a reply that ends the exchange without
//! a value leaves the Reader usable, as managed catches each read by itself.
//! An exchange that may still be answered seals the Reader like any other, and
//! the getters after it are not sent.
use super::*;
use openblade_protocol::{
    battery,
    laptop_control::{LaptopControlQuery, Readable, Setting},
};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

/// The group's own budget. Five answered exchanges take five settles; a
/// stalled one ends here rather than at the job deadline.
const QUERY_BUDGET: Duration = Duration::from_secs(1);

/// One getter of the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    BatteryPolicy,
    TemporaryFullCharge,
    StartupAnimation,
    FunctionKeyPrimary,
    GamingMode,
}

impl Control {
    /// Managed's read order.
    pub(crate) const ALL: [Self; 5] = [
        Self::BatteryPolicy,
        Self::TemporaryFullCharge,
        Self::StartupAnimation,
        Self::FunctionKeyPrimary,
        Self::GamingMode,
    ];

    /// This getter's bit in `ControlQueries::wanted` and `sent`.
    pub(crate) const fn bit(self) -> u8 {
        1 << self as u8
    }

    fn query(self, transaction: u8) -> Query {
        match self {
            Self::BatteryPolicy => Query::Policy(battery::policy_query(transaction)),
            Self::TemporaryFullCharge => Query::Temporary(battery::temporary_query(transaction)),
            Self::StartupAnimation => Query::Setting(LaptopControlQuery::new(
                transaction,
                Readable::StartupAnimation,
            )),
            Self::FunctionKeyPrimary => Query::Setting(LaptopControlQuery::new(
                transaction,
                Readable::FunctionKeyPrimary,
            )),
            Self::GamingMode => {
                Query::Setting(LaptopControlQuery::new(transaction, Readable::GamingMode))
            }
        }
    }
}

enum Query {
    Policy(RazerReport),
    Temporary(RazerReport),
    Setting(LaptopControlQuery),
}

impl Query {
    fn request(&self) -> &RazerReport {
        match self {
            Self::Policy(request) | Self::Temporary(request) => request,
            Self::Setting(query) => query.request(),
        }
    }

    fn decode(&self, reply: &[u8]) -> Option<ControlValue> {
        match self {
            Self::Policy(request) => battery::policy(request, reply)
                .ok()
                .map(ControlValue::BatteryPolicy),
            Self::Temporary(request) => battery::temporary(request, reply)
                .ok()
                .map(ControlValue::TemporaryFullCharge),
            Self::Setting(query) => query.decode(reply).ok().map(ControlValue::Setting),
        }
    }
}

/// What one getter read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlValue {
    /// The raw 07/92 byte, one of the reviewed policies.
    BatteryPolicy(u8),
    TemporaryFullCharge(bool),
    Setting(Setting),
}

/// What a job asks: the getters to send, and the ones it has started to send.
/// The worker marks a getter just before its SET, so one whose observation was
/// dropped after that SET, and whose result therefore never reaches the read
/// source, is still known to have gone out.
#[derive(Clone, Debug, Default)]
pub(crate) struct ControlQueries {
    wanted: u8,
    sent: Arc<AtomicU8>,
}

impl ControlQueries {
    pub(crate) fn new(wanted: u8) -> Self {
        Self {
            wanted,
            sent: Arc::default(),
        }
    }

    pub(crate) fn wants(&self, control: Control) -> bool {
        self.wanted & control.bit() != 0
    }

    pub(crate) fn sent(&self, control: Control) -> bool {
        self.sent.load(Ordering::Acquire) & control.bit() != 0
    }

    fn sending(&self, control: Control) {
        self.sent.fetch_or(control.bit(), Ordering::AcqRel);
    }

    /// Marks a getter as its SET would.
    #[cfg(test)]
    pub(crate) fn sent_for_tests(&self, control: Control) {
        self.sending(control);
    }
}

/// What one read job learned about one getter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ControlRead {
    /// Not sent: not asked, the Reader was already sealed, or a checkpoint,
    /// the ID pool or the budget stopped it before its SET.
    #[default]
    NotSent,
    /// Its SET went out, or may have, and its exchange did not complete. It
    /// sealed the Reader.
    Unconfirmed,
    /// The firmware answered it and gave no value this model's reviewed
    /// decoder accepts, such as a FAILED status.
    Refused,
    Confirmed(ControlValue),
}

/// Each getter's result, in `Control::ALL` order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlReads([ControlRead; Control::ALL.len()]);

impl ControlReads {
    pub(crate) fn of(&self, control: Control) -> ControlRead {
        self.0[control as usize]
    }

    fn set(&mut self, control: Control, read: ControlRead) {
        self.0[control as usize] = read;
    }

    /// A result per getter, for the read source's tests.
    #[cfg(test)]
    pub(crate) fn for_tests(reads: [ControlRead; Control::ALL.len()]) -> Self {
        Self(reads)
    }
}

impl<P: Port, A: ObservationProof> Reader<P, A> {
    /// Sends each wanted getter once, in order, within the group's budget.
    /// The first exchange that does not complete seals this Reader, and a
    /// getter whose exchange the remaining budget cannot cover is not sent.
    pub(super) async fn read_controls(
        &mut self,
        authorize: Authorize<'_, A>,
        limit: Limit<'_>,
        queries: &ControlQueries,
    ) -> ControlReads {
        let mut reads = ControlReads::default();
        let Some(deadline) = limit
            .deadline
            .checked_sub(QUERY_RESERVE)
            .map(|deadline| deadline.min(Instant::now() + QUERY_BUDGET))
        else {
            return reads;
        };
        let query = Limit { deadline, ..limit };
        let admission = self.admission;
        // IDs are reserved in pairs, each used for two getters.
        let mut spare = None;
        for control in Control::ALL {
            if !queries.wants(control) {
                continue;
            }
            if self.poisoned || !query.covers_exchange() {
                break;
            }
            let mut attempt = Attempt {
                reader: self,
                completed: false,
            };
            let read = attempt
                .query_control(authorize, admission, query, control, queries, &mut spare)
                .await;
            attempt.completed = read.is_some();
            // One stopped before its SET learned nothing.
            let unread = if queries.sent(control) {
                ControlRead::Unconfirmed
            } else {
                ControlRead::NotSent
            };
            reads.set(control, read.unwrap_or(unread));
        }
        reads
    }
}

impl Limit<'_> {
    fn covers_exchange(self) -> bool {
        self.deadline.saturating_duration_since(Instant::now()) >= EXCHANGE
    }
}

impl<P: Port, A: ObservationProof> Attempt<'_, P, A> {
    /// One getter's exchange: its value, `Refused` when a correlated terminal
    /// reply carried none, or `None` when the exchange did not complete.
    async fn query_control(
        &mut self,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
        control: Control,
        queries: &ControlQueries,
        spare: &mut Option<u8>,
    ) -> Option<ControlRead> {
        self.checkpoint(authorize, admission, limit).ok()?;
        let transaction = match spare.take() {
            Some(id) => id,
            None => {
                let [id, next] = self.reader.reserve_pair()?;
                *spare = Some(next);
                id
            }
        };
        // A slow entry checkpoint can spend the time the budget check found:
        // the SET then stays unsent and its ID free, rather than quarantined
        // by a timeout (as `mcu_version` checks).
        if !limit.covers_exchange() {
            return None;
        }
        let query = control.query(transaction);
        let mut request = [0; FRAME_LENGTH];
        request[1..].copy_from_slice(&query.request().encode());
        queries.sending(control);
        self.transfer(Transfer::SendGetter(request), limit)
            .await
            .ok()?;
        limit.wait(SETTLE).await.ok()?;
        self.checkpoint(authorize, admission, limit).ok()?;
        let (length, reply) = self.transfer(Transfer::ReceiveReply, limit).await.ok()?;
        transactions::terminal_reply(&request, length, &reply)?;
        let value = query.decode(&reply[1..]);
        self.checkpoint(authorize, admission, limit).ok()?;
        Some(value.map_or(ControlRead::Refused, ControlRead::Confirmed))
    }
}
