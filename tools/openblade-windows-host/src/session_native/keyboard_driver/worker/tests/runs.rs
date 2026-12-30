//! Whole runs that pin the worker's glue: how a refused or racing
//! submission, a focus or desktop change, a freeze, an unobservable target
//! and the function-row context steer the loop, the stop drain and cleanup.
use super::*;

/// The window another program brings to the front.
const OTHER_WINDOW: usize = 0x200;

fn reason(sim: &Sim) -> std::borrow::Cow<'static, str> {
    sim.failure().reason
}

fn states(sim: &Sim) -> Vec<State> {
    sim.statuses
        .borrow()
        .iter()
        .map(|(state, _)| *state)
        .collect()
}

#[test]
fn a_stop_racing_a_submission_refuses_it_and_releases_what_was_delivered() {
    let sim = Sim::new("1E+ 20+");
    sim.stop_when_drained.set(false);
    // The stop lands after D's press decided to release A and before the
    // transport's final check: the release is refused unsubmitted, so the
    // count mismatch is certain and cleanup releases the delivered A.
    sim.before_request
        .set(Some((SEND_INPUT, 1, |sim| sim.stop.set(true))));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.sent(), "1E+ 1E-");
    assert_eq!(sim.last(), (State::Off, None));
    assert!(sim.requests.borrow().contains(&"close"));
}

#[test]
fn a_stop_racing_the_next_hook_refuses_it_before_submission() {
    let sim = Sim::new("");
    // The stop lands after setup checked for one and before the second
    // hook's final check.
    sim.before_request
        .set(Some((SET_INPUT_HOOK, 1, |sim| sim.stop.set(true))));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN_PAUSE);
    assert_eq!(sim.last(), (State::Paused, Some(subscription_deferred())));
    assert_eq!(*sim.requests.borrow(), ["set"]);
    assert!(!sim.enabled.get());
}

#[test]
fn focus_moving_while_a_key_is_held_stops_without_a_release() {
    let sim = Sim::new("1E+");
    sim.stop_when_drained.set(false);
    sim.at_read
        .set(Some((2, |sim| sim.foreground.set(OTHER_WINDOW))));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    assert_eq!(reason(&sim), "ForegroundChanged");
    assert!(sim.failure().may_have_submitted);
    assert_eq!(sim.sent(), "1E+", "the other window never gets a release");
}

#[test]
fn a_stop_after_focus_moved_poisons_the_held_key_instead_of_releasing_it() {
    let sim = Sim::new("1E+");
    sim.stop_when_drained.set(false);
    // Focus moves and the stop lands together, so the loop ends on the stop
    // before it sees the new window; cleanup must not release into it.
    sim.at_read.set(Some((2, |sim| {
        sim.foreground.set(OTHER_WINDOW);
        sim.stop.set(true);
    })));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    assert_eq!(sim.sent(), "1E+");
    assert_eq!(reason(&sim), "CleanupFailed");
}

#[test]
fn a_held_key_without_priority_never_takes_the_clean_desktop_pause() {
    let sim = Sim::new("1E+");
    sim.stop_when_drained.set(false);
    sim.foreground.set(0);
    sim.leave_desktop_when_drained.set(true);
    // Managed publishes the failure and exits 0 here; its supervisor treats
    // the unrequested exit as a failure.
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.last().0, State::Failed);
    assert_eq!(reason(&sim), "InputDesktopUnavailable");
    assert_eq!(
        sim.failure().context.as_deref(),
        Some("PhysicallyReleased=False")
    );
}

