//! Brightness keys beside display automation on one simulated laptop: the
//! production step and transition over one display operation gate, one
//! brightness worker on the scripted WMI panel and one recovery state. Each
//! trace also runs as managed does, whose coordinator never hears of a key,
//! and must end the same. No Windows call or hardware is used.
use super::*;
use crate::session_native::display_query::{
    brightness_write::{self, WriteHost, tests as bw},
    write::{explicit_read, step},
};
use openblade_platform_windows::{
    brightness::{BrightnessError, BrightnessRequest, BrightnessTarget, SubmissionFence},
    function_row_hook::executor::Direction::Increase,
};
use std::sync::mpsc::channel;

/// Whose bookkeeping a trace runs with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keeps {
    /// Managed: each key has a record of its own, which nothing else reads.
    Managed,
    Native,
    /// Native, restarted after each unconfirmed key.
    Restarted,
}

struct Laptop {
    rig: Rig,
    panel: bw::Rig,
    gate: Gate,
    keeps: Keeps,
}

impl Laptop {
    fn new(keeps: Keeps, level: u8) -> Self {
        Self {
            rig: Rig::new(),
            panel: bw::Rig::new(level, bw::Mode::Apply, Memory::default()),
            gate: Gate::default(),
            keeps,
        }
    }

    fn status(&self, source: u8, base: Option<u8>, game: Option<u8>) -> Observation {
        self.rig.observe(Target {
            source,
            application: game.map(|_| GAME.to_owned()),
            base: settings(None, None, None, base),
            application_settings: game.map(|level| settings(None, None, None, Some(level))),
        })
    }

    /// The runner: each scheduled transition to its end.
    fn transitions(&self) -> usize {
        self.transitions_with(|| ())
    }

    /// `retry` runs in each retry delay.
    fn transitions_with(&self, mut retry: impl FnMut()) -> usize {
        let mut ran = 0;
        loop {
            let next = self.rig.recovery().take_transition();
            let Some(transition) = next else { return ran };
            ran += 1;
            let retry = RefCell::new(&mut retry);
            let mut applier = Transitions(self, bw::Host::admitted(0));
            run_transition(
                &self.rig.automation.recovery,
                &mut applier,
                &transition,
                |cancel, _| {
                    (*retry.borrow_mut())();
                    !cancel.canceled()
                },
            )
            .unwrap();
        }
    }

    fn key(&self) -> Status {
        self.key_during(|| ())
    }

    /// One key up; `during` runs at its first display read.
    fn key_during(&self, during: impl FnOnce()) -> Status {
        let own = Mutex::new(Recovery::load(Memory::legacy(1)));
        let recovery = match self.keeps {
            Keeps::Managed => &own,
            _ => &*self.rig.automation.recovery,
        };
        let mut host = Key {
            laptop: self,
            inner: bw::Host::admitted(0),
            during: Some(during),
        };
        host.inner.power = self.rig.power.capture_manual();
        let (outcome, _) = step(
            recovery,
            &self.gate,
            &mut host,
            &self.panel.owner,
            Increase,
            &AtomicBool::new(false),
            None,
        )
        .unwrap();
        outcome.status
    }

    /// One key up that ends unconfirmed without changing the panel, which
    /// takes writes again after it.
    fn unconfirmed_key(self) -> Self {
        self.panel.behave(bw::Mode::Timeout);
        assert_eq!(self.key(), Status::Indeterminate);
        self.recovered()
    }

    fn recovered(mut self) -> Self {
        self.panel.behave(bw::Mode::Apply);
        if self.keeps != Keeps::Native {
            // Managed's controller has no such gate, and a restarted Agent
            // has a new worker.
            self.panel.owner.lock().unwrap().retire_worker().unwrap();
        }
        if self.keeps == Keeps::Restarted {
            let observed = self.rig.power.capture().map(|power| power.source);
            self.rig = Rig::with(Memory::with(&self.rig.file.record().to_string()));
            if let Some(source) = observed {
                self.rig.power.observed(source.into(), false);
            }
        }
        self
    }

