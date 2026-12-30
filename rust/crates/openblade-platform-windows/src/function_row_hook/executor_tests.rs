use super::*;
use crate::function_row_hook::executor::{
    ActionEffects, Direction, DisplayBrightnessUsage, EffectOutcome, Executor, MediaEffect,
    RELEASE_RETRY, WorkerReport,
};
use std::collections::VecDeque;

use Direction::{Decrease, Increase};
use DisplayBrightnessUsage::{Held, Released};
use EffectOutcome::{Confirmed, NoOp, NotSubmitted, PossiblySubmitted, Unsupported};

const CLEAN: WorkerReport = WorkerReport {
    action_failure: None,
    reset: Ok(()),
};

#[derive(Debug, PartialEq, Eq)]
enum Call {
    Media(MediaEffect),
    KeyboardUntilPowerSourceChange(Direction),
    Native(DisplayBrightnessUsage),
    Wmi(Direction),
    Osd(u8),
    Navigation(Navigation),
    Shortcut(Shortcut),
}

struct Script {
    calls: VecDeque<(Call, EffectOutcome<u8>)>,
    after: Box<dyn FnMut(&Call) + Send>,
}

impl Script {
    fn new(calls: impl IntoIterator<Item = (Call, EffectOutcome<u8>)>) -> Self {
        Self {
            calls: calls.into_iter().collect(),
            after: Box::new(|_| {}),
        }
    }

    fn next(&mut self, call: Call) -> EffectOutcome<u8> {
        let (expected, outcome) = self.calls.pop_front().expect("unexpected effect");
        assert_eq!(call, expected);
        (self.after)(&call);
        outcome
    }

    fn unit(&mut self, call: Call) -> EffectOutcome<()> {
        match self.next(call) {
            Confirmed(_) => Confirmed(()),
            NoOp => NoOp,
            Unsupported => Unsupported,
            NotSubmitted => NotSubmitted,
            PossiblySubmitted => PossiblySubmitted,
        }
    }

    fn finished(&self) {
        assert!(self.calls.is_empty(), "missing effects: {:?}", self.calls);
    }
}

impl ActionEffects for Script {
    fn media(&mut self, effect: MediaEffect) -> EffectOutcome<()> {
        self.unit(Call::Media(effect))
    }

    fn step_keyboard_brightness_until_power_source_change(
        &mut self,
        direction: Direction,
    ) -> EffectOutcome<()> {
        self.unit(Call::KeyboardUntilPowerSourceChange(direction))
    }

    fn display_brightness_usage(&mut self, usage: DisplayBrightnessUsage) -> EffectOutcome<()> {
        self.unit(Call::Native(usage))
    }

    fn adjust_wmi_brightness(&mut self, direction: Direction) -> EffectOutcome<u8> {
        self.next(Call::Wmi(direction))
    }

    fn show_brightness_osd(&mut self, confirmed_level: u8) {
        assert_eq!(self.unit(Call::Osd(confirmed_level)), Confirmed(()));
    }

    fn navigation(&mut self, key: Navigation) -> EffectOutcome<()> {
        self.unit(Call::Navigation(key))
    }

    fn layer_shortcut(&mut self, shortcut: Shortcut) -> EffectOutcome<()> {
        self.unit(Call::Shortcut(shortcut))
    }
}

fn run(
    strokes: impl IntoIterator<Item = (u16, bool, bool)>,
    script: &mut Script,
) -> (WorkerReport, HookControl, &'static AtomicBool) {
    let slot = Box::leak(Box::new(AtomicBool::new(false)));
    let (hook, control, worker) = FunctionRowHook::with_executor();
    let mut strokes = strokes.into_iter();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if let Some((scan, down, repeat)) = strokes.next() {
            assert!(callback.route(key(scan, down), repeat, now));
        } else {
            control.stop();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(10));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
    assert_eq!(messages.calls.last(), Some(&"uninstall"));
    assert!(slot.load(SeqCst));
    assert!(!control.retired_cleanly());
    let result = worker.run(script);
    script.finished();
    (result, control, slot)
}

