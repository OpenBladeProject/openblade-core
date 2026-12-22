//! Fn+R's refresh-rate cycle over the scripted panel of the manual write's
//! tests, and the managed executor's recorded choices. No Windows supplier,
//! CCD call or hardware is used.
use super::*;
use crate::session_native::display_query::{
    manual_write::ManualHost,
    observation::SharedBrightness,
    recovery::Recovery,
    refresh_cycle::cycle,
    write::{Gate, STALE_AFTER},
};
use openblade_platform_windows::display::SubmissionFence;
use serde_json::{Value, json};
use std::io;

const VECTORS: &str = include_str!("../../../tests/data/refresh-cycle-vectors.json");

type Cycled = (Status, Option<()>);
const CHANGED: Cycled = (Status::Succeeded, Some(()));

/// Makes the panel's host refuse a submission.
type Refuse = fn(&mut Host<Panel>);

fn press(rig: &Rig, host: &mut Host<Panel>, canceled: &AtomicBool) -> Cycled {
    cycle(&rig.recovery, &Gate::default(), host, &rig.owner, canceled).unwrap()
}

fn cycled(rig: &Rig, host: &mut Host<Panel>) -> Cycled {
    press(rig, host, &AtomicBool::new(false))
}

/// The scheduling state a step may not touch: hold, pause and last source.
fn schedule(rig: &Rig) -> (Value, Value, Value) {
    let record = rig.file.record();
    (
        record["ManualHold"].clone(),
        record["AutomaticWritesPaused"].clone(),
        record["LastReconciledPowerSource"].clone(),
    )
}

#[test]
fn a_press_submits_the_next_fixed_option_once() {
    // The panel's rates and the option the read shows; none is classified for
    // a 60 Hz desktop over a 240 Hz signal.
    for (desktop, physical, current, next) in [
        (60, 240, Some("fixed-60"), 240),
        (240, 240, Some("fixed-240"), 60),
        (60, 240, None, 60),
    ] {
        let rig = Rig::new(Memory::default());
        let mut host = admitted(1, desktop, physical);
        host.panel.reply_key = Some(current);
        assert_eq!(cycled(&rig, &mut host), CHANGED);
        assert_eq!((host.panel.desktop, host.panel.physical), (next, next));
        // One read to choose, one submission and its readback, no reply.
        assert_eq!(
            (host.queries, host.submissions(), host.panel.reads),
            (1, 1, 1)
        );
        // As in managed, no manual hold: only the source is on record.
        assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
        assert!(!flag(&rig.file.record(), "UncertainRefreshRate"));
    }
}

#[test]
fn a_cycle_keeps_a_manual_hold() {
    let rig = Rig::new(Memory::default());
    let mut host = admitted(1, 60, 240);
    let outcome = rig.set(&mut host, 1, "fixed-240").unwrap();
    assert_eq!(result(&outcome), (Status::Succeeded, None));
    let held = schedule(&rig);
    assert_eq!(held, (json!(true), json!(false), json!(1)));
    assert_eq!(cycled(&rig, &mut host), CHANGED);
    assert_eq!(host.panel.desktop, 60);
    assert_eq!(schedule(&rig), held);
}

#[test]
fn a_press_that_may_not_start_records_and_submits_nothing() {
    // No trusted power source.
    let rig = Rig::new(Memory::legacy(1));
    let before = rig.file.record();
    let mut host = admitted(1, 60, 240);
    host.power = None;
    assert_eq!(cycled(&rig, &mut host), (Status::Blocked, None));
    assert_eq!(host.queries, 0);
    // The read fails, or was canceled before it.
    for canceled in [false, true] {
        let mut host = admitted(1, 60, 240);
        host.fail_query = !canceled;
        assert_eq!(
            press(&rig, &mut host, &AtomicBool::new(canceled)),
            (Status::Failed, None)
        );
        assert_eq!(host.interactions(), (0, 0, 0));
    }
    assert_eq!(rig.file.record(), before);
    // An unwritable checkpoint, which latches as any does.
    let rig = Rig::new(Memory::legacy(1));
    rig.file.allow.store(0, Ordering::SeqCst);
    let mut host = admitted(1, 60, 240);
    assert_eq!(cycled(&rig, &mut host), (Status::Blocked, None));
    assert_eq!(host.interactions(), (0, 0, 0));
}

#[test]
fn a_refused_submission_leaves_the_schedule_as_it_was() {
    let refusals: [(Refuse, Status, usize); 3] = [
        // The power context, session or Origin moved after the read.
        (|host| host.admit = false, Status::Blocked, 1),
        (|host| host.changed = true, Status::Blocked, 1),
        (|host| host.panel.validate_status = 87, Status::Failed, 0),
    ];
    for (refuse, status, fences) in refusals {
        let rig = Rig::new(Memory::legacy(1));
        let mut host = admitted(1, 60, 240);
        refuse(&mut host);
        assert_eq!(cycled(&rig, &mut host), (status, None));
        assert_eq!(host.submissions(), 0);
        assert_eq!(host.fence_checks.load(Ordering::SeqCst), fences);
        assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
        assert!(!rig.unresolved().refresh);
        // The next press may still change it.
        let mut host = admitted(1, 60, 240);
        assert_eq!(cycled(&rig, &mut host), CHANGED);
    }
}

