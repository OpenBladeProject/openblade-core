//! One subscription's hook ownership (managed `RazerSnapTapHookSession`): it
//! owns only the exact records it added for its purpose, and never restores
//! a table snapshot or retries an uncertain write.
//!
//! RzCommon keeps hooks in one global table while subscriptions belong to
//! file objects, and closing a file does not clear the table. So `start`
//! adds and reads back each record under the shared mutation gate, records
//! it as owned, then enables the subscription; `stop` only closes the file.
//! The caller recovers a process failure independently: a separately opened
//! guardian clears the owned records after the close.
use super::protocol::{self, HookRecord, MAXIMUM_HOOKS, Purpose};
use super::transport::{Error, Fault, Io, Transport};

/// The hook table as the session uses it (managed
/// `IRazerSnapTapHookTransport` without `ClearHook`).
pub trait HookTable {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error>;
    fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error>;
    fn enable(&mut self) -> Result<(), Error>;
    fn close_subscription(&mut self) -> Result<(), Error>;
}

impl<I: Io> HookTable for Transport<I> {
    fn read_hooks(&mut self) -> Result<Vec<HookRecord>, Error> {
        Transport::read_hooks(self)
    }

    fn set_hook(&mut self, record: &HookRecord) -> Result<(), Error> {
        Transport::set_hook(self, record)
    }

    fn enable(&mut self) -> Result<(), Error> {
        Transport::enable(self)
    }

    fn close_subscription(&mut self) -> Result<(), Error> {
        Transport::close_subscription(self)
    }
}

/// The durable ownership record could not be written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordFailed;

/// The session's callbacks. `report_stage` is diagnostics only and runs
/// inside the mutation sequence; `should_stop` leaves setup between hooks.
pub trait Observer {
    /// Gets every owned record after each confirmed hook. A failure ends
    /// setup before the next submission and the enable, as one that may have
    /// submitted: the confirmed hook is owned but possibly unrecorded.
    fn record_ownership(&mut self, _owned: &[HookRecord]) -> Result<(), RecordFailed> {
        Ok(())
    }
    fn report_stage(&mut self, _stage: &'static str) {}
    fn should_stop(&mut self) -> bool {
        false
    }
}

/// Managed `RazerSnapTapHookSessionState`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Created,
    Starting,
    Active,
    Stopping,
    Stopped,
    Faulted,
}

/// Why setup or the close failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    Transport(Error),
    /// The shared mutation gate could not be entered.
    Gate,
    /// The baseline already holds a keyboard-feature hook, which a new
    /// subscriber cannot adopt.
    Preexisting,
    /// The table has no room for the purpose within the enumeration bound.
    NoRoom,
    /// An enumeration over the bound.
    TooManyHooks,
    /// The purpose's records do not match this session's ownership.
    OwnershipMismatch,
    /// A record outside the purpose changed during setup.
    UnrelatedChanged,
    /// `should_stop` asked to leave before a submission.
    StopRequested,
    /// `record_ownership` failed after a confirmed hook.
    OwnershipRecord,
}

/// Managed `Failure` with `FailureMayHaveSubmitted`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Failure {
    pub stage: &'static str,
    pub reason: &'static str,
    pub cause: Cause,
    pub may_have_submitted: bool,
    /// The failure a later close failure follows.
    pub previous: Option<Box<Failure>>,
}

pub struct HookSession {
    purpose: Purpose,
    state: State,
    baseline: Vec<HookRecord>,
    owned: Vec<HookRecord>,
    failure: Option<Failure>,
    deferred: bool,
    close_attempted: bool,
    closed: bool,
    mutation_pending: bool,
    stage: &'static str,
    reason: &'static str,
}

