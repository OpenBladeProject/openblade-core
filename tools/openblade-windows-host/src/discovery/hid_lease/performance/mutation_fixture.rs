//! Explicit in-memory native-port inputs. No Windows constructor, path or token.
use super::mutation::Permit;
use super::worker::Reading;
use super::worker_tests::HANG_GUARD;
use super::*;
use std::sync::{Arc, Mutex, atomic::Ordering};
/// Edits one raw 07/8C reply frame in place.
pub(crate) type PowerEdit = Arc<dyn Fn(&mut [u8; FRAME_LENGTH]) + Send + Sync>;
#[derive(Default)]
pub(crate) struct State {
    /// Read jobs answer the battery and laptop-control getters they are
    /// asked for (`ControlQueries`); a job otherwise sends none.
    pub(crate) control_readings: bool,
    pub(crate) battery_getter_hook: Option<Arc<dyn Fn(u8, usize) + Send + Sync>>,
    pub(crate) battery_raw: u8,
    pub(crate) temporary_raw: u8,
    pub(crate) temporary_reads: usize,
    pub(crate) temporary_replies: std::collections::VecDeque<u8>,
    /// The selector and manual flag the next 0D/82 reads answer, in order,
    /// before the fixture's own.
    pub(crate) zone_replies: std::collections::VecDeque<[u8; 2]>,
    pub(crate) temporary_bad_ack: bool,
    pub(crate) temporary_fail_read: bool,
    pub(crate) temporary_bad_read: bool,
    pub(crate) battery_reads: usize,
    pub(crate) battery_replies: std::collections::VecDeque<u8>,
    pub(crate) battery_bad_ack: bool,
    pub(crate) battery_bad_read: bool,
    pub(crate) battery_fail_read: bool,
    pub(crate) sent: Vec<(u8, u8, Vec<u8>, u8)>,
    pub(crate) sent_at: Vec<Instant>,
    pub(crate) corrupt_ack: Option<usize>,
    pub(crate) writes: usize,
    pub(crate) fail_write: Option<usize>,
    pub(crate) mismatch: bool,
    // Thermal mode reads report Custom once this many setters have been accepted.
    pub(crate) mismatch_after: Option<usize>,
    // Thermal mode reads report this (selector, fans) once this many setters
    // have been accepted, whatever the setters wrote.
    pub(crate) reads_after: Option<(usize, u8, u8)>,
    pub(crate) final_read_timeout: bool,
    pub(crate) final_read_malformed: bool,
    pub(crate) on_power: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    pub(crate) on_mutation_retired: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(crate) mutation_worker_error: Option<Arc<dyn Fn() -> io::Error + Send + Sync>>,
    // The next this many write jobs fail to open their port, before any
    // exchange, as `NativePort::open` can (`windows::mutation_worker`).
    pub(crate) mutation_open_fails: usize,
    // A read job fails after its port retires, so its worker's stop stays unconfirmed.
    pub(crate) read_worker_error: Option<Arc<dyn Fn() -> io::Error + Send + Sync>>,
    pub(crate) actual: u8,
    pub(crate) recommended: u8,
    pub(crate) selectors: [u8; 2],
    pub(crate) fans: [u8; 2],
    // Firmware keeps one manual flag for both channels: a 0D/02 setter for
    // either changes what both report.
    pub(crate) shared_flag: bool,
    pub(crate) custom_levels: [u8; 2],
    // Acknowledge 0D/07 level setters without applying them.
    pub(crate) ignore_levels: bool,
    pub(crate) retired: usize,
    pub(crate) opened: usize,
    pub(crate) power_reads: usize,
    pub(crate) change_power: Option<(usize, u8)>,
    // Raw 07/8C report status (0 means success, 2): 3 FAILED and 5
    // NOT_SUPPORTED are correlated rejections. The second field switches it
    // from that power read on.
    pub(crate) power_status: u8,
    pub(crate) change_power_status: Option<(usize, u8)>,
    // The selectors and manual flags another program leaves by the time that
    // 07/8C read is answered, so the next 0D/82 reads them.
    pub(crate) change_channels: Option<(usize, [u8; 2], [u8; 2])>,
    // Windows ACLineStatus the test custody reports instead of deriving it
    // from the adapter level: Some(None) is unknown.
    pub(crate) windows_on_battery: Option<Option<bool>>,
    // Windows samples answered one by one (`State::sample_windows`): a sample
    // is named by how many 07/8C reads came before it and its 1-based place
    // among the samples since the last of them. `windows_sample` is the
    // latest one.
    pub(crate) windows_samples: std::collections::BTreeMap<(usize, usize), Option<bool>>,
    pub(crate) windows_sample: (usize, usize),
    pub(crate) change_windows: Option<(usize, Option<bool>)>,
    // Applied at the first port check after that power read's reply was
    // received: after the Reader's setter-time class decision, before its SET.
    pub(crate) change_windows_after_reply: Option<(usize, Option<bool>)>,
    // Applied when that 0D setter (1-based) is received: after its
    // submission, before its reply.
    pub(crate) change_windows_after_write: Option<(usize, Option<bool>)>,
    // The adapter level from that 0D setter (1-based) on, applied with
    // `change_windows_after_write`: Windows, when derived from the level,
    // changes before the next setter samples it.
    pub(crate) change_power_after_write: Option<(usize, u8)>,
    // The adapter level from the first 07/8C read after that 0D setter
    // (1-based) on: the setter keeps its acknowledgement.
    pub(crate) change_power_past_write: Option<(usize, u8)>,
    // Edits every raw 07/8C reply frame (byte 0 is the HID report ID).
    pub(crate) power_edit: Option<PowerEdit>,
    // Getters (class, command) whose replies time out, from that one of the
    // kind (1-based) on.
    pub(crate) silent: Vec<(u8, u8, usize)>,
    // That power read's reply completes with a receive timeout.
    pub(crate) power_timeout: Option<usize>,
    pub(crate) held_read: Option<Arc<AtomicBool>>,
    pub(crate) held_write: Option<(usize, Arc<AtomicBool>)>,
    /// The reply of each getter of this class and command holds on real time
    /// until released.
    pub(crate) held_getter: Option<(u8, u8, Arc<AtomicBool>)>,
    /// Notified each time a held read or write begins to hold.
    pub(crate) holding: Arc<tokio::sync::Notify>,
    /// Called with each setter's number (1-based) as it is sent, with the
    /// fixture state locked: a hook that stalls also stalls every reader of
    /// this state, the test custody's Windows power included.
    pub(crate) before_write: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    // Every transfer completes this long after its submission, on the
    // runtime's clock (paused in the direct Reader tests).
    pub(crate) latency: Option<Duration>,
    /// Extra latency on each 07/8C power read, on top of `latency`.
    pub(crate) power_latency: Option<Duration>,
    /// Extra latency on that 07/8C power read only (1-based), on top of
    /// `latency` and `power_latency`.
    pub(crate) power_stall: Option<(usize, Duration)>,
    /// Extra latency on each listed sent request (1-based, every class), on
    /// top of the others.
    pub(crate) exchange_stall: Vec<(usize, Duration)>,
    /// Extra latency on each 0D/01, 0D/02 and 0D/07 setter, on top of
    /// `latency`.
    pub(crate) setter_latency: Option<Duration>,
    /// The keyboard device mode a 00/84 query reports (0 Normal, 3 Driver),
    /// which an accepted 00/04 setter changes.
    pub(crate) device_mode: u8,
    pub(crate) device_mode_queries: usize,
    pub(crate) device_mode_sets: usize,
    /// Called with each 00/84 query's number (1-based) as it is sent, with
    /// the fixture state locked.
    pub(crate) device_mode_on_query: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    /// Called with each 00/04 setter's ID and mode byte as it is sent, with
    /// the fixture state locked.
    pub(crate) device_mode_on_set: Option<Arc<dyn Fn(u8, u8) + Send + Sync>>,
    /// That 00/84 query (1-based) completes with a receive timeout.
    pub(crate) device_mode_timeout: Option<usize>,
    /// The 00/04 setter fails at submission, applying nothing.
    pub(crate) device_mode_fail_set: bool,
    /// The 00/04 setter is acknowledged without changing the mode.
    pub(crate) device_mode_ignore_set: bool,
    /// The 00/04 acknowledgement echoes another mode.
    pub(crate) device_mode_bad_ack: bool,
    // Every 00/84 reply times out.
    pub(crate) device_mode_mute: bool,
    // Each keyboard 00/04 or 00/84 exchange completes this long after it is
    // sent, on the job's paused clock (see `Fixture::worker`), so a job that
    // stalls spends its own budget exactly and no host load can change it.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(crate) device_mode_latency: Option<Duration>,
    // Keeps a keyboard Driver-mode job on the real clock, for a test whose
    // subject is a delay that is itself real time, such as a record write that
    // takes real time (`delay_at`), and so has to spend the job's budget there.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(crate) device_mode_real_clock: bool,
    // A keyboard Driver-mode write job's worker retires once the Service's
    // clock has moved this far past its port's retirement, as a cancelled
    // exchange that is slow to retire would. The worker spends no real time of
    // its own: it follows the Service's clock, which a held exchange paces
    // while the worker waits (`Threads::clocked`), so the Service's bounds and
    // the retirement order by one clock whatever the host load.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    pub(crate) device_mode_retire_after: Option<Duration>,
    /// The keyboard lighting the 03/83, 03/80 and 03/82 queries report: the
    /// raw brightness, the logo state (0 off, 1 on) and the logo effect.
    /// An accepted 03/03, 03/00 or 03/02 setter changes its byte.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting: [u8; 3],
    /// Every lighting report received: its command, payload, and whether it
    /// came as a mutation transfer.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_sent: Vec<(u8, Vec<u8>, bool)>,
    /// Lighting setters (1-based, in the order received) acknowledged
    /// without being applied.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_ignore: Vec<usize>,
    /// That lighting setter (1-based) fails at submission, applying nothing.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_fail: Option<usize>,
    /// That lighting setter's (1-based) reply times out after it applies.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_timeout: Option<usize>,
    /// That lighting query's (1-based) reply times out.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_query_timeout: Option<usize>,
    /// That lighting setter's (1-based) transfer holds until released, as
    /// `held_write` holds a thermal setter.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_held: Option<(usize, Arc<AtomicBool>)>,
    /// Raw brightness values the next 03/83 queries report, in order, before
    /// the stored one.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) brightness_script: std::collections::VecDeque<u8>,
    /// The 00/86 reply payload, whose first byte is the layout; zeros when
    /// unset, the ANSI canvas layout.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) layout_reply: Option<[u8; 3]>,
    /// The 03/0A acknowledgement payload in place of its echo.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) transition_ack: Option<[u8; 2]>,
    /// Every matrix report submitted, with how many mailbox reports had been
    /// sent before it.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_frames: Vec<(usize, MatrixReport)>,
    /// When each matrix report was submitted, on the test clock.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_at: Vec<Instant>,
    /// How many matrix collections were opened.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_opens: usize,
    /// The matrix collection does not open.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_open_fails: bool,
    /// That matrix report (1-based) is refused before submission.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_refuse: Option<usize>,
    /// That matrix report (1-based) is submitted and its completion fails.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_fail: Option<usize>,
    /// That matrix report (1-based) reaches the driver, which refuses the
    /// call: it may have been received, and nothing completes.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_reject: Option<usize>,
    /// No submitted matrix report completes.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) matrix_mute: bool,
    /// A stream frame waits, submitted, until this is released; only the
    /// runtime's own bound ends it otherwise.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_held: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// A stream frame waits, queued behind a busy lane and not yet issued,
    /// until this is released; a retire meanwhile recalls it, as the lane's
    /// recall token does.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_queued: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Whether the stream's collection is open: an open or an issued frame
    /// opens it, as the lane does, and a retire closes it.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_lease: bool,
    /// How many times the stream retired its collection.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_retired: usize,
    /// The stream's collection does not open.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_unopened: bool,
    /// The stream's open never answers: only the runtime's bound ends it.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_open_hang: bool,
    /// The stream's settle never answers, as a report that never completes
    /// keeps it.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_unsettled: bool,
    /// Render jobs run on the real clock, so their handshake and frame
    /// instants compare with the Service's.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) lighting_real_clock: bool,
    /// How many times the stream opened or confirmed its collection.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_opens: usize,
    /// How many times the stream was asked to settle.
    #[cfg(feature = "service-lighting-v1")]
    pub(crate) stream_settles: usize,
    /// The one-shot laptop controls the firmware holds: the startup
    /// animation byte the 0F/98 query reports (0 on, 1 off), the
    /// function-key primary byte of 02/86 (0 function keys, 1 media keys),
    /// the Gaming Mode byte of 00/88 (1 on), and the write-only microphone
    /// indicator byte 18/04 set.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot: [u8; 4],
    /// Every one-shot report received: its class, command, payload and
    /// whether it was a mutation transfer.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot_sent: Vec<(u8, u8, Vec<u8>, bool)>,
    /// What the next one-shot setter does instead of applying and
    /// acknowledging exactly.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot_fault: Option<OneShotFault>,
    /// The next one-shot query's reply times out.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot_query_timeout: bool,
    /// Every one-shot query's reply carries this status instead of success.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot_query_status: Option<u8>,
    /// Holds the next one-shot frame, a setter or a query, after it was
    /// sent, on real time until released, as `held_write` holds a thermal
    /// setter.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(crate) one_shot_held: Option<Arc<AtomicBool>>,
}
impl State {
    /// One Windows power sample: the scripted answer for it, once, or the
    /// source the rig reads.
    pub(crate) fn sample_windows(&mut self) -> Option<bool> {
        let (reads, place) = self.windows_sample;
        self.windows_sample = if reads == self.power_reads {
            (reads, place + 1)
        } else {
            (self.power_reads, 1)
        };
        self.windows_samples
            .remove(&self.windows_sample)
            .unwrap_or_else(|| self.windows_on_battery.unwrap_or(Some(self.actual == 0)))
    }
}
/// A scripted one-shot setter fault (`State::one_shot_fault`).
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OneShotFault {
    /// The submission fails, applying nothing.
    Fail,
    /// It applies, and its reply times out.
    Timeout,
    /// It applies, and acknowledges another payload.
    BadAck,
    /// It applies nothing, and replies with this status.
    Reject(u8),
    /// It acknowledges exactly, and applies nothing.
    Ignore,
}
/// When the test sent the request a job serves, on the test's clock. They sit
/// beside the state, not in it: the state is locked for as long as a test hook
/// runs, and the rig must be able to set and clear them meanwhile.
#[derive(Default)]
struct Arrivals {
    /// A recipe on paused time takes its deadline as that request's budget from
    /// its own start (see `worker`), once.
    recipe: Option<Instant>,
    /// Every observation job of the request on paused time does the same, as a
    /// recipe does with `recipe`, so the host's time between the request and
    /// the job does not count. Not taken: the request clears it.
    observation: Option<Instant>,
}
#[derive(Clone)]
pub(crate) struct Fixture {
    pub(crate) state: Arc<Mutex<State>>,
    arrivals: Arc<Mutex<Arrivals>>,
    transactions: Arc<Transactions>,
    threads: Arc<Threads>,
}
/// Whether no lighting setter is held: a held transfer waits on real time,
/// as `held_write` does, so the port does not pause the clock for it.
#[cfg(feature = "service-lighting-v1")]
fn lighting_unheld(state: &State) -> bool {
    state.lighting_held.is_none()
}
#[cfg(not(feature = "service-lighting-v1"))]
fn lighting_unheld(_: &State) -> bool {
    true
}
/// Counted threads: started, and exited as their thread-local destructors run.
#[derive(Default)]
struct Threads {
    started: std::sync::atomic::AtomicUsize,
    exited: std::sync::atomic::AtomicUsize,
    hooked: std::sync::atomic::AtomicUsize,
    /// Started threads that are waiting on the Service's clock and do nothing
    /// until it moves (`Fixture::retire_after`), so a held clock may move for
    /// them.
    clocked: std::sync::atomic::AtomicUsize,
    /// The Service-clock instant the thread counted in `clocked` waits for.
    clock_until: Mutex<Option<Instant>>,
}
struct Exited(Arc<Threads>);
impl Drop for Exited {
    fn drop(&mut self) {
        self.0.exited.fetch_add(1, Ordering::Release);
    }
}
thread_local! {
    static EXITED: std::cell::Cell<Option<Exited>> = const { std::cell::Cell::new(None) };
}
impl Fixture {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                battery_raw: 0xd0,
                actual: 15,
                recommended: 15,
                selectors: [4, 4],
                fans: [1, 1],
                custom_levels: [2, 2],
                ..State::default()
            })),
            transactions: Arc::new(Transactions::new()),
            threads: Arc::default(),
            arrivals: Arc::default(),
        }
    }
    pub(crate) fn reserve_for_tests(&self, pairs: usize) {
        for _ in 0..pairs {
            assert!(self.transactions.reserve_pair().is_some());
        }
    }
    pub(crate) fn exhaust(&self) {
        while self.transactions.reserve_pair().is_some() {}
    }
    /// Those of `ids` the pool keeps pinned.
    pub(crate) fn pinned_transactions(&self, ids: &[u8]) -> Vec<u8> {
        ids.iter()
            .copied()
            .filter(|id| self.transactions.pinned(*id))
            .collect()
    }
    /// `Transactions::quarantine` on this port's pool.
    pub(crate) fn quarantine(&self, ids: &[u8]) {
        self.transactions.quarantine(ids);
    }
    /// IDs the pool can issue now.
    pub(crate) fn free_transactions(&self) -> usize {
        self.transactions.free()
    }
    /// Counts the current thread as running until it exits. Every job thread
    /// counts itself; a rig counts the other threads it waits on.
    pub(crate) fn count_thread(&self) {
        self.threads.started.fetch_add(1, Ordering::AcqRel);
        EXITED.set(Some(Exited(self.threads.clone())));
    }
    /// Counted threads that have exited. The count can lead a thread's
    /// finished state by its last instructions.
    pub(crate) fn exited_threads(&self) -> usize {
        self.threads.exited.load(Ordering::Acquire)
    }
    /// Runs a test hook, counting it while it runs. A hook that parks its thread
    /// is a wait the test chose, which no clock the rig holds may hide.
    pub(crate) fn hooked<R>(&self, hook: impl FnOnce() -> R) -> R {
        struct Running<'a>(&'a Threads);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.hooked.fetch_sub(1, Ordering::AcqRel);
            }
        }
        self.threads.hooked.fetch_add(1, Ordering::AcqRel);
        let _running = Running(&self.threads);
        hook()
    }
    /// Parks the calling job thread until the Service's `clock` has moved by
    /// `delay` past the arrival of the request the job serves, or past now
    /// when it serves none (`State::device_mode_retire_after`), so the host's
    /// time before the job starts does not move the instant. The thread is not
    /// counted as busy meanwhile, so a held clock moves for it in the Service's
    /// own poll steps, but never past the instant it waits for
    /// (`clock_wait_until`): the Service sees the worker retire with its clock
    /// at that instant, however late the host ran the thread. The bound only
    /// turns a clock that never moves into a failure.
    fn retire_after(
        &self,
        clock: &tokio::runtime::Handle,
        delay: Duration,
        arrival: Option<Instant>,
    ) {
        struct Waiting<'a>(&'a Threads);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.clocked.fetch_sub(1, Ordering::AcqRel);
                *self.0.clock_until.lock().unwrap() = None;
            }
        }
        let _clock = clock.enter();
        let until = arrival.unwrap_or_else(Instant::now) + delay;
        let began = std::time::Instant::now();
        *self.threads.clock_until.lock().unwrap() = Some(until);
        // One slot holds the instant, so a second waiter on a port would be
        // paced to the wrong one: fail instead.
        let others = self.threads.clocked.fetch_add(1, Ordering::AcqRel);
        assert_eq!(others, 0, "one worker at a time retires on the clock");
        let _waiting = Waiting(&self.threads);
        while Instant::now() < until {
            assert!(
                began.elapsed() < HANG_GUARD,
                "the Service's clock did not move for a worker retiring after {delay:?}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    /// The Service-clock instant a worker of this port waits for, while one
    /// does (`retire_after`): a held clock moves no further until it has.
    pub(crate) fn clock_wait_until(&self) -> Option<Instant> {
        if self.threads.clocked.load(Ordering::Acquire) == 0 {
            return None;
        }
        *self.threads.clock_until.lock().unwrap()
    }
    /// Sets the arrivals of the request the next jobs serve (see `Arrivals`).
    pub(crate) fn arrive(&self, recipe: Option<Instant>, observation: Option<Instant>) {
        let mut arrivals = self.arrivals.lock().unwrap();
        arrivals.recipe = recipe;
        arrivals.observation = observation;
    }
    /// Test hooks running now.
    pub(crate) fn hooks_running(&self) -> usize {
        self.threads.hooked.load(Ordering::Acquire)
    }
    /// Counted threads that have started and not exited.
    pub(crate) fn running_threads(&self) -> usize {
        let exited = self.exited_threads();
        let clocked = self.threads.clocked.load(Ordering::Acquire);
        self.threads.started.load(Ordering::Acquire) - exited - clocked
    }
    pub(crate) fn read(
        &self,
        authorize: Arc<dyn Fn() -> Option<ReadAdmission> + Send + Sync>,
    ) -> Worker<ReadAdmission> {
        self.worker(authorize, None)
    }
    pub(crate) fn write(&self, permit: Arc<dyn Permit>) -> Worker<ReadAdmission> {
        let auth = permit.clone();
        self.worker(Arc::new(move || auth.authorize()), Some(permit))
    }
    fn worker(
        &self,
        authorize: Arc<dyn Fn() -> Option<ReadAdmission> + Send + Sync>,
        permit: Option<Arc<dyn Permit>>,
    ) -> Worker<ReadAdmission> {
        let fixture = self.clone();
        // The clock of the runtime that asks for jobs, the Service's, on
        // which every job deadline is measured.
        let service_clock = tokio::runtime::Handle::try_current().ok();
        Worker::new(
            move |job| {
                fixture.count_thread();
                let Some(admission) = authorize() else {
                    return Ok(None);
                };
                if permit.is_some() {
                    let mut s = fixture.state.lock().unwrap();
                    if s.mutation_open_fails > 0 {
                        s.mutation_open_fails -= 1;
                        // With a worker error set, the job that never
                        // started also leaves its worker's stop unconfirmed.
                        if let Some(error) = s.mutation_worker_error.clone() {
                            return Err(error());
                        }
                        return Ok(None);
                    }
                }
                // A thermal or fan recipe, as opposed to a battery or
                // temporary-charge one.
                let thermal = permit.as_ref().is_some_and(|permit| {
                    !permit.is_battery() && permit.temporary_target().is_none()
                });
                let (paused, arrival) = {
                    let mut s = fixture.state.lock().unwrap();
                    s.opened += 1;
                    let latency = s.latency.is_some()
                        || s.power_latency.is_some()
                        || s.power_stall.is_some()
                        || !s.exchange_stall.is_empty()
                        || s.setter_latency.is_some();
                    #[cfg(feature = "service-keyboard-driver-mode-v1")]
                    let real = s.device_mode_real_clock;
                    #[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
                    let real = false;
                    #[cfg(feature = "service-lighting-v1")]
                    let real = real || s.lighting_real_clock;
                    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
                    let real = real || s.one_shot_held.is_some();
                    let paused = (latency || permit.is_none() || thermal)
                        && s.held_read.is_none()
                        && s.held_write.is_none()
                        && s.held_getter.is_none()
                        && lighting_unheld(&s)
                        && !real;
                    let arrival = if !paused {
                        None
                    } else {
                        let mut arrivals = fixture.arrivals.lock().unwrap();
                        if permit.is_some() {
                            arrivals.recipe.take()
                        } else {
                            arrivals.observation
                        }
                    };
                    (paused, arrival)
                };
                let mut reader = Reader::new(fixture.port(), admission);
                // An observation, a thermal or fan recipe, and any job with a
                // latency run on paused time unless the job holds a transfer
                // for another thread to release. The clock starts at the real
                // instant the job starts and advances only through the job's
                // own waits, so neither a slow device nor a loaded host costs it
                // time, and the deadline is compared with exact virtual
                // progress. A paused recipe, a battery or temporary-charge one
                // with a latency included, also takes the whole request budget
                // from its own start, so the host's time between the request and
                // the job does not count either. Battery and temporary-charge
                // recipes otherwise keep the real clock: the tests age their
                // results on the test's clock, which a paused job's waits would
                // run ahead of.
                //
                // Either clock starts at the real instant, which a test clock
                // a rig holds or the test paused has fallen behind. Any other
                // job therefore takes what the Service's clock leaves of its
                // deadline now, as production's real clock leaves it.
                let left = service_clock.as_ref().map(|clock| {
                    let _clock = clock.enter();
                    job.limit()
                        .deadline
                        .saturating_duration_since(Instant::now())
                });
                tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .start_paused(paused)
                    .build()?
                    .block_on(async {
                        let mut limit = job.limit();
                        if paused && let Some(arrival) = arrival {
                            limit.deadline =
                                Instant::now() + limit.deadline.saturating_duration_since(arrival);
                        } else if let Some(left) = left {
                            limit.deadline = Instant::now() + left;
                        }
                        let observed = if let Some(permit) = &permit {
                            reader
                                .mutation_job(permit.as_ref(), &job.queries, limit)
                                .await
                        } else {
                            reader.thermal_reads = job.queries.thermal_reads.clone();
                            reader.observe(&mut || authorize(), limit).await
                        };
                        let observed =
                            observed.map(|performance| Reading::thermal(admission, performance));
                        // An observation's adapter query for `canStop`, as
                        // `Reader::job` sends it after the thermal read. The
                        // other queries stay unanswered by this port.
                        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
                        let observed = match (observed, &job.queries.fan_stop_supply) {
                            (Some(reading), Some(query)) => Some(Reading {
                                fan_stop_supply: reader
                                    .read_fan_stop_supply(
                                        &mut || authorize(),
                                        limit,
                                        reading.performance,
                                        query,
                                    )
                                    .await,
                                ..reading
                            }),
                            (observed, _) => observed,
                        };
                        // The battery and laptop-control getters come last, as
                        // `Reader::job` sends them, for a test that opts in.
                        #[cfg(any(
                            feature = "service-battery-policy-v1",
                            feature = "service-one-shot-laptop-controls-v1"
                        ))]
                        let observed = match (observed, &job.queries.controls) {
                            (Some(reading), Some(queries))
                                if fixture.state.lock().unwrap().control_readings =>
                            {
                                Some(Reading {
                                    controls: reader
                                        .read_controls(&mut || authorize(), limit, queries)
                                        .await,
                                    ..reading
                                })
                            }
                            (observed, _) => observed,
                        };
                        reader.retire(None).await?;
                        #[cfg(feature = "service-keyboard-driver-mode-v1")]
                        if permit.as_ref().is_some_and(|p| p.device_mode().is_some()) {
                            let after = fixture.state.lock().unwrap().device_mode_retire_after;
                            if let (Some(after), Some(clock)) = (after, &service_clock) {
                                fixture.retire_after(clock, after, arrival);
                            }
                        }
                        if permit.is_some() {
                            let hook = fixture.state.lock().unwrap().on_mutation_retired.clone();
                            if let Some(hook) = hook {
                                fixture.hooked(|| hook());
                            }
                        }
                        let error = {
                            let state = fixture.state.lock().unwrap();
                            if permit.is_some() {
                                state.mutation_worker_error.clone()
                            } else {
                                state.read_worker_error.clone()
                            }
                        };
                        if let Some(error) = error {
                            return Err(error());
                        }
                        Ok(observed.filter(|_| {
                            permit.as_ref().map_or_else(
                                || authorize() == Some(admission),
                                |p| p.result_admitted(admission),
                            )
                        }))
                    })
            },
            None,
        )
    }
}
impl Fixture {
    fn port(&self) -> MemoryPort {
        MemoryPort {
            fixture: self.clone(),
            #[cfg(feature = "service-lighting-v1")]
            matrix: None,
            pending: None,
            reply: None,
            retired: false,
            held: None,
            reply_timeout: false,
            completion_error: None,
            ready_at: None,
        }
    }
}
struct MemoryPort {
    fixture: Fixture,
    #[cfg(feature = "service-lighting-v1")]
    matrix: Option<Option<io::Result<()>>>,
    pending: Option<(usize, Frame)>,
    reply: Option<Frame>,
    retired: bool,
    held: Option<Arc<AtomicBool>>,
    reply_timeout: bool,
    completion_error: Option<io::ErrorKind>,
    ready_at: Option<Instant>,
}
impl Port for MemoryPort {
    fn transactions(&self) -> &Transactions {
        &self.fixture.transactions
    }
    fn verify(&mut self, limit: Limit<'_>) -> io::Result<()> {
        if self.pending.is_none() && self.reply.is_none() {
            let mut s = self.fixture.state.lock().unwrap();
            if let Some((at, windows)) = s.change_windows_after_reply
                && at == s.power_reads
            {
                s.windows_on_battery = Some(windows);
                s.change_windows_after_reply = None;
            }
        }
        limit.check()
    }
    fn submit(&mut self, transfer: Transfer, limit: Limit<'_>) -> io::Result<()> {
        limit.check()?;
        assert!(!self.retired && self.pending.is_none());
        self.ready_at = self
            .fixture
            .state
            .lock()
            .unwrap()
            .latency
            .map(|latency| Instant::now() + latency);
        #[cfg(any(
            feature = "service-lighting-v1",
            feature = "service-one-shot-laptop-controls-v1"
        ))]
        let mutation = matches!(transfer, Transfer::SendMutation(_));
        match transfer {
            Transfer::ReceiveReply => {
                if self.reply_timeout {
                    self.completion_error = Some(io::ErrorKind::TimedOut);
                    self.reply_timeout = false;
                }
                self.pending = Some((91, self.reply.take().ok_or(io::ErrorKind::UnexpectedEof)?));
            }
            Transfer::SendGetter(frame) | Transfer::SendMutation(frame) => {
                let mut s = self.fixture.state.lock().unwrap();
                let class = frame[7];
                let command = frame[8];
                let id = frame[2];
                let payload = &frame[9..9 + frame[6] as usize];
                s.sent.push((class, command, payload.to_vec(), id));
                s.sent_at.push(Instant::now());
                let extra = match (class, command) {
                    (7, 0x8c) => {
                        let stall = s
                            .power_stall
                            .filter(|(at, _)| *at == s.power_reads + 1)
                            .map(|(_, stall)| stall);
                        s.power_latency.unwrap_or_default() + stall.unwrap_or_default()
                    }
                    (13, 1 | 2 | 7) => s.setter_latency.unwrap_or_default(),
                    #[cfg(feature = "service-keyboard-driver-mode-v1")]
                    (0, 0x04 | 0x84) => s.device_mode_latency.unwrap_or_default(),
                    _ => Duration::ZERO,
                } + s
                    .exchange_stall
                    .iter()
                    .filter(|(at, _)| *at == s.sent.len())
                    .map(|(_, stall)| *stall)
                    .sum::<Duration>();
                if !extra.is_zero() {
                    self.ready_at = Some(self.ready_at.unwrap_or_else(Instant::now) + extra);
                }
                if class == 7
                    && matches!(command, 0x92 | 0x8f)
                    && let Some(hook) = &s.battery_getter_hook
                {
                    let reads = s.battery_reads;
                    self.fixture.hooked(|| hook(command, reads));
                }
                #[cfg(feature = "service-one-shot-laptop-controls-v1")]
                let mut one_shot_status = None;
                let response = match (class, command) {
                    (13, 1 | 2 | 7) => {
                        if let Some(check) = &s.before_write {
                            let number = s.writes + 1;
                            self.fixture.hooked(|| check(number));
                        }
                        assert_eq!(payload.len(), if command == 2 { 4 } else { 3 });
                        assert_eq!(payload[0], 1);
                        if command == 2 {
                            assert!(payload[3] <= 1);
                        }
                        let index = (payload[1] - 1) as usize;
                        if command == 2 {
                            s.selectors[index] = payload[2];
                            if s.shared_flag {
                                s.fans = [payload[3]; 2];
                            } else {
                                s.fans[index] = payload[3];
                            }
                        }
                        // 0D/07 [1, component, level]: CPU 1, GPU 2.
                        if command == 7 && !s.ignore_levels {
                            assert!(payload[2] <= 2);
                            s.custom_levels[index] = payload[2];
                        }
                        s.writes += 1;
                        if let Some((at, windows)) = s.change_windows_after_write
                            && at == s.writes
                        {
                            s.windows_on_battery = Some(windows);
                        }
                        if let Some((at, actual)) = s.change_power_after_write
                            && at == s.writes
                        {
                            s.actual = actual;
                        }
                        if let Some((number, release)) = &s.held_write
                            && *number == s.writes
                        {
                            self.held = Some(release.clone());
                            s.holding.notify_one();
                        }
                        if s.fail_write == Some(s.writes) {
                            return Err(io::ErrorKind::Other.into());
                        }
                        payload.to_vec()
                    }
                    (13, 0x82) => {
                        if let Some(release) = &s.held_read {
                            self.held = Some(release.clone());
                            s.holding.notify_one();
                        }
                        let index = (payload[1] - 1) as usize;
                        let next = s.zone_replies.pop_front();
                        vec![
                            1,
                            payload[1],
                            match s.reads_after {
                                _ if next.is_some() => next.unwrap()[0],
                                Some((at, selector, _)) if at == s.writes => selector,
                                _ if s.mismatch && s.writes == 2
                                    || s.mismatch_after == Some(s.writes) =>
                                {
                                    4
                                }
                                _ => s.selectors[index],
                            },
                            match s.reads_after {
                                _ if next.is_some() => next.unwrap()[1],
                                Some((at, _, fans)) if at == s.writes => fans,
                                _ => s.fans[index],
                            },
                        ]
                    }
                    (13, 0x87) => vec![1, payload[1], s.custom_levels[(payload[1] - 1) as usize]],
                    (7, 0x92) => {
                        s.battery_reads += 1;
                        if s.battery_reads > 1 {
                            self.reply_timeout = s.battery_fail_read;
                        }
                        vec![if s.battery_reads > 1 {
                            s.battery_replies.pop_front().unwrap_or(s.battery_raw)
                        } else {
                            s.battery_raw
                        }]
                    }
                    (7, 0x8f) => {
                        s.temporary_reads += 1;
                        self.reply_timeout = s.temporary_fail_read;
                        vec![s.temporary_replies.pop_front().unwrap_or(s.temporary_raw)]
                    }
                    (7, 0x0f) => {
                        if let Some(check) = &s.before_write {
                            let number = s.writes + 1;
                            self.fixture.hooked(|| check(number));
                        }
                        assert_eq!(payload.len(), 1);
                        assert!(matches!(payload[0], 0 | 4));
                        s.writes += 1;
                        s.temporary_raw = payload[0];
                        if let Some((n, release)) = &s.held_write
                            && *n == s.writes
                        {
                            self.held = Some(release.clone());
                            s.holding.notify_one();
                        }
                        if s.fail_write == Some(s.writes) {
                            return Err(io::ErrorKind::Other.into());
                        }
                        vec![if s.temporary_bad_ack {
                            payload[0] ^ 1
                        } else {
                            payload[0]
                        }]
                    }
                    (7, 0x12) => {
                        if let Some(check) = &s.before_write {
                            let number = s.writes + 1;
                            self.fixture.hooked(|| check(number));
                        }
                        assert_eq!(payload.len(), 1);
                        s.writes += 1;
                        s.battery_raw = payload[0];
                        if let Some((number, release)) = &s.held_write
                            && *number == s.writes
                        {
                            self.held = Some(release.clone());
                            s.holding.notify_one();
                        }
                        if s.fail_write == Some(s.writes) {
                            return Err(io::ErrorKind::Other.into());
                        }
                        vec![if s.battery_bad_ack {
                            payload[0] ^ 1
                        } else {
                            payload[0]
                        }]
                    }
                    (7, 0x8c) => {
                        s.power_reads += 1;
                        if let Some(hook) = &s.on_power {
                            let reads = s.power_reads;
                            self.fixture.hooked(|| hook(reads));
                        }
                        if let Some((at, actual)) = s.change_power
                            && at == s.power_reads
                        {
                            s.actual = actual;
                        }
                        if let Some((at, actual)) = s.change_power_past_write
                            && at == s.writes
                        {
                            s.actual = actual;
                        }
                        if let Some((at, status)) = s.change_power_status
                            && at == s.power_reads
                        {
                            s.power_status = status;
                        }
                        if let Some((at, selectors, fans)) = s.change_channels
                            && at == s.power_reads
                        {
                            (s.selectors, s.fans) = (selectors, fans);
                        }
                        if let Some((at, windows)) = s.change_windows
                            && at == s.power_reads
                        {
                            s.windows_on_battery = Some(windows);
                        }
                        vec![s.actual, s.recommended]
                    }
                    (0, 0x84) => {
                        assert_eq!(payload, [0, 0]);
                        s.device_mode_queries += 1;
                        if let Some(hook) = &s.device_mode_on_query {
                            let queries = s.device_mode_queries;
                            self.fixture.hooked(|| hook(queries));
                        }
                        if s.device_mode_timeout == Some(s.device_mode_queries)
                            || s.device_mode_mute
                        {
                            self.reply_timeout = true;
                        }
                        vec![s.device_mode, 0]
                    }
                    (0, 0x04) => {
                        assert!(matches!(payload, [0 | 3, 0]), "{payload:?}");
                        s.device_mode_sets += 1;
                        if let Some(hook) = &s.device_mode_on_set {
                            let mode = payload[0];
                            self.fixture.hooked(|| hook(id, mode));
                        }
                        if s.device_mode_fail_set {
                            return Err(io::ErrorKind::Other.into());
                        }
                        if !s.device_mode_ignore_set {
                            s.device_mode = payload[0];
                        }
                        let mut ack = payload.to_vec();
                        if s.device_mode_bad_ack {
                            ack[0] ^= 3;
                        }
                        ack
                    }
                    #[cfg(feature = "service-lighting-v1")]
                    (0, 0x86) => {
                        assert!(!mutation);
                        assert_eq!(payload, [0, 0, 0]);
                        s.lighting_sent.push((command, payload.to_vec(), mutation));
                        s.layout_reply.unwrap_or_default().to_vec()
                    }
                    #[cfg(feature = "service-lighting-v1")]
                    (3, 0x0a) => {
                        assert!(mutation);
                        assert_eq!(payload, [5, 0]);
                        s.lighting_sent.push((command, payload.to_vec(), mutation));
                        let number = s.lighting_sent.iter().filter(|sent| sent.2).count();
                        if s.lighting_fail == Some(number) {
                            return Err(io::ErrorKind::Other.into());
                        }
                        if s.lighting_timeout == Some(number) {
                            self.reply_timeout = true;
                        }
                        s.transition_ack.unwrap_or([5, 0]).to_vec()
                    }
                    #[cfg(feature = "service-lighting-v1")]
                    (3, 0x83 | 0x80 | 0x82 | 0x03 | 0x00 | 0x02) => {
                        s.lighting_sent.push((command, payload.to_vec(), mutation));
                        let setter = matches!(command, 0x03 | 0x00 | 0x02);
                        assert_eq!(setter, mutation, "{command:x}");
                        let led = if command & 0x7f == 0x03 { 5 } else { 4 };
                        assert_eq!(payload[..2], [1, led], "{command:x}");
                        assert_eq!(payload.len(), 3);
                        let byte = match command & 0x7f {
                            0x03 => 0,
                            0x00 => 1,
                            _ => 2,
                        };
                        if setter {
                            let number = s.lighting_sent.iter().filter(|sent| sent.2).count();
                            if s.lighting_fail == Some(number) {
                                return Err(io::ErrorKind::Other.into());
                            }
                            if !s.lighting_ignore.contains(&number) {
                                s.lighting[byte] = payload[2];
                            }
                            if s.lighting_timeout == Some(number) {
                                self.reply_timeout = true;
                            }
                            if let Some((held, release)) = &s.lighting_held
                                && *held == number
                            {
                                self.held = Some(release.clone());
                                s.holding.notify_one();
                            }
                            payload.to_vec()
                        } else {
                            let number = s.lighting_sent.iter().filter(|sent| !sent.2).count();
                            if s.lighting_query_timeout == Some(number) {
                                self.reply_timeout = true;
                            }
                            let value = if byte == 0 {
                                s.brightness_script.pop_front().unwrap_or(s.lighting[0])
                            } else {
                                s.lighting[byte]
                            };
                            vec![1, led, value]
                        }
                    }
                    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
                    (0x0f, 0x18 | 0x98) | (2, 0x06 | 0x86) | (0, 0x08 | 0x88) | (0x18, 0x04) => {
                        s.one_shot_sent
                            .push((class, command, payload.to_vec(), mutation));
                        if let Some(release) = s.one_shot_held.take() {
                            self.held = Some(release);
                            s.holding.notify_one();
                        }
                        let setter = command & 0x80 == 0;
                        assert_eq!(setter, mutation, "{class:x}/{command:x}");
                        let index = match class {
                            0x0f => 0,
                            2 => 1,
                            0 => 2,
                            _ => 3,
                        };
                        if setter {
                            let (value, mut ack) = match (class, payload) {
                                (0x0f, [0, value @ (0 | 1)]) => (*value, payload.to_vec()),
                                (2, [1, value @ (0 | 1)]) => (*value, payload.to_vec()),
                                (0, [value @ (0 | 1), 0, 0, 0]) => (*value, vec![0x32, 0x0a, 0, 0]),
                                (0x18, [0, 2, value @ (0 | 1)]) => (*value, payload.to_vec()),
                                _ => panic!(
                                    "unexpected one-shot setter {class:x}/{command:x} {payload:?}"
                                ),
                            };
                            let fault = s.one_shot_fault.take();
                            if fault == Some(OneShotFault::Fail) {
                                return Err(io::ErrorKind::Other.into());
                            }
                            if !matches!(
                                fault,
                                Some(OneShotFault::Ignore | OneShotFault::Reject(_))
                            ) {
                                s.one_shot[index] = value;
                            }
                            match fault {
                                Some(OneShotFault::Timeout) => self.reply_timeout = true,
                                Some(OneShotFault::BadAck) => ack[0] ^= 1,
                                Some(OneShotFault::Reject(status)) => {
                                    one_shot_status = Some(status)
                                }
                                _ => {}
                            }
                            ack
                        } else {
                            if std::mem::take(&mut s.one_shot_query_timeout) {
                                self.reply_timeout = true;
                            }
                            one_shot_status = s.one_shot_query_status;
                            match (class, payload) {
                                (0x0f, [0]) => vec![s.one_shot[0]],
                                (2, [1, 0]) => vec![1, s.one_shot[1]],
                                (0, [0, 0, 0, 0]) => vec![s.one_shot[2], 0, 0, 0],
                                _ => panic!(
                                    "unexpected one-shot query {class:x}/{command:x} {payload:?}"
                                ),
                            }
                        }
                    }
                    _ => panic!("unexpected typed fixture command {class:x}/{command:x}"),
                };
                let mut reply = [0; FRAME_LENGTH];
                reply[1..].copy_from_slice(
                    &RazerReport::create(id, class, command, &response)
                        .unwrap()
                        .encode(),
                );
                reply[1] = 2;
                #[cfg(feature = "service-one-shot-laptop-controls-v1")]
                if let Some(status) = one_shot_status {
                    reply[1] = status;
                }
                if class == 7 && command == 0x8c && s.power_status != 0 {
                    reply[1] = s.power_status;
                }
                if class == 7 && command == 0x8c {
                    if let Some(edit) = &s.power_edit {
                        edit(&mut reply);
                    }
                    if s.power_timeout == Some(s.power_reads) {
                        self.reply_timeout = true;
                    }
                }
                if class == 13 && matches!(command, 1 | 2 | 7) && s.corrupt_ack == Some(s.writes) {
                    reply[2] ^= 1;
                }
                if class == 13 && command == 0x82 && s.writes == 2 {
                    self.reply_timeout = s.final_read_timeout;
                    if s.final_read_malformed {
                        reply[0] = 1;
                    }
                }
                if class == 7 && command == 0x92 && s.battery_reads > 1 && s.battery_bad_read {
                    reply[0] = 1;
                }
                if class == 7 && command == 0x8f && s.temporary_bad_read {
                    reply[0] = 1;
                }
                let of_kind = |sent: &&(u8, u8, Vec<u8>, u8)| (sent.0, sent.1) == (class, command);
                let count = s.sent.iter().filter(of_kind).count();
                if s.silent
                    .iter()
                    .any(|(at, of, from)| (*at, *of) == (class, command) && count >= *from)
                {
                    self.reply_timeout = true;
                }
                if let Some((at, of, release)) = &s.held_getter
                    && (*at, *of) == (class, command)
                {
                    self.held = Some(release.clone());
                    s.holding.notify_one();
                }
                self.reply = Some(reply);
                self.pending = Some((0, frame));
            }
        }
        Ok(())
    }
    fn poll(&mut self) -> Option<io::Result<(usize, Frame)>> {
        if self
            .held
            .as_ref()
            .is_some_and(|release| !release.load(std::sync::atomic::Ordering::Acquire))
            || self.ready_at.is_some_and(|at| Instant::now() < at)
        {
            return None;
        }
        self.held = None;
        if let Some(error) = self.completion_error.take() {
            self.pending.take();
            return Some(Err(error.into()));
        }
        self.pending.take().map(Ok)
    }
    fn cancel(&mut self) {}
    fn poll_retirement(&mut self) -> io::Result<bool> {
        if self
            .held
            .as_ref()
            .is_some_and(|release| !release.load(std::sync::atomic::Ordering::Acquire))
        {
            return Ok(false);
        }
        self.pending = None;
        #[cfg(feature = "service-lighting-v1")]
        {
            self.matrix = None;
        }
        if !self.retired {
            self.fixture.state.lock().unwrap().retired += 1;
            self.retired = true;
        }
        Ok(true)
    }
    #[cfg(feature = "service-lighting-v1")]
    fn open_matrix(&mut self, limit: Limit<'_>) -> io::Result<()> {
        limit.check()?;
        assert!(!self.retired);
        if self.matrix.is_some() {
            return Ok(());
        }
        let mut s = self.fixture.state.lock().unwrap();
        if s.matrix_open_fails {
            return Err(blocked("fixture matrix collection does not open"));
        }
        s.matrix_opens += 1;
        self.matrix = Some(None);
        Ok(())
    }
    #[cfg(feature = "service-lighting-v1")]
    fn submit_matrix(&mut self, report: &MatrixReport, limit: Limit<'_>) -> Result<(), Unwritten> {
        limit.check().map_err(|_| Unwritten::Unsent)?;
        assert!(!self.retired);
        let slot = self.matrix.as_mut().expect("matrix opened before a report");
        assert!(slot.is_none(), "one matrix report at a time");
        let mut s = self.fixture.state.lock().unwrap();
        let number = s.matrix_frames.len() + 1;
        if s.matrix_refuse == Some(number) {
            s.matrix_refuse = None;
            return Err(Unwritten::Unsent);
        }
        let sent = s.sent.len();
        s.matrix_frames.push((sent, *report));
        s.matrix_at.push(Instant::now());
        if s.matrix_reject == Some(number) {
            return Err(Unwritten::InDoubt);
        }
        *slot = Some(if s.matrix_fail == Some(number) {
            Err(io::ErrorKind::Other.into())
        } else {
            Ok(())
        });
        Ok(())
    }
    #[cfg(feature = "service-lighting-v1")]
    fn poll_matrix(&mut self) -> Option<io::Result<()>> {
        if self.fixture.state.lock().unwrap().matrix_mute {
            return None;
        }
        self.matrix.as_mut()?.take()
    }
}
// Every getter the job sends is answered only with both groups composed.
#[cfg(all(
    feature = "service-battery-policy-v1",
    feature = "service-one-shot-laptop-controls-v1"
))]
#[path = "control_readings_tests.rs"]
mod control_readings_tests;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_entry_tests.rs"]
mod fan_stop_entry_tests;
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
#[path = "fan_stop_supply_tests.rs"]
mod fan_stop_supply_tests;
#[cfg(feature = "service-lighting-v1")]
#[path = "lighting_render_tests.rs"]
mod lighting_render_tests;
#[cfg(feature = "service-lighting-v1")]
#[path = "lighting_tests.rs"]
mod lighting_tests;
#[path = "mutation_pace_tests.rs"]
mod pace_tests;
#[path = "mutation_pool_tests.rs"]
mod pool_tests;
/// The fixture's animated stream (`MatrixStream`): each frame is one more
/// matrix report in `State::matrix_frames`, with the same refusal, driver
/// rejection and completion failure as a job's report, `stream_held`
/// keeps it in flight and `stream_queued` keeps it queued. Its frames do
/// not end at their deadline: the runtime bounds every wait on the stream
/// itself.
#[cfg(feature = "service-lighting-v1")]
struct FixtureStream(Fixture);
#[cfg(feature = "service-lighting-v1")]
impl Fixture {
    pub(crate) fn stream(&self) -> std::rc::Rc<dyn MatrixStream> {
        std::rc::Rc::new(FixtureStream(self.clone()))
    }
}
#[cfg(feature = "service-lighting-v1")]
impl MatrixStream for FixtureStream {
    fn open(&self) -> Pending<Result<(), Unwritten>> {
        let mut s = self.0.state.lock().unwrap();
        s.stream_opens += 1;
        if s.stream_open_hang {
            return Box::pin(std::future::pending());
        }
        let opened = if s.stream_unopened {
            Err(Unwritten::Unsent)
        } else {
            s.stream_lease = true;
            Ok(())
        };
        Box::pin(std::future::ready(opened))
    }
    fn frame(&self, report: MatrixReport, _: Instant) -> Pending<Result<(), Unwritten>> {
        let state = self.0.state.clone();
        Box::pin(async move {
            let (queued, retired) = {
                let s = state.lock().unwrap();
                (s.stream_queued.clone(), s.stream_retired)
            };
            if let Some(release) = queued {
                while !release.load(Ordering::Acquire) {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                if state.lock().unwrap().stream_retired != retired {
                    return Err(Unwritten::Unsent);
                }
            }
            let held = {
                let mut s = state.lock().unwrap();
                let number = s.matrix_frames.len() + 1;
                if s.matrix_refuse == Some(number) {
                    s.matrix_refuse = None;
                    return Err(Unwritten::Unsent);
                }
                let sent = s.sent.len();
                s.stream_lease = true;
                s.matrix_frames.push((sent, report));
                s.matrix_at.push(Instant::now());
                if s.matrix_reject == Some(number) || s.matrix_fail == Some(number) {
                    return Err(Unwritten::InDoubt);
                }
                s.stream_held.clone()
            };
            if let Some(release) = held {
                while !release.load(Ordering::Acquire) {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
            }
            if state.lock().unwrap().matrix_mute {
                return Err(Unwritten::InDoubt);
            }
            Ok(())
        })
    }
    fn retire(&self) {
        let mut s = self.0.state.lock().unwrap();
        s.stream_retired += 1;
        s.stream_lease = false;
    }
    fn settle(&self, _: Instant) -> Pending<bool> {
        let mut s = self.0.state.lock().unwrap();
        s.stream_settles += 1;
        if s.stream_unsettled {
            return Box::pin(std::future::pending());
        }
        Box::pin(std::future::ready(true))
    }
}
