//! The collection a job keeps (`functional::kept`), and the installed worker's
//! job around it.
pub(super) use super::super::functional::Kept;
use super::*;
use crate::discovery::hid_lease::performance::{
    functional::read,
    worker::{Job, Worker},
};
use openblade_domain::model::observation::ModelObservation;
use std::sync::{Mutex, mpsc};
use tokio::{sync::oneshot, time::timeout};

/// The pauses after one failure in a row, two and so on.
const PAUSES: [u64; 7] = [15, 30, 60, 120, 240, 300, 300];

impl Laptop {
    /// One installed job, and whether it got the collection's whole answer.
    pub(super) async fn found(self: &Rc<Self>, kept: &Kept) -> Result<(), Refusal> {
        self.asked(kept, false).await
    }

    /// `found`, for an explicit check or a mutation with `at_once`.
    async fn asked(self: &Rc<Self>, kept: &Kept, at_once: bool) -> Result<(), Refusal> {
        let mut job = Job::for_tests(Instant::now() + MAX_OBSERVATION);
        job.queries.at_once = at_once;
        match self.run(kept, || false, job).await {
            // A state that the model does not define is an answer too.
            Ok(_) | Err(Refusal::Rejected) => Ok(()),
            Err(refusal) => Err(refusal),
        }
    }

    /// One installed job: it finds the collection, reads it and closes it.
    pub(super) async fn read(
        self: &Rc<Self>,
        kept: &Kept,
        on_battery: fn() -> bool,
    ) -> Result<ModelObservation, Refusal> {
        let job = Job::for_tests(Instant::now() + MAX_OBSERVATION);
        self.run(kept, on_battery, job).await
    }

    async fn run(
        self: &Rc<Self>,
        kept: &Kept,
        on_battery: fn() -> bool,
        job: Job,
    ) -> Result<ModelObservation, Refusal> {
        if self.cancelled.load(Ordering::Relaxed) {
            job.stop_for_tests();
        }
        // The trace's caller cancels through the laptop.
        let authorize = &mut || {
            if self.cancelled.load(Ordering::Relaxed) {
                job.stop_for_tests();
            }
            self.admitted.get().then_some(ADMITTED)
        };
        // A stop also reaches a job that waits for a reply.
        let stopped = async {
            loop {
                tokio::time::sleep(POLL).await;
                if self.cancelled.load(Ordering::Relaxed) {
                    job.stop_for_tests();
                }
            }
        };
        let read = tokio::select! {
            read = read(self, kept, on_battery, authorize, ADMITTED, &job) => read.unwrap(),
            () = stopped => unreachable!(),
        };
        if let Ok(observation) = &read {
            assert!(std::ptr::eq(observation.contract, self.contract));
        }
        read
    }

    /// The job's outcome and what it alone logged.
    async fn job(self: &Rc<Self>, kept: &Kept) -> (Result<(), Refusal>, Vec<String>) {
        let before = self.log().len();
        let outcome = self.found(kept).await;
        assert_closed(&self.log());
        (outcome, self.log().split_off(before))
    }

    /// What a job logs that asks only collection `index`.
    fn alone(&self, index: usize) -> Vec<String> {
        lines(&[
            &line(&format!("c{index} open")),
            &self.answered(index),
            &line(&format!("c{index} release")),
        ])
    }

    /// Runs `end` once, right after the log line `at`.
    pub(super) fn end_at(&self, at: &'static str, end: fn(&Self)) {
        let ran = Cell::new(false);
        self.hook.replace(Some(Box::new(move |laptop: &Self, line| {
            if line == at && !ran.replace(true) {
                end(laptop);
            }
        })));
    }

    fn quarantined(&self) -> usize {
        // One answered ID waits for a newer answer to its command.
        254 - self.transactions.free() - 1
    }
}

