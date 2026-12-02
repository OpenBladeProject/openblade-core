//! The Fan Stop safety sampler's bounded-age decisions and the pure
//! admission conditions around it.
//!
//! The expectations are managed's: `FanStopServiceSafetySamplerTests`,
//! `FanStopOwnedPowerMonitorTests`, `FanStopPowerTransitionPolicyTests` and
//! `So6120ServiceAdmissionPolicyTests` in `OpenBlade.Service.Tests`, driven
//! here with explicit timestamps instead of a worker and a fake clock. No
//! real sensor, session, power or process supplier runs.
#![cfg(feature = "fan-stop")]

use openblade_domain::fan_stop::eligibility::power;
use openblade_domain::fan_stop::sampler::{
    self, Cycle, CycleObservation, MAXIMUM_SAMPLE_AGE, OwnedPowerMonitor, OwnedStopStep,
    POLL_INTERVAL, PowerHooks, PowerTransition, Reading, SafetySampler, SessionMetadata,
    VolatileAdmission, VolatileMetadata, detail,
};
use openblade_domain::fan_stop::thermal::Rule;
use openblade_domain::fan_stop::{EndReason, FanStopSettings, TICKS_PER_SECOND, end_mode};
use std::cell::Cell;

const MS: i64 = TICKS_PER_SECOND / 1000;

/// The managed tests' `Custom` settings.
fn custom() -> FanStopSettings {
    FanStopSettings {
        end_mode: end_mode::CUSTOM,
        cpu_limit_celsius: 55,
        gpu_limit_celsius: 55,
        cpu_immediate_cutoff_celsius: 80,
        gpu_immediate_cutoff_celsius: 80,
        seconds_above_limit: 5,
        ..FanStopSettings::default()
    }
}

fn admitted() -> VolatileAdmission {
    VolatileAdmission {
        admitted: true,
        failure: EndReason::SafetyCondition,
        detail: None,
    }
}

fn cool(cpu: i32) -> Reading {
    Reading {
        cpu: Some(cpu),
        gpu: None,
        gpu_inactive: true,
        gpu_powered_down: true,
    }
}

/// One cycle started at `started` whose reads took `duration`.
fn run(sampler: &mut SafetySampler, started: i64, duration: i64, reading: Reading) -> Cycle {
    let cycle = sampler
        .begin_cycle(started)
        .expect("a running sampler starts a cycle");
    sampler.complete(
        cycle,
        CycleObservation {
            admission: admitted(),
            temperature_started: started,
            reading,
            completed: started + duration,
            deadline_canceled: false,
        },
    );
    cycle
}

fn sampler() -> SafetySampler {
    SafetySampler::new(custom()).unwrap()
}

#[test]
fn no_completed_cycle_is_ever_a_proof() {
    let mut sampler = sampler();
    assert_eq!(sampler.current().revision, 0);
    assert_eq!(
        sampler.current().detail.as_deref(),
        Some(detail::NONE_COMPLETED)
    );
    let fresh = sampler.read_fresh(0);
    assert!(!fresh.admitted);
    assert_eq!(fresh.end_reason, EndReason::SafetyCondition);
    assert_eq!(fresh.detail.as_deref(), Some(detail::PROOF_EXPIRED));
    assert_eq!(sampler.begin_cycle(0), None);
}

