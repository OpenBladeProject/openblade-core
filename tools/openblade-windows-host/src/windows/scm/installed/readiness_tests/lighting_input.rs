//! Slice L4d: the host lighting input through the installed dispatcher on
//! exact RZ09-0581. Key pulses queue on the renderer's stream and draw at its
//! next frame; session frames and the playback mute overlay draw at once
//! through `Runtime::input_frame`, the stream's own admission; persistent
//! stream connections keep one request class. Every frame goes through the
//! admitted 03/0B path, so these tests count matrix frames and mailbox writes.
use super::super::lighting_policy::written;
use super::hosted::{ambient, reactive, ripple};
use super::*;
use crate::discovery::performance::Unwritten;
use openblade_domain::lighting_policy as domain;

const RED: Rgb = Rgb {
    red: 255,
    green: 0,
    blue: 0,
};

fn body(n: u8, operation: &str, members: Value) -> Vec<u8> {
    super::super::lighting_policy::request(n, operation, members)
        .to_string()
        .into_bytes()
}
fn pulse(n: u8, slot: u8) -> Vec<u8> {
    body(n, "pulseReactiveKey", json!({"pulse":{"matrixSlot":slot}}))
}
pub(super) fn mute(n: u8, muted: bool) -> Vec<u8> {
    body(n, "setPlaybackMuteIndicator", json!({"muted":muted}))
}
/// An ambient frame with `slot` lit `color`, as the codec carries it.
fn ambient_frame(n: u8, slot: usize, color: [u8; 3]) -> Vec<u8> {
    let mut bytes = [0_u8; 306];
    bytes[slot * 3..slot * 3 + 3].copy_from_slice(&color);
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text: String = bytes
        .chunks(3)
        .flat_map(|c| {
            let n = u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2]);
            [18, 12, 6, 0].map(|shift| ALPHABET[(n >> shift & 63) as usize] as char)
        })
        .collect();
    body(n, "pushAmbientLightingFrame", json!({"rgbBytes": text}))
}
pub(super) async fn send(rig: &Rig, operation: &str, payload: Vec<u8>) -> (i64, String) {
    let response = rig.request_payload(operation, payload, USER, SID).await;
    let (status, message) = reply(&response);
    (status, message.to_owned())
}
fn answer(reply: domain::Reply) -> (i64, String) {
    (reply.status as i64, reply.message.to_owned())
}
fn last(rig: &Rig) -> MatrixFrame {
    frames(rig).pop().expect("a frame was drawn")
}

/// A pulse is queued with no gate, no frame and no write, replies managed's
/// Applied text, and the stream's next frame draws it.
#[tokio::test]
async fn a_pulse_queues_wakes_and_draws_at_the_next_frame() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &reactive()).await, (1, RENDERED.into()));
    let writes = written(&rig);
    let held = rig.runtime.hold_lighting_gate_for_tests();
    assert_eq!(
        send(&rig, "pulseReactiveKey", pulse(2, 5)).await,
        answer(domain::PULSE_APPLIED),
        "no gate is needed"
    );
    drop(held);
    assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(1));
    assert_eq!(written(&rig), writes, "a pulse writes nothing");
    let (next, _, started) = due(&rig);
    assert!(next <= Instant::now() + Duration::from_millis(5), "woken");
    assert!(next >= started);
    assert!(last(&rig).slots().iter().all(|slot| *slot == BLACK));
    rig.runtime.stream_frame(Instant::now()).await.unwrap();
    assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(0));
    assert!(last(&rig).slots().iter().any(|slot| *slot != BLACK));
    rig.stop().await;
}

/// A slot past the canvas fails; a hole of the canvas is accepted and drops
/// when the animation drains it; no renderer and a Static one refuse.
#[tokio::test]
async fn the_pulse_ladder_bounds_the_slot_and_the_renderer() {
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(
        send(&rig, "pulseReactiveKey", pulse(1, 5)).await.0,
        2,
        "no renderer"
    );
    rig.start_static_renderer().await;
    assert_eq!(
        send(&rig, "pulseReactiveKey", pulse(2, 5)).await.0,
        2,
        "a static renderer"
    );
    assert_eq!(set(&rig, 3, &reactive()).await, (1, RENDERED.into()));
    assert_eq!(
        send(&rig, "pulseReactiveKey", pulse(4, 102)).await,
        answer(domain::PULSE_FAILED)
    );
    assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(0));
    let canvas = MatrixFrame::uniform(RED);
    let holes: Vec<u8> = (0..102_u8)
        .filter(|slot| canvas.slots()[usize::from(*slot)] == BLACK)
        .collect();
    assert!(!holes.is_empty());
    for hole in holes {
        assert_eq!(
            send(&rig, "pulseReactiveKey", pulse(5, hole)).await,
            answer(domain::PULSE_APPLIED)
        );
    }
    rig.stop().await;
}

