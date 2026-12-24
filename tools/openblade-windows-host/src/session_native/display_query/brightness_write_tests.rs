//! Manual setBrightness through the real feature-owned worker, the shared
//! WMI policy and a scripted native boundary, with injected power, fence and
//! durable storage. No Windows supplier, endpoint or hardware is used.
use super::*;
use crate::session_native::display_query::observation::{BrightnessOwner, fixture_query_owned};
use crate::session_native::display_query::test_support::Memory;
use openblade_platform_windows::{
    brightness::{
        Acknowledgement, CallBudget, MethodRow, ReadingRow, Submission, TopologyFailure,
        WindowsBrightnessWorker, WmiBrightnessNative,
    },
    display::{
        DisplayReadError,
        scripted::{RefreshTiming, Scenario},
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};

const LEVELS: [u8; 5] = [0, 25, 50, 75, 100];

fn panel() -> InternalDisplayTopology {
    Scenario::Available
        .topology_with_hdr(false, RefreshTiming::default(), false)
        .unwrap()
}

fn instance() -> String {
    let InternalDisplayTopology::Single(panel) = panel() else {
        panic!("panel")
    };
    let path = panel
        .monitor_name
        .unwrap()
        .device_path
        .unwrap()
        .into_string()
        .unwrap();
    let prefix = path
        .strip_prefix(r"\\?\")
        .unwrap_or(&path)
        .split('#')
        .take(3)
        .collect::<Vec<_>>()
        .join(r"\");
    format!("{prefix}_0")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::session_native::display_query) enum Mode {
    /// Acknowledge and change the level.
    Apply,
    /// Acknowledge without changing the level (readback mismatch).
    Ignore,
    /// Fail after the submission boundary.
    Timeout,
    /// Lose the worker thread after the submission boundary.
    Panic,
}

struct Wmi {
    percent: Mutex<u8>,
    /// The panel's supported levels, as WMI reports them.
    levels: Mutex<Vec<u8>>,
    mode: Mutex<Mode>,
    /// Native setter invocations, whether or not the fence admitted them.
    setters: AtomicUsize,
    /// Submissions that passed the fence and the gate.
    submitted: AtomicUsize,
    native: AtomicUsize,
    /// Workers started by the owner (replacement after an explicit read).
    starts: AtomicUsize,
    /// 1-based active-reading call that fails (0: none).
    fail_read_at: AtomicUsize,
    reads: AtomicUsize,
    /// Set after the submission boundary (cancellation racing a write).
    cancel_on_submit: Mutex<Option<Arc<AtomicBool>>>,
}

impl Wmi {
    fn new(percent: u8, mode: Mode) -> Arc<Self> {
        Arc::new(Self {
            percent: Mutex::new(percent),
            levels: Mutex::new(LEVELS.into()),
            mode: Mutex::new(mode),
            setters: AtomicUsize::new(0),
            submitted: AtomicUsize::new(0),
            native: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
            fail_read_at: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            cancel_on_submit: Mutex::new(None),
        })
    }
}

struct Native(Arc<Wmi>);
impl WmiBrightnessNative for Native {
    type Method = ();
    fn topology(&mut self, _: &CallBudget<'_>) -> Result<InternalDisplayTopology, TopologyFailure> {
        self.0.native.fetch_add(1, Ordering::SeqCst);
        Ok(panel())
    }
    fn active_readings(
        &mut self,
        _: &CallBudget<'_>,
        _: usize,
    ) -> Result<Vec<ReadingRow>, NativeFailure> {
        self.0.native.fetch_add(1, Ordering::SeqCst);
        let read = self.0.reads.fetch_add(1, Ordering::SeqCst) + 1;
        if read == self.0.fail_read_at.load(Ordering::SeqCst) {
            return Err(NativeFailure::Status(-1));
        }
        Ok(vec![ReadingRow {
            instance: Some(instance()),
            percent: Some(*self.0.percent.lock().unwrap()),
            levels: Some(self.0.levels.lock().unwrap().clone()),
            data_failure: None,
        }])
    }
    fn active_methods(
        &mut self,
        _: &CallBudget<'_>,
        _: usize,
    ) -> Result<Vec<MethodRow<()>>, NativeFailure> {
        self.0.native.fetch_add(1, Ordering::SeqCst);
        Ok(vec![MethodRow {
            instance: Some(instance()),
            handle: (),
        }])
    }
    fn set_brightness(
        &mut self,
        _: (),
        level: u8,
        submission: &mut Submission<'_>,
    ) -> Result<Acknowledgement, NativeFailure> {
        self.0.setters.fetch_add(1, Ordering::SeqCst);
        submission.begin()?;
        self.0.submitted.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = &*self.0.cancel_on_submit.lock().unwrap() {
            cancel.store(true, Ordering::SeqCst);
        }
        match *self.0.mode.lock().unwrap() {
            Mode::Apply => {
                *self.0.percent.lock().unwrap() = level;
                Ok(Acknowledgement::Status(0))
            }
            Mode::Ignore => Ok(Acknowledgement::Status(0)),
            Mode::Timeout => Err(NativeFailure::DeadlineExceeded),
            Mode::Panic => panic!("injected WMI worker loss after submission"),
        }
    }
}

struct TestFence {
    changed: bool,
    admit: bool,
    checks: Arc<AtomicUsize>,
}
impl SubmissionFence for TestFence {
    fn topology(&self) -> Result<InternalDisplayTopology, DisplayReadError> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        Ok(if self.changed {
            InternalDisplayTopology::NoInternalDisplay
        } else {
            panel()
        })
    }
    fn admit(&self) -> bool {
        self.admit
    }
}

pub(in crate::session_native::display_query) struct Host {
    pub(in crate::session_native::display_query) power: Option<PowerContext>,
    changed: bool,
    admit: bool,
    fence_checks: Arc<AtomicUsize>,
    queries: usize,
}
impl Host {
    pub(in crate::session_native::display_query) fn admitted(source: u8) -> Self {
        Self {
            power: Some(PowerContext {
                source,
                generation: 7,
            }),
            changed: false,
            admit: true,
            fence_checks: Arc::default(),
            queries: 0,
        }
    }
}
impl WriteHost for Host {
    fn power(&self) -> Option<PowerContext> {
        self.power
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        assert_eq!(
            Some(admitted),
            self.power,
            "fence binds the captured context"
        );
        Arc::new(TestFence {
            changed: self.changed,
            admit: self.admit,
            checks: self.fence_checks.clone(),
        })
    }
    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
        let InternalDisplayTopology::Single(display) = panel() else {
            panic!("panel")
        };
        BrightnessTarget::from_display(&display)
    }
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        self.queries += 1;
        fixture_query_owned(brightness.clone(), canceled)
    }
}