/// `ValidLongReadsCannotExtendThePreviousProofThroughItsRealExpiry` and
/// `ExpiredCommandProofCannotBeRevivedByAnInFlightObservation`: a proof's
/// age runs from its cycle's start, admits exactly the bound, and expires
/// one tick later for good.
#[test]
fn a_proof_is_fresh_through_its_bound_and_expires_for_good_one_tick_later() {
    let mut sampler = sampler();
    run(&mut sampler, 0, 1200 * MS, cool(50));
    assert!(sampler.current().admitted);
    assert_eq!(sampler.current().revision, 1);
    let fresh = sampler.read_fresh(MAXIMUM_SAMPLE_AGE);
    assert!(fresh.admitted);
    assert_eq!(fresh.end_reason, EndReason::None);
    // A pending replacement read grants no additional authority.
    let pending = sampler.begin_cycle(1200 * MS).unwrap();
    let expired = sampler.read_fresh(MAXIMUM_SAMPLE_AGE + 1);
    assert!(!expired.admitted);
    assert_eq!(expired.end_reason, EndReason::SafetyCondition);
    assert_eq!(expired.detail.as_deref(), Some(detail::PROOF_EXPIRED));
    sampler.complete(
        pending,
        CycleObservation {
            admission: admitted(),
            temperature_started: 1200 * MS,
            reading: cool(40),
            completed: 1300 * MS,
            deadline_canceled: false,
        },
    );
    assert_eq!(sampler.read_fresh(1300 * MS), expired);
    assert_eq!(sampler.begin_cycle(1300 * MS), None);
    assert_eq!(sampler.next_delay(pending, 1300 * MS), None);
}

#[test]
fn a_proof_from_the_future_is_not_fresh() {
    let mut sampler = sampler();
    run(&mut sampler, 10 * MS, 10 * MS, cool(50));
    assert_eq!(
        sampler.read_fresh(10 * MS - 1).end_reason,
        EndReason::SafetyCondition
    );
}

/// `AcquisitionDeadlineUsesInjectedTimeInsteadOfElapsedWallTime`: a cycle
/// whose whole duration exceeds the bound, runs backwards or was canceled
/// is a safety condition, whatever it read.
#[test]
fn a_cycle_outside_its_bound_is_a_safety_condition() {
    let mut within = sampler();
    run(&mut within, 0, MAXIMUM_SAMPLE_AGE, cool(50));
    assert!(within.current().admitted);

    let mut late = sampler();
    run(&mut late, 0, MAXIMUM_SAMPLE_AGE + 1, cool(50));
    assert!(!late.current().admitted);
    assert_eq!(late.current().end_reason, EndReason::SafetyCondition);
    assert_eq!(late.current().thermal_decision, None);

    let mut backwards = sampler();
    run(&mut backwards, 10, -1, cool(50));
    assert_eq!(backwards.current().end_reason, EndReason::SafetyCondition);

    // The whole cycle is bounded on its own, even when the temperature read
    // inside it was quick enough for the thermal policy.
    for (started, temperature_started, completed) in [
        (0, MAXIMUM_SAMPLE_AGE, MAXIMUM_SAMPLE_AGE + 1),
        (10 * MS, 5 * MS, 9 * MS),
    ] {
        let mut sampler = sampler();
        let cycle = sampler.begin_cycle(started).unwrap();
        sampler.complete(
            cycle,
            CycleObservation {
                admission: admitted(),
                temperature_started,
                reading: cool(50),
                completed,
                deadline_canceled: false,
            },
        );
        assert_eq!(
            sampler.current().end_reason,
            EndReason::SafetyCondition,
            "{started} {completed}"
        );
        assert!(!sampler.current().admitted);
    }

    let mut canceled = sampler();
    let cycle = canceled.begin_cycle(0).unwrap();
    canceled.complete(
        cycle,
        CycleObservation {
            admission: admitted(),
            temperature_started: 0,
            reading: cool(50),
            completed: 1,
            deadline_canceled: true,
        },
    );
    assert!(canceled.current().canceled);
    assert_eq!(canceled.current().end_reason, EndReason::SafetyCondition);
}

/// The thermal age passed to the policy is the temperature read's own.
#[test]
fn the_thermal_read_is_aged_from_its_own_start() {
    let mut sampler = sampler();
    let cycle = sampler.begin_cycle(0).unwrap();
    sampler.complete(
        cycle,
        CycleObservation {
            admission: admitted(),
            temperature_started: 500 * MS,
            reading: cool(50),
            completed: 1500 * MS,
            deadline_canceled: false,
        },
    );
    assert_eq!(sampler.current().sample_age, 1000 * MS);
    assert_eq!(sampler.current().admission_started, 0);
    assert!(sampler.current().admitted);
}

