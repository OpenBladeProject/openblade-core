//! The GPU half of a performance step over a scripted driver: what each
//! decision writes, and how a failed or uncertain submission is judged
//! read-only and never replayed, and how the lane bounds each call by its
//! request and fences the thermal writers while a call is outstanding.
use super::super::gpu_clock_offsets::{Activity, RZ09_0581, fake::Fake};
use super::*;
use serde_json::json;

/// The replies of a performance step, as the table words them.
fn indeterminate(detail: &str) -> String {
    Subject::Performance.indeterminate(detail)
}

fn not_applied(detail: &str) -> String {
    Subject::Performance.not_applied(detail)
}

/// `resolve` for the performance step's replies.
fn resolve<N: Nvml>(
    management: &mut Management<N>,
    tuning: Tuning,
    detail: &str,
    unchanged: impl FnOnce(Option<&Capabilities>, State) -> bool,
) -> Completed {
    super::resolve(management, tuning, Subject::Performance, detail, unchanged)
}

fn tuning(enabled: bool, core: i32, memory: i32) -> Tuning {
    Tuning {
        enabled,
        offsets: GpuClockOffsets {
            core_megahertz: core,
            memory_megahertz: memory,
        },
    }
}

fn inactive() -> Activity {
    Box::new(|| Some(false))
}

fn management(fake: &Fake) -> Management<Fake> {
    Management::new(fake.clone(), inactive(), RZ09_0581)
}

/// A submission whose core write applies and fails, with a restore that
/// fails too: uncertain, as `gpu_clock_offsets_tests::Rig::uncertain`.
fn fail_mid_pair(fake: &Fake) {
    fake.with(|d| {
        d.sets_fail = true;
        d.storing_failures = 1;
    });
}

#[test]
fn tuning_parses_the_saved_form_and_refuses_null_offsets() {
    assert_eq!(
        Tuning::parse(
            &json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}})
        ),
        Some(tuning(true, 125, 500))
    );
    assert_eq!(
        Tuning::parse(
            &json!({"enabled":false,"offsets":{"coreMegahertz":125,"memoryMegahertz":500},"effectiveOffsets":{"coreMegahertz":0,"memoryMegahertz":0}})
        ),
        Some(tuning(false, 125, 500))
    );
    assert_eq!(Tuning::parse(&json!({"enabled":true,"offsets":null})), None);
    assert_eq!(
        tuning(false, 125, 500).effective(),
        GpuClockOffsets::default()
    );
}

#[test]
fn no_tuning_relinquishes_and_writes_nothing() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    assert_eq!(
        prepare(&mut m, None, false, None, Subject::Performance),
        Prepared::Proceed(Half::Relinquished)
    );
    assert_eq!(m.state(), State::Relinquished);
    assert_eq!((fake.sets(), fake.inits()), (0, 0));
}

#[test]
fn a_paired_write_is_preflighted_before_any_firmware_write_and_submitted_after() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        prepare(&mut m, Some(wanted), false, None, Subject::Performance),
        Prepared::Proceed(Half::Paired(wanted))
    );
    // The one support probe and the preflight queried, and wrote nothing.
    assert_eq!((fake.sets(), fake.inits(), fake.queries()), (0, 2, 4));
    assert_eq!(
        complete(&mut m, Half::Paired(wanted)),
        Completed::applied(&Subject::Performance.applied())
    );
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(m.state(), State::Managed);
}

#[test]
fn a_refused_preflight_writes_nothing() {
    // Outside the envelope, outside the driver's range, and unreadable.
    for (offsets, queries_fail, message) in [
        (
            (401, 0),
            false,
            "Performance is unavailable: The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver.",
        ),
        (
            (0, 125),
            true,
            "Performance is unavailable: GPU clock tuning is unavailable.",
        ),
    ] {
        let fake = Fake::new(0, 0);
        fake.with(|d| d.queries_fail = queries_fail);
        let mut m = management(&fake);
        assert_eq!(
            prepare(
                &mut m,
                Some(tuning(true, offsets.0, offsets.1)),
                false,
                None,
                Subject::Performance
            ),
            Prepared::Refused {
                message: message.into(),
                failed: false,
            }
        );
        assert_eq!(fake.sets(), 0);
        assert_eq!(m.state(), State::Unknown);
    }
}

#[test]
fn a_matching_tuning_writes_nothing_and_a_differing_one_is_gpu_only() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    m.set(tuning(true, 125, 500).effective(), true).unwrap();
    let sets = fake.sets();
    assert_eq!(
        prepare(
            &mut m,
            Some(tuning(true, 125, 500)),
            true,
            None,
            Subject::Performance
        ),
        Prepared::Proceed(Half::Matches(tuning(true, 125, 500)))
    );
    let wanted = tuning(true, 50, 500);
    let Prepared::Proceed(half) = prepare(&mut m, Some(wanted), true, None, Subject::Performance)
    else {
        panic!("GPU-only");
    };
    assert_eq!(
        half,
        Half::GpuOnly {
            tuning: wanted,
            initial: Some(tuning(true, 125, 500).offsets),
            subject: Subject::Performance,
        }
    );
    assert_eq!(fake.sets(), sets);
    assert_eq!(
        complete(&mut m, half),
        Completed::applied(&Subject::Performance.applied())
    );
    assert_eq!(fake.current(), (50, 500));
}