/// The queue holds 1024 pulses; the next trims it to 256 by dropping the
/// oldest, then joins.
#[tokio::test]
async fn the_pulse_queue_trims_from_1024_to_256() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ripple()).await, (1, RENDERED.into()));
    rig.runtime.queue_pulses_for_tests(1024, Instant::now());
    assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(1024));
    rig.runtime.queue_pulses_for_tests(1, Instant::now());
    assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(257));
    rig.stop().await;
}

/// A session frame draws at once through the admitted matrix path: one more
/// frame, the lit slot in it, and no mailbox or setter write.
#[tokio::test]
async fn an_ambient_frame_draws_at_once_and_writes_only_a_matrix_frame() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let before = (written(&rig), frames(&rig).len());
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert_eq!(frames(&rig).len(), before.1 + 1);
    let (mailbox, setters, _) = written(&rig);
    assert_eq!((mailbox, setters), (before.0.0, before.0.1));
    assert!(last(&rig).slots().contains(&RED));
    // Latest wins: a second frame replaces the first.
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(3, 3, [0, 255, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert!(last(&rig).slots().iter().all(|slot| *slot != RED));
    rig.stop().await;
}

/// The frame waits for the gate at most the frame budget, then replies busy
/// and draws nothing.
#[tokio::test]
async fn a_frame_waits_for_the_gate_at_most_the_frame_budget() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    let held = rig.runtime.hold_lighting_gate_for_tests();
    let started = Instant::now();
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::INPUT_BUSY)
    );
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(450), "{waited:?}");
    assert!(waited < Duration::from_millis(1500), "{waited:?}");
    drop(held);
    assert_eq!(frames(&rig).len(), drawn);
    rig.stop().await;
}

/// A frame with no clean controller reading (older than a second) draws
/// nothing; the admission order is the stream's.
#[tokio::test]
async fn a_frame_needs_a_clean_reading_like_the_stream() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    std::thread::sleep(Duration::from_millis(1100));
    let (status, _) = send(
        &rig,
        "pushAmbientLightingFrame",
        ambient_frame(2, 3, [255, 0, 0]),
    )
    .await;
    assert_eq!(status, 2);
    assert_eq!(
        frames(&rig).len(),
        drawn,
        "nothing is drawn without a clean reading"
    );
    // The origin tick confirms a fresh one, and the next frame draws.
    tick(&rig, Instant::now()).await;
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(3, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert_eq!(frames(&rig).len(), drawn + 1);
    rig.stop().await;
}

/// The mute indicator is slot 2 in FF0000 on the next frame of an animated
/// renderer, which a change redraws once; unmuting clears it.
#[tokio::test]
async fn the_mute_overlay_paints_slot_two_and_redraws_once() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(2, true)).await,
        answer(domain::mute_applied(true))
    );
    assert_eq!(frames(&rig).len(), drawn + 1);
    assert_eq!(last(&rig).slots()[2], RED);
    // Repeating it is no change and draws nothing.
    send(&rig, "setPlaybackMuteIndicator", mute(3, true)).await;
    assert_eq!(frames(&rig).len(), drawn + 1);
    send(&rig, "setPlaybackMuteIndicator", mute(4, false)).await;
    assert_eq!(frames(&rig).len(), drawn + 2);
    assert_ne!(last(&rig).slots()[2], RED);
    rig.stop().await;
}

/// A redraw that is refused restores the flag, so the indicator never claims
/// what the keyboard does not show; the renderer ends and faults.
#[tokio::test]
async fn a_refused_mute_redraw_restores_the_flag() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    rig.port.state.lock().unwrap().matrix_refuse = Some(drawn + 1);
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(2, true)).await,
        answer(domain::MUTE_FAILED)
    );
    assert_eq!(
        super::super::lighting_policy::published(&rig).await["lightingRendererOwnership"],
        9,
        "Faulted is published"
    );
    // A new renderer draws without the overlay: the flag was restored.
    assert_eq!(set(&rig, 3, &ambient()).await, (1, RENDERED.into()));
    assert_ne!(last(&rig).slots()[2], RED);
    rig.stop().await;
}