#[test]
fn every_canonical_key_drains_through_the_typed_executor() {
    use Call::*;
    use MediaEffect::*;
    let calls = [
        Media(VolumeMute),
        Media(VolumeDown),
        Media(VolumeDown),
        Media(VolumeUp),
        Media(VolumeUp),
        Media(Project),
        Media(PreviousTrack),
        Media(PlayPause),
        Media(NextTrack),
        Native(Held(Decrease)),
        Native(Held(Decrease)),
        Native(Released),
        Native(Held(Increase)),
        Native(Held(Increase)),
        Native(Released),
        KeyboardUntilPowerSourceChange(Decrease),
        KeyboardUntilPowerSourceChange(Decrease),
        KeyboardUntilPowerSourceChange(Increase),
        KeyboardUntilPowerSourceChange(Increase),
        Media(PrintScreen),
    ]
    .map(|call| (call, Confirmed(0)));
    let keys = [
        0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
    ];
    // Half the row per run: this harness queues every stroke before the
    // worker starts, and repeats leave the last slots to releases.
    let mut calls = calls.into_iter();
    for (half, effects) in [(&keys[..6], 8), (&keys[6..], 12)] {
        let mut script = Script::new(calls.by_ref().take(effects));
        let strokes = half.iter().flat_map(|&scan| {
            [
                (scan, true, false),
                (scan, true, true),
                (scan, false, false),
            ]
        });
        let (result, control, slot) = run(strokes, &mut script);
        assert_eq!(result, CLEAN);
        assert!(control.retired_cleanly());
        assert!(!slot.load(SeqCst));
    }
}

#[test]
fn fallback_is_held_per_key_and_osd_requires_a_confirmed_level() {
    use Call::*;
    let mut script = Script::new([
        (Native(Held(Decrease)), NotSubmitted),
        (Wmi(Decrease), Confirmed(30)),
        (Osd(30), Confirmed(0)),
        (Native(Held(Increase)), Confirmed(0)),
        (Wmi(Decrease), NoOp),
        (Wmi(Decrease), Unsupported),
        (Native(Held(Increase)), Confirmed(0)),
        (Native(Released), Confirmed(0)),
    ]);
    let (result, control, _) = run(
        [
            (0x42, true, false),
            (0x43, true, false),
            (0x42, true, true),
            (0x42, true, true),
            (0x42, false, false),
            (0x43, true, true),
            (0x43, false, false),
        ],
        &mut script,
    );
    assert_eq!(result, CLEAN);
    assert!(control.retired_cleanly());
}

#[test]
fn switching_native_direction_releases_the_previous_owner_before_pressing() {
    use Call::Native;
    let mut script = Script::new(
        [
            Native(Held(Decrease)),
            Native(Released),
            Native(Held(Increase)),
            Native(Released),
        ]
        .map(|call| (call, Confirmed(0))),
    );
    let (result, control, _) = run(
        [
            (0x42, true, false),
            (0x43, true, false),
            (0x42, true, true),
            (0x42, false, false),
            (0x43, false, false),
        ],
        &mut script,
    );
    assert_eq!(result, CLEAN);
    assert!(control.retired_cleanly());
}

#[test]
fn confirmed_noop_and_unsupported_native_down_do_not_select_wmi() {
    for outcome in [NoOp, Unsupported] {
        let mut script = Script::new([(Call::Native(Held(Decrease)), outcome)]);
        let (result, control, _) = run(
            [
                (0x42, true, false),
                (0x42, true, true),
                (0x42, false, false),
            ],
            &mut script,
        );
        assert_eq!(result, CLEAN);
        assert!(control.retired_cleanly());
    }
}