    fn doubted(&self) -> bool {
        self.rig.recovery().unresolved().brightness
    }

    /// Nothing is paused, held or in doubt.
    fn at_rest(&self) -> bool {
        self.rig.flags().0 == IDLE.0 && !self.doubted()
    }
}

/// `WriteHost` of a key.
struct Key<'a, D> {
    laptop: &'a Laptop,
    inner: bw::Host,
    during: Option<D>,
}

impl<D: FnOnce()> WriteHost for Key<'_, D> {
    fn power(&self) -> Option<PowerContext> {
        self.laptop.rig.power.capture_manual()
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
        if let Some(during) = self.during.take() {
            during();
        }
        self.inner.query(brightness, canceled)
    }
}

/// `ProfileApplier` over the scripted panel.
struct Transitions<'a>(&'a Laptop, bw::Host);

impl ProfileHost for Transitions<'_> {
    fn power(&self) -> Option<PowerContext> {
        self.0.rig.power.capture()
    }
    fn query(
        &mut self,
        brightness: &SharedBrightness,
        canceled: &AtomicBool,
    ) -> io::Result<Snapshot> {
        self.1.query(brightness, canceled)
    }
    fn refresh(&mut self, _: &SetRefreshRate, _: PowerContext, _: &AtomicBool) -> Attempt {
        unreachable!("only brightness is configured")
    }
    fn hdr(&mut self, _: &SetHdr, _: PowerContext, _: &AtomicBool) -> Attempt {
        unreachable!("only brightness is configured")
    }
    fn color(&mut self, _: &SetColorProfile, _: PowerContext, _: &AtomicBool) -> Attempt {
        unreachable!("only brightness is configured")
    }
    fn brightness(
        &mut self,
        brightness: &SharedBrightness,
        percent: u8,
        admitted: PowerContext,
        canceled: &AtomicBool,
    ) -> brightness_write::Attempt {
        self.1.power = Some(admitted);
        brightness_write::admitted(
            &mut self.1,
            brightness,
            BrightnessRequest::SetPercent(percent),
            admitted,
            canceled,
        )
    }
}

impl Applier for Transitions<'_> {
    fn shared(&self) -> (Gate, SharedBrightness) {
        (self.0.gate.clone(), self.0.panel.owner.clone())
    }

    fn query(&mut self, canceled: &AtomicBool) -> io::Result<Snapshot> {
        refreshed(self.1.query(&self.0.panel.owner, canceled))
    }

    fn apply(
        &mut self,
        request: &ApplyProfile,
        admitted: PowerContext,
        canceled: &AtomicBool,
    ) -> io::Result<Applied> {
        let laptop = self.0;
        Ok(profile_apply::transition(
            self,
            &laptop.panel.owner,
            request,
            admitted,
            canceled,
        ))
    }
}

const ALL: [Keeps; 3] = [Keeps::Managed, Keeps::Native, Keeps::Restarted];

/// Unplugged after an unconfirmed key: the battery profile applies when it is
/// due, so the next key's level is the one that stays.
#[test]
fn a_profile_applies_over_an_unconfirmed_key_when_it_is_due() {
    for keeps in ALL {
        let laptop = Laptop::new(keeps, 50);
        laptop.status(1, Some(100), None);
        let laptop = laptop.unconfirmed_key();
        assert_eq!(laptop.rig.flags().0, IDLE.0, "{keeps:?}");
        assert_eq!(laptop.doubted(), keeps != Keeps::Managed);
        let observed = laptop.status(0, Some(25), None);
        assert_eq!(observed, Observation::TransitionScheduled, "{keeps:?}");
        assert_eq!(laptop.transitions(), 1);
        assert_eq!(laptop.panel.level(), 25, "{keeps:?}");
        assert_eq!(laptop.key(), Status::Succeeded);
        assert_eq!(laptop.transitions(), 0, "{keeps:?}");
        assert_eq!(laptop.panel.level(), 50, "{keeps:?}");
        assert!(laptop.at_rest(), "{keeps:?}");
    }
}

