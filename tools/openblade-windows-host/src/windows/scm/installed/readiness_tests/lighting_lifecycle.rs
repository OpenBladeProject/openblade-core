//! Slice L4f: lifecycle lighting on exact RZ09-0581 through the installed
//! dispatcher. The candidates a startup, a suspend and a request stored in
//! low power owe, the restore at the resume, the two candidate members
//! (F4), and, composed with Driver mode, the keyboard's Off before a
//! suspend. Every case counts what the rig wrote.
use super::*;
use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;

const SUSPEND: u32 = 4;
const RESUME: u32 = 18;

/// The rig with the lifecycle wired in as the low-power gate.
async fn lifecycle_rig(always_override: bool) -> Rig {
    with_lifecycle(rig(always_override).await)
}

/// `rig` with its lifecycle wired in as the low-power gate.
fn with_lifecycle(rig: Rig) -> Rig {
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    rig
}

fn suspend(rig: &Rig) {
    // The low-power store takes a storage capture scoped to the boundary.
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
}

fn resume(rig: &Rig) {
    rig.custody.lifecycle.ingress(POWER, RESUME);
    rig.custody.scoped_fresh.store(false, Ordering::Release);
}

/// A persistent Static override from the console user.
async fn set_static(rig: &Rig, n: u8) -> (i64, String) {
    set_static_for(rig, n, 1).await
}

/// A Static override from the console user, for `lifetime` (1 persistent,
/// 0 temporary).
async fn set_static_for(rig: &Rig, n: u8, lifetime: u8) -> (i64, String) {
    // Raw text: the codec needs the polymorphic `kind` first, which a
    // `Value` would sort away.
    const STATIC: &str = r#"{"effect":1,"color":{"red":200,"green":10,"blue":5},"brightness":10,"parameters":{"kind":"static","color":{"red":200,"green":10,"blue":5}},"logoMode":null}"#;
    let payload = format!(
        r#"{{"operation":"setLightingOverride","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-{n:012}","value":{{"value":{STATIC},"lifetime":{lifetime}}}}}"#
    );
    let response = rig
        .request_payload("setLightingOverride", payload.into_bytes(), USER, SID)
        .await;
    let (status, message) = reply(&response);
    (status, message.to_owned())
}

/// A request while the low-power gate is set is stored, writes nothing and
/// replies with managed's standby text; its desired lighting is the
/// lifecycle candidate, which the first origin tick after the resume
/// applies.
#[tokio::test]
async fn a_request_in_low_power_is_applied_after_standby() {
    let rig = lifecycle_rig(false).await;
    origin(&rig, Instant::now()).await;
    suspend(&rig);
    let before = written(&rig);
    let (status, message) = set_static(&rig, 7).await;
    assert_eq!(
        (status, message.as_str()),
        (0, domain::STANDBY_DEFERRED.message)
    );
    assert_eq!(written(&rig), before, "stored, not written");
    assert_eq!(
        rig.runtime.pending_restore_for_tests(),
        Some((Some((SID.to_owned(), USER.session)), false, true))
    );
    // Nothing restores while the gate is set.
    period(&rig).await;
    assert_eq!(written(&rig), before);
    resume(&rig);
    origin(&rig, Instant::now()).await;
    assert!(!rig.runtime.restore_pending_for_tests(), "consumed");
    assert_eq!(frames(&rig).len(), 1, "the saved Static drawn");
    assert!(says(&rig, domain::RESTORE_APPLIED).await);
    rig.stop().await;
}

/// A refused low-power store keeps its refusal and owes nothing: a
/// temporary override off Windows battery.
#[tokio::test]
async fn a_refused_low_power_store_owes_nothing() {
    let rig = lifecycle_rig(false).await;
    suspend(&rig);
    let (status, message) = set_static_for(&rig, 8, 0).await;
    assert_eq!(status, 2, "{message}");
    assert_ne!(message, domain::STANDBY_DEFERRED.message);
    assert!(!rig.runtime.restore_pending_for_tests());
    rig.stop().await;
}