/// A Static renderer keeps the flag and draws the overlay with its next
/// keepalive frame (documented deviation); there is no rollback.
#[tokio::test]
async fn a_static_renderer_draws_the_overlay_with_its_next_keepalive() {
    let rig = Rig::new(MemoryFiles::default());
    rig.start_static_renderer().await;
    let drawn = frames(&rig).len();
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(2, true)).await,
        answer(domain::mute_applied(true))
    );
    assert_eq!(frames(&rig).len(), drawn, "no frame is drawn at once");
    tick(&rig, Instant::now() + Duration::from_millis(1)).await;
    assert!(frames(&rig).len() > drawn);
    assert_eq!(last(&rig).slots()[2], RED);
    rig.stop().await;
}

/// A frame refused before submission ends the renderer, publishes Faulted
/// and owes one automatic recovery, which the next origin tick runs once.
#[tokio::test]
async fn a_frame_known_unsent_is_recovered_once() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    rig.port.state.lock().unwrap().matrix_refuse = Some(drawn + 1);
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_FAILED)
    );
    assert!(rig.runtime.recovery_owed_for_tests());
    assert!(rig.runtime.stream_due_for_tests().is_none());
    assert_eq!(
        super::super::lighting_policy::published(&rig).await["lightingRendererOwnership"],
        9
    );
    tick(&rig, Instant::now()).await;
    assert!(!rig.runtime.recovery_owed_for_tests(), "consumed");
    assert_ne!(
        super::super::lighting_policy::published(&rig).await["lightingRendererOwnership"],
        9,
        "the renderer is back and published"
    );
    assert_eq!(frames(&rig).len(), drawn + 1, "one frame of the recovery");
    tick(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "nothing is repeated");
    rig.stop().await;
}

/// A frame that may have been submitted latches the doubt and owes no
/// recovery: nothing replays.
#[tokio::test]
async fn an_uncertain_frame_is_not_recovered() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    rig.port.state.lock().unwrap().matrix_fail = Some(drawn + 1);
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_FAILED)
    );
    assert!(rig.runtime.lighting_latched_for_tests());
    assert!(!rig.runtime.recovery_owed_for_tests());
    tick(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "no replay");
    rig.stop().await;
}

/// A frame refused before submission on an animated renderer, so the pair is
/// owed a recovery and nothing owns the keyboard.
pub(super) async fn refuse_one_frame(rig: &Rig) -> usize {
    let drawn = frames(rig).len();
    rig.port.state.lock().unwrap().matrix_refuse = Some(drawn + 1);
    assert_eq!(
        send(
            rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_FAILED)
    );
    assert!(rig.runtime.recovery_owed_for_tests());
    drawn
}

/// The recovery is owed to the renderer the frame failed: a request that
/// draws a new renderer first drops it, so it cannot fire when that renderer
/// later ends without a write (a low-power crossing, brightness zero, a lost
/// matrix, Stop).
#[tokio::test]
async fn a_new_renderer_drops_the_recovery_owed_to_the_one_before() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    assert_eq!(set(&rig, 3, &reactive()).await, (1, RENDERED.into()));
    assert!(!rig.runtime.recovery_owed_for_tests(), "dropped by render");
    tick(&rig, Instant::now()).await;
    tick(&rig, Instant::now()).await;
    rig.runtime.retire_renderer();
    let before = (frames(&rig).len(), written(&rig));
    tick(&rig, Instant::now()).await;
    assert_eq!(
        (frames(&rig).len(), written(&rig)),
        before,
        "the stale recovery wrote after the new renderer ended"
    );
    assert_eq!(
        super::super::lighting_policy::published(&rig).await["lightingRendererOwnership"],
        4,
        "no renderer, no fault"
    );
    rig.stop().await;
}

/// The renderer ending without a write (Stop, a low-power crossing) drops it
/// too.
#[tokio::test]
async fn every_other_end_of_the_renderer_drops_the_recovery() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    rig.runtime.retire_renderer();
    assert!(!rig.runtime.recovery_owed_for_tests(), "retire drops it");
    rig.stop().await;
}