/// Managed reports the change that outlived its power source as stale but
/// records nothing; its readback confirmed it, so native keeps it confirmed.
/// A cancel after the submission changes nothing either.
#[test]
fn a_submitted_change_runs_to_its_readback() {
    let rig = Rig::new(Memory::legacy(1));
    let mut host = admitted(1, 60, 240);
    host.later = Some(None);
    let canceled = Arc::new(AtomicBool::new(false));
    host.panel.cancel_on_apply = Some(canceled.clone());
    assert_eq!(press(&rig, &mut host, &canceled), CHANGED);
    assert!(canceled.load(Ordering::SeqCst));
    assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
    assert!(!rig.unresolved().refresh);
    // The manual write reports the same change as stale.
    let rig = Rig::new(Memory::legacy(1));
    let mut host = admitted(1, 60, 240);
    host.later = Some(None);
    let outcome = rig.set(&mut host, 1, "fixed-240").unwrap();
    assert_eq!(result(&outcome), (Status::Indeterminate, Some(STALE_AFTER)));
}

/// The host whose read of the display also runs `then`.
struct Reading<'a> {
    host: Host<Panel>,
    then: &'a dyn Fn(),
}

impl ManualHost for Reading<'_> {
    type Native = Panel;
    fn power(&self) -> Option<PowerContext> {
        self.host.power()
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        self.host.fence(admitted)
    }
    fn native(&mut self) -> &mut Panel {
        self.host.native()
    }
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        let read = self.host.query(brightness, canceled);
        (self.then)();
        read
    }
}

fn cycle_reading(rig: &Rig, canceled: &AtomicBool, then: &dyn Fn()) -> (Cycled, usize) {
    let mut reading = Reading {
        host: admitted(1, 60, 240),
        then,
    };
    let gate = Gate::default();
    let outcome = cycle(&rig.recovery, &gate, &mut reading, &rig.owner, canceled).unwrap();
    (outcome, reading.host.submissions())
}

#[test]
fn a_cancel_after_the_read_submits_nothing() {
    let rig = Rig::new(Memory::legacy(1));
    let canceled = AtomicBool::new(false);
    let cancel = || canceled.store(true, Ordering::SeqCst);
    let ((status, changed), submissions) = cycle_reading(&rig, &canceled, &cancel);
    assert_eq!((changed, submissions), (None, 0));
    assert!(matches!(status, Status::Blocked | Status::Failed));
    assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
    assert!(!rig.unresolved().refresh);
}

/// A manual operation would be pending from its turn at the gate on, and
/// would have canceled a scheduled transition.
#[cfg(feature = "agent-display-automation-v1")]
#[test]
fn a_cycle_is_no_manual_operation_to_display_automation() {
    let rig = Rig::new(Memory::legacy(1));
    let flags = || rig.recovery.lock().unwrap().automatic_flags();
    let before = flags();
    let read = || assert_eq!(flags(), before);
    let (outcome, _) = cycle_reading(&rig, &AtomicBool::new(false), &read);
    assert_eq!(outcome, CHANGED);
    assert_eq!(flags(), before);
}

#[test]
fn an_unconfirmed_change_refuses_the_next_press_until_an_explicit_read() {
    let doubts: [fn(&mut Panel); 3] = [
        |panel| panel.apply_status = 31,
        |panel| panel.effect = Effect::Nothing,
        |panel| {
            panel
                .read_script
                .push_back(Err(DisplayReadError::TopologyChanging));
        },
    ];
    for doubt in doubts {
        let rig = Rig::new(Memory::legacy(1));
        let mut host = admitted(1, 60, 240);
        doubt(&mut host.panel);
        assert_eq!(cycled(&rig, &mut host), (Status::Indeterminate, None));
        assert_eq!(host.submissions(), 1);
        // Paused without a hold, and only the refresh rate is in doubt.
        assert_eq!(schedule(&rig), (json!(false), json!(true), json!(1)));
        assert_eq!(rig.unresolved(), Fields::REFRESH);
        let record = rig.file.record();
        assert!(flag(&record, "UncertainRefreshRate"));
        assert!(!flag(&record, "UncertainBrightness"));
        // Neither a press nor a restart replays it.
        let mut host = admitted(1, 60, 240);
        assert_eq!(cycled(&rig, &mut host), (Status::Blocked, None));
        assert_eq!(host.interactions(), (0, 0, 0));
        let rig = Rig::new(rig.file.clone());
        assert_eq!(cycled(&rig, &mut host), (Status::Blocked, None));
        assert_eq!(host.interactions(), (0, 0, 0));
        rig.explicit_read(&snapshot(Some("fixed-60")));
        assert!(!rig.unresolved().refresh);
        assert_eq!(cycled(&rig, &mut host), CHANGED);
    }
}