pub(in crate::session_native::display_query) struct Rig {
    wmi: Arc<Wmi>,
    pub(in crate::session_native::display_query) owner: SharedBrightness,
    file: Memory,
    recovery: Mutex<Recovery<Memory>>,
}
impl Rig {
    pub(in crate::session_native::display_query) fn new(
        percent: u8,
        mode: Mode,
        file: Memory,
    ) -> Self {
        let wmi = Wmi::new(percent, mode);
        let native = wmi.clone();
        let starts = wmi.clone();
        let owner = BrightnessOwner::with_starter(move || {
            starts.starts.fetch_add(1, Ordering::SeqCst);
            let native = native.clone();
            WindowsBrightnessWorker::start_scripted(move || Native(native))
        });
        Self {
            wmi,
            owner: Arc::new(Mutex::new(owner)),
            recovery: Mutex::new(Recovery::load(file.clone())),
            file,
        }
    }
    fn set(&self, host: &mut Host, expected: u8, percent: u8) -> io::Result<WriteOutcome> {
        self.set_canceled(host, expected, percent, &AtomicBool::new(false))
    }
    fn set_canceled(
        &self,
        host: &mut Host,
        expected: u8,
        percent: u8,
        canceled: &AtomicBool,
    ) -> io::Result<WriteOutcome> {
        set_brightness(
            host,
            &self.owner,
            &self.recovery,
            SetBrightness {
                expected_power_source: expected,
                percent,
            },
            canceled,
        )
    }
    pub(in crate::session_native::display_query) fn behave(&self, mode: Mode) {
        *self.wmi.mode.lock().unwrap() = mode;
    }
    pub(in crate::session_native::display_query) fn level(&self) -> u8 {
        *self.wmi.percent.lock().unwrap()
    }
    /// The next read of the panel fails.
    pub(in crate::session_native::display_query) fn fail_next_read(&self) {
        let next = self.wmi.reads.load(Ordering::SeqCst) + 1;
        self.wmi.fail_read_at.store(next, Ordering::SeqCst);
    }
    pub(in crate::session_native::display_query) fn submitted(&self) -> usize {
        self.wmi.submitted.load(Ordering::SeqCst)
    }
    fn epoch(&self) -> super::super::recovery::Epoch {
        self.recovery.lock().unwrap().epoch()
    }
    fn setters(&self) -> usize {
        self.wmi.setters.load(Ordering::SeqCst)
    }
}
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self
            .owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shutdown();
    }
}

fn flag(record: &serde_json::Value, name: &str) -> bool {
    record[name].as_bool().unwrap()
}

#[test]
fn nearest_supported_level_is_submitted_once_confirmed_and_recorded() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Host::admitted(1);
    let outcome = rig.set(&mut host, 1, 40).unwrap();
    assert_eq!(outcome.status, Status::Succeeded);
    assert_eq!(outcome.error, None);
    // 40 selects the nearest WMI level, 50; the reply carries a fresh query.
    assert_eq!(outcome.state.brightness(), Some(50));
    assert_eq!((rig.setters(), rig.submitted()), (1, 1));
    assert_eq!(host.fence_checks.load(Ordering::SeqCst), 1);
    assert_eq!(host.queries, 1);
    // Begin and complete both reached durable storage before returning.
    assert_eq!(rig.file.writes.load(Ordering::SeqCst), 2);
    let record = rig.file.record();
    assert_eq!(record["LastReconciledPowerSource"], 1);
    assert!(flag(&record, "ManualHold"));
    assert!(!flag(&record, "AutomaticWritesPaused"));
    assert!(!flag(&record, "UncertainBrightness"));

    // The current level never invokes the setter again.
    let unchanged = rig.set(&mut host, 1, 50).unwrap();
    assert_eq!(unchanged.status, Status::Succeeded);
    assert_eq!(rig.setters(), 1);
}

#[test]
fn denied_admission_and_preparation_failures_never_reach_the_setter() {
    // Unconfirmed power: blocked after a durable manual hold, never prepared.
    let rig = Rig::new(25, Mode::Apply, Memory::legacy(0));
    let mut host = Host::admitted(0);
    host.power = None;
    let outcome = rig.set(&mut host, 0, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(UNCONFIRMED_POWER))
    );
    assert_eq!(
        rig.wmi.native.load(Ordering::SeqCst),
        3,
        "only the reply query read WMI"
    );
    // Blocked completion restores the inherited (unpaused) state.
    let record = rig.file.record();
    assert!(!flag(&record, "AutomaticWritesPaused") && !flag(&record, "UncertainBrightness"));

    // Changed power source.
    let mut host = Host::admitted(1);
    let outcome = rig.set(&mut host, 2, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(CHANGED_POWER))
    );

    // Managed ExternalUnknown needs Service external-power evidence that a
    // native power context never holds, so it is the changed-source refusal.
    let mut host = Host::admitted(0);
    let setters = rig.setters();
    let outcome = rig.set(&mut host, 3, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(CHANGED_POWER))
    );
    assert_eq!(rig.setters(), setters);

    // Origin, session or power generation changed after preparation.
    let mut host = Host::admitted(1);
    host.admit = false;
    let outcome = rig.set(&mut host, 1, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(STALE))
    );
    assert_eq!(host.fence_checks.load(Ordering::SeqCst), 1);

    // Target changed after preparation.
    let mut host = Host::admitted(1);
    host.changed = true;
    let outcome = rig.set(&mut host, 1, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(PANEL_CHANGED))
    );

    // Canceled before submission (client loss, deadline or Stop).
    let mut host = Host::admitted(1);
    let outcome = rig
        .set_canceled(&mut host, 1, 75, &AtomicBool::new(true))
        .unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(CANCELED))
    );

    // The native setter was entered twice (fence refusals) but never submitted.
    assert_eq!((rig.setters(), rig.submitted()), (2, 0));
    let record = rig.file.record();
    assert!(!flag(&record, "AutomaticWritesPaused") && !flag(&record, "UncertainBrightness"));
    // Nothing was paused: an admitted request still succeeds afterwards.
    let mut host = Host::admitted(1);
    assert_eq!(rig.set(&mut host, 1, 75).unwrap().status, Status::Succeeded);
}

#[test]
fn checkpoint_failure_before_submission_blocks_without_device_interaction() {
    let file = Memory::legacy(1);
    file.allow.store(0, Ordering::SeqCst);
    let rig = Rig::new(25, Mode::Apply, file);
    let mut host = Host::admitted(1);
    let outcome = rig.set(&mut host, 1, 75).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Blocked, Some(CHECKPOINT))
    );
    assert_eq!(rig.setters(), 0);
    assert_eq!(host.fence_checks.load(Ordering::SeqCst), 0);
    // No prior checkpoint and no confirmed source: managed saves an
    // ExternalUnknown manual hold, then refuses the unconfirmed power.
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Host::admitted(1);
    host.power = None;
    assert_eq!(
        rig.set(&mut host, 1, 75).unwrap().error,
        Some(UNCONFIRMED_POWER)
    );
    assert_eq!(rig.setters(), 0);
    assert_eq!(rig.file.record()["LastReconciledPowerSource"], 3);
}