/// `EntryCutoffRefusalIsLatchedBeforeAnyOwnedWindowExists`.
#[test]
fn an_entry_cutoff_is_a_latched_thermal_end_with_its_decision() {
    let mut sampler = sampler();
    run(&mut sampler, 0, 10 * MS, cool(81));
    let refused = sampler.current().clone();
    assert!(!refused.owned && !refused.admitted);
    assert_eq!(refused.end_reason, EndReason::ThermalThreshold);
    assert_eq!(
        refused.thermal_decision.map(|decision| decision.rule),
        Some(Rule::ImmediateCutoff)
    );
    sampler.begin_owned_stop();
    assert_eq!(sampler.begin_cycle(20 * MS), None);
    assert_eq!(sampler.read_fresh(20 * MS), refused);
}

#[test]
fn an_unreadable_entry_sample_is_a_safety_condition_without_a_decision() {
    let mut sampler = sampler();
    run(
        &mut sampler,
        0,
        10 * MS,
        Reading {
            cpu: None,
            ..cool(0)
        },
    );
    assert_eq!(sampler.current().end_reason, EndReason::SafetyCondition);
    assert_eq!(sampler.current().thermal_decision, None);
}

/// `FirstOwnedSampleFailureReturnsAFalseProofForGuardedAutoRatherThanThrowing`.
#[test]
fn an_owned_sample_ends_with_the_policy_reason() {
    for (reading, reason) in [
        (cool(81), EndReason::ThermalThreshold),
        (
            Reading {
                cpu: None,
                ..cool(0)
            },
            EndReason::SafetyCondition,
        ),
    ] {
        let mut sampler = sampler();
        run(&mut sampler, 0, 10 * MS, cool(50));
        sampler.begin_owned_stop();
        assert!(sampler.owned());
        run(&mut sampler, POLL_INTERVAL, 10 * MS, reading);
        let ended = sampler.read_fresh(POLL_INTERVAL + 10 * MS);
        assert!(ended.owned && !ended.admitted);
        assert_eq!(ended.end_reason, reason);
    }
}

#[test]
fn an_in_flight_entry_cycle_stays_an_entry_sample_after_the_handoff() {
    let mut sampler = sampler();
    let cycle = sampler.begin_cycle(0).unwrap();
    sampler.begin_owned_stop();
    sampler.complete(
        cycle,
        CycleObservation {
            admission: admitted(),
            temperature_started: 0,
            reading: cool(50),
            completed: 10 * MS,
            deadline_canceled: false,
        },
    );
    assert!(!sampler.current().owned);
    assert!(sampler.begin_cycle(POLL_INTERVAL).unwrap().for_owned_stop);
}

/// `VolatileSessionFailureIsLatchedIndependentlyOfNativeOwner`.
#[test]
fn a_volatile_refusal_ends_with_its_own_reason_and_detail() {
    let mut sampler = sampler();
    run(&mut sampler, 0, 10 * MS, cool(50));
    sampler.begin_owned_stop();
    let cycle = sampler.begin_cycle(POLL_INTERVAL).unwrap();
    sampler.complete(
        cycle,
        CycleObservation {
            admission: VolatileAdmission {
                admitted: false,
                failure: EndReason::SessionChanged,
                detail: Some("Bound console session changed".into()),
            },
            temperature_started: POLL_INTERVAL,
            reading: Reading::default(),
            completed: POLL_INTERVAL + MS,
            deadline_canceled: false,
        },
    );
    let ended = sampler.read_fresh(POLL_INTERVAL + MS);
    assert_eq!(ended.end_reason, EndReason::SessionChanged);
    assert_eq!(
        ended.detail.as_deref(),
        Some("Bound console session changed")
    );
    assert_eq!(ended.revision, 2);
}

