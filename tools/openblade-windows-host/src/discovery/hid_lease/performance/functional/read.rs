//! The ordinary read of a source-reviewed laptop, C#
//! `ExperimentalBladePort.QueryPerformanceFanStateAsync`: the preset and the
//! fan mode, and under Custom the stored levels and the maximum-fans bit.
//!
//! The two selector replies that identified the collection are the reading of
//! the preset and the fans, so an ordinary job sends no selector twice. Custom
//! adds the two 0D/87 getters, and one 07/8F getter on a model with maximum
//! fans. Everything else managed reads or infers stays unread: fan speeds and
//! targets, the battery, lighting and the optional metadata.
//!
//! A getter without a usable reply may have spent its transaction ID, so it
//! ends the attempt and pauses the next one (`kept`), wherever in the read it
//! was. A state the model does not define was answered, and does not. A getter
//! that the caller has no time for is not sent, so it costs nothing.
use super::{kept::find, *};
use crate::discovery::hid_lease::performance::worker::Job;
use openblade_domain::model::{
    observation::{ModelObservation, StoredLevels},
    thermal::{CustomLevels, Mode, PowerSource, Preset},
};
use openblade_protocol::{
    ProtocolValidationFailure, battery, custom_performance::CustomPerformanceComponent,
    thermal_selector::StoredLevelQuery,
};
use std::sync::{Mutex, PoisonError};

/// What a job is asked for on a laptop without a reviewed usage pair, and
/// where it puts the reading. The worker's own `Reading` stays the exact
/// RZ09-0581's, so no other caller can take a reviewed laptop for it.
#[derive(Clone)]
pub(crate) struct ReviewedQuery {
    /// Whether Windows runs on battery, read on the worker thread. One
    /// selector means another preset there.
    pub(crate) on_battery: fn() -> bool,
    reading: Arc<Mutex<Option<ModelObservation>>>,
    /// The kept collection's pause skipped the read.
    waited: Arc<AtomicBool>,
}

impl ReviewedQuery {
    pub(crate) fn new(on_battery: fn() -> bool) -> Self {
        Self {
            on_battery,
            reading: Arc::default(),
            waited: Arc::default(),
        }
    }

    /// What the job's read ended with. Only a reading and a pause matter to the
    /// caller.
    pub(in super::super) fn end(&self, read: Result<ModelObservation, Refusal>) {
        match read {
            Ok(observation) => self.publish(observation),
            Err(Refusal::Paused) => self.wait(),
            Err(_) => {}
        }
    }

    pub(crate) fn wait(&self) {
        self.waited.store(true, Ordering::Release);
    }

    /// Whether the job sent nothing because the pause after an earlier attempt
    /// still ran.
    pub(crate) fn waited(&self) -> bool {
        self.waited.load(Ordering::Acquire)
    }

    pub(crate) fn publish(&self, observation: ModelObservation) {
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner) = Some(observation);
    }

    /// The completed reading, once.
    pub(crate) fn take(&self) -> Option<ModelObservation> {
        self.reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl std::fmt::Debug for ReviewedQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewedQuery").finish_non_exhaustive()
    }
}