#[test]
fn ambiguous_press_or_refresh_neutralizes_at_once_and_never_falls_back_or_replays() {
    // Managed `TryNeutralizeIndeterminatePressAsync` releases at once and its
    // pump goes on. A confirmed release leaves nothing held, so the run stays
    // clean: its later repeats and release change nothing.
    for first in [PossiblySubmitted, Confirmed(0)] {
        let mut calls = vec![(Call::Native(Held(Decrease)), first)];
        if first == Confirmed(0) {
            calls.push((Call::Native(Held(Decrease)), PossiblySubmitted));
        }
        calls.push((Call::Native(Released), Confirmed(0)));
        let mut script = Script::new(calls);
        let (result, control, slot) = run(
            [
                (0x42, true, false),
                (0x42, true, true),
                (0x42, true, true),
                (0x42, false, false),
            ],
            &mut script,
        );
        assert_eq!(result, CLEAN, "{first:?}");
        assert!(!control.needs_recovery(Recovery::OutputUncertain));
        assert!(!control.needs_recovery(Recovery::ReleaseLost));
        assert!(control.retired_cleanly());
        assert!(!slot.load(SeqCst));
    }
}

#[test]
fn an_unconfirmed_neutralization_keeps_the_release_owed_and_never_replays_the_press() {
    use Call::Native;
    // Not sent: the run goes on, a repeat refreshes nothing, and the key's
    // release sends the owed release.
    let mut script = Script::new([
        (Native(Held(Decrease)), PossiblySubmitted),
        (Native(Released), NotSubmitted),
        (Native(Released), Confirmed(0)),
        (Call::Media(MediaEffect::VolumeUp), Confirmed(0)),
    ]);
    let (result, control, slot) = run(
        [
            (0x42, true, false),
            (0x42, true, true),
            (0x42, false, false),
            (0x3d, true, false),
            (0x3d, false, false),
        ],
        &mut script,
    );
    assert_eq!(result, CLEAN);
    assert!(control.retired_cleanly());
    assert!(!slot.load(SeqCst));
    // If that release is not sent either, it stays owed and nothing fails.
    // The run ends here before it is asked again, and its reset sends it.
    let mut script = Script::new([
        (Native(Held(Decrease)), PossiblySubmitted),
        (Native(Released), NotSubmitted),
        (Native(Released), NotSubmitted),
        (Native(Released), Confirmed(0)),
    ]);
    let (result, control, _) = run([(0x42, true, false), (0x42, false, false)], &mut script);
    assert_eq!(result, CLEAN);
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.retired_cleanly());
    // A release that may itself have been sent is never sent again: this run
    // is left owning an unresolved hold.
    for unconfirmed in [PossiblySubmitted, Unsupported] {
        let mut script = Script::new([
            (Native(Held(Decrease)), PossiblySubmitted),
            (Native(Released), unconfirmed),
        ]);
        let (result, control, slot) = run([(0x42, true, false), (0x42, false, false)], &mut script);
        let failure = if unconfirmed == PossiblySubmitted {
            ActionFailure::PossiblySubmitted
        } else {
            ActionFailure::NotSubmitted
        };
        assert_eq!(
            result,
            WorkerReport {
                action_failure: Some(failure),
                reset: Err(failure),
            }
        );
        assert_eq!(
            control.needs_recovery(Recovery::OutputUncertain),
            unconfirmed == PossiblySubmitted
        );
        assert!(control.needs_recovery(Recovery::ReleaseLost));
        assert!(!control.retired_cleanly());
        assert!(slot.load(SeqCst));
    }
}