#[test]
fn a_crash_mid_cycle_restarts_paused_with_the_refresh_rate_unresolved() {
    let file = Memory::legacy(1);
    let mut recovery = Recovery::load(file.clone());
    assert!(recovery.begin_step(Fields::REFRESH, Some(1)));
    let record = file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainRefreshRate"));
    assert!(!flag(&record, "ManualHold") && !flag(&record, "UncertainBrightness"));
    drop(recovery);
    assert_eq!(Rig::new(file).unresolved(), Fields::REFRESH);
}

/// A cycle waits for the display operation that holds the gate, and a cancel
/// meanwhile leaves the panel as that operation left it.
#[test]
fn a_cycle_takes_its_turn_at_the_display_operation_gate() {
    let rig = Rig::new(Memory::legacy(1));
    let gate = Gate::default();
    let canceled = AtomicBool::new(false);
    let turn = gate.lock().unwrap();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let mut host = admitted(1, 60, 240);
            let outcome = cycle(&rig.recovery, &gate, &mut host, &rig.owner, &canceled).unwrap();
            (outcome, host.interactions())
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!waiting.is_finished(), "the cycle overtook the gate");
        canceled.store(true, Ordering::SeqCst);
        drop(turn);
        let (outcome, interactions) = waiting.join().unwrap();
        assert_eq!(outcome, (Status::Failed, None));
        assert_eq!(interactions, (0, 0, 0));
    });
}

/// Which option a cycle asks the native writer for, which then refuses.
#[derive(Default)]
struct Asked(Vec<String>);

impl RefreshNative for Asked {
    fn observe(&mut self, key: &str) -> Result<RefreshObservation, DisplayReadError> {
        self.0.push(key.into());
        Err(DisplayReadError::TopologyChanging)
    }
    fn validate(&mut self, _: &RefreshPlan) -> u32 {
        unreachable!("nothing was observed")
    }
    fn apply(&mut self, _: &RefreshPlan) -> u32 {
        unreachable!("nothing was observed")
    }
    fn read(&mut self) -> Result<InternalDisplayRefresh, DisplayReadError> {
        unreachable!("nothing was submitted")
    }
}

/// One recorded row's display state and power source.
struct Recorded {
    asked: Asked,
    power: PowerContext,
    state: Value,
}

impl ManualHost for Recorded {
    type Native = Asked;
    fn power(&self) -> Option<PowerContext> {
        Some(self.power)
    }
    fn fence(&self, _: PowerContext) -> Arc<dyn SubmissionFence> {
        // Built with the attempt; the refused observation never reads it.
        Arc::new(Unread)
    }
    fn native(&mut self) -> &mut Asked {
        &mut self.asked
    }
    fn query(&mut self, _: &SharedBrightness, _: &AtomicBool) -> io::Result<Snapshot> {
        Ok(serde_json::from_value(self.state.clone()).unwrap())
    }
}

struct Unread;
impl SubmissionFence for Unread {
    fn topology(
        &self,
    ) -> Result<openblade_platform_windows::display::InternalDisplayTopology, DisplayReadError>
    {
        unreachable!("nothing was observed")
    }
    fn admit(&self) -> bool {
        unreachable!("nothing was observed")
    }
}

/// Managed `Blade18FnActionExecutor`: which option each display state makes
/// it write under which power source, and where it writes nothing.
#[test]
fn the_managed_executor_s_recorded_cycles_match() {
    let recorded: Value = serde_json::from_str(VECTORS).unwrap();
    let rows = recorded["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 15);
    for row in rows {
        let name = &row["name"];
        let mut state = serde_json::to_value(fixture_query("available")).unwrap();
        for member in ["isAvailable", "currentRefreshKey", "refreshOptions"] {
            assert!(state.get(member).is_some(), "{member}");
            state[member] = row["state"][member].clone();
        }
        let mut host = Recorded {
            asked: Asked::default(),
            power: PowerContext {
                source: row["powerSource"].as_u64().unwrap() as u8,
                generation: 1,
            },
            state,
        };
        // A record with a source, as every observed status leaves one.
        let rig = Rig::new(Memory::legacy(1));
        let outcome = cycle(
            &rig.recovery,
            &Gate::default(),
            &mut host,
            &rig.owner,
            &AtomicBool::new(false),
        )
        .unwrap();
        let expect = &row["expect"];
        let writes: Vec<Value> = host
            .asked
            .0
            .iter()
            .map(|key| json!([host.power.source, key]))
            .collect();
        assert_eq!(json!(writes), expect["writes"], "{name}");
        if writes.is_empty() {
            let refused = outcome.0 != Status::Succeeded;
            assert_eq!(json!(refused), expect["failed"], "{name}");
        }
    }
}