#[test]
fn keys_sent_before_the_target_became_unobservable_are_not_judged() {
    let sim = Sim::new("1E+");
    sim.lose_delivery.set(true);
    sim.stop_when_drained.set(false);
    // An elevated window's input cannot be observed: the pending key is
    // dropped instead of failing as lost.
    sim.at_read.set(Some((2, |sim| sim.unobservable.set(true))));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn a_freeze_restarts_the_delivery_deadline() {
    let sim = Sim::new("1E+");
    sim.lose_delivery.set(true);
    sim.stop_when_drained.set(false);
    // Five seconds pass in one read, then the stop lands 100 ms later:
    // within the rebased deadline, so the key is not yet lost.
    sim.at_read.set(Some((2, |sim| {
        sim.now.set(sim.now.get() + 5_000 * TICKS_PER_MS);
        sim.stop_after_polls.set(Some(sim.polls.get() + 10));
    })));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn priority_waits_while_windows_still_reports_a_or_d_down() {
    let sim = Sim::new("");
    sim.stop_when_drained.set(false);
    sim.foreground.set(0);
    // Focus returns while Windows reports A down that no packet showed.
    sim.at_read.set(Some((1, |sim| {
        sim.foreground.set(WINDOW);
        sim.keys_down.borrow_mut().push(0x41);
    })));
    sim.stop_after_polls.set(Some(20));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    let states = states(&sim);
    assert_eq!(
        states[states.len() - 2],
        State::WaitingForRelease,
        "{states:?}"
    );
}

#[test]
fn a_function_key_never_released_drains_for_two_seconds_then_fails() {
    let sim = Sim::new("3B+");
    let code = run_on(&sim, "02E0", Features::BOTH);
    let elapsed = sim.now.get() / TICKS_PER_MS;
    assert_eq!(code, FAILED);
    assert!((2_000..2_100).contains(&elapsed), "{elapsed} ms");
}

#[test]
fn uncertain_a_or_d_output_during_the_drain_ends_without_a_close() {
    let sim = Sim::new("3B+");
    sim.at_stop.borrow_mut().extend(strokes("1E+ 3B-"));
    sim.fail_send.set(Some(0));
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), FAILED);
    assert_eq!(reason(&sim), "OutputSubmissionFailed");
    assert!(
        !sim.requests.borrow().contains(&"close"),
        "nothing more is written after the uncertain send"
    );
}

#[test]
fn a_held_key_at_start_is_never_hooked() {
    let sim = Sim::new("");
    sim.keys_down.borrow_mut().push(0x10);
    sim.stop_after_polls.set(Some(20));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert!(sim.requests.borrow().is_empty());
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn a_and_d_pass_through_the_stop_drain() {
    let sim = Sim::new("3B+");
    // A tap while F1 is still held at the stop belongs to the user.
    sim.at_stop.borrow_mut().extend(strokes("1E+ 1E- 3B-"));
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), CLEAN);
    assert_eq!(sim.sent(), "1E+ 1E-");
    assert_eq!(sim.last(), (State::Off, None));
}

#[test]
fn uncertain_function_row_output_never_releases_other_keys() {
    // Without focus A passes through, so the priority processor holds
    // nothing to disable; with Fn held F1 is forwarded as a key, and its
    // press or its release is uncertain.
    for (keys, failing) in [("1E+ 3B+", 1), ("1E+ 3B+ 3B-", 2)] {
        let sim = Sim::new(keys);
        sim.foreground.set(0);
        sim.fn_held.set(true);
        sim.fail_send.set(Some(failing));
        assert_eq!(run_on(&sim, "02E0", Features::BOTH), FAILED, "{keys}");
        assert_eq!(sim.sent(), keys, "the delivered A is not released blind");
    }
}

#[test]
fn a_failed_function_row_context_ends_the_loop_at_once() {
    let sim = Sim::new("1E+ 1E-");
    sim.stop_when_drained.set(false);
    sim.at_read.set(Some((3, |sim| sim.row_failed.set(true))));
    // Output stayed certain, so the worker pauses for the context to rearm.
    assert_eq!(
        run_on(&sim, "02E0", Features::BOTH),
        FUNCTION_ROW_CONTEXT_PAUSE
    );
    assert!(sim.reads.get() < 10, "{} reads", sim.reads.get());
    assert_eq!(sim.last().0, State::Paused);
}

#[test]
fn a_failed_function_row_context_before_setup_hooks_nothing() {
    let sim = Sim::new("");
    sim.row_failed.set(true);
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), FAILED);
    assert!(sim.requests.borrow().is_empty());
}

#[test]
fn the_drain_ends_when_the_function_row_device_changes() {
    let sim = Sim::new("3B+");
    sim.at_stop.borrow_mut().extend(strokes("3B-"));
    sim.on_stop
        .set(Some(|sim| sim.row_device.set(Some(Device::Rz09_0528))));
    assert_ne!(run_on(&sim, "02E0", Features::BOTH), CLEAN);
    assert_eq!(sim.last().0, State::Failed);
}