/// A game that came and went after an unconfirmed key ran both its profiles
/// when they were due and leaves the next key alone.
#[test]
fn a_game_that_came_and_went_leaves_the_next_key_alone() {
    for keeps in ALL {
        let laptop = Laptop::new(keeps, 50);
        laptop.status(1, Some(25), None);
        let laptop = laptop.unconfirmed_key();
        if keeps == Keeps::Restarted {
            // The first status after a restart shows no change.
            laptop.status(1, Some(25), None);
        }
        let mut levels = Vec::new();
        for game in [Some(100), None] {
            laptop.status(1, Some(25), game);
            laptop.transitions();
            levels.push(laptop.panel.level());
        }
        assert_eq!(laptop.key(), Status::Succeeded);
        levels.push(laptop.panel.level());
        laptop.transitions();
        levels.push(laptop.panel.level());
        assert_eq!(levels, [100, 50, 75, 75], "{keeps:?}");
        assert!(laptop.at_rest(), "{keeps:?}");
    }
}

/// A key that ends unconfirmed while an admitted transition waits for its turn
/// owns its doubt: the transition reads the display and applies.
#[test]
fn a_waiting_transition_applies_after_an_unconfirmed_key() {
    for keeps in [Keeps::Managed, Keeps::Native] {
        let laptop = Laptop::new(keeps, 50);
        laptop.status(1, None, None);
        laptop.panel.behave(bw::Mode::Timeout);
        std::thread::scope(|scope| {
            let laptop = &laptop;
            let status = laptop.key_during(|| {
                // The key submitted; its reply read comes after the unplug.
                laptop.status(0, Some(25), None);
                scope.spawn(|| laptop.transitions());
                while !laptop.rig.in_flight() {
                    std::thread::yield_now();
                }
                laptop.panel.behave(bw::Mode::Apply);
                if keeps == Keeps::Managed {
                    laptop.panel.owner.lock().unwrap().retire_worker().unwrap();
                }
            });
            assert_eq!(status, Status::Indeterminate);
        });
        assert_eq!(laptop.panel.level(), 25, "{keeps:?}");
        assert!(laptop.at_rest(), "{keeps:?}");
        assert_eq!(laptop.key(), Status::Succeeded);
        assert_eq!(laptop.panel.level(), 50, "{keeps:?}");
    }
}

/// A read that observes no brightness resolves nothing: the transition ends as
/// over an unavailable display, with nothing submitted or paused, and a key
/// between its attempts counts like one before it.
#[test]
fn a_transition_submits_nothing_over_a_doubt_it_cannot_read() {
    let laptop = Laptop::new(Keeps::Native, 50);
    laptop.status(1, None, None);
    laptop.status(0, Some(25), None);
    laptop.panel.fail_next_read();
    // The first attempt reads no levels; the key follows it.
    laptop.transitions_with(|| {
        laptop.panel.behave(bw::Mode::Timeout);
        assert_eq!(laptop.key(), Status::Indeterminate);
        laptop.panel.behave(bw::Mode::Apply);
        laptop.panel.fail_next_read();
    });
    assert_eq!(laptop.panel.submitted(), 1, "only the key's");
    assert_eq!(
        laptop.rig.last(),
        (Status::Failed, Some(UNAVAILABLE.to_owned()))
    );
    assert_eq!(laptop.rig.flags(), IDLE);
    assert!(laptop.doubted());
    let record = laptop.rig.file.record();
    assert_eq!(record["FunctionRowStepBrightness"], true);
    // The next trigger applies, and so would a retry that reads the display.
    laptop.status(1, Some(75), None);
    laptop.panel.fail_next_read();
    let mut retries = 0;
    laptop.transitions_with(|| retries += 1);
    assert_eq!((retries, laptop.panel.level()), (1, 75));
    assert!(laptop.at_rest());
}