/// The user's renderer ends at the suspend without a write and is kept as
/// the lifecycle candidate, which the resume's first tick restores at once,
/// not at the next 15 s pass.
#[tokio::test]
async fn the_explicit_renderer_kept_at_the_suspend_is_restored_at_the_resume() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    origin(&rig, Instant::now()).await;
    let drawn = frames(&rig).len();
    suspend(&rig);
    origin(&rig, Instant::now()).await;
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert_eq!(frames(&rig).len(), drawn, "without a write");
    assert_eq!(
        rig.runtime.pending_restore_for_tests(),
        Some((Some((SID.to_owned(), USER.session)), false, true))
    );
    resume(&rig);
    origin(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "restored at once");
    assert!(!rig.runtime.restore_pending_for_tests());
    assert!(says(&rig, domain::RESTORE_APPLIED).await);
    rig.stop().await;
}

/// One suspend and resume from a drawn renderer: the suspend's tick ends it
/// without a write and keeps it as the owner's lifecycle candidate, and the
/// resume's first tick draws it again. Returns the frames drawn since.
async fn cycle(rig: &Rig) -> usize {
    let drawn = frames(rig).len();
    // The tick before the suspend reads the generation it will move.
    origin(rig, Instant::now()).await;
    suspend(rig);
    origin(rig, Instant::now()).await;
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert_eq!(
        rig.runtime.pending_restore_for_tests(),
        Some((Some((SID.to_owned(), USER.session)), false, true)),
        "kept"
    );
    resume(rig);
    origin(rig, Instant::now()).await;
    assert!(rig.runtime.keepalive_due_for_tests().is_some(), "redrawn");
    assert!(!rig.runtime.restore_pending_for_tests());
    frames(rig).len() - drawn
}

/// The renderer the resume's restore draws is not the user's explicit one,
/// and it is kept at the next suspend all the same (managed's
/// `IsExplicitLightingOwnership` tests the renderer kind): the keyboard is
/// lit again after the second resume too.
#[tokio::test]
async fn a_restored_renderer_is_kept_across_two_suspends() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    assert_eq!(cycle(&rig).await, 1);
    assert!(!rig.runtime.explicit_lighting_for_tests(), "restored");
    assert_eq!(cycle(&rig).await, 1);
    assert!(says(&rig, domain::RESTORE_APPLIED).await);
    rig.stop().await;
}

/// The startup candidate's renderer is kept at the first suspend after
/// the Service starts, and the resume draws it again.
#[tokio::test]
async fn the_startup_restore_is_kept_at_the_first_suspend() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    // A new Service instance: nothing owns the keyboard.
    rig.runtime.retire_renderer();
    let drawn = frames(&rig).len();
    rig.runtime.arm_startup_lighting();
    origin(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "the startup restore");
    assert!(!rig.runtime.explicit_lighting_for_tests());
    assert_eq!(cycle(&rig).await, 1);
    rig.stop().await;
}

/// A request stored in low power before the boundary's tick ends the
/// renderer owes its own candidate, which the boundary keeps (managed keeps
/// a lifecycle candidate already owed): here one from the session the
/// console switched to.
#[tokio::test]
async fn a_candidate_stored_in_low_power_is_kept_at_the_boundary() {
    const OTHER: Caller = Caller {
        session: 3,
        control_session: Some(3),
        ..USER
    };
    const STATIC: &str = r#"{"effect":1,"color":{"red":200,"green":10,"blue":5},"brightness":10,"parameters":{"kind":"static","color":{"red":200,"green":10,"blue":5}},"logoMode":null}"#;
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    origin(&rig, Instant::now()).await;
    suspend(&rig);
    rig.custody.current_session.store(3, Ordering::Release);
    let payload = format!(
        r#"{{"operation":"setLightingOverride","version":95,"requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000009","value":{{"value":{STATIC},"lifetime":1}}}}"#
    );
    let response = rig
        .request_payload("setLightingOverride", payload.into_bytes(), OTHER, SID)
        .await;
    assert_eq!(
        reply(&response),
        (0, domain::STANDBY_DEFERRED.message),
        "{response}"
    );
    assert!(
        rig.runtime.keepalive_due_for_tests().is_some(),
        "not yet ended"
    );
    origin(&rig, Instant::now()).await;
    assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
    assert_eq!(
        rig.runtime.pending_restore_for_tests(),
        Some((Some((SID.to_owned(), OTHER.session)), false, true))
    );
    rig.stop().await;
}