#[test]
fn refusals_answer_with_the_reply_query_state() {
    let state = |rig: &Rig| {
        let read = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
        serde_json::to_value(read).unwrap()
    };

    // Checkpoint refusal: one reply query, and its state is the answer.
    let file = Memory::legacy(1);
    file.allow.store(0, Ordering::SeqCst);
    let rig = Rig::new(25, Mode::Apply, file);
    let mut host = Host::admitted(1);
    let refused = rig.set(&mut host, 1, 75).unwrap();
    assert_eq!(refused.error, Some(CHECKPOINT));
    assert_eq!(host.queries, 1);
    assert_eq!(refused.state.brightness(), Some(25));
    assert_eq!(serde_json::to_value(&refused.state).unwrap(), state(&rig));

    // Gate refusal after a possible submission: likewise.
    let rig = Rig::new(25, Mode::Timeout, Memory::default());
    let mut host = Host::admitted(2);
    assert_eq!(
        rig.set(&mut host, 2, 75).unwrap().status,
        Status::Indeterminate
    );
    let queries = host.queries;
    let refused = rig.set(&mut host, 2, 75).unwrap();
    assert_eq!(refused.error, Some(PAUSED));
    assert_eq!(host.queries, queries + 1);
    assert!(refused.state.brightness().is_some());
    assert_eq!(serde_json::to_value(&refused.state).unwrap(), state(&rig));
}

#[test]
fn possible_submission_pauses_without_replay_across_restart_until_explicit_read() {
    for mode in [Mode::Timeout, Mode::Ignore] {
        let rig = Rig::new(25, mode, Memory::default());
        let mut host = Host::admitted(2);
        let outcome = rig.set(&mut host, 2, 75).unwrap();
        assert_eq!(
            (outcome.status, outcome.error),
            (Status::Indeterminate, Some(UNCONFIRMED))
        );
        assert_eq!(rig.submitted(), 1);
        let record = rig.file.record();
        assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));

        // Same process: refused before any device interaction, never replayed.
        let native = rig.wmi.native.load(Ordering::SeqCst);
        let blocked = rig.set(&mut host, 2, 75).unwrap();
        assert_eq!(
            (blocked.status, blocked.error),
            (Status::Blocked, Some(PAUSED))
        );
        assert_eq!(rig.submitted(), 1);
        assert_eq!(
            rig.wmi.native.load(Ordering::SeqCst) - native,
            3,
            "reply query only"
        );

        // Restart: the durable checkpoint restores the gate.
        let restarted = Rig::new(25, Mode::Apply, rig.file.clone());
        assert!(restarted.recovery.lock().unwrap().unresolved().brightness);
        let blocked = restarted.set(&mut host, 2, 75).unwrap();
        assert_eq!(blocked.error, Some(PAUSED));
        assert_eq!(restarted.setters(), 0);

        // An explicit read that observes brightness reopens manual writes.
        let read = fixture_query_owned(restarted.owner.clone(), &AtomicBool::new(false)).unwrap();
        restarted.recovery.lock().unwrap().explicit_read(&read);
        assert!(!restarted.recovery.lock().unwrap().unresolved().brightness);
        let outcome = restarted.set(&mut host, 2, 75).unwrap();
        assert_eq!(outcome.status, Status::Succeeded);
        assert_eq!(restarted.submitted(), 1);
    }
}

#[test]
fn uncertain_completion_persistence_latches_the_pause() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Host::admitted(0);
    // Begin persists; the completion write then fails after a confirmed change.
    rig.file.allow.store(1, Ordering::SeqCst);
    let outcome = rig.set(&mut host, 0, 100).unwrap();
    assert_eq!(outcome.status, Status::Succeeded);
    assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    // The durable bytes still hold the begin checkpoint (paused, uncertain).
    let record = rig.file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
    rig.file.allow.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(rig.set(&mut host, 0, 0).unwrap().error, Some(PAUSED));
    assert_eq!(rig.submitted(), 1);
}

#[test]
fn lost_worker_after_submission_records_indeterminate_then_stops_the_feature() {
    let rig = Rig::new(25, Mode::Panic, Memory::default());
    let mut host = Host::admitted(1);
    let error = rig
        .set(&mut host, 1, 75)
        .err()
        .expect("worker loss is fatal");
    assert_eq!(error.to_string(), "brightness worker disconnected");
    assert_eq!(rig.submitted(), 1);
    // Certainty was recorded before the fatal return; no reply query ran.
    assert_eq!(host.queries, 0);
    let record = rig.file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
    assert!(rig.recovery.lock().unwrap().unresolved().brightness);
}

#[test]
fn same_process_explicit_read_replaces_the_paused_worker_without_replay() {
    for mode in [Mode::Timeout, Mode::Ignore] {
        let rig = Rig::new(25, mode, Memory::default());
        let mut host = Host::admitted(2);
        assert_eq!(
            rig.set(&mut host, 2, 75).unwrap().status,
            Status::Indeterminate
        );
        *rig.wmi.mode.lock().unwrap() = Mode::Apply;
        let none = AtomicBool::new(false);

        // A read that misses brightness keeps the gate and the paused worker.
        rig.wmi
            .fail_read_at
            .store(rig.wmi.reads.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
        let missed = fixture_query_owned(rig.owner.clone(), &none).unwrap();
        assert_eq!(missed.brightness(), None);
        explicit_read(&rig.owner, &rig.recovery, &missed, rig.epoch()).unwrap();
        assert_eq!(rig.set(&mut host, 2, 50).unwrap().error, Some(PAUSED));
        assert_eq!(rig.submitted(), 1);

        // An explicit read through the same worker joins and replaces it.
        let read = fixture_query_owned(rig.owner.clone(), &none).unwrap();
        assert_eq!(read.brightness(), Some(25));
        explicit_read(&rig.owner, &rig.recovery, &read, rig.epoch()).unwrap();
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        let next = rig.set(&mut host, 2, 50).unwrap();
        assert_eq!((next.status, next.error), (Status::Succeeded, None));
        assert_eq!(next.state.brightness(), Some(50));
        assert_eq!(
            rig.submitted(),
            2,
            "one new submission, never a replay of 75"
        );
        assert_eq!(
            rig.wmi.starts.load(Ordering::SeqCst),
            2,
            "the paused worker was replaced"
        );
    }
}

struct NoHdr(Host);
impl WriteHost for NoHdr {
    fn power(&self) -> Option<PowerContext> {
        self.0.power()
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        self.0.fence(admitted)
    }
    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
        self.0.target()
    }
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        let mut value = serde_json::to_value(self.0.query(brightness, canceled)?).unwrap();
        value["hdrSupported"] = serde_json::Value::Bool(false);
        Ok(serde_json::from_value(value).unwrap())
    }
}