/// A power change ends a manual hold after an unconfirmed key too.
#[test]
fn a_power_change_after_an_unconfirmed_key_ends_a_manual_hold() {
    for keeps in ALL {
        let laptop = Laptop::new(keeps, 50);
        laptop.status(1, None, None);
        {
            let mut recovery = laptop.rig.recovery();
            assert!(recovery.begin(Fields::HDR, Some(1)));
            recovery.complete(Status::Succeeded, &Panel::default().snapshot());
        }
        let laptop = laptop.unconfirmed_key();
        assert_eq!(laptop.rig.flags().0, (true, false, Fields::default()));
        laptop.status(0, Some(25), None);
        assert_eq!(laptop.transitions(), 1, "{keeps:?}");
        assert_eq!(laptop.panel.level(), 25, "{keeps:?}");
        assert!(laptop.at_rest(), "{keeps:?}");
    }
}

/// The Tray's own write reads the display first as well, and its refusal
/// leaves the doubt where the read cannot observe the field.
#[test]
fn a_manual_write_resolves_an_unconfirmed_key() {
    let laptop = Laptop::new(Keeps::Native, 50);
    laptop.status(1, None, None);
    let laptop = laptop.unconfirmed_key();
    let write = || {
        let mut host = bw::Host::admitted(1);
        let request = brightness_write::SetBrightness {
            expected_power_source: 1,
            percent: 100,
        };
        brightness_write::set_brightness(
            &mut host,
            &laptop.panel.owner,
            &laptop.rig.automation.recovery,
            request,
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    laptop.panel.fail_next_read();
    let refused = write();
    assert_eq!(refused.error, Some(brightness_write::PAUSED));
    assert!(laptop.doubted());
    assert_eq!(laptop.panel.submitted(), 1);
    assert_eq!(write().status, Status::Succeeded);
    assert_eq!(laptop.panel.level(), 100);
    assert_eq!(laptop.rig.flags().0, (true, false, Fields::default()));
    assert!(!laptop.doubted());
}

/// The Tray's read that does not observe brightness, because the display or
/// only its brightness is unavailable, resolves nothing: the doubt stays, on
/// record too, and the next key still reads first.
#[test]
fn an_explicit_read_without_brightness_leaves_an_unconfirmed_key() {
    let dark = Panel {
        brightness: None,
        ..Panel::default()
    };
    for unread in [Snapshot::unavailable("unread"), dark.snapshot()] {
        let laptop = Laptop::new(Keeps::Native, 50);
        laptop.status(1, None, None);
        let laptop = laptop.unconfirmed_key();
        let flags = laptop.rig.flags();
        let recovery = &laptop.rig.automation.recovery;
        let taken = laptop.rig.recovery().epoch();
        explicit_read(&laptop.panel.owner, recovery, &unread, taken).unwrap();
        assert!(laptop.doubted(), "{unread:?}");
        assert_eq!(laptop.rig.flags(), flags, "{unread:?}");
        let record = laptop.rig.file.record();
        assert_eq!(record["FunctionRowStepBrightness"], true, "{unread:?}");
        laptop.panel.fail_next_read();
        assert_eq!(laptop.key(), Status::Blocked, "{unread:?}");
        assert!(laptop.doubted(), "{unread:?}");
        assert_eq!(laptop.panel.submitted(), 1, "only the first key's");
        assert_eq!(laptop.key(), Status::Succeeded, "{unread:?}");
        assert_eq!(laptop.panel.level(), 75, "{unread:?}");
        assert!(laptop.at_rest(), "{unread:?}");
    }
}

/// A transition of another field reads nothing for the doubt and leaves it,
/// on record too.
#[test]
fn a_transition_leaves_a_doubt_about_a_field_it_does_not_write() {
    let rig = Rig::new();
    rig.observe(target(1, None));
    assert!(rig.recovery().begin_step(Fields::REFRESH, Some(1)));
    rig.recovery().complete_step(Status::Indeterminate, Some(1));
    rig.observe(target(0, None));
    let mut applier = Scripted::default();
    rig.run(&mut applier).unwrap().0.unwrap();
    assert_eq!((applier.queries, applier.applied.len()), (0, 1));
    assert_eq!(rig.flags(), IDLE);
    assert_eq!(rig.recovery().unresolved(), Fields::REFRESH);
    assert_eq!(rig.file.record()["FunctionRowStepRefreshRate"], true);
    assert_eq!(rig.file.record()["FunctionRowStepPause"], true);
}

/// The transition's result is on record before its turn ends, so no key or
/// manual write starts over a doubt it left.
#[test]
fn a_transition_records_its_result_before_its_turn_ends() {
    let rig = Rig::new();
    rig.observe(target(1, None));
    rig.observe(target(0, None));
    let gate = Gate::default();
    let (applying, applies) = channel();
    let (holding, held) = channel();
    let mut applier = Scripted {
        gate: gate.clone(),
        results: [(Status::Indeterminate, Some(UNCERTAIN), Fields::BRIGHTNESS)].into(),
        during: Some(Box::new(move |_| {
            applying.send(()).unwrap();
            held.recv().unwrap();
        })),
        ..Scripted::default()
    };
    std::thread::scope(|scope| {
        let (rig, gate) = (&rig, &gate);
        let next = scope.spawn(move || {
            applies.recv().unwrap();
            // While nothing can be recorded, the turn does not end.
            let recovery = rig.recovery();
            holding.send(()).unwrap();
            for _ in 0..50 {
                assert!(gate.try_lock().is_err(), "the turn ended unrecorded");
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(recovery);
            let _turn = turn(gate).unwrap();
            rig.recovery().unresolved()
        });
        rig.run(&mut applier).unwrap().0.unwrap();
        assert_eq!(next.join().unwrap(), Fields::BRIGHTNESS);
    });
}

/// Automation schedules, holds and pauses with an unconfirmed key exactly as
/// without one, whatever happens meanwhile and through an explicit read.
#[test]
fn an_unconfirmed_step_changes_nothing_that_automation_schedules_by() {
    type Meanwhile = fn(&Rig) -> Observation;
    let cases: [Meanwhile; 5] = [
        |rig| rig.observe(target(1, None)),
        |rig| rig.observe(target(0, None)),
        |rig| {
            let game = settings(None, None, None, Some(80));
            rig.observe(target(1, Some(game)))
        },
        |rig| rig.unavailable(false),
        |rig| {
            let mut changed = target(1, None);
            changed.base = settings(Some("fixed-60"), None, None, None);
            rig.observe(changed)
        },
    ];
    for (index, meanwhile) in cases.into_iter().enumerate() {
        for (pending, hold) in [(false, false), (true, false), (false, true)] {
            let run = |stepped: bool| {
                let rig = Rig::new();
                rig.observe(target(1, None));
                if pending {
                    rig.observe(target(2, None));
                }
                if hold {
                    let mut recovery = rig.recovery();
                    assert!(recovery.begin(Fields::HDR, Some(1)));
                    recovery.complete(Status::Succeeded, &Panel::default().snapshot());
                }
                if stepped {
                    assert!(rig.recovery().begin_step(Fields::BRIGHTNESS, Some(1)));
                    rig.recovery().complete_step(Status::Indeterminate, Some(1));
                }
                let state = |observed| {
                    let recovery = rig.recovery();
                    let next = recovery.scheduled().map(|next| next.target.source);
                    let flags = (recovery.flags(), recovery.automatic_flags());
                    (observed, flags, next)
                };
                let after_step = state(None);
                let observed = state(Some(meanwhile(&rig)));
                let resumed = rig.recovery().explicit_read(&Panel::default().snapshot());
                assert_eq!(rig.recovery().unresolved(), Fields::default());
                (
                    after_step,
                    observed,
                    resumed,
                    state(None),
                    rig.file.record(),
                )
            };
            assert_eq!(run(true), run(false), "{index} {pending} {hold}");
        }
    }
}

/// Whichever saves fail around a key, a restart doubts every field that the
/// running Agent doubts, so nothing is written there before a read.
#[test]
fn a_restart_after_a_failed_save_doubts_what_the_agent_did() {
    const KEY: Fields = Fields::BRIGHTNESS;
    let write = |rig: &Rig, status| {
        assert!(rig.recovery().begin(Fields::HDR, Some(1)));
        rig.recovery()
            .complete(status, &Panel::default().snapshot());
    };
    let transition = |rig: &Rig, base: Settings| {
        rig.observe(Target {
            base,
            ..target(0, None)
        });
        let next = rig.recovery().take_transition().unwrap();
        let admitted = rig
            .recovery()
            .admit_transition(&next, Fields::default(), &next.target.base);
        assert_eq!(admitted, Some(true));
        Some(next)
    };
    for beside in 0..5 {
        for ended in [
            Status::Succeeded,
            Status::Blocked,
            Status::Failed,
            Status::Indeterminate,
        ] {
            for saves in 0..4 {
                let rig = Rig::new();
                rig.observe(target(1, None));
                let running = match beside {
                    0 => None,
                    1 => {
                        write(&rig, Status::Succeeded);
                        None
                    }
                    2 => {
                        write(&rig, Status::Indeterminate);
                        None
                    }
                    3 => transition(&rig, settings(None, None, None, Some(40))),
                    _ => transition(&rig, settings(None, Some(true), None, None)),
                };
                let on_record = || {
                    let restarted = Rig::with(Memory::with(&rig.file.record().to_string()));
                    restarted.recovery().unresolved()
                };
                let covered = |step: &str| {
                    let (doubted, on_record) = (rig.recovery().unresolved(), on_record());
                    assert_eq!(
                        on_record.include(doubted),
                        on_record,
                        "{step}: {beside} {ended:?} {saves}"
                    );
                };
                assert!(rig.recovery().begin_step(KEY, Some(1)));
                assert!(on_record().overlaps(KEY), "a crash during the key");
                let saved = rig.file.writes.load(Ordering::SeqCst);
                rig.file.allow.store(saved + saves, Ordering::SeqCst);
                rig.recovery().complete_step(ended, Some(1));
                covered("the key's end");
                if saves == 0 {
                    assert!(on_record().overlaps(KEY), "the end was not saved");
                }
                if let Some(running) = running {
                    rig.recovery().complete_transition(
                        &running,
                        true,
                        ended,
                        None,
                        Fields::default(),
                    );
                    covered("the transition's end");
                }
                let taken = rig.recovery().epoch();
                rig.recovery()
                    .resolve_step(KEY, &Panel::default().snapshot(), taken);
                covered("the read");
                // The next key starts only on record.
                if rig.recovery().begin_step(KEY, Some(1)) {
                    assert!(on_record().overlaps(KEY), "a crash during the next key");
                    rig.recovery().complete_step(Status::Indeterminate, Some(1));
                }
                covered("the next key");
            }
        }
    }
}

/// The key's end was not saved: after the restart a transition still reads
/// before it writes, and submits nothing until a read observes the level.
#[test]
fn a_restart_after_an_unsaved_key_reads_before_it_writes() {
    let laptop = Laptop::new(Keeps::Restarted, 50);
    laptop.status(1, None, None);
    let saved = laptop.rig.file.writes.load(Ordering::SeqCst);
    laptop.rig.file.allow.store(saved + 1, Ordering::SeqCst);
    let laptop = laptop.unconfirmed_key();
    assert!(laptop.doubted());
    laptop.status(1, None, None);
    laptop.status(0, Some(25), None);
    laptop.panel.fail_next_read();
    let mut retries = 0;
    laptop.transitions_with(|| {
        assert_eq!(laptop.panel.submitted(), 1, "only the key's");
        retries += 1;
    });
    assert_eq!((retries, laptop.panel.level()), (1, 25));
    assert!(laptop.at_rest());
}
