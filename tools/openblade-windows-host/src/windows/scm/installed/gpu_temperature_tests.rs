//! The Service's GPU temperature worker over the shared sampler: its
//! requests, the wait of an observation for its sample, what it publishes
//! and Stop. The sampler's own policy is tested beside it
//! (`gpu_sampler::tests`).
use super::*;
use crate::gpu_sampler::{
    IDLE_DWELL, NvmlSession, SAMPLE_BUDGET,
    fake::{FakeNvml, Hold, READ, calls},
};
use serde_json::Value;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

/// Only what the managed v91 codec writes is published.
#[tokio::test]
async fn publication_matches_the_managed_codec() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../tests/data/gpu-temperature-vectors.json"
    ))
    .unwrap();
    let rows = vectors["publication"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        let celsius = row["celsius"].as_i64().unwrap() as i32;
        let (reply, receiver) = oneshot::channel();
        reply.send(Some(celsius)).unwrap();
        let pending = Pending {
            reply: receiver,
            until: tokio::time::Instant::now() + Duration::from_secs(1),
        };
        let published = pending.temperature().await;
        assert_eq!(
            published.is_some(),
            row["accepted"].as_bool().unwrap(),
            "{}",
            row["name"]
        );
        assert!(published.is_none_or(|published| published == celsius));
    }
}

/// A D0 GPU with a workload or always idle, counting its workload samples.
/// `hold`, when set, blocks each workload read as `FakeNvml` blocks `init`.
struct D0Probes {
    active: bool,
    workloads: Arc<AtomicUsize>,
    hold: Option<Hold>,
}

impl Probes for D0Probes {
    fn workload(&mut self) -> Option<bool> {
        self.workloads.fetch_add(1, Ordering::SeqCst);
        if let Some(hold) = &self.hold {
            hold.wait();
        }
        Some(self.active)
    }

    fn power(&mut self) -> Power {
        Power::On
    }
}

/// A worker over `D0Probes`, active unless built `idle`, and a fake NVML.
/// Its clock is the real one plus `ahead`, and `started` counts the
/// factory's runs.
struct Worker {
    active: bool,
    nvml: FakeNvml,
    workloads: Arc<AtomicUsize>,
    workload_hold: Option<Hold>,
    started: Arc<AtomicUsize>,
    ahead: Arc<Mutex<Duration>>,
}

impl Worker {
    fn new() -> Self {
        Self {
            active: true,
            nvml: FakeNvml::new(52),
            workloads: Arc::new(AtomicUsize::new(0)),
            workload_hold: None,
            started: Arc::new(AtomicUsize::new(0)),
            ahead: Arc::new(Mutex::new(Duration::ZERO)),
        }
    }

    fn idle() -> Self {
        Self {
            active: false,
            ..Self::new()
        }
    }

    /// Blocks NVML `init` until the returned sender sends or drops, and
    /// reports each entry on the returned receiver.
    fn hold_init(&mut self) -> (mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (hold, release, entries) = Hold::new();
        self.nvml.hold = Some(hold);
        (release, entries)
    }

    /// Blocks each workload read as `hold_init` blocks `init`.
    fn hold_workload(&mut self) -> (mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (hold, release, entries) = Hold::new();
        self.workload_hold = Some(hold);
        (release, entries)
    }

    /// A receiver that reports when the worker drops its sampler. Only the
    /// next factory's copy of the NVML reports it.
    fn watch_exit(&mut self) -> mpsc::Receiver<()> {
        let (dropped, exits) = mpsc::channel();
        self.nvml.dropped = Some(dropped);
        exits
    }

    fn factory(&mut self, lease: Duration) -> Factory {
        let nvml = self.nvml.clone();
        self.nvml.dropped = None;
        let active = self.active;
        let (workloads, hold, started, ahead) = (
            self.workloads.clone(),
            self.workload_hold.clone(),
            self.started.clone(),
            self.ahead.clone(),
        );
        Box::new(move || {
            started.fetch_add(1, Ordering::SeqCst);
            Sampler::new(
                Box::new(D0Probes {
                    active,
                    workloads,
                    hold,
                }),
                Box::new(NvmlSession::new(nvml)),
                Box::new(move || Instant::now() + *ahead.lock().unwrap()),
            )
            .with_lease(lease)
        })
    }

    fn host(&mut self) -> Host {
        Host::new(self.factory(LEASE))
    }