/// Q5: with the override policy off the resume restore writes nothing
/// beside a named competing controller and forgets the candidate; with it
/// on it restores beside it.
#[tokio::test]
async fn no_resume_restore_beside_a_competitor_with_the_policy_off() {
    for always_override in [false, true] {
        let rig = lifecycle_rig(always_override).await;
        rig.start_static_renderer().await;
        origin(&rig, Instant::now()).await;
        suspend(&rig);
        origin(&rig, Instant::now()).await;
        assert!(rig.runtime.restore_pending_for_tests());
        let before = written(&rig);
        resume(&rig);
        competitor(&rig, true, false);
        origin(&rig, Instant::now()).await;
        assert_eq!(
            written(&rig) != before,
            always_override,
            "{always_override}"
        );
        assert!(!rig.runtime.restore_pending_for_tests());
        rig.stop().await;
    }
}

/// Q5: any active suppression skips the resume restore and keeps the
/// candidate.
#[tokio::test]
async fn an_active_suppression_skips_the_resume_restore() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    origin(&rig, Instant::now()).await;
    suspend(&rig);
    origin(&rig, Instant::now()).await;
    resume(&rig);
    let suppressed = rig.request(suppression(9, true)).await;
    assert_eq!(reply(&suppressed).0, 1, "{suppressed}");
    let before = written(&rig);
    origin(&rig, Instant::now()).await;
    assert_eq!(written(&rig), before);
    assert!(rig.runtime.restore_pending_for_tests(), "kept");
    rig.stop().await;
}

/// A restore refused for missing evidence (Windows power unknown, so no
/// class) stays owed for the next 15 s pass, which applies it.
#[tokio::test]
async fn a_restore_without_a_power_class_stays_for_the_next_pass() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    origin(&rig, Instant::now()).await;
    suspend(&rig);
    origin(&rig, Instant::now()).await;
    let drawn = frames(&rig).len();
    resume(&rig);
    rig.port.state.lock().unwrap().windows_on_battery = Some(None);
    origin(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn);
    assert!(rig.runtime.restore_pending_for_tests(), "deferred");
    rig.port.state.lock().unwrap().windows_on_battery = None;
    period(&rig).await;
    assert_eq!(frames(&rig).len(), drawn + 1);
    assert!(!rig.runtime.restore_pending_for_tests());
    rig.stop().await;
}

/// The startup candidate restores the console user's saved lighting at the
/// first origin tick, without waiting 15 s.
#[tokio::test]
async fn the_startup_candidate_restores_the_saved_lighting_at_once() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    // A new Service instance: nothing owns the keyboard.
    rig.runtime.retire_renderer();
    let drawn = frames(&rig).len();
    rig.runtime.arm_startup_lighting();
    assert_eq!(
        rig.runtime.pending_restore_for_tests(),
        Some((None, false, false))
    );
    origin(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1);
    assert!(!rig.runtime.restore_pending_for_tests());
    rig.stop().await;
}

/// F4: a Faulted recovery and a pending restore are separate members, as
/// managed's are: arming the recovery keeps the pending restore.
#[tokio::test]
async fn a_faulted_recovery_keeps_the_pending_restore() {
    let rig = lifecycle_rig(false).await;
    rig.start_static_renderer().await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    rig.runtime
        .end_faulted_for_tests(crate::discovery::performance::Unwritten::Unsent);
    assert!(rig.runtime.recovery_owed_for_tests());
    assert!(rig.runtime.restore_pending_for_tests(), "kept");
    rig.stop().await;
}

/// An applied request supersedes a pending restore (managed
/// `UpdateOwnedLightingSnapshot`).
#[tokio::test]
async fn an_applied_request_supersedes_the_pending_restore() {
    let rig = lifecycle_rig(false).await;
    rig.runtime
        .arm_restore_for_tests(SID, USER.session, green());
    assert_eq!(set_static(&rig, 3).await.0, 1);
    assert!(!rig.runtime.restore_pending_for_tests());
    rig.stop().await;
}