/// A renderer a recovery drew owes none: its own frame refused unsent ends it
/// as Faulted without arming another, so a persistent refusal is one retry
/// and not a loop at the origin tick's rate.
#[tokio::test]
async fn a_recovered_renderer_is_not_recovered_again() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = refuse_one_frame(&rig).await;
    tick(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "the recovery drew once");
    assert!(rig.runtime.recovered_for_tests());
    // Every later frame is refused before submission.
    rig.port.state.lock().unwrap().matrix_refuse = Some(frames(&rig).len() + 1);
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(3, 4, [0, 255, 0])
        )
        .await,
        answer(domain::AMBIENT_FAILED)
    );
    assert!(!rig.runtime.recovery_owed_for_tests(), "no second recovery");
    assert!(!rig.runtime.recovered_for_tests());
    let after = frames(&rig).len();
    for _ in 0..3 {
        tick(&rig, Instant::now()).await;
    }
    assert_eq!(frames(&rig).len(), after, "no retry loop");
    assert_eq!(
        super::super::lighting_policy::published(&rig).await["lightingRendererOwnership"],
        9,
        "Faulted until the next request"
    );
    // A request draws a new renderer, which a later refusal may recover again.
    assert_eq!(set(&rig, 5, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    rig.stop().await;
}

/// A frame that may have been submitted owes no recovery even with the
/// renderer still owned when it ends (`end_faulted` arms only for Unsent).
#[tokio::test]
async fn only_a_frame_known_unsent_arms_the_recovery() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    rig.runtime.end_faulted_for_tests(Unwritten::InDoubt);
    assert!(!rig.runtime.recovery_owed_for_tests());
    assert_eq!(set(&rig, 2, &ambient()).await, (1, RENDERED.into()));
    rig.runtime.end_faulted_for_tests(Unwritten::Unsent);
    assert!(rig.runtime.recovery_owed_for_tests());
    rig.stop().await;
}

/// A locked console keeps the recovery owed and writes nothing; it runs once
/// the session unlocks. The restore slice admits the locked console
/// (`lighting_restore::a_locked_console_session_is_recovered_at_once`).
#[cfg(not(feature = "service-lighting-restore-v1"))]
#[tokio::test]
async fn a_locked_console_keeps_the_recovery_owed_until_it_unlocks() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = refuse_one_frame(&rig).await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.console_locked.store(true, Ordering::Release);
    tick(&rig, Instant::now()).await;
    tick(&rig, Instant::now()).await;
    assert!(rig.runtime.recovery_owed_for_tests(), "kept while locked");
    assert_eq!(frames(&rig).len(), drawn);
    rig.custody.console_locked.store(false, Ordering::Release);
    tick(&rig, Instant::now()).await;
    assert!(!rig.runtime.recovery_owed_for_tests());
    assert_eq!(frames(&rig).len(), drawn + 1, "recovered once unlocked");
    rig.stop().await;
}

/// A competing controller ends the recovery without a write, as managed's
/// refreshed controller inventory does.
#[tokio::test]
async fn a_competing_controller_ends_the_recovery_unwritten() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = refuse_one_frame(&rig).await;
    rig.custody.controller.store(true, Ordering::Release);
    tick(&rig, Instant::now()).await;
    assert!(!rig.runtime.recovery_owed_for_tests(), "ended");
    rig.custody.controller.store(false, Ordering::Release);
    tick(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn, "and never written");
    rig.stop().await;
}

/// Q7: the active console session's own frames continue while the session
/// is locked; the stream and an input frame agree. A request from another
/// session never reaches the runtime.
#[tokio::test]
async fn a_locked_console_session_keeps_streaming_its_frames() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    rig.custody.console_locked.store(true, Ordering::Release);
    tick(&rig, Instant::now()).await;
    let drawn = frames(&rig).len();
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert_eq!(frames(&rig).len(), drawn + 1);
    rig.custody.console_locked.store(false, Ordering::Release);
    rig.stop().await;
}

/// A caller outside the active console pair when it connects gets managed's failure
/// response and writes nothing (`a_caller_that_loses_the_session_is_refused_and_closed`
/// covers one that loses the session after it connected).
#[tokio::test]
async fn another_session_is_refused_before_the_runtime() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    let other = Caller {
        control_session: Some(9),
        ..USER
    };
    let request = serde_json::from_slice::<Value>(&ambient_frame(2, 3, [255, 0, 0])).unwrap();
    let response = tokio::time::timeout(
        Duration::from_secs(10),
        super::super::lighting_policy::exchange_as(&rig, &request, other),
    )
    .await
    .expect("the refusal closes the connection");
    let text = String::from_utf8_lossy(&response);
    assert!(
        text.contains(r#""success":false"#)
            && text.contains("Another Windows session currently controls OpenBlade hardware."),
        "{text}"
    );
    assert_eq!(frames(&rig).len(), drawn);
    rig.stop().await;
}

mod connections {
    use super::*;
    use tokio::io::{AsyncReadExt, duplex};