#[test]
fn a_refresh_that_may_have_been_applied_is_neutralized_like_a_press() {
    use Call::Native;
    // The usage is held and confirmed when the refresh goes out, so the
    // neutralizing release is owed whatever the refresh did. Not sent: the
    // run goes on, a further repeat refreshes nothing, and the key's release
    // sends the owed one.
    let mut script = Script::new([
        (Native(Held(Decrease)), Confirmed(0)),
        (Native(Held(Decrease)), PossiblySubmitted),
        (Native(Released), NotSubmitted),
        (Native(Released), Confirmed(0)),
    ]);
    let (result, control, slot) = run(
        [
            (0x42, true, false),
            (0x42, true, true),
            (0x42, true, true),
            (0x42, false, false),
        ],
        &mut script,
    );
    assert_eq!(result, CLEAN);
    assert!(!control.needs_recovery(Recovery::OutputUncertain));
    assert!(!control.needs_recovery(Recovery::ReleaseLost));
    assert!(control.retired_cleanly());
    assert!(!slot.load(SeqCst));
    // A neutralizing release that may itself have been sent is never sent
    // again: the run is left owning the unresolved hold.
    let mut script = Script::new([
        (Native(Held(Decrease)), Confirmed(0)),
        (Native(Held(Decrease)), PossiblySubmitted),
        (Native(Released), PossiblySubmitted),
    ]);
    let (result, control, slot) = run(
        [
            (0x42, true, false),
            (0x42, true, true),
            (0x42, false, false),
        ],
        &mut script,
    );
    assert_eq!(
        result,
        WorkerReport {
            action_failure: Some(ActionFailure::PossiblySubmitted),
            reset: Err(ActionFailure::PossiblySubmitted),
        }
    );
    assert!(control.needs_recovery(Recovery::OutputUncertain));
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(!control.retired_cleanly());
    assert!(slot.load(SeqCst));
}

/// The Service went away while the key was held: a refresh that was not sent
/// leaves the hold and the run, and the key's release is asked for until the
/// Service is back.
#[test]
fn an_unsent_refresh_keeps_the_hold_and_its_release_is_delivered() {
    use Call::Native;
    for unsent in [NotSubmitted, Unsupported, NoOp] {
        let mut started = false;
        let (result, control) = live(
            [
                (Native(Held(Increase)), Confirmed(0)),
                (Native(Held(Increase)), unsent),
                (Native(Held(Increase)), unsent),
                (Native(Released), NotSubmitted),
                (Native(Released), Confirmed(0)),
            ],
            |stroke, next, control| {
                if std::mem::replace(&mut started, true) {
                    return;
                }
                stroke(key(0x43, true), false);
                let _ = next();
                for _ in 0..2 {
                    // A repeat is coalesced into the action still running.
                    while control.0.running.load(SeqCst) != 0 {
                        std::thread::yield_now();
                    }
                    stroke(key(0x43, true), true);
                    let _ = next();
                }
                stroke(key(0x43, false), false);
                let released = next();
                assert!(next() - released >= RELEASE_RETRY);
                control.stop();
            },
        );
        assert_eq!(result, CLEAN, "{unsent:?}");
        assert!(control.retired_cleanly(), "{unsent:?}");
    }
}

#[test]
fn failed_release_does_not_switch_routes_and_only_proven_non_submission_can_reset() {
    use Call::Native;
    for outcome in [NotSubmitted, PossiblySubmitted, NoOp, Unsupported] {
        let mut calls = vec![
            (Native(Held(Decrease)), Confirmed(0)),
            (Native(Released), outcome),
        ];
        if outcome == NotSubmitted {
            // Asked again at the key's release and at the end of the run, whose
            // reset then reports it. The other key pressed nothing.
            calls.push((Native(Released), NotSubmitted));
            calls.push((Native(Released), NotSubmitted));
        }
        let mut script = Script::new(calls);
        let (result, control, slot) = run(
            [
                (0x42, true, false),
                (0x43, true, false),
                (0x42, false, false),
                (0x43, false, false),
            ],
            &mut script,
        );
        let failure = if outcome == PossiblySubmitted {
            ActionFailure::PossiblySubmitted
        } else {
            ActionFailure::NotSubmitted
        };
        assert_eq!(
            result,
            WorkerReport {
                action_failure: (outcome != NotSubmitted).then_some(failure),
                reset: Err(failure)
            }
        );
        assert_eq!(
            control.needs_recovery(Recovery::OutputUncertain),
            outcome == PossiblySubmitted
        );
        assert!(control.needs_recovery(Recovery::ReleaseLost));
        assert!(!control.retired_cleanly());
        assert!(slot.load(SeqCst));
    }
}

