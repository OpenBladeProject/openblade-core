//! Fn+R's refresh-rate cycle over the scripted panel of the manual write's
//! tests, and the managed executor's recorded choices. No Windows supplier,
//! CCD call or hardware is used.
use super::*;
use crate::session_native::display_query::{
    manual_write::ManualHost,
    observation::SharedBrightness,
    recovery::Recovery,
    refresh_cycle::{
        CycleOutcome::{self, Changed, Refused, Uncertain, Unchanged},
        cycle, settle,
    },
    write::{Gate, STALE_AFTER},
};
use openblade_platform_windows::{
    agent_diagnostics::RefreshRateRefusal::{
        ContextMoved, DisplayUnread, PowerUnconfirmed, StepUnrecorded, WriteRefused, WritesPaused,
    },
    display::SubmissionFence,
};
use serde_json::{Value, json};
use std::io;

const VECTORS: &str = include_str!("../../../tests/data/refresh-cycle-vectors.json");

/// Makes the panel's host refuse a submission.
type Refuse = fn(&mut Host<Panel>);

fn press(rig: &Rig, host: &mut Host<Panel>, canceled: &AtomicBool) -> CycleOutcome {
    cycle(&rig.recovery, &Gate::default(), host, &rig.owner, canceled).unwrap()
}

fn cycled(rig: &Rig, host: &mut Host<Panel>) -> CycleOutcome {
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
        assert_eq!(cycled(&rig, &mut host), Changed);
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
    assert_eq!(cycled(&rig, &mut host), Changed);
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
    assert_eq!(cycled(&rig, &mut host), Refused(PowerUnconfirmed));
    assert_eq!(host.queries, 0);
    // The read fails, or was canceled before it.
    for canceled in [false, true] {
        let mut host = admitted(1, 60, 240);
        host.fail_query = !canceled;
        assert_eq!(
            press(&rig, &mut host, &AtomicBool::new(canceled)),
            Refused(DisplayUnread)
        );
        assert_eq!(host.interactions(), (0, 0, 0));
    }
    assert_eq!(rig.file.record(), before);
    // An unwritable checkpoint, which latches as any does.
    let rig = Rig::new(Memory::legacy(1));
    rig.file.allow.store(0, Ordering::SeqCst);
    let mut host = admitted(1, 60, 240);
    assert_eq!(cycled(&rig, &mut host), Refused(StepUnrecorded));
    assert_eq!(host.interactions(), (0, 0, 0));
}

/// Unclassified external power names no source, so a record without one, and
/// without the hold that needs none, admits no step: native refuses the press
/// where managed writes.
#[test]
fn unclassified_external_power_needs_a_source_on_record() {
    let rig = Rig::new(Memory::default());
    let mut host = admitted(3, 60, 240);
    assert_eq!(cycled(&rig, &mut host), Refused(StepUnrecorded));
    assert_eq!((host.queries, host.submissions()), (1, 0));
    assert!(rig.file.bytes.lock().unwrap().is_none());
    // A press on a classified source records it.
    assert_eq!(cycled(&rig, &mut admitted(1, 60, 240)), Changed);
    assert_eq!(cycled(&rig, &mut host), Changed);
    assert_eq!(host.submissions(), 1);
}