#[test]
fn inherited_unrelated_uncertainty_keeps_the_managed_pause_but_not_the_write_gate() {
    let file = Memory::default();
    *file.bytes.lock().unwrap() = Some(
        br#"{"SchemaVersion":4,"LastReconciledPowerSource":1,"ManualHold":true,"AutomaticWritesPaused":true,"UncertainHdr":true}"#
            .to_vec(),
    );
    let rig = Rig::new(25, Mode::Apply, file);
    let mut host = NoHdr(Host::admitted(1));
    let none = AtomicBool::new(false);
    for (percent, submitted) in [(75, 1), (50, 2)] {
        let request = SetBrightness {
            expected_power_source: 1,
            percent,
        };
        let outcome = set_brightness(&mut host, &rig.owner, &rig.recovery, request, &none).unwrap();
        assert_eq!((outcome.status, outcome.error), (Status::Succeeded, None));
        assert_eq!(rig.submitted(), submitted);
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        // Managed CompleteManualOperation still cannot confirm HDR.
        let record = rig.file.record();
        assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainHdr"));
    }
}

#[test]
fn unchanged_request_is_never_uncertain_even_if_the_reply_read_fails() {
    let rig = Rig::new(50, Mode::Apply, Memory::default());
    let mut host = Host::admitted(1);
    // Read 1 is the worker's own observation; read 2 is the reply query.
    rig.wmi.fail_read_at.store(2, Ordering::SeqCst);
    let outcome = rig.set(&mut host, 1, 40).unwrap();
    assert_eq!((outcome.status, outcome.error), (Status::Succeeded, None));
    assert_eq!(outcome.state.brightness(), None);
    assert_eq!(rig.setters(), 0);
    assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
    assert_eq!(rig.set(&mut host, 1, 75).unwrap().status, Status::Succeeded);
}

#[test]
fn cancellation_after_submission_is_recorded_without_replay() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Host::admitted(1);
    let canceled = Arc::new(AtomicBool::new(false));
    *rig.wmi.cancel_on_submit.lock().unwrap() = Some(canceled.clone());
    let outcome = rig.set_canceled(&mut host, 1, 75, &canceled).unwrap();
    // The submission completed; the interrupted reply query cannot show it, so
    // the record is uncertain (managed records cancellation the same way).
    assert_eq!(rig.submitted(), 1);
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Indeterminate, Some(UNCONFIRMED))
    );
    assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    *rig.wmi.cancel_on_submit.lock().unwrap() = None;
    assert_eq!(rig.set(&mut host, 1, 75).unwrap().error, Some(PAUSED));
    assert_eq!(rig.submitted(), 1);
}

#[test]
fn explicit_read_without_an_unresolved_write_keeps_the_worker() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Host::admitted(1);
    assert_eq!(rig.set(&mut host, 1, 75).unwrap().status, Status::Succeeded);
    let read = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
    assert_eq!(read.brightness(), Some(75));
    explicit_read(&rig.owner, &rig.recovery, &read, rig.epoch()).unwrap();
    assert_eq!(rig.set(&mut host, 1, 50).unwrap().status, Status::Succeeded);
    assert_eq!(
        rig.wmi.starts.load(Ordering::SeqCst),
        1,
        "no replacement without a gate"
    );
}

/// The power generation changes after the first `power()` read.
struct Drifting(Host, AtomicUsize);
impl WriteHost for Drifting {
    fn power(&self) -> Option<PowerContext> {
        let read = self.1.fetch_add(1, Ordering::SeqCst);
        self.0.power().map(|mut power| {
            if read > 0 {
                power.generation += 1;
            }
            power
        })
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        self.0.fence(admitted)
    }
    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
        self.0.target()
    }
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        self.0.query(brightness, canceled)
    }
}

#[test]
fn power_change_after_a_confirmed_write_is_indeterminate_like_managed() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = Drifting(Host::admitted(1), AtomicUsize::new(0));
    let request = SetBrightness {
        expected_power_source: 1,
        percent: 75,
    };
    let none = AtomicBool::new(false);
    let outcome = set_brightness(&mut host, &rig.owner, &rig.recovery, request, &none).unwrap();
    assert_eq!(
        (outcome.status, outcome.error),
        (Status::Indeterminate, Some(STALE_AFTER))
    );
    assert_eq!(rig.submitted(), 1);
    assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    let record = rig.file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
}

#[test]
fn unchanged_request_skips_the_post_write_power_check_like_managed() {
    // Managed SetBrightnessAsync returns before the setter for a no-op, so
    // EnsureCurrent never runs and a later power change is not uncertainty.
    let rig = Rig::new(50, Mode::Apply, Memory::default());
    let mut host = Drifting(Host::admitted(1), AtomicUsize::new(0));
    let request = SetBrightness {
        expected_power_source: 1,
        percent: 50,
    };
    let none = AtomicBool::new(false);
    let outcome = set_brightness(&mut host, &rig.owner, &rig.recovery, request, &none).unwrap();
    assert_eq!((outcome.status, outcome.error), (Status::Succeeded, None));
    assert_eq!(rig.setters(), 0);
    assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
}

/// The reply query fails with a non-cancellation error.
struct FailingQuery(Host);
impl WriteHost for FailingQuery {
    fn power(&self) -> Option<PowerContext> {
        self.0.power()
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        self.0.fence(admitted)
    }
    fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
        self.0.target()
    }
    fn query(&mut self, _: &SharedBrightness, _: &AtomicBool) -> io::Result<Snapshot> {
        self.0.queries += 1;
        Err(io::Error::other("display query failed"))
    }
}

#[test]
fn fatal_reply_query_records_the_submitted_write_before_failing() {
    let rig = Rig::new(25, Mode::Apply, Memory::default());
    let mut host = FailingQuery(Host::admitted(1));
    let request = SetBrightness {
        expected_power_source: 1,
        percent: 75,
    };
    let none = AtomicBool::new(false);
    let error = set_brightness(&mut host, &rig.owner, &rig.recovery, request, &none)
        .err()
        .expect("a failed reply query is fatal");
    assert_eq!(error.to_string(), "display query failed");
    assert_eq!((rig.submitted(), host.0.queries), (1, 1));
    // The confirmed level cannot be shown, so the record is uncertain.
    assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    let record = rig.file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
    assert!(!flag(&record, "UncertainHdr"));
}