/// A run whose worker takes each delivery as it comes. `pump` gets the times
/// of the effects and drives the hook until the run retires.
fn live(
    calls: impl IntoIterator<Item = (Call, EffectOutcome<u8>)>,
    mut pump: impl FnMut(&mut dyn FnMut(Stroke, bool), &dyn Fn() -> Instant, &HookControl),
) -> (WorkerReport, HookControl) {
    let slot = Box::leak(Box::new(AtomicBool::new(false)));
    let (hook, control, worker) = FunctionRowHook::with_executor();
    let (called, times) = sync_channel(16);
    let mut script = Script::new(calls);
    script.after = Box::new(move |_| called.send(Instant::now()).unwrap());
    let consumer = std::thread::spawn(move || {
        let report = worker.run(&mut script);
        script.finished();
        report
    });
    let next = || times.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        // A run that is left to retire by itself is pumped at a real pace.
        std::thread::sleep(Duration::from_millis(1));
        pump(
            &mut |stroke, repeat| assert!(callback.route(stroke, repeat, now)),
            &next,
            &control,
        );
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(600));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
    (consumer.join().unwrap(), control)
}

/// The Service restarted while the key was held and refuses its release: the
/// hold stays, nothing latches, and the release is asked for once every
/// `RELEASE_RETRY` until it is taken. The row works meanwhile.
#[test]
fn a_refused_key_up_release_is_asked_for_again_until_it_is_taken() {
    use Call::{Media, Native};
    let mut started = false;
    let (result, control) = live(
        [
            (Native(Held(Decrease)), PossiblySubmitted),
            (Native(Released), NotSubmitted),
            (Native(Released), NotSubmitted),
            (Media(MediaEffect::VolumeUp), Confirmed(0)),
            (Native(Released), NotSubmitted),
            (Native(Released), Confirmed(0)),
        ],
        |stroke, next, control| {
            if std::mem::replace(&mut started, true) {
                return;
            }
            stroke(key(0x42, true), false);
            stroke(key(0x42, false), false);
            let _ = (next(), next());
            let released = next();
            stroke(key(0x3d, true), false);
            stroke(key(0x3d, false), false);
            let _ = next();
            let again = next();
            assert!(again - released >= RELEASE_RETRY);
            assert!(next() - again >= RELEASE_RETRY);
            assert!(!control.needs_recovery(Recovery::ReleaseLost));
            control.stop();
        },
    );
    assert_eq!(result, CLEAN);
    assert!(control.retired_cleanly());
}