#[test]
fn a_disabled_tuning_matches_only_a_confirmed_reset() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let disabled = tuning(false, 125, 500);
    // Defaults the driver happens to hold are not OpenBlade's reset.
    assert!(matches!(
        prepare(&mut m, Some(disabled), true, None, Subject::Performance),
        Prepared::Proceed(Half::GpuOnly { .. })
    ));
    m.set(GpuClockOffsets::default(), false).unwrap();
    assert_eq!(
        prepare(&mut m, Some(disabled), true, None, Subject::Performance),
        Prepared::Proceed(Half::Matches(disabled))
    );
    // A paired disable reuses the confirmed reset without a query.
    let inits = fake.inits();
    assert_eq!(
        prepare(&mut m, Some(disabled), false, None, Subject::Performance),
        Prepared::Proceed(Half::PairedReuse)
    );
    assert_eq!(fake.inits(), inits);
    let sets = fake.sets();
    assert_eq!(
        complete(&mut m, Half::PairedReuse),
        Completed::applied(&Subject::Performance.applied())
    );
    assert_eq!(fake.sets(), sets);
    assert_eq!(m.state(), State::ResetConfirmed);
}

#[test]
fn an_nvml_failure_mid_pair_is_indeterminate_judged_read_only_and_never_replayed() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        prepare(&mut m, Some(wanted), false, None, Subject::Performance),
        Prepared::Proceed(Half::Paired(wanted))
    );
    fail_mid_pair(&fake);
    let completed = complete(&mut m, Half::Paired(wanted));
    assert!(!completed.applied);
    assert!(
        completed.message.starts_with(
            "Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. "
        ),
        "{}",
        completed.message
    );
    // The follow-up read found the core written and the memory not: neither
    // the request nor the prior state.
    assert!(
        completed
            .message
            .ends_with("Fresh readback did not match the requested or prior performance state."),
        "{}",
        completed.message
    );
    // One core write and its failed restore; nothing after the read.
    assert_eq!(fake.sets(), 2);
    assert_eq!(m.state(), State::Managed);
}

#[test]
fn an_unreadable_uncertain_submission_blocks_the_next_step_until_resolved() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    fail_mid_pair(&fake);
    assert_eq!(
        m.set(wanted.effective(), true).unwrap_err().failure,
        Failure::Indeterminate
    );
    // The driver is lost before the follow-up read.
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = true;
    });
    assert_eq!(
        resolve(&mut m, wanted, "lost.", |_, _| false),
        Completed::failed(
            "Performance write is indeterminate: lost. Fresh readback cannot confirm the GPU clock offsets."
        )
    );
    let (sets, inits) = (fake.sets(), fake.inits());
    // Every next step is refused while the driver stays unreadable and the
    // dGPU idle, with or without tuning; nothing is submitted or queried.
    fake.with(|d| d.queries_fail = false);
    for next in [Some(wanted), None] {
        for unchanged in [false, true] {
            assert_eq!(
                prepare(&mut m, next, unchanged, None, Subject::Performance),
                Prepared::Pending
            );
        }
    }
    assert_eq!((fake.sets(), fake.inits()), (sets, inits));
    // A power-change rearm allows one query, which resolves it read-only:
    // the core landed and the memory did not.
    m.rearm();
    assert_eq!(
        prepare(
            &mut m,
            Some(tuning(true, 125, 0)),
            true,
            None,
            Subject::Performance
        ),
        Prepared::Proceed(Half::Matches(tuning(true, 125, 0)))
    );
    assert_eq!(fake.sets(), sets);
}

#[test]
fn a_gpu_only_failure_is_reported_as_managed_reports_it() {
    // Unavailable: the dGPU cannot be read at the setter's own preflight.
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    fake.with(|d| d.queries_fail = true);
    let half = Half::GpuOnly {
        tuning: wanted,
        initial: None,
        subject: Subject::Performance,
    };
    assert_eq!(
        complete(&mut m, half),
        Completed::blocked("Performance is unavailable: GPU clock tuning is unavailable.")
    );
    // Not applied: the write failed and its restore confirmed the prior state.
    fake.with(|d| {
        d.queries_fail = false;
        d.sets_fail = true;
    });
    let completed = complete(&mut m, half);
    assert!(
        completed
            .message
            .starts_with("Performance write was not applied: "),
        "{}",
        completed.message
    );
    assert_eq!(fake.current(), (0, 0));
    // Indeterminate with the prior managed offsets read back: the prior
    // state remained active.
    fake.with(|d| d.sets_fail = false);
    m.set(tuning(true, 50, 50).effective(), true).unwrap();
    fake.with(|d| {
        d.sets_fail = true;
        d.storing_failures = 0;
        d.clamp_core = None;
    });
    let completed = resolve(&mut m, wanted, "x", |current, _| {
        current.map(Capabilities::current) == Some(tuning(true, 50, 50).offsets)
    });
    assert_eq!(
        completed.message,
        "Performance write is indeterminate: x Fresh readback confirmed that the prior performance state remained active."
    );
}