#[tokio::test(start_paused = true)]
async fn the_same_candidates_are_asked_once_and_then_only_the_chosen_one() {
    for contract in probed() {
        let answers = [Answer::Silence, COHERENT, Answer::Status(REJECTED)];
        let laptop = Rc::new(Laptop::new(contract, &answers));
        let kept = Kept::new();
        let (outcome, log) = laptop.job(&kept).await;
        // The silent one took the caller's whole time, not the discovery's.
        assert_eq!(outcome, Err(Refusal::TimedOut));
        assert!(log.contains(&"c0 open".into()) && log.contains(&"c2 open".into()));
        assert_eq!(laptop.quarantined(), 1);
        // On one model the round passes its last ID.
        let rounds = if contract.model == "RZ09-0508" { 40 } else { 3 };
        for round in 0..rounds {
            // Windows lists them in any order.
            laptop.listed.borrow_mut().rotate_left(1);
            let (outcome, log) = laptop.job(&kept).await;
            assert_eq!((outcome, log), (Ok(()), laptop.alone(1)), "{round}");
            // The verdicts on the others cost nothing more.
            assert_eq!(laptop.quarantined(), 1, "{round}");
        }
        let last = contract.wire.last_transaction;
        assert!(laptop.sent_ids().iter().all(|id| (1..=last).contains(id)));
    }
}

#[tokio::test(start_paused = true)]
async fn another_candidate_set_runs_a_new_discovery() {
    let contract = row("RZ09-0508");
    let kept = Kept::new();
    let laptop = Rc::new(Laptop::new(contract, &[COHERENT, Answer::Status(REJECTED)]));
    laptop.listed.replace(vec![0]);
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
    let both = |log: Vec<String>| log[..2] == ["c0 open", "c1 open"];
    // One more, one less, then the same number with another usage hint.
    laptop.listed.replace(vec![0, 1]);
    let (outcome, log) = laptop.job(&kept).await;
    assert!(outcome.is_ok() && both(log));
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
    laptop.listed.replace(vec![0]);
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
    laptop.listed.replace(vec![0, 1]);
    let (outcome, log) = laptop.job(&kept).await;
    assert!(outcome.is_ok() && both(log));
    laptop.collections[1].usage.set(Some((0xFF00, 1)));
    let (outcome, log) = laptop.job(&kept).await;
    assert!(outcome.is_ok() && both(log));
    // The other collection may be the one that answers now.
    laptop.collections[1].usage.set(None);
    laptop.collections[0].answer.set(Answer::Status(REJECTED));
    laptop.collections[1].answer.set(COHERENT);
    let (outcome, log) = laptop.job(&kept).await;
    assert!(outcome.is_ok() && both(log));
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(1)));
}

/// The kept path can open another collection while its hints stay the same.
/// Nothing is sent to that one, and the next job asks every candidate.
#[tokio::test(start_paused = true)]
async fn a_replaced_collection_is_not_asked_and_is_found_again() {
    let laptop = Rc::new(Laptop::new(
        row("RZ09-0508"),
        &[COHERENT, Answer::Status(REJECTED)],
    ));
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Ok(()));
    laptop.collections[0].version.set(7);
    let (outcome, log) = laptop.job(&kept).await;
    assert_eq!(outcome, Err(Refusal::Replaced));
    assert_eq!(log, ["c0 open", "c0 release"]);
    let (outcome, log) = laptop.job(&kept).await;
    assert_eq!(outcome, Ok(()));
    assert_eq!(log[..2], ["c0 open", "c1 open"]);
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
}

/// The kept collection's getters are a session's: they are served from the
/// half of the range that probes leave.
#[tokio::test(start_paused = true)]
async fn the_kept_collection_needs_no_probe_ids() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Ok(()));
    for _ in 0..8 {
        let pair = laptop.transactions.reserve_session_pair(0x1F).unwrap();
        assert!(pair.iter().all(|id| laptop.transactions.sent(*id)));
    }
    assert_eq!(laptop.outcome().await, Err(Refusal::Exhausted));
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
}