/// The time of the next ask stands whatever other keys do meanwhile, and
/// then it comes before what they have queued.
#[test]
fn other_keys_do_not_postpone_a_release_that_is_due() {
    use Call::{Media, Native};
    let edge = |action, phase| openblade_domain::function_row::Event {
        scan_code: 0x43,
        action,
        phase,
    };
    use openblade_domain::function_row::Action::{DisplayBrightnessUp, VolumeUp};
    let mut script = Script::new([
        (Native(Held(Increase)), Confirmed(0)),
        (Native(Released), NotSubmitted),
        (Media(MediaEffect::VolumeUp), Confirmed(0)),
    ]);
    let mut executor = Executor::default();
    for phase in [Phase::Down, Phase::Up] {
        let display = edge(DisplayBrightnessUp, phase);
        assert_eq!(executor.execute(display, &mut script), Ok(()));
    }
    let first = executor.retry_at(None);
    assert!(first.is_some());
    let volume = edge(VolumeUp, Phase::Down);
    assert_eq!(executor.execute(volume, &mut script), Ok(()));
    assert_eq!(executor.retry_at(first), first);
    script.finished();

    let mut script = Script::new([
        (Native(Held(Decrease)), Confirmed(0)),
        (Native(Released), NotSubmitted),
        (Media(MediaEffect::VolumeUp), Confirmed(0)),
        (Native(Released), Confirmed(0)),
        (Media(MediaEffect::VolumeDown), Confirmed(0)),
    ]);
    // The first key's action lasts until the release is due.
    script.after = Box::new(|call| {
        if *call == Media(MediaEffect::VolumeUp) {
            std::thread::sleep(RELEASE_RETRY);
        }
    });
    let (result, control, _) = run(
        [
            (0x42, true, false),
            (0x42, false, false),
            (0x3d, true, false),
            (0x3c, true, false),
            (0x3d, false, false),
            (0x3c, false, false),
        ],
        &mut script,
    );
    assert_eq!(result, CLEAN);
    assert!(control.retired_cleanly());
}

/// The release asked for again may have been submitted: it is never sent
/// again, and the run ends owning the hold, as at a key's release.
#[test]
fn a_retried_release_in_doubt_ends_the_run_and_is_never_sent_again() {
    use Call::Native;
    for outcome in [PossiblySubmitted, Unsupported] {
        let mut started = false;
        let (result, control) = live(
            [
                (Native(Held(Increase)), Confirmed(0)),
                (Native(Released), NotSubmitted),
                (Native(Released), outcome),
            ],
            |stroke, next, _| {
                if std::mem::replace(&mut started, true) {
                    return;
                }
                stroke(key(0x43, true), false);
                stroke(key(0x43, false), false);
                let _ = (next(), next(), next());
            },
        );
        let failure = if outcome == PossiblySubmitted {
            ActionFailure::PossiblySubmitted
        } else {
            ActionFailure::NotSubmitted
        };
        assert_eq!(
            result,
            WorkerReport {
                action_failure: Some(failure),
                reset: Err(failure),
            }
        );
        assert!(control.needs_recovery(Recovery::ReleaseLost));
        assert!(!control.retired_cleanly());
    }
}

/// Only a release that was not sent is asked for again: once a retry may have
/// been submitted, no owner has a time for the next.
#[test]
fn a_release_in_doubt_is_no_longer_due() {
    let display = |phase| openblade_domain::function_row::Event {
        scan_code: 0x43,
        action: openblade_domain::function_row::Action::DisplayBrightnessUp,
        phase,
    };
    for outcome in [PossiblySubmitted, Unsupported] {
        let mut script = Script::new([
            (Call::Native(Held(Increase)), Confirmed(0)),
            (Call::Native(Released), NotSubmitted),
            (Call::Native(Released), outcome),
        ]);
        let mut executor = Executor::default();
        for phase in [Phase::Down, Phase::Up] {
            assert_eq!(executor.execute(display(phase), &mut script), Ok(()));
        }
        assert!(executor.retry_at(None).is_some());
        assert!(executor.retry_release(&mut script).is_err());
        assert_eq!(executor.retry_at(None), None);
        script.finished();
    }
}

/// A press while a release is due sends that release first. Refused, the
/// press and its repeats do nothing; taken, the press goes.
#[test]
fn a_press_while_a_release_is_due_releases_first() {
    use Call::Native;
    for (scan, direction) in [(0x42, Decrease), (0x43, Increase)] {
        let mut script = Script::new([
            (Native(Held(Decrease)), Confirmed(0)),
            (Native(Released), NotSubmitted),
            (Native(Released), NotSubmitted),
            // The key's release: its own direction asks again, the other
            // holds nothing. The next press asks either way.
            (Native(Released), NotSubmitted),
            (Native(Released), Confirmed(0)),
            (Native(Held(direction)), Confirmed(0)),
            (Native(Released), Confirmed(0)),
        ]);
        if scan == 0x43 {
            script.calls.remove(3);
        }
        let (result, control, _) = run(
            [
                (0x42, true, false),
                (0x42, false, false),
                (scan, true, false),
                (scan, true, true),
                (scan, false, false),
                (scan, true, false),
                (scan, false, false),
            ],
            &mut script,
        );
        assert_eq!(result, CLEAN);
        assert!(control.retired_cleanly());
    }
}