/// `DefaultCadenceKeepsProofFreshAcrossNonzeroAcquisitionTime`: cycles run
/// start to start, and an overdue cycle runs at once.
#[test]
fn cycles_keep_their_start_to_start_cadence() {
    let mut sampler = sampler();
    let cycle = run(&mut sampler, 0, 300 * MS, cool(50));
    assert_eq!(sampler.next_delay(cycle, 300 * MS), Some(700 * MS));
    assert_eq!(sampler.next_delay(cycle, POLL_INTERVAL), Some(0));
    assert_eq!(sampler.next_delay(cycle, 1500 * MS), Some(0));
    let mut proof = sampler.read_fresh(300 * MS);
    for second in 1..10 {
        run(&mut sampler, second * POLL_INTERVAL, 300 * MS, cool(50));
        proof = sampler.read_fresh(second * POLL_INTERVAL + MAXIMUM_SAMPLE_AGE);
        assert!(proof.admitted, "{second}");
    }
    assert_eq!(proof.revision, 10);
}

#[test]
fn a_failed_cycle_ends_stop_unless_the_sampler_is_stopping() {
    let mut failed = sampler();
    run(&mut failed, 0, 10 * MS, cool(50));
    failed.fail_cycle("IOException");
    assert_eq!(failed.current().end_reason, EndReason::SafetyCondition);
    assert_eq!(
        failed.current().detail.as_deref(),
        Some("Safety observation failed (IOException).")
    );

    let mut stopping = sampler();
    run(&mut stopping, 0, 10 * MS, cool(50));
    stopping.dispose();
    stopping.fail_cycle("OperationCanceledException");
    assert_eq!(stopping.current().end_reason, EndReason::None);
    assert_eq!(stopping.begin_cycle(20 * MS), None);
    // A disposed sampler's proof is never fresh, however recent.
    let read = stopping.read_fresh(20 * MS);
    assert_eq!(read.end_reason, EndReason::SafetyCondition);
    assert_eq!(read.detail.as_deref(), Some(detail::PROOF_EXPIRED));
}

#[test]
fn the_first_end_wins_and_a_disposed_sampler_never_owns_stop() {
    let mut sampler = sampler();
    sampler.end(EndReason::CallerRequest, "Stop requested.");
    sampler.end(EndReason::PowerChanged, detail::POWER_ENDED);
    assert_eq!(sampler.current().end_reason, EndReason::CallerRequest);
    assert_eq!(sampler.current().detail.as_deref(), Some("Stop requested."));

    let mut disposed = SafetySampler::new(custom()).unwrap();
    disposed.dispose();
    disposed.begin_owned_stop();
    assert!(!disposed.owned());
    assert!(
        SafetySampler::new(FanStopSettings {
            end_mode: 7,
            ..custom()
        })
        .is_none()
    );
}

// -------------------------------------------------------------- admission

const CONSOLE: u32 = 3;
const SERVICE: i32 = 4242;

fn session() -> SessionMetadata {
    SessionMetadata {
        interactive: false,
        process_session: 0,
        console_session: CONSOLE,
        ac_line_status: 1,
    }
}

fn metadata(writers: &[i32]) -> VolatileMetadata<'_> {
    VolatileMetadata {
        started: 0,
        completed: 0,
        session: session(),
        controller_count: 0,
        service_running: true,
        writer_pids: writers,
    }
}