#[cfg(feature = "service-keyboard-driver-mode-v1")]
mod standby_off {
    use super::*;
    use openblade_domain::lighting_policy::{Reply, standby};

    /// The lifecycle rig with the Service cleanup admission over its custody,
    /// as `Runtime::native` wires `CleanupGuard`.
    async fn standby_rig(always_override: bool) -> Rig {
        with_cleanup(lifecycle_rig(always_override).await)
    }

    /// `rig` with the Service cleanup admission over its custody.
    fn with_cleanup(rig: Rig) -> Rig {
        let custody = rig.custody.clone();
        rig.runtime
            .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
        rig
    }

    fn mailbox(rig: &Rig) -> MailboxSource {
        MailboxSource::Reader(rig.reader.clone())
    }

    /// The low-power preparation of the current generation and the
    /// lighting Off's reply. Frozen: the Off's 600 ms share is spent by the
    /// Service's own waits only, not by what a loaded host keeps the test
    /// thread waiting. A case that means a share to expire cannot use it.
    async fn prepare(rig: &Rig) -> Option<Reply> {
        frozen(&rig.port, async {
            rig.runtime
                .prepare_for_low_power(&mailbox(rig))
                .await
                .unwrap();
        })
        .await;
        rig.runtime.low_power_lighting_for_tests()
    }

    /// The lighting reports after the first `from`: command, payload and
    /// whether it was a setter.
    fn lighting_sent(rig: &Rig, from: usize) -> Vec<(u8, Vec<u8>, bool)> {
        rig.port.state.lock().unwrap().lighting_sent[from..].to_vec()
    }

    fn lighting_count(rig: &Rig) -> usize {
        rig.port.state.lock().unwrap().lighting_sent.len()
    }

    /// The Off reads the brightness, writes zero and reads it back, as
    /// managed's `SetBrightnessAndVerifyCoreAsync` does, and nothing else:
    /// no logo, power or matrix report. The user's renderer is kept as the
    /// lifecycle candidate, and the Off is OpenBlade's own confirmed Off.
    #[tokio::test]
    async fn the_standby_off_reads_writes_zero_and_reads_it_back() {
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        rig.port.state.lock().unwrap().lighting[0] = 0x40;
        // The tick before the suspend reads the generation it will move.
        origin(&rig, Instant::now()).await;
        rig.runtime.latch_lighting_drift_for_tests();
        let from = lighting_count(&rig);
        let frames_before = frames(&rig).len();
        suspend(&rig);
        assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
        assert_eq!(
            lighting_sent(&rig, from),
            [
                (0x83, vec![1, 5, 0], false),
                (0x03, vec![1, 5, 0], true),
                (0x83, vec![1, 5, 0], false),
            ]
        );
        assert_eq!(rig.port.state.lock().unwrap().lighting[0], 0);
        assert_eq!(frames(&rig).len(), frames_before, "no matrix frame");
        assert!(rig.runtime.keepalive_due_for_tests().is_none(), "retired");
        assert_eq!(
            rig.runtime.pending_restore_for_tests(),
            Some((Some((SID.to_owned(), USER.session)), false, true))
        );
        assert!(!rig.runtime.lighting_drifted_for_tests(), "acknowledged");
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert_eq!(
            rig.runtime.lighting_notice_for_tests(),
            Some(standby::CONFIRMED.message)
        );
        // Once per generation.
        assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
        assert_eq!(lighting_sent(&rig, from).len(), 3);
        // The resume restores the renderer.
        resume(&rig);
        origin(&rig, Instant::now()).await;
        assert_eq!(frames(&rig).len(), frames_before + 1);
        rig.stop().await;
    }

    /// A keyboard already Off is the confirmed Off with one query and no
    /// setter, as managed's zero baseline is.
    #[tokio::test]
    async fn an_off_keyboard_is_confirmed_without_a_setter() {
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        rig.port.state.lock().unwrap().lighting[0] = 0;
        let from = lighting_count(&rig);
        suspend(&rig);
        assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
        assert_eq!(lighting_sent(&rig, from), [(0x83, vec![1, 5, 0], false)]);
        rig.stop().await;
    }