    async fn open(rig: &Rig, subscriptions: &Rc<Subscriptions>) -> (DuplexStream, JoinHandle) {
        let (client, server) = duplex(65536);
        let source = rig.source.clone();
        let publications = source.lock().await.publications();
        let served = serve_connection(
            Box::new(SidStream {
                inner: test_stream(server, USER, Fault::None),
                sid: SID.to_owned(),
            }),
            source,
            publications,
            subscriptions.clone(),
        );
        (client, Box::pin(served))
    }
    type JoinHandle = std::pin::Pin<Box<dyn Future<Output = Result<(), ExchangeError>>>>;
    use tokio::io::DuplexStream;

    async fn exchange(client: &mut DuplexStream, payload: &[u8]) -> Value {
        crate::service_frame::write_payload(client, payload)
            .await
            .unwrap();
        let bytes = crate::service_frame::read_payload(client).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// One connection carries many pulses, then closes on a request of
    /// another class with managed's Failed text; there is no read deadline
    /// between requests.
    #[tokio::test]
    async fn a_stream_connection_keeps_one_class_and_closes_on_another() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, &reactive()).await, (1, RENDERED.into()));
        let subscriptions = Rc::new(Subscriptions::new(2));
        let (mut client, served) = open(&rig, &subscriptions).await;
        let script = async {
            for n in 0..3 {
                let reply = exchange(&mut client, &pulse(10 + n, 5)).await;
                assert_eq!(
                    reply["result"]["message"],
                    domain::PULSE_APPLIED.message,
                    "{reply}"
                );
                // Longer than a read deadline of one request.
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let reply = exchange(&mut client, &mute(20, true)).await;
            assert_eq!(reply["success"], false);
            assert_eq!(
                reply["error"],
                "A lighting input stream accepts only one request type."
            );
            assert!(reply["result"].is_null(), "{reply}");
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty(), "the connection closes");
        };
        let (served, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(served, script)
        })
        .await
        .expect("the class lock closes the connection");
        assert!(served.is_ok());
        assert_eq!(rig.runtime.pulses_queued_for_tests(), Some(3));
        rig.stop().await;
    }

    /// A caller that loses the active console session between frames gets
    /// managed's failure response (`Success: false`) with its text, and the
    /// connection closes; the frame writes nothing. It must not hang: a
    /// connection left open reads until the producer closes it.
    #[tokio::test]
    async fn a_caller_that_loses_the_session_is_refused_and_closed() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
        let drawn = frames(&rig).len();
        let session = Rc::new(Cell::new(USER.control_session));
        let authority: ControlSession = {
            let session = session.clone();
            Rc::new(move || Ok(session.get()))
        };
        let (mut client, server) = duplex(65536);
        let source = rig.source.clone();
        let publications = source.lock().await.publications();
        let served = serve_connection(
            Box::new(SidStream {
                inner: test_stream_with_authority(server, USER, Fault::None, authority),
                sid: SID.to_owned(),
            }),
            source,
            publications,
            Rc::new(Subscriptions::new(2)),
        );
        let script = async {
            let reply = exchange(&mut client, &ambient_frame(1, 3, [255, 0, 0])).await;
            assert_eq!(reply["result"]["status"], 1, "{reply}");
            session.set(Some(9));
            let reply = exchange(&mut client, &ambient_frame(2, 4, [0, 255, 0])).await;
            assert_eq!(reply["success"], false, "{reply}");
            assert_eq!(
                reply["error"],
                "Another Windows session currently controls OpenBlade hardware."
            );
            assert!(reply["result"].is_null(), "{reply}");
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty(), "the connection closes");
        };
        let both = async { tokio::join!(served, script) };
        let (served, ()) = tokio::time::timeout(Duration::from_secs(10), both)
            .await
            .expect("the refusal closes the connection");
        assert!(served.is_ok());
        assert_eq!(frames(&rig).len(), drawn + 1, "only the first frame drew");
        rig.stop().await;
    }

    /// Two stream connections hold the slots; a third is refused with
    /// CapacityUnavailable and managed's text, and a freed slot is reusable.
    #[tokio::test]
    async fn a_third_lighting_stream_is_refused_at_capacity() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, &reactive()).await, (1, RENDERED.into()));
        let subscriptions = Rc::new(Subscriptions::new(2));
        let (mut first, served_first) = open(&rig, &subscriptions).await;
        let (mut second, served_second) = open(&rig, &subscriptions).await;
        let (mut third, served_third) = open(&rig, &subscriptions).await;
        let script = async {
            exchange(&mut first, &pulse(1, 5)).await;
            exchange(&mut second, &pulse(2, 5)).await;
            let refused = exchange(&mut third, &pulse(3, 5)).await;
            assert_eq!(refused["success"], false);
            assert_eq!(
                refused["error"],
                "The service has reached its lighting stream capacity."
            );
            assert_eq!(refused["errorCode"], 0);
            drop(first);
            drop(second);
        };
        let (a, b, c, ()) = tokio::join!(served_first, served_second, served_third, script);
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        let (mut again, served) = open(&rig, &subscriptions).await;
        let script = async {
            let reply = exchange(&mut again, &pulse(4, 5)).await;
            assert_eq!(reply["success"], true);
            drop(again);
        };
        let (served, ()) = tokio::join!(served, script);
        assert!(served.is_ok());
        rig.stop().await;
    }

    /// A Failed operation result is an ordinary reply, as managed's (its
    /// `Success` is true): only a transport failure closes the connection, so
    /// the stream serves the next frame, here refused with no renderer.
    #[tokio::test]
    async fn a_failed_result_keeps_the_stream_open() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
        let drawn = frames(&rig).len();
        rig.port.state.lock().unwrap().matrix_refuse = Some(drawn + 1);
        let subscriptions = Rc::new(Subscriptions::new(2));
        let (mut client, served) = open(&rig, &subscriptions).await;
        let script = async {
            let reply = exchange(&mut client, &ambient_frame(1, 3, [255, 0, 0])).await;
            assert_eq!(reply["result"]["status"], 3);
            let next = exchange(&mut client, &ambient_frame(2, 3, [255, 0, 0])).await;
            assert_eq!(next["success"], true, "{next}");
            assert_eq!(next["result"]["status"], 2, "blocked: no renderer");
            drop(client);
        };
        let (served, ()) = tokio::join!(served, script);
        assert!(served.is_ok());
        rig.stop().await;
    }
}