#[test]
fn volatile_admission_needs_every_condition_and_checks_the_service_last() {
    let writers = [SERVICE];
    let checked = &Cell::new(0);
    let original = |result: bool| {
        move || {
            checked.set(checked.get() + 1);
            result
        }
    };
    let admit = |now, metadata: &VolatileMetadata<'_>| {
        sampler::volatile_admission(now, metadata, CONSOLE, SERVICE, original(true))
    };
    assert!(admit(MAXIMUM_SAMPLE_AGE, &metadata(&writers)).admitted);
    assert_eq!(checked.get(), 1);
    assert_eq!(admit(MAXIMUM_SAMPLE_AGE, &metadata(&writers)).detail, None);

    let other = [SERVICE, 7];
    let none: [i32; 0] = [];
    let refusals: Vec<(i64, VolatileMetadata<'_>)> = vec![
        (MAXIMUM_SAMPLE_AGE + 1, metadata(&writers)),
        (-1, metadata(&writers)),
        (
            0,
            VolatileMetadata {
                completed: -1,
                ..metadata(&writers)
            },
        ),
        (
            0,
            VolatileMetadata {
                session: SessionMetadata {
                    ac_line_status: 255,
                    ..session()
                },
                ..metadata(&writers)
            },
        ),
        (
            0,
            VolatileMetadata {
                controller_count: 1,
                ..metadata(&writers)
            },
        ),
        (
            0,
            VolatileMetadata {
                service_running: false,
                ..metadata(&writers)
            },
        ),
        (0, metadata(&other)),
        (0, metadata(&none)),
    ];
    let before = checked.get();
    for (now, metadata) in &refusals {
        let refused = admit(*now, metadata);
        assert!(!refused.admitted, "{metadata:?}");
        assert_eq!(refused.failure, EndReason::SafetyCondition);
        assert_eq!(refused.detail.as_deref(), Some("stage=Volatile"));
    }
    assert_eq!(
        checked.get(),
        before,
        "the process identity check runs only when all else holds"
    );
    let replaced =
        sampler::volatile_admission(0, &metadata(&writers), CONSOLE, SERVICE, original(false));
    assert!(!replaced.admitted);
    assert_eq!(replaced.failure, EndReason::SafetyCondition);

    for changed in [
        SessionMetadata {
            console_session: CONSOLE + 1,
            ..session()
        },
        SessionMetadata {
            console_session: 0,
            ..session()
        },
        SessionMetadata {
            interactive: true,
            ..session()
        },
        SessionMetadata {
            process_session: 1,
            ..session()
        },
    ] {
        let refused = admit(
            0,
            &VolatileMetadata {
                session: changed,
                ..metadata(&writers)
            },
        );
        assert!(!refused.admitted);
        assert_eq!(refused.failure, EndReason::SessionChanged, "{changed:?}");
    }
    let unknown = SessionMetadata {
        console_session: u32::MAX,
        ..session()
    };
    assert!(!unknown.active(u32::MAX));
    assert!(
        SessionMetadata {
            ac_line_status: 0,
            ..session()
        }
        .admitted(CONSOLE)
    );
}

/// `CompletedRelativeWattageStatesRetainTheirTypedPowerMeaning` and
/// `CompleteUnknownPowerReplyLosesStopScopeWithoutInventingNativeAmbiguity`,
/// over every `AdapterPowerState`.
#[test]
fn adapter_states_classify_to_their_typed_power_source() {
    let expected = [
        (0, power::EXTERNAL_UNKNOWN),
        (1, power::USB_C),
        (2, power::PLUGGED_IN),
        (3, power::PLUGGED_IN),
        (4, power::USB_C),
        (5, power::USB_C),
        (6, power::USB_C),
        (7, power::USB_C),
        (8, power::USB_C),
        (9, power::BATTERY),
        (10, power::EXTERNAL_UNKNOWN),
        (11, power::PLUGGED_IN),
        (12, power::USB_C),
        (99, power::EXTERNAL_UNKNOWN),
        (-1, power::EXTERNAL_UNKNOWN),
    ];
    for (state, source) in expected {
        assert_eq!(sampler::classify(state), source, "{state}");
    }
    assert_eq!(
        sampler::transition(power::USB_C, sampler::classify(0)),
        PowerTransition::Automatic
    );
}