/// The function row's display brightness keys: one step through the same
/// manual operation, gate and checkpoint as `setBrightness`.
#[cfg(openblade_function_row_brightness)]
mod step {
    use super::*;
    use openblade_platform_windows::function_row_hook::executor::Direction::{
        self, Decrease, Increase,
    };
    use serde_json::json;

    impl Rig {
        fn step(&self, host: &mut Host, direction: Direction) -> (WriteOutcome, Option<u8>) {
            step_brightness(
                host,
                &self.owner,
                &self.recovery,
                direction,
                &AtomicBool::new(false),
            )
            .unwrap()
        }
    }

    /// Managed `WmiDisplayBrightnessController.SelectAdjacentLevel` cases
    /// (`FunctionRowActionExecutorTests`): the current level, the panel's
    /// levels, the direction and the level managed selects (`None` for null).
    fn managed_cases() -> Vec<(u8, Vec<u8>, Direction, Option<u8>)> {
        let coarse = vec![0, 25, 50, 75, 100];
        let dense: Vec<u8> = (0..=100).collect();
        vec![
            (50, coarse.clone(), Decrease, Some(25)),
            (50, coarse.clone(), Increase, Some(75)),
            (60, coarse.clone(), Decrease, Some(50)),
            (60, coarse.clone(), Increase, Some(75)),
            (92, dense.clone(), Decrease, Some(82)),
            (92, dense, Increase, Some(100)),
            (
                5,
                vec![0, 1, 2, 3, 4, 5, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100],
                Decrease,
                Some(0),
            ),
            (
                96,
                vec![0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 96, 97, 98, 99, 100],
                Increase,
                Some(100),
            ),
            (0, coarse.clone(), Decrease, None),
            (100, coarse, Increase, None),
        ]
    }

    #[test]
    fn a_step_selects_the_level_managed_selects() {
        for (current, levels, direction, expected) in managed_cases() {
            let rig = Rig::new(current, Mode::Apply, Memory::default());
            *rig.wmi.levels.lock().unwrap() = levels.clone();
            let mut host = Host::admitted(1);
            let (outcome, changed) = rig.step(&mut host, direction);
            let case = format!("{current} {levels:?} {direction:?}");
            assert_eq!(
                (outcome.status, outcome.error),
                (Status::Succeeded, None),
                "{case}"
            );
            assert_eq!(changed, expected, "{case}");
            assert_eq!(rig.submitted(), usize::from(expected.is_some()), "{case}");
            assert_eq!(
                outcome.state.brightness(),
                Some(expected.unwrap_or(current)),
                "{case}"
            );
        }
    }

    /// A held automatic record that owns an application's brightness: what a
    /// step must leave exactly as it found it.
    fn owned_record(hold: bool) -> String {
        json!({
            "SchemaVersion": 4,
            "LastReconciledPowerSource": 1,
            "ApplicationProfileId": "0f8fad5b-d9cb-469f-a165-70867728950e",
            "Baseline": {"RefreshRateKey": null, "HdrEnabled": null,
                "ColorProfileKey": null, "BrightnessPercent": 70},
            "OwnedRefreshRate": false,
            "OwnedHdr": false,
            "OwnedColorProfile": false,
            "OwnedBrightness": true,
            "ManualHold": hold,
            "AutomaticWritesPaused": false,
            "UncertainRefreshRate": false,
            "UncertainHdr": false,
            "UncertainColorProfile": false,
            "UncertainBrightness": false,
        })
        .to_string()
    }

    #[test]
    fn a_step_records_no_manual_operation() {
        // Managed's Fn step bypasses the display automation coordinator: the
        // hold, automation's baseline and ownership and the last source stay.
        for hold in [false, true] {
            let before = owned_record(hold);
            let rig = Rig::new(25, Mode::Apply, Memory::with(&before));
            // A different confirmed source does not become the record's.
            let mut host = Host::admitted(0);
            let (outcome, changed) = rig.step(&mut host, Increase);
            assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
            assert_eq!(host.fence_checks.load(Ordering::SeqCst), 1);
            // The step's in-flight record and its completion both persisted.
            assert_eq!(rig.file.writes.load(Ordering::SeqCst), 2);
            assert_eq!(
                rig.file.record(),
                serde_json::from_str::<serde_json::Value>(&before).unwrap()
            );
            assert_eq!(rig.recovery.lock().unwrap().flags().0, hold);
        }
    }