async fn ownership(rig: &Rig) -> Value {
    super::super::lighting_policy::published(rig).await["lightingRendererOwnership"].clone()
}

/// The mark that bounds a recovery lasts until the renderer the recovery
/// drew has had a frame written: then a later transient refusal is owed its
/// own recovery again, as managed's is, while a refusal that persists (the
/// recovered renderer's first frame fails) stays one recovery.
#[tokio::test]
async fn a_written_frame_clears_the_recovered_mark() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    tick(&rig, Instant::now()).await;
    assert!(rig.runtime.recovered_for_tests(), "drawn by the recovery");
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(3, 4, [0, 255, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert!(!rig.runtime.recovered_for_tests(), "a frame was written");
    refuse_one_frame(&rig).await;
    rig.stop().await;
}

/// The control: a renderer a user request drew anew is not a recovered one,
/// so its first refused frame is owed a recovery.
#[tokio::test]
async fn a_redrawn_renderer_is_recovered_again() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    tick(&rig, Instant::now()).await;
    assert!(rig.runtime.recovered_for_tests());
    assert_eq!(set(&rig, 3, &reactive()).await, (1, RENDERED.into()));
    assert_eq!(set(&rig, 4, &ambient()).await, (1, RENDERED.into()));
    assert!(!rig.runtime.recovered_for_tests(), "drawn by a request");
    refuse_one_frame(&rig).await;
    rig.stop().await;
}

/// An animation that draws nothing (a failed random source) ends as every
/// unwritten frame does: `Faulted`, one recovery, and none for the renderer
/// the recovery draws when it fails the same way. The stream path.
#[tokio::test]
async fn a_stream_animation_that_draws_nothing_is_recovered_once() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    // Each animation gets one cycle colour: its source fails at the second
    // cycle, 7 s after the effect starts.
    rig.runtime.script_lighting_random(|| {
        Box::new(ScriptedRandom {
            indices: [3].into(),
            seed: [7; 32],
            draws: Arc::new(AtomicUsize::new(0)),
        })
    });
    assert_eq!(set(&rig, 1, RANDOM_BREATHING).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    let (_, _, started) = due(&rig);
    let later = started + Duration::from_secs(8);
    tick(&rig, later).await;
    rig.runtime.stream_frame(later).await.unwrap();
    assert_eq!(frames(&rig).len(), drawn, "nothing was sent");
    assert!(rig.runtime.stream_due_for_tests().is_none(), "ended");
    assert!(rig.runtime.recovery_owed_for_tests());
    assert!(!rig.runtime.lighting_latched_for_tests());
    tick(&rig, Instant::now()).await;
    assert_eq!(frames(&rig).len(), drawn + 1, "the recovery drew");
    assert!(rig.runtime.recovered_for_tests());
    // The recovered renderer fails the same way at its second cycle.
    let (_, _, started) = rig.runtime.stream_due_for_tests().expect("recovered");
    let later = started + Duration::from_secs(8);
    tick(&rig, later).await;
    rig.runtime.stream_frame(later).await.unwrap();
    assert!(rig.runtime.stream_due_for_tests().is_none());
    assert!(!rig.runtime.recovery_owed_for_tests(), "owes none");
    let after = (frames(&rig).len(), written(&rig));
    for _ in 0..3 {
        tick(&rig, Instant::now()).await;
    }
    assert_eq!((frames(&rig).len(), written(&rig)), after, "no loop");
    assert_eq!(ownership(&rig).await, 9, "Faulted until the next request");
    rig.stop().await;
}