/// A failed attempt may cost IDs, so the same candidates wait for the pause
/// and other ones do not.
#[tokio::test(start_paused = true)]
async fn a_failed_attempt_is_repeated_after_a_growing_pause() {
    let laptop = Rc::new(Laptop::new(
        row("RZ09-0508"),
        &[Answer::Silence, Answer::Status(REJECTED)],
    ));
    laptop.listed.replace(vec![0]);
    let kept = Kept::new();
    for (failures, pause) in PAUSES.into_iter().enumerate() {
        let sent = laptop.sent_ids().len();
        assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
        assert_eq!(laptop.sent_ids().len(), sent + 1);
        let until = Instant::now() + Duration::from_secs(pause);
        for _ in 0..2 {
            let paused = (Err(Refusal::Paused), vec![]);
            assert_eq!(laptop.job(&kept).await, paused, "{failures}");
            tokio::time::sleep_until(until - Duration::from_millis(1)).await;
        }
        tokio::time::sleep_until(until).await;
    }
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    // Another set starts over, with the first pause.
    laptop.listed.replace(vec![1]);
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    tokio::time::sleep(Duration::from_secs(14)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
    tokio::time::sleep(Duration::from_secs(1)).await;
    // A success ends the count.
    laptop.collections[1].answer.set(COHERENT);
    assert_eq!(laptop.found(&kept).await, Ok(()));
    assert_eq!(laptop.found(&kept).await, Ok(()));
    laptop.collections[1].answer.set(Answer::Status(REJECTED));
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
}

/// An explicit check and a mutation do not wait for the pause, which an
/// ordinary read still does after them. Their failure doubles it, and their
/// success ends it.
#[tokio::test(start_paused = true)]
async fn only_a_job_that_asks_at_once_does_not_wait_for_the_pause() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[Answer::Silence]));
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    let sent = laptop.sent_ids().len();
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
    assert_eq!(laptop.sent_ids().len(), sent);
    assert_eq!(laptop.asked(&kept, true).await, Err(Refusal::NoAnswer));
    assert_eq!(laptop.sent_ids().len(), sent + 1);
    // The second failure in a row, so 30 s.
    let until = Instant::now() + Duration::from_secs(30);
    tokio::time::sleep_until(until - Duration::from_millis(1)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
    laptop.collections[0].answer.set(COHERENT);
    assert_eq!(laptop.asked(&kept, true).await, Ok(()));
    assert_eq!(laptop.found(&kept).await, Ok(()));
}

/// An explicit check that this host left no time is no answer: the pause after
/// a silence stays as long as it was, and as deep.
#[tokio::test(start_paused = true)]
async fn a_check_without_time_ends_no_pause_early() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[Answer::Silence]));
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    let until = Instant::now() + Duration::from_secs(15);
    laptop
        .stall
        .set((laptop.scans.get() + 2, Duration::from_secs(5)));
    let sent = laptop.sent_ids().len();
    assert_eq!(laptop.asked(&kept, true).await, Err(Refusal::TimedOut));
    assert_eq!(laptop.sent_ids().len(), sent);
    assert!(Instant::now() < until - Duration::from_secs(1));
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
    tokio::time::sleep_until(until).await;
    // The second silence, so 30 s.
    assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    tokio::time::sleep(Duration::from_secs(29)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
}

/// A collection that comes and goes gives two candidate sets in turn. Neither
/// ends the pause of the other, nor does an answer of the other.
#[tokio::test(start_paused = true)]
async fn alternating_candidate_sets_keep_their_own_pauses() {
    let silent = [Answer::Silence, Answer::Silence, COHERENT, Answer::Silence];
    let laptop = Rc::new(Laptop::new(row("RZ09-0483"), &silent));
    let kept = Kept::new();
    for pause in [15, 30, 60] {
        for set in [0, 1] {
            laptop.listed.replace(vec![set]);
            assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
        }
        let started = Instant::now();
        // An answering set in between ends its own count only.
        laptop.listed.replace(vec![2]);
        assert_eq!(laptop.found(&kept).await, Ok(()));
        for _ in 0..3 {
            for set in [0, 1] {
                laptop.listed.replace(vec![set]);
                let paused = (Err(Refusal::Paused), vec![]);
                assert_eq!(laptop.job(&kept).await, paused, "{pause} {set}");
            }
        }
        tokio::time::sleep_until(started + Duration::from_secs(pause)).await;
    }
    // Four sets are kept. A fifth takes the place of the one that failed first.
    let laptop = Rc::new(Laptop::new(row("RZ09-0483"), &[Answer::Refused; 4]));
    let kept = Kept::new();
    for set in [vec![0], vec![1], vec![2], vec![3], vec![0, 1]] {
        laptop.listed.replace(set);
        assert_eq!(laptop.found(&kept).await, Err(Refusal::NoAnswer));
    }
    for (set, paused) in [
        (vec![0, 1], true),
        (vec![3], true),
        (vec![2], true),
        (vec![1], true),
        (vec![0], false),
    ] {
        laptop.listed.replace(set);
        let outcome = laptop.found(&kept).await;
        assert_eq!(outcome == Err(Refusal::Paused), paused, "{outcome:?}");
    }
}