    fn wait_for(&self, call: &str, count: usize) {
        let until = Instant::now() + Duration::from_secs(5);
        while self.nvml.calls().iter().filter(|c| *c == call).count() < count {
            assert!(
                Instant::now() < until,
                "{call} x{count}: {:?}",
                self.nvml.calls()
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(2)
}

/// A request once the worker has taken the skipped one before it, which
/// holds the one waiting place until then.
fn accepted(host: &Host) -> Pending {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(pending) = host.request(deadline()) {
            return pending;
        }
        assert!(Instant::now() < until, "no request was accepted");
        thread::sleep(Duration::from_millis(1));
    }
}

/// No source never samples, a request without time for a sample neither
/// starts the worker nor samples, and the first request with time starts it.
#[tokio::test]
async fn the_worker_starts_on_the_first_request_with_time_for_a_sample() {
    assert!(Host::none().request(deadline()).is_none());
    let mut worker = Worker::new();
    let host = worker.host();
    let now = tokio::time::Instant::now();
    assert!(host.request(now + RESERVE).is_none());
    assert!(host.request(now).is_none());
    assert_eq!(worker.started.load(Ordering::SeqCst), 0);
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    assert_eq!(worker.started.load(Ordering::SeqCst), 1);
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    assert_eq!(worker.started.load(Ordering::SeqCst), 1);
    assert_eq!(worker.nvml.calls(), calls(&[&["init"], &READ, &READ]));
}

/// While a sample runs, one request waits and any other gets none; a
/// waiting request whose observation went is skipped without a sample.
#[tokio::test]
async fn a_request_behind_a_running_sample_waits_once_and_an_abandoned_one_is_skipped() {
    let mut worker = Worker::new();
    let (release, entries) = worker.hold_init();
    let host = worker.host();
    let running = host.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let waiting = host.request(deadline()).unwrap();
    assert!(host.request(deadline()).is_none());
    drop(waiting);
    release.send(()).unwrap();
    assert_eq!(running.temperature().await, Some(52));
    drop(release);
    let pending = accepted(&host);
    assert_eq!(pending.temperature().await, Some(52));
    assert_eq!(worker.workloads.load(Ordering::SeqCst), 2);
    assert_eq!(worker.nvml.calls(), calls(&[&["init"], &READ, &READ]));
}

/// A waiting request whose time ran out while it waited is skipped, though
/// its observation still holds it.
#[tokio::test]
async fn a_request_whose_time_ran_out_while_it_waited_is_skipped() {
    let mut worker = Worker::new();
    let (release, entries) = worker.hold_init();
    let host = worker.host();
    let running = host.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let short = tokio::time::Instant::now() + RESERVE + Duration::from_millis(200);
    let late = host.request(short).unwrap();
    thread::sleep(Duration::from_millis(400));
    release.send(()).unwrap();
    assert_eq!(running.temperature().await, Some(52));
    drop(release);
    let pending = accepted(&host);
    assert_eq!(pending.temperature().await, Some(52));
    assert_eq!(worker.workloads.load(Ordering::SeqCst), 2);
    drop(late);
}

/// Stop returns while an NVML call hangs, and the observation publishes no
/// value at its own deadline. When the call returns, the sample ends the
/// session it opened and the worker exits.
#[tokio::test]
async fn stop_does_not_wait_for_a_hanging_call() {
    let mut worker = Worker::new();
    let (release, entries) = worker.hold_init();
    let exits = worker.watch_exit();
    let host = worker.host();
    // A first sample whose NVML start fails starts the worker and leaves no
    // session, so the held sample below does not wait for a thread to start.
    worker.nvml.script(|script| script.init = 9);
    release.send(()).unwrap();
    assert_eq!(host.request(deadline()).unwrap().temperature().await, None);
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.nvml.script(|script| script.init = 0);
    let until = tokio::time::Instant::now() + RESERVE + Duration::from_secs(1);
    let pending = host.request(until).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let stopped = Instant::now();
    host.stop();
    assert!(stopped.elapsed() < Duration::from_secs(1));
    assert!(host.request(deadline()).is_none());
    assert_eq!(pending.temperature().await, None);
    assert!(tokio::time::Instant::now() < until);
    assert!(exits.try_recv().is_err());
    drop(release);
    exits.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init", "init"], &READ, &["shutdown"]])
    );
    assert_eq!(worker.started.load(Ordering::SeqCst), 1);
}

/// A held session ends when the worker stops, without a further request.
#[tokio::test]
async fn the_worker_ends_a_held_session_when_it_stops() {
    let mut worker = Worker::new();
    let exits = worker.watch_exit();
    let host = worker.host();
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    host.stop();
    exits.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown"]])
    );
}

/// The worker ends a session at the end of its lease while no request
/// comes, and a lease that ends within `SAMPLE_BUDGET` of a request ends
/// before that sample, which starts a new session.
#[tokio::test]
async fn the_worker_ends_the_session_at_the_end_of_its_lease() {
    let mut worker = Worker::new();
    let host = Host::new(worker.factory(Duration::from_millis(50)));
    let sampled = Instant::now();
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    worker.wait_for("shutdown", 1);
    assert!(sampled.elapsed() >= Duration::from_millis(50));
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown"]])
    );

    let mut worker = Worker::new();
    let host = worker.host();
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    *worker.ahead.lock().unwrap() = LEASE - SAMPLE_BUDGET;
    let pending = host.request(deadline()).unwrap();
    assert_eq!(pending.temperature().await, Some(52));
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown", "init"], &READ])
    );
}