/// `OnlyLowerPowerCanRetainOwnedStopAfterReadback`.
#[test]
fn only_lower_power_can_retain_an_owned_stop_after_readback() {
    use PowerTransition::{Automatic, Continue, VerifyOwnedStop};
    let (plugged, usb, battery, unknown) = (
        power::PLUGGED_IN,
        power::USB_C,
        power::BATTERY,
        power::EXTERNAL_UNKNOWN,
    );
    for (previous, current, expected) in [
        (plugged, plugged, Continue),
        (usb, usb, Continue),
        (battery, battery, Continue),
        (plugged, usb, VerifyOwnedStop),
        (plugged, battery, VerifyOwnedStop),
        (usb, battery, VerifyOwnedStop),
        (battery, usb, Automatic),
        (battery, plugged, Automatic),
        (usb, plugged, Automatic),
        (unknown, battery, Automatic),
        (usb, unknown, Automatic),
        (99, usb, Automatic),
        (unknown, unknown, Automatic),
    ] {
        assert_eq!(
            sampler::transition(previous, current),
            expected,
            "{previous} -> {current}"
        );
    }
}

/// The entry power gate keeps managed's USB-C-only scope.
///
/// This pins parity, not a firmware contract: the attended trials and the
/// caller-loss validation in `docs/so6120-fan-stop-crash-recovery.md` cover
/// exact RZ09-0581 at USB-C Balanced only, and managed's `EnterCore` and
/// `FanStopController` describe the selector and adapter as experiment
/// scope. No reviewed source makes the Stop or Auto commands depend on the
/// adapter. Widening the gate needs attended validation and an owner
/// decision.
#[test]
fn stop_entry_is_scoped_to_a_resolved_usb_c_source() {
    for (source, admitted) in [
        (power::USB_C, true),
        (power::PLUGGED_IN, false),
        (power::BATTERY, false),
        (power::EXTERNAL_UNKNOWN, false),
    ] {
        assert_eq!(sampler::entry_power_admitted(source), admitted, "{source}");
    }
    let session = session();
    assert!(sampler::cached_entry_admitted(
        &session,
        CONSOLE,
        false,
        true,
        true,
        power::USB_C
    ));
    for (session, unresolved, fresh, safe, source) in [
        (
            SessionMetadata {
                ac_line_status: 0,
                ..session
            },
            false,
            true,
            true,
            power::USB_C,
        ),
        (
            SessionMetadata {
                console_session: CONSOLE + 1,
                ..session
            },
            false,
            true,
            true,
            power::USB_C,
        ),
        (session, true, true, true, power::USB_C),
        (session, false, false, true, power::USB_C),
        (session, false, true, false, power::USB_C),
        (session, false, true, true, power::PLUGGED_IN),
        (session, false, true, true, power::BATTERY),
    ] {
        assert!(!sampler::cached_entry_admitted(
            &session, CONSOLE, unresolved, fresh, safe, source
        ));
    }
}

#[test]
fn a_typed_power_read_is_reused_only_while_fresh_and_on_ac() {
    let bound = sampler::POWER_OBSERVATION_AGE;
    assert!(sampler::power_observation_fresh(bound, Some(0)));
    assert!(!sampler::power_observation_fresh(bound + 1, Some(0)));
    assert!(!sampler::power_observation_fresh(0, Some(1)));
    assert!(!sampler::power_observation_fresh(0, None));
    assert!(!sampler::entry_needs_power_read(true, 1));
    assert!(sampler::entry_needs_power_read(false, 1));
    assert!(sampler::entry_needs_power_read(true, 0));
    assert!(sampler::entry_needs_power_read(true, 255));
}