/// Time that this host used up once is no failure of the collection while every
/// getter was answered: it starts no pause, and leaves an earlier one as long
/// as it was.
#[tokio::test(start_paused = true)]
async fn a_host_that_runs_out_of_time_starts_and_grows_no_pause() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
    // The discovery's scans outlast its limit: before the first getter and
    // after an answer.
    for scan in [2, 4, 6, 7] {
        let kept = Kept::new();
        let stalled = laptop.scans.get() + scan;
        laptop.stall.set((stalled, Duration::from_secs(60)));
        assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut), "{scan}");
        assert_eq!(laptop.found(&kept).await, Ok(()), "{scan}");
    }
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Ok(()));
    // The kept collection's: before the first getter, after both selectors.
    for (scan, sent) in [(1, 0), (2, 0), (3, 2)] {
        let stalled = laptop.scans.get() + scan;
        laptop.stall.set((stalled, MAX_OBSERVATION));
        let before = laptop.sent_ids().len();
        assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut), "{scan}");
        assert_eq!(laptop.sent_ids().len() - before, sent);
        assert_eq!(laptop.found(&kept).await, Ok(()));
    }

    // One silence, then a read without time, then the second silence.
    laptop.collections[0].answer.set(Answer::Silence);
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
    tokio::time::sleep(Duration::from_secs(15)).await;
    laptop.stall.set((laptop.scans.get() + 2, MAX_OBSERVATION));
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
    tokio::time::sleep(Duration::from_secs(29)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
}

/// A host whose scans stay too slow never completes the read. From the second
/// attempt in a row on, it waits as after any other failure, and loses no ID.
#[tokio::test(start_paused = true)]
async fn a_host_that_stays_too_slow_waits_longer_each_time() {
    let laptop = Rc::new(super::reading::maximum_fans("RZ09-0510"));
    let kept = Kept::new();
    let read = || async { laptop.read(&kept, || false).await.map(|_| ()) };
    assert_eq!(read().await, Ok(()));
    let free = laptop.transactions.free();
    for _ in 0..2 {
        laptop.stall.set((0, Duration::from_millis(700)));
        assert_eq!(read().await, Err(Refusal::TimedOut));
        for pause in [15, 30, 60, 120, 240, 300, 300] {
            assert_eq!(read().await, Err(Refusal::TimedOut), "{pause}");
            tokio::time::sleep(Duration::from_secs(pause - 1)).await;
            let sent = laptop.sent_ids().len();
            assert_eq!(read().await, Err(Refusal::Paused), "{pause}");
            assert_eq!(laptop.sent_ids().len(), sent);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(laptop.transactions.free(), free);
        // One whole read ends it.
        laptop.stall.set((usize::MAX, Duration::ZERO));
        assert_eq!(read().await, Ok(()));
    }
}

/// The caller cancels its job when it leaves at its deadline. That is no
/// failure either when only a scan kept it waiting.
#[tokio::test(start_paused = true)]
async fn a_caller_that_waited_for_a_scan_starts_no_pause() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT]));
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Ok(()));
    laptop.stall.set((laptop.scans.get() + 3, MAX_OBSERVATION));
    let job = Job::for_tests(Instant::now() + MAX_OBSERVATION);
    let checks = Cell::new(0);
    let authorize = &mut || {
        checks.set(checks.get() + 1);
        if Instant::now() >= job.limit().deadline {
            job.cancel_for_tests();
        }
        Some(ADMITTED)
    };
    let read = read(&laptop, &kept, || false, authorize, ADMITTED, &job).await;
    assert_eq!(read.unwrap().err(), Some(Refusal::Canceled));
    assert_eq!(laptop.sent_ids().len(), 4);
    assert_eq!(laptop.found(&kept).await, Ok(()));
}

/// A completed rejection answers its getter and frees its ID. A discovery that
/// got one and then ran out of time therefore starts no pause; after a BUSY
/// reply, whose ID is still out, it does.
#[tokio::test(start_paused = true)]
async fn a_rejection_is_an_answer_when_time_runs_out() {
    let replies = [(REJECTED, Ok(())), (BUSY, Err(Refusal::Paused))];
    for (status, next) in replies {
        for scan in [4, 6, 8] {
            let answers = [Answer::Status(status), COHERENT];
            let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &answers));
            let kept = Kept::new();
            laptop.stall.set((scan, Duration::from_secs(60)));
            let found = laptop.found(&kept).await;
            assert_eq!(found, Err(Refusal::TimedOut), "{status} {scan}");
            assert_eq!(laptop.found(&kept).await, next, "{status} {scan}");
        }
    }
}