    /// The skips, each with managed's text and nothing sent: a delegated
    /// keyboard and a write in doubt, also once it was read (lighting
    /// authority, managed 13667), and a named
    /// controller or a detection warning (the cleanup admission's fresh
    /// competing-controller absence).
    #[tokio::test]
    async fn the_standby_off_skips_without_authority_or_beside_a_competitor() {
        for case in ["delegated", "doubt", "read", "controller", "warning"] {
            // A delegation saved behind the store's back quarantines the
            // configuration instead, so the delegated rig starts delegated,
            // with no write. The others are drawn first, so that only the
            // case refuses the Off.
            let rig = if case == "delegated" {
                let files = files(false);
                commit_lighting(&files, 1, false, 0);
                let rig = with_cleanup(with_lifecycle(rig_with(files).await));
                rig.port.state.lock().unwrap().lighting[0] = 0x40;
                rig
            } else {
                let rig = standby_rig(false).await;
                rig.start_static_renderer().await;
                rig
            };
            match case {
                "doubt" => rig.runtime.latch_lighting_for_tests(),
                "read" => {
                    rig.runtime.latch_lighting_for_tests();
                    super::super::lighting_override::set(&rig, 9, None, 0).await;
                    assert!(!rig.runtime.lighting_latched_for_tests());
                }
                "controller" => competitor(&rig, true, false),
                "warning" => competitor(&rig, true, true),
                _ => {}
            }
            let from = lighting_count(&rig);
            suspend(&rig);
            let expected = match case {
                "delegated" | "doubt" | "read" => standby::UNAUTHORIZED,
                _ => standby::BLOCKED,
            };
            assert_eq!(prepare(&rig).await, Some(expected), "{case}");
            assert!(lighting_sent(&rig, from).is_empty(), "{case}");
            rig.stop().await;
        }
    }

    /// An Off for a generation no longer current is stale, whether a resume
    /// arrived first (its own generation, no longer suspending) or the next
    /// suspend did (suspending, another generation). Nothing is sent.
    #[tokio::test]
    async fn a_stale_generation_is_skipped() {
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        let generation = |rig: &Rig| rig.custody.lifecycle.low_power().unwrap().generation;
        let off = |generation: u64| {
            let rig = &rig;
            rig.held(HeldClock::CatchUp, async move {
                rig.runtime
                    .turn_off_lighting_for_standby(
                        &mailbox(rig),
                        generation,
                        std::time::Duration::from_millis(600),
                    )
                    .await
                    .unwrap()
            })
        };
        suspend(&rig);
        let first = generation(&rig);
        resume(&rig);
        let from = lighting_count(&rig);
        assert_eq!(off(generation(&rig)).await, standby::STALE, "resumed");
        suspend(&rig);
        assert_eq!(off(first).await, standby::STALE, "the next suspend");
        assert!(lighting_sent(&rig, from).is_empty());
        // The current one is not.
        assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
        rig.stop().await;
    }

    /// A setter whose acknowledgement is lost, or whose readback shows
    /// another value, is managed's `Indeterminate`: Failed, the doubt
    /// latched, nothing restored and nothing replayed, and no restore runs
    /// at the resume until a request resolves it.
    #[tokio::test]
    async fn an_off_in_doubt_latches_the_doubt_and_is_not_replayed() {
        for case in ["timeout", "ignored"] {
            let rig = standby_rig(false).await;
            rig.start_static_renderer().await;
            rig.port.state.lock().unwrap().lighting[0] = 0x40;
            let setter = rig
                .port
                .state
                .lock()
                .unwrap()
                .lighting_sent
                .iter()
                .filter(|sent| sent.2)
                .count()
                + 1;
            match case {
                "timeout" => rig.port.state.lock().unwrap().lighting_timeout = Some(setter),
                _ => rig.port.state.lock().unwrap().lighting_ignore.push(setter),
            }
            let from = lighting_count(&rig);
            suspend(&rig);
            assert_eq!(
                prepare(&rig).await,
                Some(standby::unconfirmed(true)),
                "{case}"
            );
            assert!(rig.runtime.lighting_latched_for_tests(), "{case}");
            let setters = |rig: &Rig| {
                lighting_sent(rig, from)
                    .iter()
                    .filter(|sent| sent.2)
                    .count()
            };
            assert_eq!(setters(&rig), 1, "{case}");
            let before = written(&rig);
            resume(&rig);
            period(&rig).await;
            assert_eq!(written(&rig), before, "{case}: no restore over a doubt");
            assert_eq!(setters(&rig), 1, "{case}: not replayed");
            rig.stop().await;
        }
    }

