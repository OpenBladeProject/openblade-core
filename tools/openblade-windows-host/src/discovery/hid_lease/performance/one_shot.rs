//! The one-shot laptop-control write recipe a mutation Reader runs for
//! `applyOneShotLaptopControl` (`apply_one_shot`), and its read-only
//! reconciliation of pending controls: managed `LaptopControlExecutor`'s
//! submission, readback and `ReconcileAsync` reads, on the same serialized
//! native Reader custody as every other recipe. The setters exist only with
//! `service-one-shot-laptop-controls-v1`; the host's guard tests fail when
//! another setter user or a new report construction appears.
use super::*;
use openblade_protocol::laptop_control::{
    LaptopControlQuery, LaptopControlSet, ProtocolValidationFailure, Readable, Setting,
};
use std::sync::Mutex;

/// How far one write job got (`OneShotJob::step`). The runtime reads the
/// last step after the job, so a job that stops at any point, cancellation
/// included, leaves the step that says what may have reached the firmware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OneShotStep {
    /// Nothing was recorded or sent: the job never ran on a bound, admitted
    /// device, or its first checkpoint refused (managed's first
    /// `writeAllowed`).
    Pending,
    /// The checkpoint admitted the write, but the pending record could not
    /// be saved, so the setter was not sent.
    Unrecorded,
    /// The pending record was saved, but the setter was not submitted
    /// (managed `KnownNotApplied`): its checkpoint refused (managed's second
    /// `writeAllowed`).
    Claimed,
    /// The setter's correlated reply was a terminal rejection (FAILED or
    /// NOT_SUPPORTED): managed maps that status to `KnownNotApplied`.
    Rejected,
    /// The setter may have been submitted and no correlated reply was read.
    Submitted,
    /// A correlated success acknowledged a payload other than the fixture's
    /// expected one (managed: indeterminate, the payload did not match).
    Misacknowledged,
    /// The exact acknowledgement was read. The readback, if the control has
    /// one, was not confirmed.
    Acknowledged,
    /// The exact acknowledgement was read, and the independent readback read
    /// this value.
    Read(Setting),
}

/// The pending record's save (`OneShotJob::write`): an error means the
/// record was not saved and the setter must not be sent.
type Claim = Box<dyn Fn() -> io::Result<()> + Send + Sync>;

enum Kind {
    Write { setting: Setting, claim: Claim },
    Read(Vec<Readable>),
}

/// One job, carried by its permit (`mutation::Permit::one_shot`).
pub(crate) struct OneShotJob {
    kind: Kind,
    step: Mutex<OneShotStep>,
    readings: Mutex<Vec<Setting>>,
}

impl OneShotJob {
    /// A write of `setting`: a checkpoint, `claim`, which saves the pending
    /// record durably, a checkpoint immediately before the setter, the
    /// setter and its exact acknowledgement, then, for a readable control,
    /// a checkpoint and the independent readback.
    pub(crate) fn write(
        setting: Setting,
        claim: impl Fn() -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            kind: Kind::Write {
                setting,
                claim: Box::new(claim),
            },
            step: Mutex::new(OneShotStep::Pending),
            readings: Mutex::default(),
        }
    }

    /// A read-only job of `readables`, each under its own checkpoint. It
    /// sends no setter.
    pub(crate) fn read(readables: Vec<Readable>) -> Self {
        Self {
            kind: Kind::Read(readables),
            step: Mutex::new(OneShotStep::Pending),
            readings: Mutex::default(),
        }
    }

    /// The last step a write job reached. A poisoned record is the most
    /// conservative step: the setter may have been submitted.
    pub(crate) fn step(&self) -> OneShotStep {
        self.step
            .lock()
            .map_or(OneShotStep::Submitted, |step| *step)
    }

    /// What a read job confirmed, in the order it read them.
    pub(crate) fn readings(&self) -> Vec<Setting> {
        self.readings
            .lock()
            .map(|readings| readings.clone())
            .unwrap_or_default()
    }

    fn record(&self, step: OneShotStep) {
        if let Ok(mut current) = self.step.lock() {
            *current = step;
        }
    }

    fn confirm(&self, setting: Setting) {
        if let Ok(mut readings) = self.readings.lock() {
            readings.push(setting);
        }
    }
}