/// What a discovery lost to the others is settled by its choice, so the read
/// after it may run out of time without a pause.
#[tokio::test(start_paused = true)]
async fn a_read_that_a_discovery_left_no_time_starts_no_pause() {
    let laptop = Laptop::new(
        row("RZ09-0508"),
        &[Answer::Refused, Answer::Selectors(4, 0)],
    );
    let laptop = Rc::new(laptop);
    let kept = Kept::new();
    // The levels find too little of the caller's 3 s left.
    laptop.stall.set((0, Duration::from_millis(350)));
    assert_eq!(laptop.read(&kept, || false).await, Err(Refusal::TimedOut));
    assert_eq!(laptop.sent_ids().len(), 3);
    laptop.stall.set((usize::MAX, Duration::ZERO));
    laptop.collections[1].answer.set(COHERENT);
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(1)));
}

/// A kept collection that stays silent is an ordinary failed read: it ends
/// with the ordinary limit, and the others are not asked in its place.
#[tokio::test(start_paused = true)]
async fn a_silent_kept_collection_keeps_its_place_and_the_ordinary_limit() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT, Answer::Silence]));
    let kept = Kept::new();
    // The discovery needs more than one ordinary job, so its caller leaves.
    let started = Instant::now();
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
    assert!(started.elapsed() > MAX_OBSERVATION);
    laptop.collections[0].answer.set(Answer::Silence);
    laptop.collections[1].answer.set(COHERENT);
    let started = Instant::now();
    let (outcome, log) = laptop.job(&kept).await;
    assert_eq!(outcome, Err(Refusal::TimedOut));
    assert!(started.elapsed() <= MAX_OBSERVATION + POLL);
    let only = |log: &[String]| log[0] == "c0 open" && !log.iter().any(|l| l.starts_with("c1"));
    assert!(only(&log));
    // It waits like a failed discovery.
    tokio::time::sleep(Duration::from_secs(14)).await;
    assert_eq!(laptop.job(&kept).await, (Err(Refusal::Paused), vec![]));
    tokio::time::sleep(Duration::from_secs(1)).await;
    laptop.collections[0].answer.set(COHERENT);
    assert_eq!(laptop.job(&kept).await, (Ok(()), laptop.alone(0)));
}

/// What this host ends itself is not the device's failure: a session or power
/// notice, and a stop for a mutation or a suspend, leave the next job free to
/// ask at once, and an earlier pause as long as it was.
#[tokio::test(start_paused = true)]
async fn an_attempt_this_host_ends_starts_no_pause() {
    type End = fn(&Laptop);
    let contract = row("RZ09-0508");
    let lost = "c0 G 0D/82 01010000 > lost";
    let answered = "c0 G 0D/82 01010000 > 01010000";
    let ends: [(End, Refusal); 2] = [
        (|laptop| laptop.admitted.set(false), Refusal::Changed),
        (
            |laptop| laptop.cancelled.store(true, Ordering::Relaxed),
            Refusal::Canceled,
        ),
    ];
    for (end, refusal) in ends {
        for (at, answer) in [(answered, COHERENT), (lost, Answer::Silence)] {
            for known in [false, true] {
                let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
                let kept = Kept::new();
                if known {
                    assert_eq!(laptop.found(&kept).await, Ok(()));
                }
                laptop.collections[0].answer.set(answer);
                laptop.end_at(at, end);
                let outcome = laptop.found(&kept).await;
                assert!(outcome.is_err(), "{refusal:?} {at} {known}");
                laptop.admitted.set(true);
                laptop.cancelled.store(false, Ordering::Relaxed);
                laptop.collections[0].answer.set(COHERENT);
                assert_eq!(
                    laptop.found(&kept).await,
                    Ok(()),
                    "{refusal:?} {at} {known}"
                );
            }
        }
    }
}

/// A discovery has no caller to wait in vain, so a stop is no failure of its
/// candidates however late it comes.
#[tokio::test(start_paused = true)]
async fn a_discovery_stopped_after_its_caller_left_starts_no_pause() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[Answer::Silence, COHERENT]));
    let kept = Kept::new();
    let started = Instant::now();
    laptop.end_at("c1 G 0D/82 01010000 > 01010000", |laptop| {
        laptop.cancelled.store(true, Ordering::Relaxed);
    });
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Canceled));
    assert!(started.elapsed() >= MAX_OBSERVATION);
    laptop.cancelled.store(false, Ordering::Relaxed);
    // The next discovery outlasts its caller too.
    assert_eq!(laptop.found(&kept).await, Err(Refusal::TimedOut));
}