#[test]
fn a_moved_gate_generation_withdraws_a_confirmed_reset_before_the_next_decision() {
    let fake = Fake::new(0, 0);
    let driver = fake.clone();
    let lane = Lane::new(
        Worker::spawn(move || Management::new(Box::new(driver) as Backend, inactive(), RZ09_0581))
            .unwrap(),
    );
    let before = Boundary {
        gate: Some(0),
        power: Some(1),
        source: Some(1),
    };
    let disabled = tuning(false, 125, 500);
    // A confirmed reset.
    let Prepared::Proceed(half) = lane.prepare(
        before,
        Some(disabled),
        true,
        None,
        Subject::Performance,
        CALL_BUDGET,
    ) else {
        panic!("GPU-only");
    };
    assert!(matches!(half, Half::GpuOnly { .. }));
    assert!(lane.complete(before, half, CALL_BUDGET).unwrap().applied);
    assert_eq!(
        lane.prepare(
            before,
            Some(disabled),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::PairedReuse)
    );
    // After a resume the reset is not evidence: the paired disable queries
    // and submits it again, and it no longer matches a disabled tuning.
    let resumed = Boundary {
        gate: Some(2),
        ..before
    };
    let inits = fake.inits();
    assert_eq!(
        lane.prepare(
            resumed,
            Some(disabled),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(disabled))
    );
    assert_eq!(fake.inits(), inits + 1);
    assert!(matches!(
        lane.prepare(
            resumed,
            Some(disabled),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly { .. })
    ));
}

#[test]
fn a_moved_power_generation_rearms_one_ungated_query() {
    let fake = Fake::new(0, 0);
    let driver = fake.clone();
    let lane = Lane::new(
        Worker::spawn(move || Management::new(Box::new(driver) as Backend, inactive(), RZ09_0581))
            .unwrap(),
    );
    let first = Boundary {
        gate: Some(0),
        power: Some(1),
        source: Some(1),
    };
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    // The paired submission fails after writing core, and the driver is
    // lost before its follow-up read.
    fail_mid_pair(&fake);
    fake.with(|d| d.lose_on_set = true);
    let completed = lane
        .complete(first, Half::Paired(wanted), CALL_BUDGET)
        .unwrap();
    assert_eq!(
        completed.message,
        format!(
            "Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. {} Fresh readback cannot confirm the GPU clock offsets.",
            completed
                .message
                .strip_prefix("Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. ")
                .and_then(|rest| rest.strip_suffix(" Fresh readback cannot confirm the GPU clock offsets."))
                .unwrap()
        )
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let (sets, inits) = (fake.sets(), fake.inits());
    // The dGPU is idle and the one ungated query was spent: refused, with
    // no query and no write.
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Pending
    );
    assert_eq!(
        lane.prepare(first, None, false, None, Subject::Performance, CALL_BUDGET),
        Prepared::Pending
    );
    assert_eq!(fake.inits(), inits);
    // A power change rearms one query, which resolves it read-only.
    let changed = Boundary {
        power: Some(2),
        ..first
    };
    assert_eq!(
        lane.prepare(
            changed,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly {
            tuning: wanted,
            initial: Some(tuning(true, 125, 0).offsets),
            subject: Subject::Performance,
        })
    );
    assert_eq!((fake.sets(), fake.inits()), (sets, inits + 1));
}

#[test]
fn a_lost_admission_submits_nothing_and_names_the_applied_firmware_half() {
    let wanted = tuning(true, 125, 500);
    assert_eq!(unadmitted(Half::Matches(wanted)), None);
    assert_eq!(
        unadmitted(Half::GpuOnly {
            tuning: wanted,
            initial: None,
            subject: Subject::Performance,
        })
        .unwrap()
        .message,
        "Performance write was not applied: GPU clock tuning lost its write admission before it was submitted."
    );
    assert_eq!(
        unadmitted(Half::Paired(wanted)).unwrap().message,
        "Performance write is indeterminate: The power mode was applied, but GPU clock tuning failed. GPU clock tuning lost its write admission before it was submitted."
    );
}

/// An explicit HyperBoost exit's deferred half is decided as for a
/// confirmed firmware destination, inside the one call after its readback:
/// a relinquish, nothing, or the GPU-only setter, never the paired write.
/// Unsupported tuning submits nothing. Each failure path names what it left.
#[test]
fn a_deferred_exit_half_decides_and_submits_in_one_call() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    assert!(m.set(tuning(true, 125, 500).effective(), true).is_ok());
    let sets = fake.sets();
    let matched = complete(&mut m, Half::Deferred(Some(tuning(true, 125, 500))));
    assert!(matched.applied, "{matched:?}");
    assert_eq!(fake.sets(), sets);
    let restored = complete(&mut m, Half::Deferred(Some(tuning(true, 150, 600))));
    assert!(restored.applied, "{restored:?}");
    assert!(fake.sets() > sets);
    assert_eq!(fake.current(), (150, 600));
    let sets = fake.sets();
    let relinquished = complete(&mut m, Half::Deferred(None));
    assert!(relinquished.applied, "{relinquished:?}");
    assert_eq!(m.state(), State::Relinquished);
    let unsupported = complete(&mut m, Half::Unsupported);
    assert_eq!(
        (unsupported.applied, unsupported.failed, unsupported.message),
        (false, false, Subject::Performance.unsupported())
    );
    assert_eq!(fake.sets(), sets);
    let deferred = Half::Deferred(Some(tuning(true, 125, 500)));
    assert_eq!(
        unadmitted(deferred).unwrap().message,
        "Performance write was not applied: GPU clock tuning lost its write admission before it was submitted."
    );
    assert_eq!(
        lost(deferred).unwrap().message,
        "Performance write is indeterminate: GPU clock tuning did not finish within its budget."
    );
    assert_eq!(
        unadmitted(Half::Unsupported).unwrap().message,
        Subject::Performance.unsupported()
    );
    assert_eq!(
        lost(Half::Unsupported).unwrap().message,
        Subject::Performance.unsupported()
    );
}