/// A reset while the run goes on is a key's release: refused, it stays owed
/// and the run goes on, and the reset at the end sends it.
#[test]
fn a_refused_release_at_a_layer_reset_stays_owed() {
    let slot = Box::leak(Box::new(AtomicBool::new(false)));
    let (hook, control, worker) = FunctionRowHook::with_executor();
    let mut script = Script::new([
        (Call::Native(Held(Decrease)), Confirmed(0)),
        (Call::Native(Released), NotSubmitted),
        (Call::Navigation(super::Navigation::End), Confirmed(0)),
        (Call::Native(Released), NotSubmitted),
        (Call::Native(Released), Confirmed(0)),
    ]);
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x42, true), false, now));
        assert!(callback.deliver(Delivered::Reset));
        assert!(callback.deliver(Delivered::Navigation {
            key: super::Navigation::End,
            scan_code: 0x4F,
            phase: Phase::Down,
        }));
        assert!(callback.route(key(0x42, false), false, now));
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
    assert_eq!(worker.run(&mut script), CLEAN);
    script.finished();
    assert!(control.retired_cleanly());
}

#[test]
fn cancellation_skips_queued_ordinary_effects_but_drains_the_held_release() {
    let (hook, control, worker) = FunctionRowHook::with_executor();
    static SLOT: AtomicBool = AtomicBool::new(false);
    let mut script = Script::new([
        (Call::Native(Held(Increase)), Confirmed(0)),
        (Call::Native(Released), Confirmed(0)),
    ]);
    let canceller = control.clone();
    script.after = Box::new(move |call| {
        assert!(!canceller.retired_cleanly());
        if *call == Call::Native(Held(Increase)) {
            canceller.cancel();
        }
    });
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        for (scan, down, repeat) in [
            (0x43, true, false),
            (0x43, true, true),
            (0x3b, true, false),
            (0x43, false, false),
            (0x3b, false, false),
        ] {
            assert!(callback.route(key(scan, down), repeat, now));
        }
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, &SLOT), Ok(()));
    assert_eq!(worker.run(&mut script), CLEAN);
    script.finished();
    assert!(control.retired_cleanly());
    assert!(!SLOT.load(SeqCst));
}

#[test]
fn live_worker_resets_after_a_missing_up_and_handoff_stays_blocked() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    run_without_up(&SLOT, false);
}

#[test]
fn panic_during_reset_keeps_release_and_output_ownership_blocked() {
    static SLOT: AtomicBool = AtomicBool::new(false);
    run_without_up(&SLOT, true);
}

fn run_without_up(slot: &'static AtomicBool, reset_panics: bool) {
    let (hook, control, worker) = FunctionRowHook::with_executor();
    let (pressed, received) = sync_channel(1);
    let observer = control.clone();
    let mut script = Script::new([
        (Call::Native(Held(Increase)), Confirmed(0)),
        (Call::Native(Released), Confirmed(0)),
    ]);
    script.after = Box::new(move |call| {
        assert!(!observer.retired_cleanly());
        assert!(slot.load(SeqCst));
        if *call == Call::Native(Held(Increase)) {
            pressed.send(()).unwrap();
        } else if reset_panics {
            panic!("scripted unwind during native release");
        }
    });
    let consumer = std::thread::spawn(move || {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.run(&mut script)));
        if reset_panics {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap(), CLEAN);
        }
        script.finished();
    });
    let mut admitted = false;
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        if !admitted {
            admitted = true;
            assert!(callback.route(key(0x43, true), false, now));
            received.recv_timeout(Duration::from_secs(2)).unwrap();
            control.cancel();
        }
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
    consumer.join().unwrap();
    assert_eq!(
        control.needs_recovery(Recovery::OutputUncertain),
        reset_panics
    );
    assert!(control.needs_recovery(Recovery::KeysHeld));
    assert!(control.needs_recovery(Recovery::ReleaseLost));
    assert!(!control.retired_cleanly());
    assert!(slot.load(SeqCst));
}

