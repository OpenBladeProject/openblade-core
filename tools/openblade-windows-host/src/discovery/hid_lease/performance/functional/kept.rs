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
//! itself, by a lost admission or a stopped worker, is no failure of theirs.
//! Only a job that asks at once (`Queries::at_once`), an explicit check or a
//! mutation's, does not wait for the pause; its failure lengthens it all the
//! same.
use super::*;
use crate::discovery::hid_lease::performance::worker::Job;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The pause after the first failed attempt, and the longest one.
const FIRST_PAUSE: Duration = Duration::from_secs(15);
const MAX_PAUSE: Duration = Duration::from_secs(300);

pub(in super::super) struct Kept(Mutex<State>);

struct State {
    chosen: Option<(Arc<Candidates>, Choice)>,
    failed: Option<Failed>,
}

/// The attempts on these candidates that failed in a row.
struct Failed {
    candidates: Arc<Candidates>,
    count: u32,
    until: Instant,
}

impl State {
    /// The attempts that failed on `candidates`, not on others.
    fn failed(&self, candidates: &Candidates) -> Option<&Failed> {
        self.failed
            .as_ref()
            .filter(|failed| failed.candidates.same(candidates))
    }
}

impl Kept {
    pub(in super::super) const fn new() -> Self {
        Self(Mutex::new(State {
            chosen: None,
            failed: None,
        }))
    }

    // Each update is one assignment, so a poisoned state is still whole.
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
        *self.state() = State {
            chosen: Some((candidates, choice)),
            failed: None,
        };
    }

    fn refused(&self, candidates: Arc<Candidates>, refusal: Refusal) {
        let mut state = self.state();
        // The path opens another collection than the one that answered, so
        // this is another candidate set. Nothing was sent to it.
        if refusal == Refusal::Replaced {
            state.chosen = None;
            return;
        }
        let count = state.failed(&candidates).map_or(0, |failed| failed.count);
        let pause = FIRST_PAUSE.saturating_mul(1 << count.min(16));
        state.failed = Some(Failed {
            candidates,
            count: count.saturating_add(1),
            until: Instant::now() + pause.min(MAX_PAUSE),
        });
    }
}

/// Opens the control collection for one job: the kept one, or the one a new
/// discovery chooses. Only a discovery outlasts the job's own limit
/// (`Job::discovery`). Errors and custody are `discover`'s.
pub(in super::super) async fn find<'s, S: ProbeSource, A: ObservationProof>(
    source: &'s S,
    kept: &Kept,
    authorize: Authorize<'_, A>,
    admission: A,
    job: &Job,
) -> io::Result<Result<Found<'s, S, A>, Refusal>> {
    let time = job.limit().deadline;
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
        Ok(found) => kept.found(candidates, found.choice()),
        // A session or power notice, a stop or a mutation says nothing about
        // the device. A caller that leaves at its own deadline cancels too,
        // and then a silent collection used up its time.
        Err(Refusal::Canceled) if chosen.is_none() || Instant::now() < time => {}
        Err(_) if verify_admission(authorize, admission).is_err() => {}
        Err(refusal) => kept.refused(candidates, *refusal),
    }
    Ok(result)
}

/// One whole job on a laptop without a reviewed usage pair: it finds the
/// collection and closes it again. It reads nothing else from it, because no
/// such model is served, so the job has no reading to return.
pub(in super::super) async fn locate<S: ProbeSource, A: ObservationProof>(
    source: &S,
    kept: &Kept,
    authorize: Authorize<'_, A>,
    admission: A,
    job: &Job,
) -> io::Result<()> {
    match find(source, kept, authorize, admission, job).await? {
        Ok(found) => found.retire().await,
        Err(_) => Ok(()),
    }
}
