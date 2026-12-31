//! Which collection functional discovery chose, kept for the process.
//!
//! A discovery spends up to one transaction ID and 3 s per silent candidate,
//! so a job does not repeat one. While a fresh scan shows the candidates of
//! the last discovery, a job asks only the collection that one chose, as an
//! ordinary job under the ordinary 3 s limit; other candidates run a new
//! discovery. No handle stays open between jobs.
//!
//! An attempt that chose nothing may have spent IDs whose replies can still
//! arrive. The same candidates are then asked again only after a pause that
//! doubles with each failure in a row, as after the installed read source's
//! other unconfirmed queries (`query_backoff`). An attempt that this host ended
//! itself, by a lost admission or a stopped worker, is no failure of theirs. Nor
//! is one that ran out of time with every getter it sent answered, unless the
//! attempt before it did too: then this host is too slow for the read. Only a
//! job that asks at once (`Queries::at_once`), an explicit check or a
//! mutation's, does not wait for the pause. Its failure counts all the same, and
//! none ends a pause early.
use super::*;
use crate::discovery::hid_lease::performance::worker::Job;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The pause after the first failed attempt, and the longest one.
const FIRST_PAUSE: Duration = Duration::from_secs(15);
const MAX_PAUSE: Duration = Duration::from_secs(300);

/// The candidate sets whose pauses are kept. A collection that comes and goes
/// alternates between two sets, and neither may end the other's pause.
const FAILED_SETS: usize = 4;

pub(in super::super) struct Kept(Mutex<State>);

struct State {
    chosen: Option<(Arc<Candidates>, Choice)>,
    /// Each set once, the one that failed last at the end.
    failed: Vec<Failed>,
}

/// The attempts on these candidates that failed in a row.
struct Failed {
    candidates: Arc<Candidates>,
    count: u32,
    /// The last one ran out of time with every getter answered.
    ran_out: bool,
    until: Instant,
}

impl State {
    /// The attempts that failed on `candidates`, not on others.
    fn failed(&self, candidates: &Candidates) -> Option<&Failed> {
        self.failed
            .iter()
            .find(|failed| failed.candidates.same(candidates))
    }

    fn forget(&mut self, candidates: &Candidates) {
        self.failed
            .retain(|failed| !failed.candidates.same(candidates));
    }
}

impl Kept {
    pub(in super::super) const fn new() -> Self {
        Self(Mutex::new(State {
            chosen: None,
            failed: Vec::new(),
        }))
    }

    // Whatever update a panic ends leaves a usable state.
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The collection chosen among the same candidates. `None` asks for a
    /// discovery. A job that asks `at_once` does not wait for the pause.
    fn recall(&self, candidates: &Candidates, at_once: bool) -> Result<Option<Choice>, Refusal> {
        let state = self.state();
        if !at_once
            && state
                .failed(candidates)
                .is_some_and(|failed| Instant::now() < failed.until)
        {
            return Err(Refusal::Paused);
        }
        Ok(state
            .chosen
            .as_ref()
            .filter(|(among, _)| among.same(candidates))
            .map(|(_, choice)| choice.clone()))
    }

    fn found(&self, candidates: Arc<Candidates>, choice: Choice) {
        self.state().chosen = Some((candidates, choice));
    }

    /// The whole attempt was answered, so these candidates have no failure left
    /// to pause for.
    pub(super) fn answered(&self, candidates: &Candidates) {
        self.state().forget(candidates);
    }

    /// An attempt that got no whole answer. A session or power notice, a stop
    /// or a mutation says nothing about the device. A caller that leaves at its
    /// own deadline (`time`; a discovery has none) cancels too, and then a
    /// silent collection used up its time. When every getter was answered, this
    /// host's scans did, and no ID was lost: one slow scan is no failure, but a
    /// host that stays too slow gets no reading and waits like the others.
    pub(super) fn ended<A: ObservationProof>(
        &self,
        candidates: Arc<Candidates>,
        refusal: Refusal,
        time: Option<Instant>,
        authorize: Authorize<'_, A>,
        admission: A,
    ) {
        let stopped = refusal == Refusal::Canceled && time.is_none_or(|time| Instant::now() < time);
        let ran_out = matches!(refusal, Refusal::Canceled | Refusal::TimedOut)
            && !candidates.unanswered.load(Ordering::Relaxed);
        if !stopped && verify_admission(authorize, admission).is_ok() {
            self.refused(candidates, refusal, ran_out);
        }
    }

    fn refused(&self, candidates: Arc<Candidates>, refusal: Refusal, ran_out: bool) {
        let mut state = self.state();
        // The path opens another collection than the one that answered, so
        // this is another candidate set. Nothing was sent to it.
        if refusal == Refusal::Replaced {
            state.chosen = None;
            return;
        }
        let now = Instant::now();
        let (count, ran_out_before, until) =
            state.failed(&candidates).map_or((0, false, now), |failed| {
                (failed.count, failed.ran_out, failed.until)
            });
        let (count, pause) = if ran_out && !ran_out_before {
            (count, Duration::ZERO)
        } else {
            let pause = FIRST_PAUSE.saturating_mul(1 << count.min(16));
            (count.saturating_add(1), pause.min(MAX_PAUSE))
        };
        state.forget(&candidates);
        if state.failed.len() == FAILED_SETS {
            state.failed.remove(0);
        }
        state.failed.push(Failed {
            candidates,
            count,
            ran_out,
            // An attempt made at once may run out of time while they wait.
            until: until.max(now + pause),
        });
    }
}

/// Opens the control collection for one job: the kept one, or the one a new
/// discovery chooses. Only a discovery outlasts the job's own limit
/// (`Job::discovery`). Errors and custody are `discover`'s. The caller tells
/// `kept` how the rest of its attempt ended.
pub(super) async fn find<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    kept: &Kept,
    authorize: Authorize<'_, A>,
    admission: A,
    job: &Job,
) -> io::Result<Result<Found<'s, S, A>, Refusal>> {
    let candidates = Candidates::admitted(source, &mut *authorize, admission, job.limit());
    let recalled = candidates.and_then(|candidates| {
        let chosen = kept.recall(&candidates, job.queries.at_once)?;
        Ok((candidates, chosen))
    });
    let (candidates, chosen) = match recalled {
        Ok(recalled) => recalled,
        Err(refusal) => return Ok(Err(refusal)),
    };
    let limit = match chosen {
        Some(_) => job.limit(),
        None => job.discovery(needed(candidates.hints.len())),
    };
    let asked = Arc::clone(&candidates);
    let result = discover(
        source,
        asked,
        chosen.as_ref(),
        &mut *authorize,
        admission,
        limit,
    )
    .await?;
    match &result {
        Ok(found) => {
            // The others are not asked again, so what they cost is no failure
            // of the read that follows.
            candidates.unanswered.store(false, Ordering::Relaxed);
            kept.found(candidates, found.choice());
        }
        Err(refusal) => {
            let time = chosen.is_some().then_some(job.limit().deadline);
            kept.ended(candidates, *refusal, time, authorize, admission);
        }
    }
    Ok(result)
}