#[test]
fn continuation_needs_an_owned_proof_and_ends_on_power_loss() {
    let owned = || {
        let mut sampler = sampler();
        run(&mut sampler, 0, 10 * MS, cool(50));
        sampler.begin_owned_stop();
        run(&mut sampler, POLL_INTERVAL, 10 * MS, cool(50));
        sampler
    };
    let now = POLL_INTERVAL + 10 * MS;
    for source in [power::USB_C, power::BATTERY] {
        let mut sampler = owned();
        assert!(sampler::continue_stop_admitted(
            &mut sampler,
            now,
            false,
            source
        ));
        assert_eq!(sampler.current().end_reason, EndReason::None);
    }
    for (unresolved, source) in [
        (true, power::USB_C),
        (false, power::PLUGGED_IN),
        (false, power::EXTERNAL_UNKNOWN),
    ] {
        let mut sampler = owned();
        assert!(!sampler::continue_stop_admitted(
            &mut sampler,
            now,
            unresolved,
            source
        ));
        assert_eq!(sampler.current().end_reason, EndReason::PowerChanged);
        assert_eq!(
            sampler.current().detail.as_deref(),
            Some(detail::POWER_ENDED)
        );
    }
    // An entry proof is not a continuation proof, and refusing it does not
    // end the sampler.
    let mut entry = sampler();
    run(&mut entry, 0, 10 * MS, cool(50));
    assert!(!sampler::continue_stop_admitted(
        &mut entry,
        10 * MS,
        false,
        power::USB_C
    ));
    assert_eq!(entry.current().end_reason, EndReason::None);
    // An expired owned proof ends as a safety condition, never PowerChanged.
    let mut expired = owned();
    assert!(!sampler::continue_stop_admitted(
        &mut expired,
        POLL_INTERVAL + MAXIMUM_SAMPLE_AGE + 1,
        false,
        power::PLUGGED_IN
    ));
    assert_eq!(expired.current().end_reason, EndReason::SafetyCondition);
}

// ------------------------------------------------------- power monitor

#[derive(Clone, Copy, Debug, PartialEq)]
struct ReadFailed;

struct Hooks<R: FnMut(usize) -> Result<i32, ReadFailed>> {
    read: R,
    reads: usize,
    verifications: usize,
    verified: Result<bool, ReadFailed>,
    safe_after_reads: Option<usize>,
}

fn hooks<R: FnMut(usize) -> Result<i32, ReadFailed>>(read: R) -> Hooks<R> {
    Hooks {
        read,
        reads: 0,
        verifications: 0,
        verified: Ok(true),
        safe_after_reads: None,
    }
}

impl<R: FnMut(usize) -> Result<i32, ReadFailed>> PowerHooks for Hooks<R> {
    type Error = ReadFailed;
    fn continuation(&mut self) -> bool {
        self.safe_after_reads.is_none_or(|limit| self.reads < limit)
    }
    fn read_power(&mut self) -> Result<i32, ReadFailed> {
        self.reads += 1;
        (self.read)(self.reads)
    }
    fn verify_owned_stopped(&mut self) -> Result<bool, ReadFailed> {
        self.verifications += 1;
        self.verified
    }
}

/// `AdapterUpgradeOrUnknownAtEitherPublicationBoundaryRequiresAuto`.
#[test]
fn an_adapter_upgrade_or_unknown_source_requires_auto() {
    for next in [power::PLUGGED_IN, power::EXTERNAL_UNKNOWN] {
        for coast in [true, false] {
            let mut monitor = OwnedPowerMonitor::new(power::USB_C);
            let mut hooks = hooks(|_| Ok(next));
            let refreshed = if coast {
                monitor.before_coast_observation(&mut hooks)
            } else {
                monitor.before_held_stop(&mut hooks)
            };
            assert_eq!(refreshed, Ok(false));
            assert_eq!(monitor.end_reason(), EndReason::PowerChanged);
            assert_eq!(monitor.before_held_stop(&mut hooks), Ok(false));
            assert_eq!((hooks.reads, hooks.verifications), (1, 0));
        }
    }
}

/// `LowerPowerCoastUsesTheUpcomingMandatoryObservationWithoutAnExtraRead`.
#[test]
fn a_lower_source_before_a_coast_observation_needs_no_extra_read() {
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut hooks = hooks(|_| Ok(power::BATTERY));
    assert_eq!(monitor.before_coast_observation(&mut hooks), Ok(true));
    assert_eq!(monitor.current(), power::BATTERY);
    assert_eq!((hooks.reads, hooks.verifications), (1, 0));
}