    /// The setters sent after the first `from` lighting report.
    fn setters_since(rig: &Rig, from: usize) -> usize {
        lighting_sent(rig, from)
            .iter()
            .filter(|sent| sent.2)
            .count()
    }

    /// The Off of the current suspend generation within `millis`, on the
    /// caller's clock.
    async fn off_within(rig: &Rig, millis: u64) -> Reply {
        let generation = rig.custody.lifecycle.low_power().unwrap().generation;
        rig.runtime
            .turn_off_lighting_for_standby(
                &mailbox(rig),
                generation,
                std::time::Duration::from_millis(millis),
            )
            .await
            .unwrap()
    }

    /// A share too short for the job and the lane's retire is managed's
    /// exhausted budget, not an admission refusal: nothing is sent or
    /// latched, and the renderer is still kept.
    #[tokio::test]
    async fn a_share_too_short_for_the_job_is_exhausted() {
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        let from = lighting_count(&rig);
        suspend(&rig);
        let reply = rig.held(HeldClock::CatchUp, off_within(&rig, 30)).await;
        assert_eq!(reply, standby::EXHAUSTED);
        assert!(lighting_sent(&rig, from).is_empty());
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert!(rig.runtime.restore_pending_for_tests(), "kept");
        rig.stop().await;
    }

    /// A share that ends while the lane is still busy with an earlier job,
    /// before the Off's job is registered, submitted nothing: the reply is
    /// managed's exhausted budget, nothing is latched, and the resume
    /// restores the renderer.
    #[tokio::test]
    async fn an_off_whose_share_ends_before_its_job_is_registered_latches_nothing() {
        use crate::installed::readiness::tests::mutation::read_worker_restart::{
            abandon_held_read, release_held_read,
        };
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        origin(&rig, Instant::now()).await;
        let from = lighting_count(&rig);
        let drawn = frames(&rig).len();
        let held = Arc::new(AtomicBool::new(false));
        abandon_held_read(&rig, &held).await;
        suspend(&rig);
        assert_eq!(off_within(&rig, 100).await, standby::EXHAUSTED);
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert!(lighting_sent(&rig, from).is_empty());
        release_held_read(&rig, &held);
        resume(&rig);
        origin(&rig, Instant::now()).await;
        assert_eq!(frames(&rig).len(), drawn + 1, "restored at the resume");
        rig.stop().await;
    }

    /// A share that ends while the registered job's setter is still in
    /// flight may have submitted it: Failed, and the dropped claim latched
    /// the doubt.
    #[tokio::test]
    async fn an_off_whose_share_ends_after_its_setter_latches_the_doubt() {
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        rig.port.state.lock().unwrap().lighting[0] = 0x40;
        let from = lighting_count(&rig);
        let setter = setters_since(&rig, 0) + 1;
        let release = Arc::new(AtomicBool::new(false));
        let holding = {
            let mut state = rig.port.state.lock().unwrap();
            state.lighting_held = Some((setter, release.clone()));
            state.holding.clone()
        };
        suspend(&rig);
        // The share is spent only once the port holds the setter, so that a
        // loaded host cannot end it first: the clock is frozen until then. A
        // held job runs on the real clock with what the share leaves it, so
        // the share is generous; advancing past it is what ends the Off.
        let reply = frozen(&rig.port, async {
            let mut off = std::pin::pin!(off_within(&rig, 5_000));
            tokio::select! {
                reply = &mut off => panic!("ended before its setter: {}", reply.message),
                () = holding.notified() => {}
            }
            tokio::time::advance(std::time::Duration::from_secs(6)).await;
            off.await
        })
        .await;
        release.store(true, Ordering::Release);
        rig.reader.drain_active().await.unwrap();
        rig.port.state.lock().unwrap().lighting_held = None;
        assert_eq!(reply, standby::unconfirmed(true));
        assert!(rig.runtime.lighting_latched_for_tests());
        assert_eq!(setters_since(&rig, from), 1, "not replayed");
        rig.stop().await;
    }