#[test]
fn a_function_row_that_is_not_ready_never_starts_a_media_action() {
    let ready = Sim::new("3B+ 3B-");
    assert_eq!(run_on(&ready, "02E0", Features::BOTH), CLEAN);
    assert_eq!(ready.row_events.borrow().len(), 2);

    let sim = Sim::new("3B+ 3B-");
    sim.at_read
        .set(Some((1, |sim| sim.row_not_ready.set(true))));
    run_on(&sim, "02E0", Features::BOTH);
    assert!(sim.row_events.borrow().is_empty());
}

#[test]
fn a_context_reporting_ready_for_another_device_is_not_ready() {
    let sim = Sim::new("3B+ 3B-");
    // The context still says ready, but for a device this worker did not
    // admit: F1 is handled as if the row were not ready.
    sim.at_read.set(Some((1, |sim| {
        sim.row_device.set(Some(Device::Rz09_0528));
    })));
    run_on(&sim, "02E0", Features::BOTH);
    assert!(sim.row_events.borrow().is_empty());

    // Before setup it holds the subscription back.
    let sim = Sim::new("");
    sim.row_device.set(Some(Device::Rz09_0528));
    sim.stop_after_polls.set(Some(20));
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), CLEAN);
    assert!(sim.requests.borrow().is_empty());
}

#[test]
fn uncertain_a_or_d_output_skips_the_function_row_drain() {
    let sim = Sim::new("3B+ 1E+ 3B-");
    sim.fail_send.set(Some(0));
    assert_eq!(run_on(&sim, "02E0", Features::BOTH), FAILED);
    assert_eq!(reason(&sim), "OutputSubmissionFailed");
    assert_eq!(
        Some(sim.reads.get()),
        sim.reads_at_failure.get(),
        "F1's release is never read"
    );
}

/// Every model with each key set its driver serves, and how many hooks that
/// set has, as managed's standby theory runs them.
fn hook_sets() -> impl Iterator<Item = (&'static str, Features, usize)> {
    let sets: Vec<_> = PROFILES
        .iter()
        .flat_map(|profile| {
            let row = device(profile).is_some();
            [Features::SNAP_TAP, Features::FUNCTION_ROW, Features::BOTH]
                .into_iter()
                .filter(move |&features| row || features == Features::SNAP_TAP)
                .map(|features| {
                    let hooks = purpose(features).unwrap().scan_codes().len();
                    (profile.product_id, features, hooks)
                })
        })
        .collect();
    assert_eq!(sets.len(), 13);
    sets.into_iter()
}

#[test]
fn an_unknown_display_keeps_the_setup_waiting_with_heartbeats() {
    for (product, features, hooks) in hook_sets() {
        let sim = Sim::new("");
        sim.display.set(None);
        // Its supervisor already sees the display on: this worker must
        // outlast its own first notification, however late.
        sim.at_sleep
            .set(Some((400, |sim| sim.display.set(Some(true)))));
        sim.before_request.set(Some((SET_INPUT_HOOK, 0, |sim| {
            assert!(sim.heartbeats.get() >= 400, "{}", sim.heartbeats.get());
        })));
        assert_eq!(run_on(&sim, product, features), CLEAN, "{product}");
        assert_eq!(states(&sim)[0], State::WaitingForRelease, "{product}");
        assert_eq!(sim.owned_records.borrow().len(), hooks, "{product}");
        assert!(sim.enabled.get(), "{product}");

        // It hooks nothing while it waits, and a stop still ends it cleanly.
        let sim = Sim::new("");
        sim.display.set(None);
        sim.at_sleep.set(Some((400, |sim| sim.stop.set(true))));
        assert_eq!(run_on(&sim, product, features), CLEAN, "{product}");
        assert!(sim.requests.borrow().is_empty(), "{product}");
        assert_eq!(sim.last(), (State::Off, None), "{product}");
    }
}