impl HookSession {
    pub fn new(purpose: Purpose) -> Self {
        Self {
            purpose,
            state: State::Created,
            baseline: Vec::new(),
            owned: Vec::new(),
            failure: None,
            deferred: false,
            close_attempted: false,
            closed: false,
            mutation_pending: false,
            stage: "BaselineRead",
            reason: "DriverRequestFailed",
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    /// Managed `SubscriptionDeferred`: the check refused before submission,
    /// with the owned records recorded and the subscription never enabled,
    /// so the guardian can reconcile and rearm.
    pub fn subscription_deferred(&self) -> bool {
        self.deferred
    }

    pub fn subscription_closed(&self) -> bool {
        self.closed
    }

    pub fn baseline(&self) -> &[HookRecord] {
        &self.baseline
    }

    pub fn owned(&self) -> &[HookRecord] {
        &self.owned
    }

    /// Managed `Start`: once, from `Created`, under the shared mutation
    /// gate `enter` holds until setup ends. Active means the enable request
    /// completed; RzCommon offers no readback of the subscription flag.
    pub fn start<T: HookTable, G>(
        &mut self,
        table: &mut T,
        enter: impl FnOnce() -> Result<G, ()>,
        observer: &mut impl Observer,
    ) -> bool {
        match self.state {
            State::Active => return true,
            State::Created => {}
            _ => return false,
        }
        self.state = State::Starting;
        let result = enter().map_err(|()| Cause::Gate).and_then(|gate| {
            let result = self.set_up(table, observer);
            drop(gate);
            result
        });
        match result {
            Ok(()) => {
                self.state = State::Active;
                true
            }
            Err(cause) => self.fail(cause),
        }
    }

    fn set_up<T: HookTable>(
        &mut self,
        table: &mut T,
        observer: &mut impl Observer,
    ) -> Result<(), Cause> {
        self.set_stage(observer, "BaselineRead", "DriverRequestFailed");
        self.baseline = read(table)?;
        self.set_stage(observer, "BaselineValidation", "HookValidationFailed");
        if self.baseline.iter().any(|record| {
            protocol::decode_hook(record).is_some_and(|hook| hook.is_purpose(Purpose::Combined))
        }) {
            return Err(Cause::Preexisting);
        }
        self.verify(&self.baseline, &[])?;
        if self.baseline.len() > MAXIMUM_HOOKS - self.purpose.scan_codes().len() {
            return Err(Cause::NoRoom);
        }
        for &scan in self.purpose.scan_codes() {
            let Some(hook) = protocol::encode_hook(scan, self.purpose) else {
                unreachable!("every purpose scan code encodes");
            };
            self.set_stage(observer, "HookMutation", "SetHookFailed");
            if observer.should_stop() {
                return Err(Cause::StopRequested);
            }
            self.mutation_pending = true;
            table.set_hook(&hook).map_err(Cause::Transport)?;
            self.set_stage(observer, "HookReadback", "HookReadbackFailed");
            let mut expected = self.owned.clone();
            expected.push(hook);
            self.verify(&read(table)?, &expected)?;
            self.owned = expected;
            observer.report_stage("OwnershipRecord");
            observer
                .record_ownership(&self.owned)
                .map_err(|RecordFailed| Cause::OwnershipRecord)?;
            self.mutation_pending = false;
        }
        self.mutation_pending = true;
        self.set_stage(observer, "Subscription", "EnableFailed");
        table.enable().map_err(Cause::Transport)?;
        self.set_stage(observer, "SubscriptionReadback", "HookReadbackFailed");
        self.verify(&read(table)?, &self.owned)?;
        self.mutation_pending = false;
        Ok(())
    }

    /// Managed `Stop`: closes the subscription once, never disabling the
    /// hook flag. A faulted session closes too and stays faulted.
    pub fn stop<T: HookTable>(&mut self, table: &mut T) -> bool {
        if self.state == State::Stopped {
            return true;
        }
        if self.close_attempted {
            return false;
        }
        let faulted = self.state == State::Faulted;
        if !faulted && !matches!(self.state, State::Active | State::Created) {
            return false;
        }
        if !faulted {
            self.state = State::Stopping;
        }
        self.close_attempted = true;
        self.stage = "SubscriptionClose";
        self.reason = "CloseFailed";
        match table.close_subscription() {
            Ok(()) => {
                self.closed = true;
                if faulted {
                    return false;
                }
                self.state = State::Stopped;
                true
            }
            Err(error) if faulted => {
                let previous = self.failure.take().map(Box::new);
                self.failure = Some(Failure {
                    stage: self.stage,
                    reason: self.reason,
                    cause: Cause::Transport(error),
                    may_have_submitted: previous
                        .as_ref()
                        .is_some_and(|failure| failure.may_have_submitted),
                    previous,
                });
                false
            }
            Err(error) => self.fail(Cause::Transport(error)),
        }
    }

    /// Managed `VerifyOwnedHooks`: the purpose's records are exactly
    /// `expected`, and every other record is the baseline's.
    fn verify(&self, actual: &[HookRecord], expected: &[HookRecord]) -> Result<(), Cause> {
        let (owned, mut unrelated): (Vec<&HookRecord>, Vec<&HookRecord>) =
            actual.iter().partition(|record| {
                protocol::decode_hook(record.as_slice())
                    .is_some_and(|hook| hook.is_purpose(self.purpose))
            });
        if owned.len() != expected.len()
            || expected.iter().any(|record| {
                owned
                    .iter()
                    .filter(|candidate| **candidate == record)
                    .count()
                    != 1
            })
        {
            return Err(Cause::OwnershipMismatch);
        }
        for record in &self.baseline {
            let index = unrelated
                .iter()
                .position(|candidate| *candidate == record)
                .ok_or(Cause::UnrelatedChanged)?;
            unrelated.remove(index);
        }
        if unrelated.is_empty() {
            Ok(())
        } else {
            Err(Cause::UnrelatedChanged)
        }
    }

    fn set_stage(
        &mut self,
        observer: &mut impl Observer,
        stage: &'static str,
        reason: &'static str,
    ) {
        self.stage = stage;
        self.reason = reason;
        observer.report_stage(stage);
    }

    fn fail(&mut self, cause: Cause) -> bool {
        self.deferred = matches!(
            cause,
            Cause::StopRequested | Cause::Transport(Error::Io(Fault::Deferred))
        );
        self.failure = Some(Failure {
            stage: self.stage,
            reason: self.reason,
            cause,
            may_have_submitted: self.mutation_pending && !self.deferred,
            previous: None,
        });
        self.state = State::Faulted;
        false
    }
}

/// Managed `ReadSnapshot`: within the enumeration bound.
fn read<T: HookTable>(table: &mut T) -> Result<Vec<HookRecord>, Cause> {
    let records = table.read_hooks().map_err(Cause::Transport)?;
    if records.len() > MAXIMUM_HOOKS {
        return Err(Cause::TooManyHooks);
    }
    Ok(records)
}