/// A caller cancels its job when it leaves at its deadline, before the job may
/// have seen that deadline. The kept collection's silence still counts, and so
/// does a candidate set that changes while it is asked.
#[tokio::test(start_paused = true)]
async fn a_caller_that_waited_in_vain_and_a_changed_set_start_the_pause() {
    let laptop = Rc::new(Laptop::new(row("RZ09-0508"), &[COHERENT, COHERENT]));
    laptop.listed.replace(vec![0]);
    let kept = Kept::new();
    assert_eq!(laptop.found(&kept).await, Ok(()));
    laptop.collections[0].answer.set(Answer::Silence);
    let job = Job::for_tests(Instant::now() + MAX_OBSERVATION);
    let authorize = &mut || Some(ADMITTED);
    let (read, ()) = tokio::join!(
        read(&laptop, &kept, || false, authorize, ADMITTED, &job),
        async {
            tokio::time::sleep_until(job.limit().deadline).await;
            job.cancel_for_tests();
        }
    );
    assert_eq!(read.unwrap().err(), Some(Refusal::Canceled));
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));

    tokio::time::sleep(Duration::from_secs(15)).await;
    laptop.collections[0].answer.set(COHERENT);
    laptop.end_at("c0 G 0D/82 01010000 > 01010000", |laptop| {
        laptop.listed.replace(vec![0, 1]);
    });
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Changed));
    laptop.listed.replace(vec![0]);
    assert_eq!(laptop.found(&kept).await, Err(Refusal::Paused));
}

/// The limit a discovery gets lets every candidate but the last stay silent
/// on a host as slow as an ordinary read allows.
#[tokio::test(start_paused = true)]
async fn a_discovery_gets_the_time_its_candidates_need() {
    for silent in 0..4 {
        let mut answers = vec![Answer::Silence; silent];
        answers.push(COHERENT);
        let laptop = Laptop::new(row("RZ09-0508"), &answers);
        laptop.stall.set((0, Duration::from_millis(375)));
        let (laptop, kept) = (Rc::new(laptop), Kept::new());
        // Its caller has left by then. The next job asks what it chose, at
        // once and alone.
        let _ = laptop.found(&kept).await;
        laptop.stall.set((usize::MAX, Duration::ZERO));
        let next = laptop.job(&kept).await;
        assert_eq!(next, (Ok(()), laptop.alone(silent)), "{silent}");
    }
}

/// RZ09-0581 and RZ09-0528 have a reviewed usage pair. Their job ends at the
/// host's name when the ordinary open refused them.
#[tokio::test(start_paused = true)]
async fn a_reviewed_usage_pair_is_never_looked_for() {
    for contract in model::ALL.iter().filter(|row| row.product_id != 0) {
        if contract.control == ControlCollection::FunctionalProbe {
            continue;
        }
        let laptop = Rc::new(Laptop::new(contract, &[COHERENT]));
        assert_eq!(laptop.found(&Kept::new()).await, Err(Refusal::Host));
        assert_eq!((laptop.host_reads.get(), laptop.scans.get()), (1, 0));
        assert!(laptop.log().is_empty());
    }
}

/// A worker whose job finds the collection among a silent and an answering
/// one, as the installed reader's does. The job stops after `at` until the
/// test releases it, and then sends its log.
struct Installed {
    worker: Worker<ReadAdmission>,
    entered: oneshot::Receiver<()>,
    release: mpsc::Sender<()>,
    logs: mpsc::Receiver<Vec<String>>,
}