#[test]
fn ambiguous_wmi_adjustment_stops_without_osd_retry_or_native_release() {
    let mut script = Script::new([
        (Call::Native(Held(Decrease)), NotSubmitted),
        (Call::Wmi(Decrease), PossiblySubmitted),
    ]);
    let (report, control, _) = run(
        [
            (0x42, true, false),
            (0x42, true, true),
            (0x42, false, false),
        ],
        &mut script,
    );
    assert_eq!(
        report,
        WorkerReport {
            action_failure: Some(ActionFailure::PossiblySubmitted),
            reset: Ok(())
        }
    );
    assert!(control.needs_recovery(Recovery::OutputUncertain));
    assert!(!control.retired_cleanly());
}

/// The layer's deliveries reach their own effects through the worker: a
/// navigation key, a shortcut, and a reset that releases what a delivered
/// press holds when it arrives (managed `ResetFunctionRowInput`).
#[test]
fn layer_deliveries_reach_their_effects_and_a_reset_releases_at_once() {
    let slot = Box::leak(Box::new(AtomicBool::new(false)));
    let (hook, control, worker) = FunctionRowHook::with_executor();
    let mut script = Script::new(
        [
            Call::Native(Held(Decrease)),
            Call::Navigation(super::Navigation::Home),
            Call::Shortcut(Shortcut::Touchpad),
            Call::Native(Released),
            Call::Navigation(super::Navigation::End),
        ]
        .map(|call| (call, Confirmed(0))),
    );
    let mut messages = Fake::new(|callback: &mut Callback, now| {
        assert!(callback.route(key(0x42, true), false, now));
        for delivered in [
            Delivered::Navigation {
                key: super::Navigation::Home,
                scan_code: 0x47,
                phase: Phase::Down,
            },
            Delivered::Shortcut(Shortcut::Touchpad),
            Delivered::Reset,
            Delivered::Navigation {
                key: super::Navigation::End,
                scan_code: 0x4F,
                phase: Phase::Down,
            },
        ] {
            assert!(callback.deliver(delivered));
        }
        // The release pairs with the press; the reset already released it.
        assert!(callback.route(key(0x42, false), false, now));
        control.stop();
        Ok(true)
    });
    control.publish(ACTIVE, messages.now + Duration::from_secs(1));
    assert_eq!(hook.run_with(ADMITTED, &mut messages, slot), Ok(()));
    assert_eq!(worker.run(&mut script), CLEAN);
    script.finished();
    assert!(control.retired_cleanly());
}

/// A cancellation still performs a release and a reset, and skips the rest.
#[test]
fn a_cancellation_keeps_only_releases_and_resets() {
    let row = |phase| {
        Delivered::Row(Event {
            scan_code: 0x42,
            action: Action::DisplayBrightnessDown,
            phase,
        })
    };
    assert!(Delivered::Reset.is_cleanup());
    assert!(row(Phase::Up).is_cleanup());
    assert!(!row(Phase::Down).is_cleanup());
    assert!(!row(Phase::Repeat).is_cleanup());
    assert!(!Delivered::Shortcut(Shortcut::Touchpad).is_cleanup());
    assert!(
        !Delivered::Navigation {
            key: super::Navigation::Home,
            scan_code: 0x47,
            phase: Phase::Down,
        }
        .is_cleanup()
    );
}