/// A non-paired half left less than [`MIN_CALL_BUDGET`] starts nothing: the
/// exit's deferred half and a GPU-only setter reply not applied, write
/// nothing and fence nothing. The budget just below the floor comes first,
/// since a worker given it would finish the call.
#[test]
fn a_non_paired_half_without_time_starts_nothing() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let boundary = Boundary::default();
    let not_started = Some(Completed::failed(not_applied(NOT_STARTED)));
    for budget in [MIN_CALL_BUDGET - Duration::from_millis(1), Duration::ZERO] {
        for half in [
            Half::Deferred(Some(tuning(true, 125, 500))),
            Half::Deferred(None),
            Half::GpuOnly {
                tuning: tuning(true, 125, 500),
                initial: None,
                subject: Subject::Performance,
            },
        ] {
            assert_eq!(
                lane.complete(boundary, half, budget),
                not_started,
                "{half:?}"
            );
        }
    }
    assert_eq!((fake.sets(), fake.inits()), (0, 0));
    assert!(!lane.fenced(boundary, CALL_BUDGET));
}

/// A deferred half whose management holds an unresolvable uncertain
/// submission replies managed's pending block and writes nothing, whether
/// it relinquishes or restores tuning.
#[test]
fn a_deferred_half_under_an_uncertain_submission_is_pending() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    fail_mid_pair(&fake);
    assert!(m.set(wanted.effective(), true).is_err());
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = true;
    });
    assert!(!resolve(&mut m, wanted, "lost.", |_, _| false).applied);
    assert_eq!(m.state(), State::SubmissionUncertain);
    let (sets, inits) = (fake.sets(), fake.inits());
    fake.with(|d| d.queries_fail = false);
    for next in [None, Some(tuning(true, 150, 600))] {
        let completed = complete(&mut m, Half::Deferred(next));
        assert_eq!(completed, Completed::blocked(PENDING), "{next:?}");
    }
    assert_eq!((fake.sets(), fake.inits()), (sets, inits));
    assert_eq!(m.state(), State::SubmissionUncertain);
}

fn lane(fake: &Fake) -> Lane {
    let driver = fake.clone();
    Lane::new(
        Worker::spawn(move || Management::new(Box::new(driver) as Backend, inactive(), RZ09_0581))
            .unwrap(),
    )
}

/// Waits on the real clock until the lane's outstanding call finishes.
fn unfenced(lane: &Lane, boundary: Boundary) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if !lane.fenced(boundary, CALL_BUDGET) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn a_classified_source_change_rearms_one_ungated_query() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let first = Boundary {
        gate: Some(0),
        power: Some(1),
        source: Some(1),
    };
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    fail_mid_pair(&fake);
    fake.with(|d| d.lose_on_set = true);
    assert!(
        lane.complete(first, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .failed
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let (sets, inits) = (fake.sets(), fake.inits());
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Pending
    );
    assert_eq!(fake.inits(), inits);
    // PluggedIn to USB-C in the same power generation (managed
    // `ServiceControlRuntime.cs:18684`): one query resolves it read-only.
    let changed = Boundary {
        source: Some(2),
        ..first
    };
    assert_eq!(
        lane.prepare(
            changed,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly {
            tuning: wanted,
            initial: Some(tuning(true, 125, 0).offsets),
            subject: Subject::Performance,
        })
    );
    assert_eq!((fake.sets(), fake.inits()), (sets, inits + 1));
}

#[test]
fn a_call_that_outlasts_its_request_is_indeterminate_and_fences_writers_until_it_ends() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let boundary = Boundary::default();
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            boundary,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert!(!lane.fenced(boundary, CALL_BUDGET));
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    // The submission starts and blocks in the driver past the request.
    let completed = lane
        .complete(boundary, Half::Paired(wanted), Duration::from_millis(100))
        .unwrap();
    assert_eq!(
        completed,
        Completed::failed(indeterminate(&paired_detail(ABANDONED)))
    );
    // Every writer is fenced while it runs, and the next step is pending.
    assert!(lane.fenced(boundary, CALL_BUDGET));
    assert_eq!(
        lane.prepare(
            boundary,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Pending
    );
    release.send(()).unwrap();
    // It finished on the worker and recorded what the driver holds.
    assert!(unfenced(&lane, boundary));
    assert_eq!(fake.current(), (125, 500));
    assert_eq!(
        lane.prepare(
            boundary,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Matches(wanted))
    );
}

#[test]
fn a_spent_request_starts_no_gpu_call() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let boundary = Boundary::default();
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            boundary,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            Duration::ZERO
        ),
        Prepared::Refused {
            message: UNRESPONSIVE.into(),
            failed: false,
        }
    );
    let Prepared::Proceed(half) = lane.prepare(
        boundary,
        Some(wanted),
        false,
        None,
        Subject::Performance,
        CALL_BUDGET,
    ) else {
        panic!("paired");
    };
    // The firmware half landed; the GPU half never started.
    assert_eq!(
        lane.complete(boundary, half, Duration::ZERO),
        Some(Completed::failed(indeterminate(&paired_detail(
            NOT_STARTED
        ))))
    );
    assert_eq!(fake.sets(), 0);
    assert!(!lane.fenced(boundary, CALL_BUDGET));
}