    /// The delegation is read from the console user's saved preferences:
    /// nobody at the console delegates nothing, so the Off runs, and
    /// preferences that cannot be read skip it with nothing sent.
    #[tokio::test]
    async fn the_delegation_read_admits_nobody_and_refuses_unreadable_preferences() {
        for nobody in [true, false] {
            let rig = if nobody {
                let rig = Rig::new(files(false));
                rig.runtime.read_console(|| None);
                rig.get().await;
                with_cleanup(with_lifecycle(rig))
            } else {
                standby_rig(false).await
            };
            rig.start_static_renderer().await;
            let from = lighting_count(&rig);
            suspend(&rig);
            if nobody {
                assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
                assert_eq!(setters_since(&rig, from), 1);
            } else {
                rig.files.fail_preferences_read.store(1, Ordering::Release);
                assert_eq!(prepare(&rig).await, Some(standby::UNAUTHORIZED));
                assert_eq!(rig.files.fail_preferences_read.load(Ordering::Acquire), 0);
                assert!(lighting_sent(&rig, from).is_empty());
            }
            rig.stop().await;
        }
    }

    /// The confirmed Off is OpenBlade's own: with the override policy on,
    /// the resume's restore beside a competitor that appeared in standby
    /// reads it back as no external change.
    #[tokio::test]
    async fn the_confirmed_off_is_no_external_change_at_the_resume() {
        let rig = standby_rig(true).await;
        rig.start_static_renderer().await;
        origin(&rig, Instant::now()).await;
        let drawn = frames(&rig).len();
        suspend(&rig);
        assert_eq!(prepare(&rig).await, Some(standby::CONFIRMED));
        resume(&rig);
        competitor(&rig, true, false);
        origin(&rig, Instant::now()).await;
        assert_eq!(frames(&rig).len(), drawn + 1, "restored beside it");
        assert!(!rig.runtime.lighting_drifted_for_tests());
        rig.stop().await;
    }

    /// An Off stalled on the gate ends at its own share, not managed's whole
    /// 2 s budget, and the keyboard release still runs in what the window
    /// has left once the gate is free.
    #[tokio::test]
    async fn a_stalled_off_ends_at_its_share_and_the_keyboard_still_releases() {
        use crate::installed::readiness::thermal_mutation::Release;
        let rig = standby_rig(false).await;
        rig.start_static_renderer().await;
        let from = lighting_count(&rig);
        let gate = rig.runtime.driver_mode_gate_for_tests();
        let held = gate.lock().await;
        suspend(&rig);
        let free = async {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            drop(held);
        };
        // The share is meant to expire, so on the held clock, not `prepare`'s.
        let mailbox = mailbox(&rig);
        let prepared = rig.held(HeldClock::CatchUp, async {
            rig.runtime.prepare_for_low_power(&mailbox).await.unwrap();
        });
        tokio::join!(free, prepared);
        let reply = rig.runtime.low_power_lighting_for_tests();
        assert_eq!(reply, Some(standby::EXHAUSTED));
        assert!(lighting_sent(&rig, from).is_empty());
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert_eq!(
            rig.runtime.low_power_outcome_for_tests(),
            Some(Release::NotDriver)
        );
        rig.stop().await;
    }

    /// The lighting Off takes only what the window holds beyond the
    /// keyboard's share, at most managed's 2 s: from a fresh notice the
    /// plan's 0.6 s, and nothing once only the keyboard's share is left.
    #[test]
    fn the_standby_off_takes_only_what_the_keyboard_leaves() {
        use std::time::Duration;
        let share = Runtime::lighting_share_for_tests;
        assert_eq!(
            share(Duration::from_millis(1500)),
            Duration::from_millis(600)
        );
        assert_eq!(
            share(Duration::from_millis(1000)),
            Duration::from_millis(100)
        );
        assert_eq!(share(Duration::from_millis(900)), Duration::ZERO);
        assert_eq!(share(Duration::from_secs(10)), Duration::from_secs(2));
    }