#[test]
fn an_off_display_pauses_the_setup_before_any_hook() {
    let off_at_start: fn(&Sim) = |sim| sim.display.set(Some(false));
    let off_after_unknown: fn(&Sim) = |sim| {
        sim.display.set(None);
        sim.at_sleep
            .set(Some((3, |sim| sim.display.set(Some(false)))));
    };
    for (product, features, _) in hook_sets() {
        for prepare in [off_at_start, off_after_unknown] {
            let sim = Sim::new("");
            prepare(&sim);
            assert_eq!(run_on(&sim, product, features), CLEAN_PAUSE, "{product}");
            assert_eq!(sim.last(), (State::Paused, Some(subscription_deferred())));
            assert!(sim.requests.borrow().is_empty(), "{product}");
        }
    }
}

#[test]
fn a_display_turning_off_refuses_the_next_hook_and_the_enable() {
    // After every earlier check and before the transport's final one: the
    // second hook, then the enable.
    for (product, features, hooks) in hook_sets() {
        for (request, index, set) in [(SET_INPUT_HOOK, 1, 1), (ENABLE_INPUT_HOOK, 0, hooks)] {
            let sim = Sim::new("");
            sim.before_request
                .set(Some((request, index, |sim| sim.display.set(Some(false)))));
            assert_eq!(run_on(&sim, product, features), CLEAN_PAUSE, "{product}");
            assert_eq!(sim.last(), (State::Paused, Some(subscription_deferred())));
            assert_eq!(*sim.requests.borrow(), vec!["set"; set], "{product}");
            assert!(!sim.enabled.get(), "{product}");
        }
    }
}

#[test]
fn a_display_turning_off_during_the_first_record_defers_the_rest_of_the_setup() {
    for (product, features, _) in hook_sets() {
        let sim = Sim::new("");
        // Standby during the record's flush, which takes four seconds.
        sim.on_record.set(Some(|sim| {
            sim.display.set(Some(false));
            sim.now.set(sim.now.get() + 4_000 * TICKS_PER_MS);
        }));
        assert_eq!(run_on(&sim, product, features), CLEAN_PAUSE, "{product}");
        assert_eq!(sim.last(), (State::Paused, Some(subscription_deferred())));
        // The set hook is recorded for the supervisor's cleanup, and the
        // setup stops before the next hook's admission.
        assert_eq!(*sim.owned_records.borrow(), [1], "{product}");
        assert_eq!(*sim.requests.borrow(), ["set"], "{product}");
        assert_eq!(sim.admissions.get(), 3, "{product}");
    }
}

#[test]
fn a_failed_ownership_record_ends_the_setup_with_its_window_closed() {
    let sim = Sim::new("");
    sim.record_fails.set(true);
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    assert_eq!(*sim.requests.borrow(), ["set"]);
    assert!(!sim.enabled.get());
    assert!(!sim.window_open.get());
    assert!(sim.failure().may_have_submitted);
}

#[test]
fn a_display_that_turns_off_never_ends_a_working_subscription() {
    let sim = Sim::new("1E+ 20+ 20- 1E-");
    sim.at_read
        .set(Some((2, |sim| sim.display.set(Some(false)))));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), CLEAN);
    assert_eq!(sim.sent(), "1E+ 1E- 20+ 20- 1E+ 1E-");
    assert!(!states(&sim).contains(&State::Paused));

    for (product, features, hooks) in hook_sets() {
        // A key the set hooks, still to be read when the display goes off.
        let key = if features == Features::FUNCTION_ROW {
            "3B+ 3B-"
        } else {
            "1E+ 1E-"
        };
        let sim = Sim::new(key);
        sim.at_read
            .set(Some((1, |sim| sim.display.set(Some(false)))));
        assert_eq!(run_on(&sim, product, features), CLEAN, "{product}");
        assert!(sim.packets.borrow().is_empty(), "{product}");
        assert_eq!(sim.owned_records.borrow().len(), hooks, "{product}");
        assert!(!states(&sim).contains(&State::Paused), "{product}");
    }
}

#[test]
fn a_refused_display_registration_opens_nothing() {
    let sim = Sim::new("");
    sim.display_error.set(Some(5));
    assert_eq!(run_on(&sim, "02C6", Features::SNAP_TAP), FAILED);
    let failure = sim.failure();
    assert_eq!(failure.stage, "SessionDisplay");
    assert_eq!(failure.native_error_code, Some(5));
    assert_eq!(sim.admissions.get(), 0);
}