    #[test]
    fn a_step_without_a_recorded_source_takes_the_confirmed_one() {
        for source in [0, 1, 2] {
            let rig = Rig::new(25, Mode::Apply, Memory::default());
            let mut host = Host::admitted(source);
            let (outcome, changed) = rig.step(&mut host, Increase);
            assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
            let record = rig.file.record();
            assert_eq!(record["LastReconciledPowerSource"], source);
            assert!(!flag(&record, "ManualHold"));
            assert!(!flag(&record, "AutomaticWritesPaused"));
            assert!(!flag(&record, "UncertainBrightness"));
        }
        // Manual external power with no source on record: only a held record
        // would be admitted, so the step is refused, changing nothing.
        let rig = Rig::new(25, Mode::Apply, Memory::default());
        let mut host = Host::admitted(3);
        let (outcome, changed) = rig.step(&mut host, Increase);
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Blocked, Some(CHECKPOINT), None)
        );
        assert_eq!(rig.submitted(), 0);
        assert_eq!(rig.file.writes.load(Ordering::SeqCst), 0);
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (false, false, Fields::default())
        );
        // With a recorded source it admits the step and keeps that source.
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(2));
        let (outcome, _) = rig.step(&mut host, Decrease);
        assert_eq!(outcome.status, Status::Succeeded);
        assert_eq!(rig.file.record()["LastReconciledPowerSource"], 2);
    }

    #[test]
    fn a_crash_mid_step_restarts_with_an_unconfirmed_step() {
        let file = Memory::with(&owned_record(false));
        let mut recovery = Recovery::load(file.clone());
        assert!(recovery.begin_step(Fields::BRIGHTNESS, Some(1)));
        let record = file.record();
        assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
        assert!(!flag(&record, "ManualHold"));
        assert_eq!(record["OwnedBrightness"], true);
        // The in-memory pause automation schedules by is untouched.
        assert_eq!(recovery.flags(), (false, false, Fields::default()));
        drop(recovery);

        let restarted = Rig::new(25, Mode::Apply, file);
        {
            let recovery = restarted.recovery.lock().unwrap();
            assert!(recovery.unresolved().brightness);
            assert_eq!(recovery.flags(), (false, false, Fields::default()));
        }
        let mut host = Host::admitted(1);
        let (outcome, changed) = restarted.step(&mut host, Increase);
        assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
        let record = restarted.file.record();
        assert!(!flag(&record, "AutomaticWritesPaused") && !flag(&record, "ManualHold"));
    }

    #[test]
    fn a_failed_save_of_a_step_s_result_costs_a_restart_one_read() {
        let file = Memory::legacy(1);
        // The step's begin persists; its completion does not.
        file.allow.store(1, Ordering::SeqCst);
        let rig = Rig::new(25, Mode::Apply, file);
        let mut host = Host::admitted(1);
        let (outcome, _) = rig.step(&mut host, Increase);
        assert_eq!(outcome.status, Status::Succeeded);
        let record = rig.file.record();
        assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
        // The step is confirmed, and managed's coordinator knows of none.
        {
            let recovery = rig.recovery.lock().unwrap();
            assert_eq!(recovery.unresolved(), Fields::default());
            assert_eq!(recovery.flags(), (false, false, Fields::default()));
        }
        let restarted = Rig::new(50, Mode::Apply, Memory::with(&record.to_string()));
        assert!(restarted.recovery.lock().unwrap().unresolved().brightness);
        let queries = host.queries;
        let (outcome, changed) = restarted.step(&mut host, Increase);
        assert_eq!((outcome.status, changed), (Status::Succeeded, Some(75)));
        assert_eq!(host.queries, queries + 2);
    }

    #[test]
    fn a_refused_step_never_reaches_the_setter() {
        // No trusted power context (a source on record admits the record).
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let mut host = Host::admitted(1);
        host.power = None;
        let (outcome, changed) = rig.step(&mut host, Increase);
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Blocked, Some(UNCONFIRMED_POWER), None)
        );
        // The checkpoint could not be saved.
        let file = Memory::legacy(1);
        file.allow.store(0, Ordering::SeqCst);
        let rig = Rig::new(25, Mode::Apply, file);
        let mut host = Host::admitted(1);
        let (outcome, _) = rig.step(&mut host, Increase);
        assert_eq!(
            (outcome.status, outcome.error),
            (Status::Blocked, Some(CHECKPOINT))
        );
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (false, false, Fields::default())
        );
        assert_eq!(host.fence_checks.load(Ordering::SeqCst), 0);
        // The fence refused after preparation (Origin, session, power or Stop).
        let rig = Rig::new(25, Mode::Apply, Memory::default());
        let mut host = Host::admitted(1);
        host.admit = false;
        let (outcome, _) = rig.step(&mut host, Decrease);
        assert_eq!(
            (outcome.status, outcome.error),
            (Status::Blocked, Some(STALE))
        );
        // Canceled before submission (the hook run stopped).
        let (outcome, _) = step_brightness(
            &mut Host::admitted(1),
            &rig.owner,
            &rig.recovery,
            Decrease,
            &AtomicBool::new(true),
        )
        .unwrap();
        assert_eq!(
            (outcome.status, outcome.error),
            (Status::Blocked, Some(CANCELED))
        );
        assert_eq!(rig.submitted(), 0);
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
    }

    #[test]
    fn the_next_key_resolves_an_unconfirmed_step_and_steps_afresh() {
        for mode in [Mode::Timeout, Mode::Ignore] {
            let rig = Rig::new(25, mode, Memory::default());
            let mut host = Host::admitted(1);
            let (outcome, changed) = rig.step(&mut host, Increase);
            assert_eq!(
                (outcome.status, outcome.error, changed),
                (Status::Indeterminate, Some(UNCONFIRMED), None)
            );
            let record = rig.file.record();
            assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
            assert!(flag(&record, "FunctionRowStepBrightness"));

            // Managed pauses nothing for a step.
            assert_eq!(
                rig.recovery.lock().unwrap().flags(),
                (false, false, Fields::default())
            );
            rig.behave(Mode::Apply);

            // A key whose read shows no brightness resolves nothing and keeps
            // the worker whose submission is unresolved.
            let starts = rig.wmi.starts.load(Ordering::SeqCst);
            rig.fail_next_read();
            let before = rig.file.record();
            let (blocked, _) = rig.step(&mut host, Increase);
            assert_eq!(blocked.error, Some(PAUSED));
            assert_eq!(rig.file.record(), before);
            assert_eq!(rig.wmi.starts.load(Ordering::SeqCst), starts);

            // Restart: the record alone carries the doubt to the next key.
            let file = Memory::with(&rig.file.record().to_string());
            let restarted = Rig::new(25, Mode::Apply, file);
            for (rig, submitted) in [(&rig, 2), (&restarted, 1)] {
                let queries = host.queries;
                let (outcome, changed) = rig.step(&mut host, Increase);
                assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
                assert_eq!(rig.submitted(), submitted, "one new step, never a replay");
                // The resolving read and the reply.
                assert_eq!(host.queries, queries + 2);
                let record = rig.file.record();
                assert!(!flag(&record, "AutomaticWritesPaused"));
                assert!(!flag(&record, "UncertainBrightness"));
                assert!(record["FunctionRowStepBrightness"].is_null());
                // Without a doubt a key makes no read of its own.
                rig.step(&mut host, Increase);
                assert_eq!(host.queries, queries + 3);
            }
            // The worker that held the submission is replaced.
            assert_eq!(rig.wmi.starts.load(Ordering::SeqCst), starts + 1);
        }
    }

    #[test]
    fn a_manual_write_left_unresolved_pauses_the_keys() {
        let rig = Rig::new(25, Mode::Ignore, Memory::default());
        let mut host = Host::admitted(2);
        assert_eq!(
            rig.set(&mut host, 2, 75).unwrap().status,
            Status::Indeterminate
        );
        let (blocked, changed) = rig.step(&mut host, Decrease);
        assert_eq!(
            (blocked.status, blocked.error, changed),
            (Status::Blocked, Some(PAUSED), None)
        );
        assert_eq!(rig.setters(), 1);
    }

    #[test]
    fn a_lost_worker_after_submission_is_fatal_and_recorded() {
        let rig = Rig::new(25, Mode::Panic, Memory::default());
        let mut host = Host::admitted(1);
        let error = step_brightness(
            &mut host,
            &rig.owner,
            &rig.recovery,
            Increase,
            &AtomicBool::new(false),
        )
        .err()
        .expect("worker loss is fatal");
        assert_eq!(error.to_string(), "brightness worker disconnected");
        assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    }

    /// A host whose trusted power context moves once the step was admitted
    /// (a power generation advanced by automation or the status watcher).
    struct Moving {
        inner: Host,
        after: Option<PowerContext>,
        calls: AtomicUsize,
    }
    impl WriteHost for Moving {
        fn power(&self) -> Option<PowerContext> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.inner.power
            } else {
                self.after
            }
        }
        fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
            self.inner.fence(admitted)
        }
        fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
            self.inner.target()
        }
        fn query(
            &mut self,
            brightness: &SharedBrightness,
            canceled: &AtomicBool,
        ) -> io::Result<Snapshot> {
            self.inner.query(brightness, canceled)
        }
    }

    fn moving(source: u8, after: Option<PowerContext>) -> Moving {
        Moving {
            inner: Host::admitted(source),
            after,
            calls: AtomicUsize::new(0),
        }
    }

    /// Review probe C: managed's step checks no power context after its
    /// write, so a confirmed step is not made uncertain by a moved one.
    #[test]
    fn a_confirmed_step_stays_confirmed_when_the_power_context_moves() {
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let next = PowerContext {
            source: 1,
            generation: 8,
        };
        let (outcome, changed) = step_brightness(
            &mut moving(1, Some(next)),
            &rig.owner,
            &rig.recovery,
            Increase,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Succeeded, None, Some(50))
        );
        let record = rig.file.record();
        assert!(!flag(&record, "AutomaticWritesPaused"));
        assert!(!flag(&record, "UncertainBrightness"));
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        // The next key is not paused.
        let (outcome, changed) = rig.step(&mut Host::admitted(1), Increase);
        assert_eq!((outcome.status, changed), (Status::Succeeded, Some(75)));
    }

    #[test]
    fn a_step_keeps_no_source_it_can_no_longer_vouch_for() {
        // A held record that owns nothing needs no source.
        let held = json!({
            "SchemaVersion": 4,
            "LastReconciledPowerSource": 3,
            "ApplicationProfileId": null,
            "Baseline": null,
            "OwnedRefreshRate": false,
            "OwnedHdr": false,
            "OwnedColorProfile": false,
            "OwnedBrightness": false,
            "ManualHold": true,
            "AutomaticWritesPaused": false,
            "UncertainRefreshRate": false,
            "UncertainHdr": false,
            "UncertainColorProfile": false,
            "UncertainBrightness": false,
        })
        .to_string();
        let moved = PowerContext {
            source: 2,
            generation: 8,
        };
        for (after, kept) in [(Some(moved), 3), (None, 3), (Host::admitted(1).power, 1)] {
            let rig = Rig::new(25, Mode::Apply, Memory::with(&held));
            let (outcome, _) = step_brightness(
                &mut moving(1, after),
                &rig.owner,
                &rig.recovery,
                Increase,
                &AtomicBool::new(false),
            )
            .unwrap();
            assert_eq!(outcome.status, Status::Succeeded);
            let record = rig.file.record();
            assert_eq!(record["LastReconciledPowerSource"], kept, "{after:?}");
            assert!(flag(&record, "ManualHold"));
        }
        // Without a hold a record needs a source, so it keeps the admitted one
        // and saves the completed step, leaving nothing paused.
        let rig = Rig::new(25, Mode::Apply, Memory::default());
        step_brightness(
            &mut moving(1, Some(moved)),
            &rig.owner,
            &rig.recovery,
            Increase,
            &AtomicBool::new(false),
        )
        .unwrap();
        let record = rig.file.record();
        assert_eq!(record["LastReconciledPowerSource"], 1);
        assert!(!flag(&record, "AutomaticWritesPaused"));
        assert!(!flag(&record, "UncertainBrightness"));
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (false, false, Fields::default())
        );
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        let (outcome, changed) = rig.step(&mut Host::admitted(1), Increase);
        assert_eq!((outcome.status, changed), (Status::Succeeded, Some(75)));
    }

    /// A step that found automation paused and held leaves both to the read
    /// that would end them without it.
    #[test]
    fn an_unconfirmed_step_leaves_a_held_pause_to_its_read() {
        let latched = json!({
            "SchemaVersion": 4,
            "LastReconciledPowerSource": 1,
            "ApplicationProfileId": null,
            "Baseline": null,
            "OwnedRefreshRate": false,
            "OwnedHdr": false,
            "OwnedColorProfile": false,
            "OwnedBrightness": false,
            "ManualHold": true,
            "AutomaticWritesPaused": true,
            "UncertainRefreshRate": false,
            "UncertainHdr": false,
            "UncertainColorProfile": false,
            "UncertainBrightness": false,
        })
        .to_string();
        let rig = Rig::new(25, Mode::Ignore, Memory::with(&latched));
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (true, true, Fields::default())
        );
        let (outcome, _) = rig.step(&mut Host::admitted(1), Increase);
        assert_eq!(outcome.status, Status::Indeterminate);
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (true, true, Fields::default())
        );
        let read = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
        explicit_read(&rig.owner, &rig.recovery, &read, rig.epoch()).unwrap();
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (false, false, Fields::default())
        );
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        assert!(!flag(&rig.file.record(), "ManualHold"));
    }

    /// The reply read shows another level than the worker confirmed, so the
    /// step reports no level (and the role shows no OSD).
    #[test]
    fn a_step_its_reply_does_not_confirm_reports_no_level() {
        struct Drifting {
            inner: Host,
            wmi: Arc<Wmi>,
        }
        impl WriteHost for Drifting {
            fn power(&self) -> Option<PowerContext> {
                self.inner.power()
            }
            fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
                self.inner.fence(admitted)
            }
            fn target(&mut self) -> Result<BrightnessTarget, BrightnessError> {
                self.inner.target()
            }
            fn query(
                &mut self,
                brightness: &SharedBrightness,
                canceled: &AtomicBool,
            ) -> io::Result<Snapshot> {
                *self.wmi.percent.lock().unwrap() = 25;
                self.inner.query(brightness, canceled)
            }
        }
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let mut host = Drifting {
            inner: Host::admitted(1),
            wmi: rig.wmi.clone(),
        };
        let (outcome, changed) = step_brightness(
            &mut host,
            &rig.owner,
            &rig.recovery,
            Increase,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(rig.submitted(), 1);
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Indeterminate, Some(UNCONFIRMED), None)
        );
        assert!(rig.recovery.lock().unwrap().unresolved().brightness);
    }

    #[test]
    fn a_step_refused_before_its_record_reads_and_records_nothing() {
        // No trusted power context.
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let mut host = Host::admitted(1);
        host.power = None;
        let (outcome, _) = rig.step(&mut host, Increase);
        assert_eq!(outcome.error, Some(UNCONFIRMED_POWER));
        assert_eq!(outcome.state.brightness(), None);
        assert_eq!(host.queries, 0);
        assert_eq!(rig.file.writes.load(Ordering::SeqCst), 0);
        // Paused by an unresolved manual brightness write.
        let rig = Rig::new(25, Mode::Ignore, Memory::legacy(1));
        let mut host = Host::admitted(1);
        rig.set(&mut host, 1, 75).unwrap();
        let (queries, writes) = (host.queries, rig.file.writes.load(Ordering::SeqCst));
        let (outcome, _) = rig.step(&mut host, Increase);
        assert_eq!(outcome.error, Some(PAUSED));
        assert_eq!(host.queries, queries);
        assert_eq!(rig.file.writes.load(Ordering::SeqCst), writes);
        // The record could not be saved.
        let file = Memory::legacy(1);
        file.allow.store(0, Ordering::SeqCst);
        let rig = Rig::new(25, Mode::Apply, file);
        let mut host = Host::admitted(1);
        let (outcome, _) = rig.step(&mut host, Increase);
        assert_eq!(outcome.error, Some(CHECKPOINT));
        assert_eq!(host.queries, 0);
    }

    /// Review probe B: a manual write that began before an unconfirmed step
    /// completes after it. Its completion neither restores nor confirms over
    /// the step's pause and uncertainty, in memory or across a restart.
    #[test]
    fn a_completion_overtaken_by_an_unconfirmed_step_keeps_it_unresolved() {
        for (status, level) in [(Status::Failed, 25), (Status::Succeeded, 75)] {
            let file = Memory::legacy(1);
            let mut recovery = Recovery::load(file.clone());
            assert!(recovery.begin(Fields::BRIGHTNESS, Some(1)));
            assert!(recovery.begin_step(Fields::BRIGHTNESS, Some(1)));
            recovery.complete_step(Status::Indeterminate, Some(1));
            let rig = Rig::new(level, Mode::Apply, Memory::default());
            let state = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
            recovery.complete(status, &state);
            assert!(recovery.unresolved().brightness, "{status:?}");
            let (_, paused, uncertain) = recovery.flags();
            assert!(paused && uncertain.brightness, "{status:?}");
            let record = file.record();
            assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainBrightness"));
            drop(recovery);
            assert!(Recovery::load(file).unresolved().brightness);
        }
    }

    /// The stale-snapshot variant: a read taken before an unconfirmed step
    /// resolves nothing, and a read taken after it does.
    #[test]
    fn a_read_taken_before_an_unconfirmed_step_resolves_nothing() {
        let rig = Rig::new(25, Mode::Ignore, Memory::legacy(1));
        let taken = rig.epoch();
        let stale = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
        let (outcome, _) = rig.step(&mut Host::admitted(1), Increase);
        assert_eq!(outcome.status, Status::Indeterminate);
        explicit_read(&rig.owner, &rig.recovery, &stale, taken).unwrap();
        assert!(rig.recovery.lock().unwrap().unresolved().brightness);
        // Nor did it retire the worker whose submission is unresolved.
        let starts = rig.wmi.starts.load(Ordering::SeqCst);
        let fresh = fixture_query_owned(rig.owner.clone(), &AtomicBool::new(false)).unwrap();
        assert_eq!(rig.wmi.starts.load(Ordering::SeqCst), starts);
        explicit_read(&rig.owner, &rig.recovery, &fresh, rig.epoch()).unwrap();
        assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
        assert!(!flag(&rig.file.record(), "AutomaticWritesPaused"));
    }

    /// Review probe B at the gate: a step waits for an endpoint operation's
    /// turn, with or without display automation, so the two never overlap.
    #[test]
    fn a_step_waits_for_the_display_operation_gate() {
        use crate::session_native::display_query::write::{Gate, operation_turn, step};
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let gate = Gate::default();
        let turn = operation_turn(&rig.recovery, &gate, true).unwrap();
        std::thread::scope(|scope| {
            let stepping = scope.spawn(|| {
                step(
                    &rig.recovery,
                    &gate,
                    &mut Host::admitted(1),
                    &rig.owner,
                    Increase,
                    &AtomicBool::new(false),
                    None,
                )
                .unwrap()
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!stepping.is_finished(), "the step did not wait");
            assert_eq!(rig.file.writes.load(Ordering::SeqCst), 0);
            drop(turn);
            let (outcome, changed) = stepping.join().unwrap();
            assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
        });
    }

    /// A relayed step waits for the gate only within its bound: past it, or
    /// on a cancel, it is refused with nothing recorded or submitted, and it
    /// takes no turn once the gate frees. Within it, it steps.
    #[test]
    fn a_relayed_step_waits_for_the_gate_only_within_its_bound() {
        use crate::session_native::display_query::{
            brightness_write::{BUSY, CANCELED},
            write::{Gate, operation_turn, step},
        };
        use std::time::{Duration, Instant};
        let wait = Duration::from_millis(100);
        let held = |wait: Duration, canceled: &AtomicBool, cancel_after: Option<Duration>| {
            let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
            let gate = Gate::default();
            let turn = operation_turn(&rig.recovery, &gate, true).unwrap();
            let began = Instant::now();
            let (outcome, changed) = std::thread::scope(|scope| {
                if let Some(after) = cancel_after {
                    scope.spawn(move || {
                        std::thread::sleep(after);
                        canceled.store(true, Ordering::Release);
                    });
                }
                step(
                    &rig.recovery,
                    &gate,
                    &mut Host::admitted(1),
                    &rig.owner,
                    Increase,
                    canceled,
                    Some(wait),
                )
                .unwrap()
            });
            let took = began.elapsed();
            drop(turn);
            // Nothing was recorded or submitted, and nothing follows.
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(rig.file.writes.load(Ordering::SeqCst), 0);
            assert_eq!(rig.wmi.setters.load(Ordering::SeqCst), 0);
            assert_eq!(rig.wmi.submitted.load(Ordering::SeqCst), 0);
            assert!(!rig.recovery.lock().unwrap().unresolved().brightness);
            (outcome, changed, took)
        };
        let (outcome, changed, took) = held(wait, &AtomicBool::new(false), None);
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Blocked, Some(BUSY), None)
        );
        assert!(took >= wait && took < Duration::from_secs(2), "{took:?}");
        // A cancel ends the wait long before its bound.
        let (outcome, changed, took) = held(
            Duration::from_secs(5),
            &AtomicBool::new(false),
            Some(Duration::from_millis(20)),
        );
        assert_eq!(
            (outcome.status, outcome.error, changed),
            (Status::Blocked, Some(CANCELED), None)
        );
        assert!(took < Duration::from_secs(4), "{took:?}");

        // The gate frees within the bound: the step runs.
        let rig = Rig::new(25, Mode::Apply, Memory::legacy(1));
        let gate = Gate::default();
        let turn = operation_turn(&rig.recovery, &gate, true).unwrap();
        std::thread::scope(|scope| {
            let stepping = scope.spawn(|| {
                step(
                    &rig.recovery,
                    &gate,
                    &mut Host::admitted(1),
                    &rig.owner,
                    Increase,
                    &AtomicBool::new(false),
                    Some(Duration::from_secs(5)),
                )
                .unwrap()
            });
            std::thread::sleep(Duration::from_millis(30));
            assert!(!stepping.is_finished(), "the step did not wait");
            drop(turn);
            let (outcome, changed) = stepping.join().unwrap();
            assert_eq!((outcome.status, changed), (Status::Succeeded, Some(50)));
        });
    }
}