#[test]
fn an_uncertain_submission_fences_writers_until_a_read_resolves_it() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let first = Boundary {
        gate: Some(0),
        power: Some(1),
        source: Some(1),
    };
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    fail_mid_pair(&fake);
    fake.with(|d| d.lose_on_set = true);
    assert!(
        lane.complete(first, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .failed
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let sets = fake.sets();
    // The dGPU is idle and the ungated query was spent: the fence's own read
    // cannot resolve it, and too short a budget reads nothing.
    assert!(lane.fenced(first, CALL_BUDGET));
    assert!(lane.fenced(first, REPLY_MARGIN));
    // A classified change rearms one query, which resolves it read-only;
    // the writers are released and nothing was written.
    assert!(matches!(
        lane.prepare(
            Boundary {
                source: Some(2),
                ..first
            },
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly { .. })
    ));
    assert!(!lane.fenced(first, CALL_BUDGET));
    assert_eq!(fake.sets(), sets);
}

/// Delta review F2: the fence crosses its writer's boundary. A power change
/// rearms the one ungated query its read then takes; a fence without a
/// source, which resolves no class, keeps the source last seen, so neither
/// it nor the step after it at that source rearms anything.
#[test]
fn a_fence_crosses_a_power_change_and_keeps_the_source_it_does_not_know() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let first = Boundary {
        gate: Some(0),
        power: Some(1),
        source: Some(1),
    };
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    fail_mid_pair(&fake);
    fake.with(|d| d.lose_on_set = true);
    assert!(
        lane.complete(first, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .failed
    );
    fake.with(|d| {
        d.sets_fail = false;
        d.queries_fail = false;
        d.lose_on_set = false;
    });
    let (sets, inits) = (fake.sets(), fake.inits());
    let fence = Boundary {
        source: None,
        ..first
    };
    assert!(lane.fenced(fence, CALL_BUDGET));
    assert_eq!(
        lane.prepare(
            first,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Pending
    );
    assert!(lane.fenced(fence, CALL_BUDGET));
    assert_eq!(fake.inits(), inits);
    assert!(!lane.fenced(
        Boundary {
            power: Some(2),
            ..fence
        },
        CALL_BUDGET
    ));
    assert_eq!((fake.sets(), fake.inits()), (sets, inits + 1));
}

#[test]
fn a_recorded_uncertainty_is_resolved_by_the_fence_read_when_the_driver_reads() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    lane.mark_uncertain_for_tests();
    // The management itself holds no uncertain submission: one read clears it.
    assert!(!lane.fenced(Boundary::default(), CALL_BUDGET));
    assert_eq!(fake.sets(), 0);
}

#[test]
fn a_queued_call_withdrawn_at_its_budget_is_retired_and_fences_nothing() {
    let fake = Fake::new(0, 0);
    let lane = Arc::new(lane(&fake));
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let (started, running) = std::sync::mpsc::channel();
    let busy = {
        let lane = lane.clone();
        std::thread::spawn(move || {
            lane.call_for_tests(move |m| {
                started.send(()).unwrap();
                let _ = m.set(tuning(true, 125, 500).effective(), true);
            })
        })
    };
    running.recv().unwrap();
    // The submission waits behind the running call and is withdrawn unrun
    // when its budget ends: the firmware half stands, nothing was sent.
    let wanted = tuning(true, 50, 50);
    assert_eq!(
        lane.complete(
            Boundary::default(),
            Half::Paired(wanted),
            Duration::from_millis(100)
        ),
        Some(Completed::failed(indeterminate(&paired_detail(
            NOT_STARTED
        ))))
    );
    release.send(()).unwrap();
    assert!(matches!(busy.join().unwrap(), Called::Done(())));
    // Only the running call was outstanding; it ended, so nothing fences.
    assert!(!lane.fenced(Boundary::default(), CALL_BUDGET));
    assert_eq!(fake.current(), (125, 500));
}

/// The status publishes what the last finished call left confirmed, under
/// the gate generation it crossed (managed `confirmedManagedGpuClockOffsets`):
/// nothing before a confirmation, the envelope-clipped confirmation after it,
/// nothing at another gate generation or in low power, nothing while a
/// submission that may change the offsets runs, and nothing once a resume or
/// an uncertain submission leaves none confirmed.
#[test]
fn the_status_publishes_only_offsets_the_management_confirmed() {
    let fake = Fake::new(0, 0);
    let lane = lane(&fake);
    let at = Boundary {
        gate: Some(3),
        power: Some(1),
        source: Some(0),
    };
    let wanted = tuning(true, 125, 500);
    let confirmed = |core: i32, memory: i32| {
        json!({
            "deviceName": "NVIDIA GeForce RTX 5090 Laptop GPU",
            "core": {"minimumMegahertz": -1000, "maximumMegahertz": 400, "currentMegahertz": core, "isWellFormed": true},
            "memory": {"minimumMegahertz": -1000, "maximumMegahertz": 3000, "currentMegahertz": memory, "isWellFormed": true},
            "current": {"coreMegahertz": core, "memoryMegahertz": memory},
            "isWellFormed": true,
        })
    };
    // A preflight confirms nothing.
    assert_eq!(
        lane.prepare(
            at,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert_eq!(lane.published(Some(3)), None);
    assert!(
        lane.complete(at, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .applied
    );
    assert_eq!(lane.published(Some(3)), Some(confirmed(125, 500)));
    // Another gate generation, or low power, publishes nothing.
    assert_eq!(lane.published(Some(4)), None);
    assert_eq!(lane.published(None), None);
    // While the GPU-only submission runs nothing is published.
    let next = tuning(true, 200, 600);
    let Prepared::Proceed(half) = lane.prepare(
        at,
        Some(next),
        true,
        None,
        Subject::Performance,
        CALL_BUDGET,
    ) else {
        panic!("the GPU-only setter");
    };
    assert_eq!(lane.published(Some(3)), Some(confirmed(125, 500)));
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    std::thread::scope(|scope| {
        let running = scope.spawn(|| lane.complete(at, half, CALL_BUDGET));
        let start = std::time::Instant::now();
        while lane.published(Some(3)).is_some() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lane.published(Some(3)), None);
        release.send(()).unwrap();
        assert!(running.join().unwrap().unwrap().applied);
    });
    assert_eq!(lane.published(Some(3)), Some(confirmed(200, 600)));
    // A resume withdraws the confirmation at the next call.
    let resumed = Boundary {
        gate: Some(5),
        ..at
    };
    assert!(matches!(
        lane.prepare(
            resumed,
            Some(next),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly { initial: None, .. })
    ));
    assert_eq!(lane.published(Some(5)), None);
    assert_eq!(lane.published(Some(3)), None);
    // An uncertain submission leaves none.
    let Prepared::Proceed(half) = lane.prepare(
        resumed,
        Some(next),
        true,
        None,
        Subject::Performance,
        CALL_BUDGET,
    ) else {
        panic!("the GPU-only setter");
    };
    assert!(lane.complete(resumed, half, CALL_BUDGET).unwrap().applied);
    assert_eq!(lane.published(Some(5)), Some(confirmed(200, 600)));
    let Prepared::Proceed(half) = lane.prepare(
        resumed,
        Some(wanted),
        true,
        None,
        Subject::Performance,
        CALL_BUDGET,
    ) else {
        panic!("the GPU-only setter");
    };
    fail_mid_pair(&fake);
    fake.with(|d| d.lose_on_set = true);
    assert!(lane.complete(resumed, half, CALL_BUDGET).unwrap().failed);
    assert_eq!(lane.published(Some(5)), None);
}

/// The GPU-only half's replies name the tuning when the half is about it
/// (`setGpuClockTuning`), and every other reply keeps the performance setting.
#[test]
fn a_gpu_only_half_names_the_subject_it_is_about() {
    let fake = Fake::new(0, 0);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    let Prepared::Proceed(half) =
        prepare(&mut m, Some(wanted), true, None, Subject::GpuClockTuning)
    else {
        panic!("a differing tuning with the firmware unchanged is GPU-only");
    };
    assert_eq!(
        half,
        Half::GpuOnly {
            tuning: wanted,
            initial: None,
            subject: Subject::GpuClockTuning,
        }
    );
    let applied = complete(&mut m, half);
    assert_eq!(
        applied,
        Completed::applied("GPU clock tuning setting applied and confirmed by readback.")
    );
    assert_eq!(
        unadmitted(half).unwrap().message,
        "GPU clock tuning write was not applied: GPU clock tuning lost its write admission before it was submitted."
    );
    assert_eq!(
        lost(half).unwrap().message,
        "GPU clock tuning write is indeterminate: GPU clock tuning did not finish within its budget."
    );
    assert_eq!(
        Subject::GpuClockTuning.unchanged(),
        "GPU clock tuning is already confirmed."
    );
    assert_eq!(
        Subject::GpuClockTuning.unsupported(),
        "GPU clock tuning value is not supported by the verified capability table."
    );
    // A call that never started submitted nothing and says so with the subject.
    let lane = Lane::new(
        Worker::spawn({
            let fake = fake.clone();
            move || Management::new(Box::new(fake) as Backend, inactive(), RZ09_0581)
        })
        .unwrap(),
    );
    let boundary = Boundary::default();
    assert_eq!(
        lane.complete(boundary, half, Duration::ZERO)
            .unwrap()
            .message,
        "GPU clock tuning write was not applied: GPU clock tuning did not start."
    );
}

/// A lane over a driver whose dGPU is active, so a read queries it.
fn active_lane(fake: &Fake) -> Lane {
    let driver = fake.clone();
    Lane::new(
        Worker::spawn(move || {
            Management::new(
                Box::new(driver) as Backend,
                Box::new(|| Some(true)) as Activity,
                RZ09_0581,
            )
        })
        .unwrap(),
    )
}

/// Another tool sets the driver's offsets (NVML units: memory doubled).
fn outside(fake: &Fake, core: i32, memory: i32) {
    fake.with(|d| {
        d.core.2 = core;
        d.memory.2 = memory * 2;
    });
}

const AT: Boundary = Boundary {
    gate: Some(0),
    power: Some(1),
    source: Some(1),
};

fn offsets(core: i32, memory: i32) -> GpuClockOffsets {
    tuning(true, core, memory).offsets
}

/// The observation returns the offsets the driver shows, as a state read
/// reads them (only while the dGPU is active), and leaves the verdict to the
/// drift tracker: the same read twice shows the same offsets, since nothing
/// the lane keeps is the baseline it compares with.
#[test]
fn an_observation_returns_the_driver_offsets_each_time_it_is_asked() {
    let fake = Fake::new(0, 0);
    let lane = active_lane(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            AT,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert!(
        lane.complete(AT, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .applied
    );
    assert_eq!(
        lane.observe(AT, CALL_BUDGET),
        Observed::Offsets(offsets(125, 500))
    );
    outside(&fake, 10, 20);
    for _ in 0..3 {
        assert_eq!(
            lane.observe(AT, CALL_BUDGET),
            Observed::Offsets(offsets(10, 20))
        );
    }
    // It writes nothing.
    assert_eq!(fake.sets(), 2);
}

/// A resume withdraws the management's confirmation, and the first
/// observation after it reads the driver afresh: it still shows what another
/// tool set, so a comparison against OpenBlade's own offsets, which no resume
/// withdraws, still finds the change.
#[test]
fn an_observation_after_a_resume_reads_the_driver_afresh() {
    let fake = Fake::new(0, 0);
    let lane = active_lane(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            AT,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert!(
        lane.complete(AT, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .applied
    );
    outside(&fake, 10, 20);
    let resumed = Boundary {
        gate: Some(1),
        ..AT
    };
    assert_eq!(
        lane.observe(resumed, CALL_BUDGET),
        Observed::Offsets(offsets(10, 20))
    );
    // An idle dGPU after the resume shows nothing: the confirmation is gone.
    let idle = lane_idle_after(&fake);
    assert_eq!(idle.observe(AT, CALL_BUDGET), Observed::NoOffsets);
}

fn lane_idle_after(fake: &Fake) -> Lane {
    let lane = lane(fake);
    assert_eq!(lane.observe(AT, CALL_BUDGET), Observed::NoOffsets);
    lane
}

/// An observation behind a running call starts nothing, and one whose budget
/// leaves no time reads nothing: neither queues work behind the call, and
/// neither is a verdict.
#[test]
fn an_observation_queues_nothing_behind_an_outstanding_call_or_without_time() {
    let fake = Fake::new(0, 0);
    let lane = Arc::new(active_lane(&fake));
    let (release, hold) = std::sync::mpsc::channel();
    fake.with(|d| d.hold = Some(hold));
    let (started, running) = std::sync::mpsc::channel();
    let busy = {
        let lane = lane.clone();
        std::thread::spawn(move || {
            lane.call_for_tests(move |m| {
                started.send(()).unwrap();
                let _ = m.set(tuning(true, 125, 500).effective(), true);
            })
        })
    };
    running.recv().unwrap();
    // It returns at once rather than waiting out its budget behind the call.
    let asked = std::time::Instant::now();
    assert_eq!(lane.observe(AT, CALL_BUDGET), Observed::Blind);
    assert!(asked.elapsed() < CALL_BUDGET / 2, "{:?}", asked.elapsed());
    release.send(()).unwrap();
    assert!(matches!(busy.join().unwrap(), Called::Done(())));
    // Only the running call was outstanding, and it ended: nothing was queued.
    let queries = fake.queries();
    assert_eq!(lane.observe(AT, Duration::ZERO), Observed::Blind);
    assert_eq!(fake.queries(), queries);
    assert_eq!(
        lane.observe(AT, CALL_BUDGET),
        Observed::Offsets(offsets(125, 500))
    );
}

/// The drift decision's observation is bounded by what remains of the
/// request, less the reply margin: with no time left it reads nothing, and
/// with time it reads the driver.
#[test]
fn an_observer_is_bounded_by_the_request_deadline_less_the_reply_margin() {
    let fake = Fake::new(0, 0);
    let lane = Arc::new(active_lane(&fake));
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            AT,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert!(
        lane.complete(AT, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .applied
    );
    let queries = fake.queries();
    let now = tokio::time::Instant::now();
    for left in [Duration::ZERO, REPLY_MARGIN / 2, REPLY_MARGIN] {
        let observer = Observer::new(lane.clone(), AT, now + left);
        assert_eq!(observer.observe(1), Observed::Blind, "{left:?}");
    }
    assert_eq!(fake.queries(), queries);
    let observer = Observer::new(lane.clone(), AT, now + Duration::from_secs(60));
    assert_eq!(observer.observe(1), Observed::Offsets(offsets(125, 500)));
    assert!(fake.queries() > queries);
}

/// A step takes the offsets its drift decision observed for its own read, so
/// a reconciliation asks the driver once.
#[test]
fn a_prepare_reads_nothing_when_the_decision_just_observed() {
    let fake = Fake::new(0, 0);
    let lane = active_lane(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        lane.prepare(
            AT,
            Some(wanted),
            false,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Paired(wanted))
    );
    assert!(
        lane.complete(AT, Half::Paired(wanted), CALL_BUDGET)
            .unwrap()
            .applied
    );
    let queries = fake.queries();
    // The observation showed the tuning already applied: nothing to write.
    assert_eq!(
        lane.prepare(
            AT,
            Some(wanted),
            true,
            Some(Observed::Offsets(offsets(125, 500))),
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::Matches(wanted))
    );
    assert_eq!(fake.queries(), queries);
    // Without one it reads, and sees what the driver shows.
    outside(&fake, 10, 20);
    assert!(matches!(
        lane.prepare(
            AT,
            Some(wanted),
            true,
            None,
            Subject::Performance,
            CALL_BUDGET
        ),
        Prepared::Proceed(Half::GpuOnly { .. })
    ));
    assert!(fake.queries() > queries);
}

/// What OpenBlade manages once a half settled, for the drift tracker.
#[test]
fn a_settled_half_names_the_offsets_openblade_manages() {
    let wanted = tuning(true, 125, 500);
    let off = tuning(false, 125, 500);
    assert_eq!(Half::Relinquished.managed_offsets(false), Some(None));
    assert_eq!(
        Half::Matches(wanted).managed_offsets(false),
        Some(Some(offsets(125, 500)))
    );
    assert_eq!(
        Half::Matches(off).managed_offsets(false),
        Some(Some(GpuClockOffsets::default()))
    );
    let written = [
        Half::Paired(wanted),
        Half::GpuOnly {
            tuning: wanted,
            initial: None,
            subject: Subject::Performance,
        },
        Half::Deferred(Some(wanted)),
    ];
    for half in written {
        assert_eq!(half.managed_offsets(true), Some(Some(offsets(125, 500))));
        // A write that was not confirmed settles nothing, and may have left
        // its target in the driver.
        assert_eq!(half.managed_offsets(false), None);
        assert_eq!(half.submitted_offsets(), Some(offsets(125, 500)));
    }
    assert_eq!(
        Half::PairedReuse.managed_offsets(true),
        Some(Some(GpuClockOffsets::default()))
    );
    assert_eq!(
        Half::PairedReuse.submitted_offsets(),
        Some(GpuClockOffsets::default())
    );
    assert_eq!(Half::Deferred(None).managed_offsets(true), Some(None));
    assert_eq!(Half::Deferred(None).submitted_offsets(), None);
    assert_eq!(Half::Unsupported.managed_offsets(true), None);
    // A half that writes nothing leaves nothing that may have landed.
    for half in [Half::Relinquished, Half::Matches(wanted), Half::Unsupported] {
        assert_eq!(half.submitted_offsets(), None);
    }
}

/// A GPU whose driver refuses clock offsets (managed
/// `WithInstalledGpuClockOffsetSupport` publishing `ObservedOnly` tuning): a
/// performance step drops its tuning and relinquishes, as managed
/// `FilterUnsupportedGpuClockTuning` does, and `setGpuClockTuning` is
/// refused as unsupported with nothing written (`ApplyGpuClockTuningOutcomeAsync`).
#[test]
fn a_gpu_that_refuses_offsets_drops_step_tuning_and_refuses_the_setter() {
    let fake = Fake::new(0, 0);
    fake.with(|d| d.unsupported = true);
    let mut m = management(&fake);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        prepare(&mut m, Some(wanted), false, None, Subject::Performance),
        Prepared::Proceed(Half::Relinquished)
    );
    assert_eq!(m.state(), State::Relinquished);
    assert_eq!(
        prepare(&mut m, Some(wanted), true, None, Subject::GpuClockTuning),
        Prepared::Refused {
            message: Subject::GpuClockTuning.unsupported(),
            failed: false,
        }
    );
    // The exit's deferred half drops it the same way.
    assert_eq!(
        complete(&mut m, Half::Deferred(Some(wanted))),
        Completed::applied(&Subject::Performance.applied())
    );
    // One probe, and no write.
    assert_eq!((fake.inits(), fake.sets()), (1, 0));
}

/// A GPU whose support is not known keeps its tuning: only the driver's
/// refusal drops it.
#[test]
fn an_unknown_support_verdict_keeps_the_tuning() {
    let fake = Fake::new(0, 0);
    fake.with(|d| d.queries_fail = true);
    let mut m = management(&fake);
    assert_eq!(m.installed_support(), None);
    fake.with(|d| d.queries_fail = false);
    let wanted = tuning(true, 125, 500);
    assert_eq!(
        prepare(&mut m, Some(wanted), false, None, Subject::Performance),
        Prepared::Proceed(Half::Paired(wanted))
    );
}

/// The lane probes on its first call and publishes the verdict as the
/// capability's writability; until a call finishes, the policy stands.
#[test]
fn the_lane_publishes_a_refusal_as_unwritable_tuning() {
    let fake = Fake::new(0, 0);
    fake.with(|d| d.unsupported = true);
    let refusing = lane(&fake);
    assert!(refusing.writable());
    assert_eq!(fake.inits(), 0);
    assert_eq!(
        refusing.prepare(AT, None, true, None, Subject::Performance, CALL_BUDGET),
        Prepared::Proceed(Half::Relinquished)
    );
    assert!(!refusing.writable());
    assert_eq!((fake.inits(), fake.sets()), (1, 0));
    // The probe is spent: a later call opens no NVML session for it.
    refusing.prepare(AT, None, true, None, Subject::Performance, CALL_BUDGET);
    assert_eq!(fake.inits(), 1);

    let fake = Fake::new(0, 0);
    let supported = lane(&fake);
    supported.prepare(AT, None, true, None, Subject::Performance, CALL_BUDGET);
    assert!(supported.writable());
}