/// The same end through the input path: a mute redraw whose animation draws
/// nothing replies Failed, restores the flag and owes one recovery.
#[tokio::test]
async fn an_input_animation_that_draws_nothing_is_recovered_once() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.runtime.script_lighting_random(|| {
        Box::new(ScriptedRandom {
            indices: [3].into(),
            seed: [7; 32],
            draws: Arc::new(AtomicUsize::new(0)),
        })
    });
    assert_eq!(set(&rig, 1, RANDOM_BREATHING).await, (1, RENDERED.into()));
    let drawn = frames(&rig).len();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(8)).await;
    tick(&rig, Instant::now()).await;
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(2, true)).await,
        answer(domain::MUTE_FAILED)
    );
    assert_eq!(frames(&rig).len(), drawn, "nothing was sent");
    assert!(rig.runtime.stream_due_for_tests().is_none(), "ended");
    assert!(rig.runtime.recovery_owed_for_tests());
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(ownership(&rig).await, 9);
    // The paused clock only brought the second cycle forward. The recovery
    // runs on the real clock: a paused one can auto-advance past its budget
    // while the fixture's blocking reads run on a loaded host. A tick that
    // finds the operation gate busy skips and leaves the recovery owed, so
    // give it a few ticks; it still draws exactly once.
    tokio::time::resume();
    for _ in 0..5 {
        if !rig.runtime.recovery_owed_for_tests() {
            break;
        }
        tick(&rig, Instant::now()).await;
    }
    assert_eq!(frames(&rig).len(), drawn + 1, "the recovery drew");
    assert!(rig.runtime.recovered_for_tests());
    rig.stop().await;
}

/// A session frame answered Busy is not stored: a later redraw of what the
/// animation holds does not draw it.
#[tokio::test]
async fn a_busy_session_frame_stores_nothing() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let held = rig.runtime.hold_lighting_gate_for_tests();
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0])
        )
        .await,
        answer(domain::INPUT_BUSY)
    );
    drop(held);
    // A fresh clean reading, then a mute redraw of what the animation holds.
    tick(&rig, Instant::now()).await;
    let drawn = frames(&rig).len();
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(3, true)).await,
        answer(domain::mute_applied(true))
    );
    assert_eq!(frames(&rig).len(), drawn + 1, "the redraw drew");
    assert!(
        last(&rig)
            .slots()
            .iter()
            .enumerate()
            .all(|(slot, color)| slot == 2 || *color != RED),
        "a Busy frame was stored and drawn later"
    );
    rig.stop().await;
}

/// A mute change answered Busy leaves no flag, so a later frame does not draw
/// the indicator, and its reply says the indicator was not changed.
#[tokio::test]
async fn a_busy_mute_sets_no_flag() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let held = rig.runtime.hold_lighting_gate_for_tests();
    let started = Instant::now();
    assert_eq!(
        send(&rig, "setPlaybackMuteIndicator", mute(2, true)).await,
        answer(domain::MUTE_BUSY)
    );
    assert!(started.elapsed() >= Duration::from_millis(450));
    drop(held);
    tick(&rig, Instant::now()).await;
    let drawn = frames(&rig).len();
    assert_eq!(
        send(
            &rig,
            "pushAmbientLightingFrame",
            ambient_frame(3, 5, [0, 255, 0])
        )
        .await,
        answer(domain::AMBIENT_APPLIED)
    );
    assert_eq!(frames(&rig).len(), drawn + 1, "the push drew");
    assert_ne!(last(&rig).slots()[2], RED, "a Busy mute left its flag");
    rig.stop().await;
}