#[test]
fn a_refused_submission_leaves_the_schedule_as_it_was() {
    let refusals: [(Refuse, CycleOutcome, usize); 3] = [
        // The power context, session or Origin moved after the read.
        (|host| host.admit = false, Refused(ContextMoved), 1),
        (|host| host.changed = true, Refused(ContextMoved), 1),
        (
            |host| host.panel.validate_status = 87,
            Refused(WriteRefused),
            0,
        ),
    ];
    for (refuse, refusal, fences) in refusals {
        let rig = Rig::new(Memory::legacy(1));
        let mut host = admitted(1, 60, 240);
        refuse(&mut host);
        assert_eq!(cycled(&rig, &mut host), refusal);
        assert_eq!(host.submissions(), 0);
        assert_eq!(host.fence_checks.load(Ordering::SeqCst), fences);
        assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
        assert!(!rig.unresolved().refresh);
        // The next press may still change it.
        let mut host = admitted(1, 60, 240);
        assert_eq!(cycled(&rig, &mut host), Changed);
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
    assert_eq!(press(&rig, &mut host, &canceled), Changed);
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

fn cycle_reading(rig: &Rig, canceled: &AtomicBool, then: &dyn Fn()) -> (CycleOutcome, usize) {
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
    let (outcome, submissions) = cycle_reading(&rig, &canceled, &cancel);
    assert_eq!(submissions, 0);
    assert!(matches!(outcome, Refused(_)), "{outcome:?}");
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
    assert_eq!(outcome, Changed);
    assert_eq!(flags(), before);
}

type Doubt = fn(&mut Panel);
/// The submission's ways to stay unconfirmed. Only the last one changed the
/// panel.
const DOUBTS: [Doubt; 3] = [
    |panel| {
        panel.apply_status = 31;
        panel.effect = Effect::Nothing;
    },
    |panel| panel.effect = Effect::Nothing,
    |panel| {
        panel
            .read_script
            .push_back(Err(DisplayReadError::TopologyChanging));
    },
];

/// The host of a panel whose current rate is this fixed option.
fn at(rate: u32) -> Host<Panel> {
    // A 60 Hz signal offers no 240 Hz option to change to.
    let mut host = admitted(1, rate, 240);
    host.panel.reply_key = (rate == 60).then_some(Some("fixed-60"));
    host
}

/// An unconfirmed change from 60 to 240 Hz, and the rate it left.
fn doubted(rig: &Rig, doubt: Doubt) -> u32 {
    let mut host = at(60);
    doubt(&mut host.panel);
    assert_eq!(cycled(rig, &mut host), Uncertain);
    assert_eq!(host.submissions(), 1);
    assert!(rig.unresolved().refresh);
    host.panel.desktop
}

/// The members only a step's doubt adds to managed's record.
fn step_members(rig: &Rig) -> Vec<Value> {
    ["RefreshRate", "Brightness", "Pause"]
        .map(|member| rig.file.record()[format!("FunctionRowStep{member}")].clone())
        .into()
}

/// The next press reads the display before anything else, which resolves the
/// doubt, and requests the option after the one it read: never the uncertain
/// write again. After a restart the record alone carries the doubt.
#[test]
fn the_next_press_resolves_an_unconfirmed_change_and_starts_afresh() {
    for (doubt, restart) in DOUBTS.into_iter().flat_map(|d| [(d, false), (d, true)]) {
        let mut rig = Rig::new(Memory::legacy(1));
        let left = doubted(&rig, doubt);
        // Paused without a hold, and only the refresh rate is in doubt.
        assert_eq!(schedule(&rig), (json!(false), json!(true), json!(1)));
        let record = rig.file.record();
        assert!(flag(&record, "UncertainRefreshRate"));
        assert!(!flag(&record, "UncertainBrightness"));
        assert_eq!(step_members(&rig), [json!(true), json!(false), json!(true)]);
        if restart {
            rig = Rig::new(rig.file.clone());
            assert_eq!(rig.unresolved(), Fields::REFRESH);
        }
        let mut host = at(left);
        assert_eq!(cycled(&rig, &mut host), Changed);
        assert_eq!(host.panel.desktop, if left == 60 { 240 } else { 60 });
        assert_eq!((host.queries, host.submissions()), (1, 1));
        assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
        assert!(!flag(&rig.file.record(), "UncertainRefreshRate"));
        assert_eq!(step_members(&rig), [Value::Null, Value::Null, Value::Null]);
        assert!(!rig.unresolved().refresh);
    }
}

/// A read that did not observe the display resolves nothing, and the press
/// submits nothing.
#[test]
fn a_press_that_cannot_read_the_display_leaves_the_doubt() {
    let rig = Rig::new(Memory::legacy(1));
    let left = doubted(&rig, DOUBTS[1]);
    let before = rig.file.record();
    let refused = |rig: &Rig, host: &mut Host<Panel>, canceled| {
        assert_eq!(
            press(rig, host, &AtomicBool::new(canceled)),
            Refused(DisplayUnread)
        );
        assert_eq!(host.interactions(), (0, 0, 0));
        assert_eq!(rig.file.record(), before);
        assert_eq!(rig.unresolved(), Fields::REFRESH);
    };
    let mut host = at(left);
    refused(&rig, &mut host, true);
    host.fail_query = true;
    refused(&rig, &mut host, false);
    // An unavailable snapshot, and one taken before the doubt.
    let mut recovery = rig.recovery.lock().unwrap();
    let taken = recovery.epoch();
    assert!(!recovery.resolve_step(Fields::REFRESH, &Snapshot::unavailable("gone"), taken));
    let stale = Recovery::load(Memory::default()).epoch();
    assert!(!recovery.resolve_step(Fields::REFRESH, &snapshot(Some("fixed-60")), stale));
    // Nor does a step of another field resolve this one.
    assert!(!recovery.resolve_step(Fields::BRIGHTNESS, &snapshot(Some("fixed-60")), taken));
    assert_eq!(recovery.unresolved(), Fields::REFRESH);
    // A rate that matches no option was observed.
    assert!(recovery.resolve_step(Fields::REFRESH, &snapshot(None), taken));
    assert_eq!(recovery.flags(), (false, false, Fields::default()));
}

/// The press ends only its own doubt: a manual hold stays through it, before
/// and after a restart.
#[test]
fn a_resolving_press_keeps_a_manual_hold() {
    for restart in [false, true] {
        let mut rig = Rig::new(Memory::default());
        let outcome = rig.set(&mut admitted(1, 60, 240), 1, "fixed-240").unwrap();
        assert_eq!(result(&outcome), (Status::Succeeded, None));
        let left = doubted(&rig, DOUBTS[1]);
        assert_eq!(schedule(&rig), (json!(true), json!(true), json!(1)));
        if restart {
            rig = Rig::new(rig.file.clone());
        }
        assert_eq!(cycled(&rig, &mut at(left)), Changed);
        assert_eq!(schedule(&rig), (json!(true), json!(false), json!(1)));
    }
}

/// What a manual write left in doubt waits for an explicit read, as does a
/// record that does not name the doubt as a step's: managed's own, or an
/// earlier build's.
#[test]
fn a_press_resolves_no_other_doubt_about_the_refresh_rate() {
    let blocked = |rig: &Rig| {
        let before = rig.file.record();
        let mut host = admitted(1, 60, 240);
        assert_eq!(cycled(rig, &mut host), Refused(WritesPaused));
        assert_eq!((host.queries, host.interactions()), (1, (0, 0, 0)));
        assert_eq!(rig.file.record(), before);
        assert_eq!(rig.unresolved(), Fields::REFRESH);
        rig.explicit_read(&snapshot(Some("fixed-60")));
        assert_eq!(cycled(rig, &mut host), Changed);
    };
    for restart in [false, true] {
        let mut rig = Rig::new(Memory::default());
        let mut host = admitted(1, 60, 240);
        host.panel.effect = Effect::Nothing;
        let outcome = rig.set(&mut host, 1, "fixed-240").unwrap();
        assert_eq!(outcome.status, Status::Indeterminate);
        if restart {
            rig = Rig::new(rig.file.clone());
        }
        blocked(&rig);
    }
    let rig = Rig::new(Memory::legacy(1));
    doubted(&rig, DOUBTS[1]);
    let mut record = rig.file.record();
    record
        .as_object_mut()
        .unwrap()
        .retain(|member, _| !member.starts_with("FunctionRowStep"));
    blocked(&Rig::new(Memory::with(&record.to_string())));
    // A member that is not a flag claims nothing and refuses no record.
    record["FunctionRowStepRefreshRate"] = json!("yes");
    blocked(&Rig::new(Memory::with(&record.to_string())));
}

/// Another field's doubt, and the pause for it, outlast the press that
/// resolves the refresh rate.
#[test]
fn a_press_keeps_the_doubt_about_another_field() {
    for restart in [false, true] {
        let mut rig = Rig::new(Memory::legacy(1));
        {
            let mut recovery = rig.recovery.lock().unwrap();
            assert!(recovery.begin(Fields::HDR, Some(1)));
            recovery.complete(Status::Indeterminate, &Snapshot::unavailable("unread"));
        }
        doubted(&rig, DOUBTS[1]);
        assert_eq!(rig.unresolved(), Fields::REFRESH.include(Fields::HDR));
        assert_eq!(
            step_members(&rig),
            [json!(true), json!(false), json!(false)]
        );
        if restart {
            rig = Rig::new(rig.file.clone());
        }
        assert_eq!(cycled(&rig, &mut at(60)), Changed);
        assert_eq!(rig.unresolved(), Fields::HDR);
        assert_eq!(
            rig.recovery.lock().unwrap().flags(),
            (true, true, Fields::HDR)
        );
        assert!(flag(&rig.file.record(), "UncertainHdr"));
    }
}

/// A pause the change found, with no field in doubt, is not its own.
#[test]
fn a_press_keeps_a_pause_that_it_did_not_add() {
    for restart in [false, true] {
        let mut record = {
            let rig = Rig::new(Memory::legacy(1));
            doubted(&rig, DOUBTS[1]);
            rig.file.record()
        };
        let members = record.as_object_mut().unwrap();
        members.retain(|member, _| !member.starts_with("FunctionRowStep"));
        members["UncertainRefreshRate"] = json!(false);
        let mut rig = Rig::new(Memory::with(&record.to_string()));
        assert_eq!(rig.unresolved(), Fields::default());
        let left = doubted(&rig, DOUBTS[1]);
        assert_eq!(
            step_members(&rig),
            [json!(true), json!(false), json!(false)]
        );
        if restart {
            rig = Rig::new(rig.file.clone());
        }
        assert_eq!(cycled(&rig, &mut at(left)), Changed);
        assert_eq!(schedule(&rig), (json!(false), json!(true), json!(1)));
        assert_eq!(rig.unresolved(), Fields::default());
    }
}

/// A manual operation whose end the checkpoint did not save doubts every
/// uncertain field, so a step's is no longer a step's alone.
#[test]
fn a_press_leaves_a_doubt_that_a_manual_operation_took_over() {
    let rig = Rig::new(Memory::legacy(1));
    let left = doubted(&rig, DOUBTS[1]);
    {
        let mut recovery = rig.recovery.lock().unwrap();
        assert!(recovery.begin(Fields::HDR, Some(1)));
        let saved = rig.file.allow.swap(0, Ordering::SeqCst);
        recovery.complete(Status::Failed, &Snapshot::unavailable("unread"));
        rig.file.allow.store(saved, Ordering::SeqCst);
    }
    let mut host = at(left);
    assert_eq!(cycled(&rig, &mut host), Refused(WritesPaused));
    assert_eq!(host.interactions(), (0, 0, 0));
    assert!(rig.unresolved().refresh);
}

/// Two steps' doubts are one pause, which ends with the last of them.
#[test]
fn a_pause_of_two_steps_ends_with_the_last_doubt() {
    for restart in [false, true] {
        let mut rig = Rig::new(Memory::legacy(1));
        {
            let mut recovery = rig.recovery.lock().unwrap();
            assert!(recovery.begin_step(Fields::BRIGHTNESS, Some(1)));
            recovery.complete_step(Status::Indeterminate, Some(1));
        }
        let left = doubted(&rig, DOUBTS[1]);
        assert_eq!(step_members(&rig), [json!(true), json!(true), json!(true)]);
        if restart {
            rig = Rig::new(rig.file.clone());
        }
        assert_eq!(cycled(&rig, &mut at(left)), Changed);
        assert_eq!(schedule(&rig), (json!(false), json!(true), json!(1)));
        let mut recovery = rig.recovery.lock().unwrap();
        let taken = recovery.epoch();
        let mut read = serde_json::to_value(snapshot(Some("fixed-60"))).unwrap();
        read["brightnessPercent"] = json!(50);
        read["supportedBrightnessLevels"] = json!([0, 50, 100]);
        let read: Snapshot = serde_json::from_value(read).unwrap();
        assert!(recovery.resolve_step(Fields::BRIGHTNESS, &read, taken));
        assert_eq!(recovery.flags(), (false, false, Fields::default()));
    }
}

/// A resolution the checkpoint cannot save resolves nothing, and latches as
/// every failed checkpoint does. The next press resolves the refresh rate; the
/// latched pause and hold wait for an explicit read.
#[test]
fn a_resolution_that_cannot_be_saved_resolves_nothing() {
    let rig = Rig::new(Memory::legacy(1));
    let left = doubted(&rig, DOUBTS[1]);
    let before = rig.file.record();
    let mut host = at(left);
    let saved = rig.file.allow.swap(0, Ordering::SeqCst);
    assert_eq!(cycled(&rig, &mut host), Refused(WritesPaused));
    assert_eq!(host.interactions(), (0, 0, 0));
    assert_eq!(rig.unresolved(), Fields::REFRESH);
    assert_eq!(rig.file.record(), before);
    rig.file.allow.store(saved, Ordering::SeqCst);
    assert_eq!(cycled(&rig, &mut host), Changed);
    assert_eq!(schedule(&rig), (json!(true), json!(true), json!(1)));
}

/// A doubt whose own record could not be saved latches the pause and the hold.
/// The next press resolves the refresh rate alone.
#[test]
fn a_press_keeps_the_pause_of_a_failed_checkpoint() {
    let rig = Rig::new(Memory::legacy(1));
    // The step's begin is saved; its end is not.
    rig.file.allow.store(1, Ordering::SeqCst);
    let left = doubted(&rig, DOUBTS[1]);
    rig.file.allow.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(cycled(&rig, &mut at(left)), Changed);
    assert_eq!(schedule(&rig), (json!(true), json!(true), json!(1)));
    assert_eq!(rig.unresolved(), Fields::default());
}

/// The worker's later read resolves the doubt without a press, and reads
/// nothing without one to resolve.
#[test]
fn a_later_read_resolves_an_unconfirmed_change() {
    let rig = Rig::new(Memory::legacy(1));
    let settled = |host: &mut Host<Panel>, canceled| {
        let canceled = AtomicBool::new(canceled);
        settle(&rig.recovery, &Gate::default(), host, &rig.owner, &canceled).unwrap();
        assert_eq!(host.interactions(), (0, 0, 0));
        std::mem::take(&mut host.queries)
    };
    let mut host = admitted(1, 60, 240);
    assert_eq!(settled(&mut host, false), 0);
    doubted(&rig, DOUBTS[1]);
    assert_eq!(settled(&mut host, true), 1);
    assert_eq!(rig.unresolved(), Fields::REFRESH);
    assert_eq!(settled(&mut host, false), 1);
    assert_eq!(rig.unresolved(), Fields::default());
    assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
    assert_eq!(settled(&mut host, false), 0);
}

/// The host on a live power admission: its fence admits only the context the
/// step was admitted under.
#[cfg(feature = "agent-display-automation-v1")]
struct Live {
    host: Host<Panel>,
    power: crate::session_native::power_admission::PowerAdmission,
}

#[cfg(feature = "agent-display-automation-v1")]
impl ManualHost for Live {
    type Native = Panel;
    fn power(&self) -> Option<PowerContext> {
        self.power.capture_manual()
    }
    fn fence(&self, admitted: PowerContext) -> Arc<dyn SubmissionFence> {
        assert_eq!(self.power.capture_manual(), Some(admitted));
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
        self.host.query(brightness, canceled)
    }
}

/// Automation resumes with the read that resolves the doubt, but only after
/// the press's own write, whose power context scheduling a transition moves.
/// It then applies only a target the pause withheld: with none, the rate the
/// user just chose stays.
#[cfg(feature = "agent-display-automation-v1")]
#[test]
fn a_resolving_press_lets_automation_go_on_after_its_own_change() {
    use crate::session_native::{
        display_query::{profile_apply::Settings, recovery::Target},
        power_admission::PowerAdmission,
    };
    let target = |source| Target {
        source,
        application: None,
        base: Settings {
            refresh_rate_key: Some("fixed-240".into()),
            hdr_enabled: None,
            color_profile_key: None,
            brightness_percent: None,
        },
        application_settings: None,
    };
    for (withheld, pressed) in [(false, true), (true, true), (true, false)] {
        let rig = Rig::new(Memory::default());
        let power = PowerAdmission::default();
        rig.recovery
            .lock()
            .unwrap()
            .attach(power.clone(), Arc::default());
        let observe = |source: u8| {
            power.observed(source.into(), false);
            rig.recovery.lock().unwrap().observe(target(source));
        };
        let scheduled = || {
            let recovery = rig.recovery.lock().unwrap();
            recovery
                .scheduled()
                .map(|transition| transition.target.source)
        };
        observe(1);
        doubted(&rig, DOUBTS[1]);
        if withheld {
            observe(0);
        }
        assert_eq!(scheduled(), None);
        let mut host = Live {
            host: at(60),
            power: power.clone(),
        };
        host.host.power = power.capture_manual();
        let (gate, canceled) = (Gate::default(), AtomicBool::new(false));
        if pressed {
            let outcome = cycle(&rig.recovery, &gate, &mut host, &rig.owner, &canceled);
            assert_eq!(outcome.unwrap(), Changed, "withheld {withheld}");
        } else {
            settle(&rig.recovery, &gate, &mut host, &rig.owner, &canceled).unwrap();
        }
        assert!(!rig.recovery.lock().unwrap().flags().1);
        assert_eq!(scheduled(), withheld.then_some(0));
    }
}

/// A power source the step recorded and that moved during it is not kept
/// where a record without one is admitted; one already on record stays.
#[test]
fn a_cycle_keeps_no_source_it_can_no_longer_vouch_for() {
    let moved = PowerContext {
        source: 2,
        generation: 8,
    };
    let held = {
        // A manual write on unclassified external power holds without one.
        let rig = Rig::new(Memory::default());
        let outcome = rig.set(&mut admitted(3, 60, 240), 3, "fixed-240").unwrap();
        assert_eq!(result(&outcome), (Status::Succeeded, None));
        assert_eq!(schedule(&rig), (json!(true), json!(false), json!(3)));
        rig.file.record().to_string()
    };
    for (after, kept) in [(Some(moved), 3), (None, 3), (admitted(1, 60, 60).power, 1)] {
        let rig = Rig::new(Memory::with(&held));
        let mut host = admitted(1, 60, 240);
        host.later = Some(after);
        assert_eq!(cycled(&rig, &mut host), Changed);
        assert_eq!(schedule(&rig), (json!(true), json!(false), json!(kept)));
    }
}

/// A crash mid-cycle restarts paused with the refresh rate unresolved, and
/// the record names the doubt as the step's, so the next press resolves it.
#[test]
fn a_crash_mid_cycle_is_resolved_by_the_next_press() {
    let file = Memory::legacy(1);
    let mut recovery = Recovery::load(file.clone());
    assert!(recovery.begin_step(Fields::REFRESH, Some(1)));
    let record = file.record();
    assert!(flag(&record, "AutomaticWritesPaused") && flag(&record, "UncertainRefreshRate"));
    assert!(!flag(&record, "ManualHold") && !flag(&record, "UncertainBrightness"));
    drop(recovery);
    let rig = Rig::new(file);
    assert_eq!(rig.unresolved(), Fields::REFRESH);
    assert_eq!(step_members(&rig), [json!(true), json!(false), json!(true)]);
    assert_eq!(cycled(&rig, &mut admitted(1, 60, 240)), Changed);
    assert_eq!(schedule(&rig), (json!(false), json!(false), json!(1)));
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
        assert_eq!(outcome, Refused(DisplayUnread));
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
        // A record with a source, as every classified status leaves one:
        // without it native refuses the row on unclassified external power
        // (`unclassified_external_power_needs_a_source_on_record`).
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
            let refused = outcome != Unchanged;
            assert_eq!(json!(refused), expect["failed"], "{name}");
        }
    }
}