impl<P: Port, A: ObservationProof> Attempt<'_, P, A> {
    /// One getter exchange with an already reserved `transaction`, after the
    /// caller's own checkpoint.
    async fn query_one_shot(
        &mut self,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
        transaction: u8,
        readable: Readable,
    ) -> Option<Setting> {
        let query = LaptopControlQuery::new(transaction, readable);
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(&query.request().encode());
        self.transfer(Transfer::SendGetter(frame), limit)
            .await
            .ok()?;
        limit.wait(SETTLE).await.ok()?;
        self.checkpoint(authorize, admission, limit).ok()?;
        let (length, reply) = self.transfer(Transfer::ReceiveReply, limit).await.ok()?;
        if !matches!(length, REPORT_LENGTH | FRAME_LENGTH) || reply[0] != 0 {
            return None;
        }
        let value = query.decode(&reply[1..]).ok()?;
        self.checkpoint(authorize, admission, limit).ok()?;
        Some(value)
    }
}

impl<P: Port> Reader<P, ReadAdmission> {
    /// The recipe (`OneShotJob`). Every ID it may send is reserved before the
    /// first send, so exhaustion strands no setter.
    pub(super) async fn apply_one_shot(
        &mut self,
        permit: &dyn mutation::Permit,
        job: &OneShotJob,
        limit: Limit<'_>,
    ) {
        match &job.kind {
            Kind::Write { setting, claim } => {
                let _ = self
                    .run_one_shot_write(permit, job, *setting, claim, limit)
                    .await;
            }
            Kind::Read(readables) => {
                let _ = self.run_one_shot_read(permit, job, readables, limit).await;
            }
        }
    }

    async fn run_one_shot_write(
        &mut self,
        permit: &dyn mutation::Permit,
        job: &OneShotJob,
        setting: Setting,
        claim: &Claim,
        limit: Limit<'_>,
    ) -> Option<()> {
        let mut authorize = || permit.authorize();
        let [set_id, readback_id] = self.reserve_pair()?;
        let admission = self.admission;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        // Managed's first `writeAllowed`, before the record is saved.
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        if claim().is_err() {
            job.record(OneShotStep::Unrecorded);
            return None;
        }
        job.record(OneShotStep::Claimed);
        let set = LaptopControlSet::new(set_id, setting);
        let mut frame = [0; FRAME_LENGTH];
        frame[1..].copy_from_slice(&set.request().encode());
        // Managed's second `writeAllowed`, immediately before submission.
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        // From the call that may submit it, the setter counts as possibly
        // submitted until a correlated reply is read.
        job.record(OneShotStep::Submitted);
        attempt
            .transfer(Transfer::SendMutation(frame), limit)
            .await
            .ok()?;
        limit.wait(SETTLE).await.ok()?;
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        let (length, reply) = attempt.transfer(Transfer::ReceiveReply, limit).await.ok()?;
        if !matches!(length, REPORT_LENGTH | FRAME_LENGTH) || reply[0] != 0 {
            return None;
        }
        if set.request().is_completed_rejection(&reply[1..]) {
            job.record(OneShotStep::Rejected);
            attempt.completed = true;
            return Some(());
        }
        match set.acknowledge(&reply[1..]) {
            Ok(()) => {}
            Err(ProtocolValidationFailure::PayloadValidator) => {
                job.record(OneShotStep::Misacknowledged);
                return None;
            }
            Err(_) => return None,
        }
        job.record(OneShotStep::Acknowledged);
        let Some(readable) = setting.readable() else {
            // The microphone indicator is write-only.
            attempt.completed = true;
            return Some(());
        };
        attempt.checkpoint(&mut authorize, admission, limit).ok()?;
        let value = attempt
            .query_one_shot(&mut authorize, admission, limit, readback_id, readable)
            .await?;
        job.record(OneShotStep::Read(value));
        attempt.completed = true;
        Some(())
    }

    async fn run_one_shot_read(
        &mut self,
        permit: &dyn mutation::Permit,
        job: &OneShotJob,
        readables: &[Readable],
        limit: Limit<'_>,
    ) -> Option<()> {
        let mut authorize = || permit.authorize();
        let mut ids = Vec::with_capacity(readables.len());
        for _ in readables {
            // IDs are reserved in pairs; the second of each is never sent.
            let [transaction, _] = self.reserve_pair()?;
            ids.push(transaction);
        }
        let admission = self.admission;
        let mut attempt = Attempt {
            reader: self,
            completed: false,
        };
        for (readable, transaction) in readables.iter().zip(ids) {
            attempt.checkpoint(&mut authorize, admission, limit).ok()?;
            let value = attempt
                .query_one_shot(&mut authorize, admission, limit, transaction, *readable)
                .await?;
            job.confirm(value);
        }
        attempt.completed = true;
        Some(())
    }
}