fn installed(at: &'static str, fence: &'static AtomicBool) -> Installed {
    let (enter, entered) = oneshot::channel();
    let (release, released) = mpsc::channel::<()>();
    let (log, logs) = mpsc::channel();
    let hold = Mutex::new(Some((enter, released)));
    let log = Mutex::new(log);
    let kept = Kept::new();
    let worker = Worker::new(
        move |job| {
            // The candidate's silence passes at once on the job's own clock.
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()?
                .block_on(async {
                    let laptop = Laptop::new(row("RZ09-0508"), &[Answer::Silence, COHERENT]);
                    let hold = RefCell::new(hold.lock().unwrap().take());
                    laptop.hook.replace(Some(Box::new(move |_, line| {
                        // Every handle closes before the guard is released.
                        assert!(fence.load(Ordering::Acquire), "{line}");
                        if line == at
                            && let Some((enter, released)) = hold.take()
                        {
                            enter.send(()).unwrap();
                            released.recv().unwrap();
                        }
                    })));
                    let laptop = Rc::new(laptop);
                    let authorize = &mut || Some(ADMITTED);
                    let result = read(&laptop, &kept, || false, authorize, ADMITTED, &job).await;
                    log.lock().unwrap().send(laptop.log()).unwrap();
                    result.map(|_| None)
                })
        },
        Some(fence),
    );
    Installed {
        worker,
        entered,
        release,
        logs,
    }
}

const SOON: Duration = Duration::from_secs(20);
const LOST: &str = "c0 G 0D/82 01010000 > lost";

/// The caller leaves at its own deadline, and with it the read lane. The
/// discovery ends without it, and the next job profits from it.
#[tokio::test]
async fn a_discovery_outlives_its_caller() {
    static FENCE: AtomicBool = AtomicBool::new(false);
    let mut held = installed(LOST, &FENCE);
    {
        let read = held.worker.observe(Instant::now() + SOON, None);
        tokio::pin!(read);
        tokio::select! {
            reached = timeout(SOON, &mut held.entered) => reached.unwrap().unwrap(),
            _ = &mut read => panic!("the job ended before its first getter"),
        }
    }
    // Until it ends no other job runs, and none waits for it.
    let refused = held.worker.observe(Instant::now() + SOON, None);
    assert!(refused.await.unwrap().is_none());
    assert!(FENCE.load(Ordering::Acquire));
    held.release.send(()).unwrap();
    let log = held.logs.recv_timeout(SOON).unwrap();
    assert!(
        log.contains(&"c1 G 0D/82 01020000 > 01020000".into()),
        "{log:?}"
    );
    assert_closed(&log);

    timeout(SOON, async {
        while FENCE.load(Ordering::Acquire) {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    let deadline = Instant::now() + SOON;
    // The finished thread may still be ending.
    let log = loop {
        assert!(held.worker.observe(deadline, None).await.unwrap().is_none());
        if let Ok(log) = held.logs.try_recv() {
            break log;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(POLL).await;
    };
    assert_eq!((log.len(), log[0].as_str()), (4, "c1 open"));
    held.worker.stop().await.unwrap();
}

/// Stop, a suspend and a mutation all stop the reader (`Worker::stop`). That
/// ends a discovery inside a candidate's silence, with its caller or after it
/// left, and nothing more is sent.
#[tokio::test]
async fn stopping_the_worker_ends_a_discovery() {
    static FENCES: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
    for (case, fence) in FENCES.iter().enumerate() {
        let Installed {
            worker,
            mut entered,
            release,
            logs,
        } = installed(LOST, fence);
        let mut read = Box::pin(async {
            let read = worker.observe(Instant::now() + SOON, None).await;
            assert!(read.unwrap().is_none());
        });
        tokio::select! {
            reached = timeout(SOON, &mut entered) => reached.unwrap().unwrap(),
            () = &mut read => panic!("the job ended before its first getter"),
        }
        match case {
            // The caller still waits.
            0 => {
                let stop = worker.stop();
                tokio::pin!(stop);
                assert!(timeout(POLL * 2, &mut stop).await.is_err());
                release.send(()).unwrap();
                timeout(SOON, stop).await.unwrap().unwrap();
                read.await;
            }
            // It left.
            1 => {
                drop(read);
                let stop = worker.stop();
                tokio::pin!(stop);
                assert!(timeout(POLL * 2, &mut stop).await.is_err());
                release.send(()).unwrap();
                timeout(SOON, stop).await.unwrap().unwrap();
            }
            // The owner is dropped without a stop.
            _ => {
                drop(read);
                drop(worker);
                release.send(()).unwrap();
            }
        }
        let log = logs.recv_timeout(SOON).unwrap();
        assert_eq!(
            log,
            ["c0 open", "c1 open", LOST, "c0 release", "c1 release"],
            "{case}"
        );
        timeout(SOON, async {
            while fence.load(Ordering::Acquire) {
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap();
    }
}