/// `LowerPowerBeforeHeldStopRequiresOwnershipProofThenAStablePowerRead`.
#[test]
fn a_lower_source_before_a_held_stop_needs_readback_then_a_stable_read() {
    for (after, held) in [
        (power::BATTERY, true),
        (power::USB_C, false),
        (power::PLUGGED_IN, false),
        (power::EXTERNAL_UNKNOWN, false),
    ] {
        let mut monitor = OwnedPowerMonitor::new(power::USB_C);
        let mut hooks = hooks(move |read| Ok(if read == 1 { power::BATTERY } else { after }));
        assert_eq!(monitor.before_held_stop(&mut hooks), Ok(held), "{after}");
        assert_eq!((hooks.reads, hooks.verifications), (2, 1));
        if !held {
            assert_eq!(monitor.end_reason(), EndReason::PowerChanged);
        }
    }
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut unverified = hooks(|_| Ok(power::BATTERY));
    unverified.verified = Ok(false);
    assert_eq!(monitor.before_held_stop(&mut unverified), Ok(false));
    assert_eq!((unverified.reads, unverified.verifications), (1, 1));
    assert_eq!(monitor.end_reason(), EndReason::None);
    assert_eq!(monitor.before_held_stop(&mut unverified), Ok(false));
    assert_eq!(unverified.reads, 1);
}

/// Managed `Program`: a verification read that is not `Confirmed` throws
/// into the catch, which needs read-only reconciliation, never Auto. Only a
/// confirmed read that no longer shows Stop returns the fans to Auto.
#[test]
fn a_failed_ownership_verification_requires_recovery_without_auto() {
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut failed = hooks(|_| Ok(power::BATTERY));
    failed.verified = Err(ReadFailed);
    let refreshed = monitor.before_held_stop(&mut failed);
    assert_eq!(refreshed, Err(ReadFailed));
    assert_eq!(
        OwnedStopStep::from(refreshed),
        OwnedStopStep::RecoveryRequired(ReadFailed)
    );
    assert_eq!((failed.reads, failed.verifications), (1, 1));
    assert_eq!(monitor.end_reason(), EndReason::None);
    // The monitor has ended: nothing is read or verified again.
    assert_eq!(monitor.before_held_stop(&mut failed), Ok(false));
    assert_eq!((failed.reads, failed.verifications), (1, 1));

    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut moved = hooks(|_| Ok(power::BATTERY));
    moved.verified = Ok(false);
    assert_eq!(
        OwnedStopStep::from(monitor.before_held_stop(&mut moved)),
        OwnedStopStep::ReturnToAutomatic
    );
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut held = hooks(|_| Ok(power::BATTERY));
    assert_eq!(
        OwnedStopStep::<ReadFailed>::from(monitor.before_held_stop(&mut held)),
        OwnedStopStep::Hold
    );
}

/// `PowerQueryFailureIsNotRetriedOrConvertedIntoCleanupAuthority`.
#[test]
fn a_failed_power_read_is_never_retried() {
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut hooks = hooks(|_| Err(ReadFailed));
    assert_eq!(
        monitor.before_coast_observation(&mut hooks),
        Err(ReadFailed)
    );
    assert_eq!(monitor.before_held_stop(&mut hooks), Ok(false));
    assert_eq!(hooks.reads, 1);
}

/// `ThermalOrSessionLossDuringPowerReadPreventsOwnershipReadAndPublication`.
#[test]
fn a_safety_loss_during_the_power_read_prevents_verification() {
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    let mut hooks = hooks(|_| Ok(power::BATTERY));
    hooks.safe_after_reads = Some(1);
    assert_eq!(monitor.before_held_stop(&mut hooks), Ok(false));
    assert_eq!(hooks.verifications, 0);
    let mut unsafe_before = hooks_at_zero();
    let mut monitor = OwnedPowerMonitor::new(power::USB_C);
    assert_eq!(monitor.before_held_stop(&mut unsafe_before), Ok(false));
    assert_eq!(unsafe_before.reads, 0);
}

fn hooks_at_zero() -> Hooks<impl FnMut(usize) -> Result<i32, ReadFailed>> {
    let mut hooks = hooks(|_| Ok(power::USB_C));
    hooks.safe_after_reads = Some(0);
    hooks
}