/// L1: a recovery owed when a suspend and a resume both arrive before the
/// next origin tick finds the gate free is cleared: nothing owns the
/// keyboard, so no renderer's boundary generation notices it, and the
/// recovery carries its own.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_recovery_owed_across_a_boundary_no_tick_saw_is_dropped() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    const RESUME: u32 = 18;
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    refuse_one_frame(&rig).await;
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    rig.custody.lifecycle.ingress(POWER, RESUME);
    rig.custody.scoped_fresh.store(false, Ordering::Release);
    assert!(rig.runtime.recovery_owed_for_tests());
    let before = (frames(&rig).len(), written(&rig));
    tick(&rig, Instant::now()).await;
    assert_eq!((frames(&rig).len(), written(&rig)), before, "no write");
    assert!(!rig.runtime.recovery_owed_for_tests(), "dropped");
    rig.stop().await;
}

/// T-a: the Fan Stop fences of the input. While the guardian blocks ordinary
/// hardware a pulse, a session frame and a mute change draw nothing, and a
/// fence that arrives while a request waits on the gate still stops its
/// frame (the check after the wait, not only the ladder's).
#[cfg(feature = "service-fan-stop-guardian-client-v1")]
mod fenced {
    use super::super::super::fan_stop_guardian::{Guarded, guarded};
    use super::*;

    async fn owned(settings: &str) -> Guarded {
        let guarded = guarded();
        lit(&guarded.rig, [0x40, 1, 0]);
        assert_eq!(set(&guarded.rig, 1, settings).await, (1, RENDERED.into()));
        guarded
    }

    #[tokio::test]
    async fn a_pulse_is_refused_while_the_guardian_blocks_hardware() {
        let guarded = owned(&reactive()).await;
        let lease = guarded
            .rig
            .reader
            .delegate_fan_stop()
            .await
            .expect("a delegation");
        let reply = send(&guarded.rig, "pulseReactiveKey", pulse(2, 5)).await;
        assert_eq!(
            reply,
            (
                2,
                "Key-triggered lighting input is blocked while laptop controls are unavailable."
                    .into()
            )
        );
        assert_eq!(guarded.rig.runtime.pulses_queued_for_tests(), Some(0));
        drop(lease);
        assert_eq!(
            send(&guarded.rig, "pulseReactiveKey", pulse(3, 5)).await,
            answer(domain::PULSE_APPLIED)
        );
        guarded.rig.stop().await;
    }

    #[tokio::test]
    async fn a_frame_and_a_mute_are_refused_while_the_guardian_blocks_hardware() {
        let guarded = owned(&ambient()).await;
        let rig = &guarded.rig;
        let drawn = frames(rig).len();
        let lease = rig.reader.delegate_fan_stop().await.expect("a delegation");
        let frame = send(
            rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0]),
        )
        .await;
        assert_eq!(
            frame,
            (
                2,
                "Ambient Awareness is blocked while laptop controls are unavailable.".into()
            )
        );
        let muted = send(rig, "setPlaybackMuteIndicator", mute(3, true)).await;
        assert_eq!(
            muted,
            (
                2,
                "Playback mute indication is blocked while laptop controls are unavailable.".into()
            )
        );
        assert_eq!(frames(rig).len(), drawn, "nothing drew");
        drop(lease);
        rig.stop().await;
    }

    /// The fence arrives after the ladder admitted the request and before it
    /// has the gate: the frame is still not drawn.
    #[tokio::test]
    async fn a_fence_that_arrives_while_a_frame_waits_on_the_gate_stops_it() {
        let guarded = owned(&ambient()).await;
        let rig = &guarded.rig;
        let drawn = frames(rig).len();
        let held = rig.runtime.hold_lighting_gate_for_tests();
        let request = send(
            rig,
            "pushAmbientLightingFrame",
            ambient_frame(2, 3, [255, 0, 0]),
        );
        let fence = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let lease = rig.reader.delegate_fan_stop().await.expect("a delegation");
            drop(held);
            lease
        };
        let (reply, lease) = tokio::join!(request, fence);
        assert_ne!(reply, answer(domain::AMBIENT_APPLIED), "{reply:?}");
        assert_ne!(reply, answer(domain::INPUT_BUSY), "the gate was freed");
        assert_eq!(frames(rig).len(), drawn, "nothing drew");
        drop(lease);
        rig.stop().await;
    }
}

/// The control for the boundary check: with a lifecycle reading composed and
/// no suspend or resume since the frame failed, the recovery still runs.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_recovery_under_an_unchanged_boundary_runs() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    assert_eq!(set(&rig, 1, &ambient()).await, (1, RENDERED.into()));
    let drawn = refuse_one_frame(&rig).await;
    tick(&rig, Instant::now()).await;
    assert!(!rig.runtime.recovery_owed_for_tests());
    assert_eq!(frames(&rig).len(), drawn + 1, "the recovery drew");
    rig.stop().await;
}