    /// The managed rows the native Off replays: its texts and statuses,
    /// one Off per generation, and the confirmed Off's renderer kept as the
    /// lifecycle candidate. Managed's refused Off leaves its renderer to its
    /// own boundary invalidation (ownership Static, no candidate); native ends
    /// it at the boundary whatever the admission decides and keeps it as
    /// the candidate, so the controller and warning rows assert that
    /// deviation.
    #[tokio::test]
    async fn managed_standby_off_rows_replay_with_the_documented_deviations() {
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let rows: Vec<_> = vectors["standby"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["scenario"].as_str().unwrap().starts_with("off/"))
            .collect();
        assert_eq!(rows.len(), 4);
        let kept = || Some((Some((SID.to_owned(), USER.session)), false, true));
        for row in rows {
            let scenario = row["scenario"].as_str().unwrap();
            let rig = standby_rig(false).await;
            rig.start_static_renderer().await;
            match scenario {
                "off/controller" => competitor(&rig, true, false),
                "off/warning" => competitor(&rig, true, true),
                _ => {}
            }
            let from = lighting_count(&rig);
            let frames_before = frames(&rig).len();
            suspend(&rig);
            let mut reply = prepare(&rig).await.unwrap();
            if scenario == "off/repeat" {
                // Native prepares a generation once, so its repeat runs no
                // Off and the reply is managed's stale text only by name.
                assert_eq!(prepare(&rig).await, Some(reply), "{scenario}");
                reply = standby::STALE;
            }
            assert_eq!(
                (i64::from(reply.status as u8), reply.message),
                (
                    row["status"].as_i64().unwrap(),
                    row["message"].as_str().unwrap()
                ),
                "{scenario}"
            );
            let setters = lighting_sent(&rig, from)
                .iter()
                .filter(|sent| sent.2)
                .count();
            assert_eq!(setters, row["offWrites"], "{scenario}");
            assert_eq!(frames(&rig).len() - frames_before, 0, "{scenario}");
            assert_eq!(row["lightingWrites"], 0, "{scenario}");
            assert_eq!(
                rig.runtime.pending_restore_for_tests(),
                kept(),
                "{scenario}"
            );
            // Published at the next origin tick, with the reply.
            origin(&rig, Instant::now()).await;
            assert_eq!(ownership(&rig).await, 0, "{scenario}");
            let notice = rig.runtime.low_power_lighting_for_tests().unwrap().message;
            assert!(says(&rig, notice).await, "{scenario}");
            match scenario {
                "off/static" | "off/repeat" => {
                    assert_eq!(row["ownership"], 0, "{scenario}");
                    assert_eq!(row["lifecycleRestore"], true, "{scenario}");
                }
                _ => {
                    assert_eq!(row["ownership"], 1, "{scenario}: managed keeps it");
                    assert_eq!(row["lifecycleRestore"], false, "{scenario}");
                }
            }
            rig.stop().await;
        }
    }
}

/// Managed's request row: a lighting request while the low-power gate is
/// set is stored without a write, replies "will be applied after standby"
/// and owes the lifecycle restore.
#[tokio::test]
async fn the_managed_standby_request_row_replays() {
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let row = vectors["standby"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["scenario"] == "request/static")
        .unwrap();
    let rig = lifecycle_rig(false).await;
    suspend(&rig);
    let before = written(&rig);
    let (status, message) = set_static(&rig, 4).await;
    assert_eq!(
        (status, message.as_str()),
        (
            row["status"].as_i64().unwrap(),
            row["message"].as_str().unwrap()
        )
    );
    assert_eq!(row["lightingWrites"], 0);
    assert_eq!(row["offWrites"], 0);
    assert_eq!(written(&rig), before);
    assert_eq!(ownership(&rig).await, row["ownership"]);
    assert_eq!(row["lifecycleRestore"], true);
    assert!(
        rig.runtime
            .pending_restore_for_tests()
            .is_some_and(|(_, _, lifecycle)| lifecycle)
    );
    rig.stop().await;
}