/// A lease that runs out while the workload read is held ends the session
/// before NVML is called; the read then opens a new one.
#[tokio::test]
async fn a_lease_that_runs_out_during_a_held_workload_read_ends_before_nvml() {
    let mut worker = Worker::new();
    let (release, entries) = worker.hold_workload();
    let lease = SAMPLE_BUDGET + Duration::from_millis(200);
    let host = Host::new(worker.factory(lease));
    release.send(()).unwrap();
    let first = host.request(deadline()).unwrap();
    assert_eq!(first.temperature().await, Some(52));
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let held = host.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    thread::sleep(lease + Duration::from_millis(100));
    drop(release);
    worker.wait_for("init", 2);
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown", "init"], &READ])
    );
    drop(held);
}

/// Stop during a held workload read makes no NVML call, and the request
/// waiting behind it is skipped.
#[tokio::test]
async fn stop_during_a_held_workload_read_makes_no_nvml_call() {
    let mut worker = Worker::new();
    let (release, entries) = worker.hold_workload();
    let exits = worker.watch_exit();
    let host = worker.host();
    let running = host.request(deadline()).unwrap();
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    let waiting = host.request(deadline()).unwrap();
    host.stop();
    drop(release);
    exits.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(running.temperature().await, None);
    assert_eq!(waiting.temperature().await, None);
    assert_eq!(worker.workloads.load(Ordering::SeqCst), 1);
    assert_eq!(worker.nvml.calls(), Vec::<String>::new());
}

/// Once the reading has arrived, the reply waits for its sample at most
/// `AFTER_READING`, and never past the request's own time.
#[tokio::test(start_paused = true)]
async fn the_reply_waits_for_a_slow_sample_at_most_after_reading() {
    for (until, waited) in [
        (Duration::from_secs(10), AFTER_READING),
        (Duration::from_millis(100), Duration::from_millis(100)),
    ] {
        let (_sample, reply) = oneshot::channel();
        let asked = tokio::time::Instant::now();
        let pending = Pending {
            reply,
            until: asked + until,
        };
        assert_eq!(pending.temperature().await, None);
        assert_eq!(asked.elapsed(), waited);
    }
}

/// An idle sample whose NVML read outlasts its observation's wait publishes
/// nothing but keeps the reading, so the idle samples after it within
/// `IDLE_INTERVAL` reuse it instead of each opening a session of their own.
#[tokio::test]
async fn an_idle_read_that_outlasts_the_wait_is_reused_by_the_next_samples() {
    let mut worker = Worker::idle();
    let (release, entries) = worker.hold_init();
    let host = worker.host();
    // The first sample starts the dwell and reads nothing.
    assert_eq!(host.request(deadline()).unwrap().temperature().await, None);
    *worker.ahead.lock().unwrap() = IDLE_DWELL;
    let slow = accepted(&host);
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    // The observation stops waiting `AFTER_READING` after its reading, well
    // before its deadline, while `init` is held.
    assert_eq!(slow.temperature().await, None);
    drop(release);
    worker.wait_for("shutdown", 1);
    for _ in 0..2 {
        assert_eq!(accepted(&host).temperature().await, Some(52));
    }
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown"]])
    );
    assert_eq!(worker.workloads.load(Ordering::SeqCst), 4);
}

/// An idle NVML read that ends after its request's time, `RESERVE` before
/// the observation's deadline, publishes nothing even to an observation
/// that asks for it only then, but keeps the reading as managed does: the
/// next idle samples reuse it without a session of their own.
#[tokio::test]
async fn an_idle_read_past_its_requests_time_is_kept_but_not_published() {
    let mut worker = Worker::idle();
    let (release, entries) = worker.hold_init();
    let host = worker.host();
    assert_eq!(host.request(deadline()).unwrap().temperature().await, None);
    *worker.ahead.lock().unwrap() = IDLE_DWELL;
    let short = Duration::from_millis(200);
    let late = loop {
        if let Some(late) = host.request(tokio::time::Instant::now() + RESERVE + short) {
            break late;
        }
        thread::sleep(Duration::from_millis(1));
    };
    entries.recv_timeout(Duration::from_secs(5)).unwrap();
    thread::sleep(short + Duration::from_millis(100));
    drop(release);
    worker.wait_for("shutdown", 1);
    // The observation asks only after the sample ended.
    assert_eq!(late.temperature().await, None);
    for _ in 0..2 {
        assert_eq!(accepted(&host).temperature().await, Some(52));
    }
    assert_eq!(
        worker.nvml.calls(),
        calls(&[&["init"], &READ, &["shutdown"]])
    );
}