/// One whole job: it finds the collection, completes the ordinary read on it
/// and closes it again. Errors and custody are `discover`'s.
///
/// The read keeps the job's own limit, which a discovery may have outlasted.
/// The caller is gone then, so nothing more is sent.
pub(in super::super) async fn read<S: ProbeSource, A: ObservationProof>(
    source: &S,
    kept: &Kept,
    on_battery: fn() -> bool,
    authorize: Authorize<'_, A>,
    admission: A,
    job: &Job,
) -> io::Result<Result<ModelObservation, Refusal>> {
    let mut found = match find(source, kept, &mut *authorize, admission, job).await? {
        Ok(found) => found,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let limit = job.limit();
    let candidates = Arc::clone(&found.reader.port.candidates);
    let read = match limit.check() {
        Ok(()) => {
            let read = found
                .observe(on_battery, &mut *authorize, admission, limit)
                .await
                .map_err(|refusal| match limit.check() {
                    // The caller's own end is not the collection's silence.
                    Err(gone) if refusal == Refusal::NoAnswer => gone.into(),
                    _ => refusal,
                });
            match read {
                Ok(_) | Err(Refusal::Rejected) => kept.answered(&candidates),
                Err(refusal) => kept.ended(
                    candidates,
                    refusal,
                    Some(limit.deadline),
                    &mut *authorize,
                    admission,
                ),
            }
            read
        }
        Err(gone) => {
            kept.answered(&candidates);
            Err(gone.into())
        }
    };
    found.retire().await?;
    // A reading is good while its admission lasts.
    Ok(read.and_then(|observation| {
        verify_admission(authorize, admission)?;
        Ok(observation)
    }))
}

impl<S: ProbeSource, A: ObservationProof> Found<'_, S, A> {
    async fn observe(
        &mut self,
        on_battery: fn() -> bool,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<ModelObservation, Refusal> {
        let contract = self.contract;
        let [first, second] = self.reader.port.selectors.ok_or(Refusal::NoAnswer)?;
        // The adapter's class changes no reading.
        let power = if on_battery() {
            PowerSource::Battery
        } else {
            PowerSource::UnclassifiedExternal
        };
        let reading = contract
            .thermal
            .decode(first.state(), second.state(), power)
            .ok_or(Refusal::Rejected)?;
        let custom = if reading.mode == Mode::Preset(Preset::Custom) {
            let levels = contract.thermal.custom.ok_or(Refusal::Rejected)?;
            let mut attempt = Attempt {
                reader: &mut self.reader,
                completed: false,
            };
            let stored = attempt
                .read_stored_levels(levels, &mut *authorize, admission, limit)
                .await?;
            // The scan that the levels' own checks left out.
            attempt.checkpoint(authorize, admission, limit)?;
            attempt.completed = true;
            Some(stored)
        } else {
            None
        };
        Ok(ModelObservation {
            contract,
            reading,
            custom,
        })
    }
}

/// A reply this getter asked for, whose content the codec refuses, was still
/// answered. Any other failure is no answer.
fn answered<T>(decoded: Result<T, ProtocolValidationFailure>) -> Option<Option<T>> {
    match decoded {
        Ok(value) => Some(Some(value)),
        Err(ProtocolValidationFailure::PayloadValidator) => Some(None),
        Err(_) => None,
    }
}

impl<S: ProbeSource, A: ObservationProof> Attempt<'_, Probe<'_, S>, A> {
    /// Managed `ReadStoredCustomLevelsAsync`.
    async fn read_stored_levels(
        &mut self,
        levels: CustomLevels,
        authorize: Authorize<'_, A>,
        admission: A,
        limit: Limit<'_>,
    ) -> Result<StoredLevels, Refusal> {
        let profiles = &self.reader.port.candidates.contract.wire.query_profiles;
        let profile = profiles.custom_level.ok_or(Refusal::Rejected)?;
        let ids = self.reserve_session_pair()?;
        let mut stored = [0; 2];
        for ((id, component), level) in ids
            .into_iter()
            .zip([
                CustomPerformanceComponent::Cpu,
                CustomPerformanceComponent::Gpu,
            ])
            .zip(&mut stored)
        {
            let query = StoredLevelQuery::new(id, profile, profiles.selector_echo, component);
            *level = self
                .ask_getter(
                    query.request().encode(),
                    |reply| answered(query.decode(reply)),
                    true,
                    &mut *authorize,
                    admission,
                    limit,
                )
                .await?
                .ok_or(Refusal::NoAnswer)?
                .ok_or(Refusal::Rejected)?;
        }
        let [cpu, gpu] = stored;
        let offered = levels.offers_stored(cpu, gpu).ok_or(Refusal::Rejected)?;
        let maximum_fans = levels.maximum_fans && {
            // The pool issues pairs. The second one returns unsent.
            let [id, _] = self.reserve_session_pair()?;
            let query = battery::temporary_query(id);
            let flags = self
                .ask_getter(
                    query.encode(),
                    |reply| answered(battery::power_flags(&query, reply)),
                    true,
                    authorize,
                    admission,
                    limit,
                )
                .await?
                .ok_or(Refusal::NoAnswer)?
                .ok_or(Refusal::Rejected)?;
            flags & battery::MAXIMUM_FANS != 0
        };
        Ok(StoredLevels {
            cpu,
            gpu,
            offered,
            maximum_fans,
        })
    }

    /// Two IDs of the model's range for the found collection's own getters.
    fn reserve_session_pair(&mut self) -> Result<[u8; 2], Refusal> {
        let last = self.reader.port.candidates.contract.wire.last_transaction;
        let pair = self
            .reader
            .port
            .transactions()
            .reserve_session_pair(last)
            .ok_or(Refusal::Exhausted)?;
        self.reader.held.extend(pair);
        Ok(pair)
    }
}

/// A worker whose job ends as `read` tells the query, for the tests of what the
/// Service publishes.
#[cfg(test)]
pub(crate) fn reviewed_worker(
    read: impl Fn(&ReviewedQuery) + Send + Sync + 'static,
) -> super::super::Worker<super::super::ReadAdmission> {
    super::super::Worker::new(
        move |job: Job| {
            if let Some(query) = &job.queries.reviewed {
                read(query);
            }
            Ok(None)
        },
        None,
    )
}
