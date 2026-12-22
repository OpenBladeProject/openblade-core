//! Slice L3 on exact RZ09-0581 through the installed dispatcher: the animated
//! effects on the Service's matrix stream, `stepKeyboardBrightness` and
//! `setLightingRefreshRate`. The stream is driven frame by frame
//! (`Runtime::stream_frame`) on named instants, so no test depends on how fast
//! the host runs it.
use super::*;
use crate::discovery::performance::{
    Animation, Effect, FailingRandom, MatrixReport, Overlay, Random, RefreshRate, Rgb,
    ScriptedRandom, SystemRandom, stream_report,
};
use crate::installed::readiness::thermal_mutation::StreamNext::{At, Wake};
use openblade_protocol::lighting::matrix::MatrixFrame;

const RENDERED: &str =
    "Lighting command completed, but this laptop does not report the resulting state.";
const PENDING: &str =
    "Lighting was not written because OpenBlade must confirm the current laptop state first.";
const SPECTRUM: &str = r#"{"effect":2,"color":{"red":0,"green":0,"blue":0},"brightness":50,"parameters":{"kind":"spectrumCycling"},"logoMode":null}"#;
const WAVE: &str = r#"{"effect":7,"color":{"red":0,"green":0,"blue":0},"brightness":50,"parameters":{"kind":"wave","direction":1},"logoMode":null}"#;
const RANDOM_BREATHING: &str = r#"{"effect":3,"color":{"red":0,"green":0,"blue":0},"brightness":50,"parameters":{"kind":"breathing","colorMode":2,"primaryColor":null,"secondaryColor":null},"logoMode":null}"#;
const STATIC: &str = r#"{"effect":1,"color":{"red":200,"green":10,"blue":5},"brightness":10,"parameters":{"kind":"static","color":{"red":200,"green":10,"blue":5}},"logoMode":null}"#;

fn request(n: u8, settings: &str) -> Vec<u8> {
    format!(
        r#"{{"operation":"setLightingOverride","version":93,"requestId":"aaaaaaaa-bbbb-cccc-dddd-{n:012}","value":{{"value":{settings},"lifetime":1}}}}"#
    )
    .into_bytes()
}
async fn set(rig: &Rig, n: u8, settings: &str) -> (i64, String) {
    let response = rig
        .request_payload("setLightingOverride", request(n, settings), USER, SID)
        .await;
    reply(&response)
}
fn reply(response: &Value) -> (i64, String) {
    let result = &response["result"];
    (
        result["status"].as_i64().unwrap(),
        result["message"].as_str().unwrap().to_owned(),
    )
}
fn lit(rig: &Rig, lighting: [u8; 3]) {
    rig.port.state.lock().unwrap().lighting = lighting;
}
fn sent(rig: &Rig) -> Vec<(u8, bool)> {
    let s = rig.port.state.lock().unwrap();
    s.lighting_sent.iter().map(|s| (s.0, s.2)).collect()
}
/// The matrix frames submitted, decoded: the transaction byte is the
/// transport's.
fn frames(rig: &Rig) -> Vec<MatrixFrame> {
    let s = rig.port.state.lock().unwrap();
    s.matrix_frames
        .iter()
        .map(|frame| decoded(&frame.1))
        .collect()
}
fn decoded(report: &MatrixReport) -> MatrixFrame {
    openblade_protocol::lighting::matrix::decode_feature_report(report)
        .expect("a valid matrix report")
        .1
}
fn retired(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().stream_retired
}
/// Whether the stream's collection is open.
fn lease(rig: &Rig) -> bool {
    rig.port.state.lock().unwrap().stream_lease
}
/// The animated stream's next deadline, effect and start.
fn due(rig: &Rig) -> (Instant, Effect, Instant) {
    rig.runtime
        .stream_due_for_tests()
        .expect("an animated renderer")
}
/// Ticks of 100 ns from `started` to `at`, as managed's stopwatch counts.
fn ticks(started: Instant, at: Instant) -> i64 {
    i64::try_from(at.duration_since(started).as_nanos() / 100).unwrap()
}
/// The frame `effect` draws at `elapsed` on the default (ANSI) layout.
fn expected(effect: Effect, color: Rgb, random: Box<dyn Random>, elapsed: i64) -> MatrixFrame {
    let mut animation = Animation::new(effect, color, random).unwrap();
    decoded(&stream_report(&mut animation, 0, elapsed, &Overlay::default()).unwrap())
}
const BLACK: Rgb = Rgb {
    red: 0,
    green: 0,
    blue: 0,
};

/// One origin tick's lighting step at `at`: an animated renderer's clean
/// controller reading.
async fn tick(rig: &Rig, at: Instant) {
    let maintain = rig.source.lock().await.maintain_lighting(at);
    if let Some(maintain) = maintain {
        maintain.await.unwrap();
    }
}

/// Spectrum is drawn by the request's own job, first frame included, and
/// replied as managed's setter completion; the stream then draws each frame
/// at the time elapsed since the effect started, at managed's deadlines.
/// Every frame is managed's (the effect vectors pin the math).
#[tokio::test]
async fn an_animated_effect_streams_managed_frames_at_managed_deadlines() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await, (1, RENDERED.into()));
    let first = frames(&rig);
    assert_eq!(first.len(), 1);
    assert_eq!(
        first[0],
        expected(Effect::Spectrum, BLACK, Box::new(SystemRandom), 0)
    );
    let (next, effect, started) = due(&rig);
    assert_eq!(effect, Effect::Spectrum);
    assert_eq!(
        ticks(started, next),
        Animation::new(Effect::Spectrum, BLACK, Box::new(SystemRandom))
            .unwrap()
            .next_delay(0, RefreshRate::ThirtyHz)
            .unwrap()
    );
    // Not yet due: nothing is sent, and the deadline is returned.
    let early = next - Duration::from_millis(1);
    assert_eq!(rig.runtime.stream_frame(early).await.unwrap(), At(next));
    assert_eq!(frames(&rig).len(), 1);
    // Due: the frame at that instant's elapsed time.
    let At(after) = rig.runtime.stream_frame(next).await.unwrap() else {
        panic!("the stream continues");
    };
    let frames_now = frames(&rig);
    assert_eq!(frames_now.len(), 2);
    assert_eq!(
        frames_now[1],
        expected(
            Effect::Spectrum,
            BLACK,
            Box::new(SystemRandom),
            ticks(started, next)
        )
    );
    assert!(after > next, "the next deadline advances past the frame");
    assert_eq!(due(&rig).0, after);
    // The brightness and handshake went once, with the first frame.
    assert_eq!(sent(&rig).iter().filter(|s| s.1).count(), 2);
    rig.stop().await;
}

/// Each streamed effect is admitted by the table and continues on the
/// stream; a random palette is drawn once, from the injected source, when
/// the request starts the effect.
#[tokio::test]
async fn random_palettes_come_from_the_injected_source() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    let draws = Arc::new(AtomicUsize::new(0));
    let counted = draws.clone();
    rig.runtime.script_lighting_random(move || {
        Box::new(ScriptedRandom {
            indices: [3, 1, 4, 1, 5, 2, 6].into(),
            seed: [7; 32],
            draws: counted.clone(),
        })
    });
    assert_eq!(
        set(&rig, 1, RANDOM_BREATHING).await,
        (1, RANDOM_BREATHING_REPLY.into())
    );
    let drawn = draws.load(Ordering::Relaxed);
    assert!(drawn > 0);
    let random = Effect::Breathing {
        mode: crate::discovery::performance::ColorMode::Random,
        primary: None,
        secondary: None,
    };
    let scripted = || {
        Box::new(ScriptedRandom {
            indices: [3, 1, 4, 1, 5, 2, 6].into(),
            seed: [7; 32],
            draws: Arc::new(AtomicUsize::new(0)),
        })
    };
    assert_eq!(frames(&rig)[0], expected(random, BLACK, scripted(), 0));
    let (next, effect, _) = due(&rig);
    assert_eq!(effect, random);
    rig.runtime.stream_frame(next).await.unwrap();
    assert_eq!(frames(&rig).len(), 2);
    // Wave from the same stream, and a failed source, which managed's
    // generator throws for: the job draws the first frame before it sends
    // anything, so nothing is sent and nothing is in doubt.
    assert_eq!(set(&rig, 2, WAVE).await, (1, RENDERED.into()));
    assert_eq!(due(&rig).1, Effect::Wave { rightward: true });
    rig.runtime
        .script_lighting_random(|| Box::new(FailingRandom));
    let frames_before = frames(&rig).len();
    let setters = sent(&rig).iter().filter(|s| s.1).count();
    let (status, message) = set(&rig, 3, RANDOM_BREATHING).await;
    assert_eq!(status, 3);
    assert!(
        message.ends_with("no lighting setter was submitted."),
        "{message}"
    );
    assert_eq!(frames(&rig).len(), frames_before);
    assert_eq!(sent(&rig).iter().filter(|s| s.1).count(), setters);
    assert!(!rig.runtime.lighting_latched_for_tests());
    rig.stop().await;
}
const RANDOM_BREATHING_REPLY: &str = RENDERED;

/// Q1: the stream writes only under a clean competing-controller reading
/// from the origin tick no older than 1 s. A reading 1 s old is enough; one
/// older writes nothing, and the cadence continues without a frame until a
/// tick confirms a new one. Deliberate change from managed's per-write
/// inventory: a controller that appears between two ticks is seen at the
/// next tick, so up to one more second of frames can go.
#[tokio::test]
async fn a_clean_reading_older_than_a_second_writes_no_frame() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    let before = Instant::now();
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let at = Instant::now();
    // A controller that appears now is not inventoried per frame.
    rig.custody.controller.store(true, Ordering::Release);
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next).await.unwrap();
    assert_eq!(frames(&rig).len(), 2, "within 1 s of the request's reading");
    rig.custody.controller.store(false, Ordering::Release);
    // More than 1 s after the request's reading: nothing is sent, and the
    // stream waits for the tick that confirms a reading, its cadence kept.
    let stale = before.max(at) + Duration::from_millis(1_100);
    assert_eq!(rig.runtime.stream_frame(stale).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 2, "a stale reading writes nothing");
    let (later, _, _) = due(&rig);
    assert!(later > stale);
    // A tick at `stale` confirms a clean reading; the next frame goes, and
    // one 1 s after it still does.
    tick(&rig, stale).await;
    rig.runtime.stream_frame(later).await.unwrap();
    assert_eq!(frames(&rig).len(), 3);
    let (next, _, _) = due(&rig);
    let edge = stale + Duration::from_secs(1);
    assert!(next <= edge);
    rig.runtime.stream_frame(edge).await.unwrap();
    assert_eq!(frames(&rig).len(), 4, "a reading exactly 1 s old admits");
    // A tick whose capture is refused for any other reason leaves no clean
    // reading.
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    let refused = edge + Duration::from_millis(100);
    tick(&rig, refused).await;
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next.max(refused)).await.unwrap();
    assert_eq!(frames(&rig).len(), 4, "no clean reading, no frame");
    assert!(rig.runtime.stream_due_for_tests().is_some(), "still owned");
    rig.stop().await;
}

/// A competing controller in the origin tick's inventory retires the
/// animated renderer without a write, as managed's controller refresh
/// relinquishes lighting: the stream sends nothing more.
#[tokio::test]
async fn a_competing_controller_retires_the_stream_without_a_write() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let reports = sent(&rig).len();
    rig.custody.controller.store(true, Ordering::Release);
    tick(&rig, Instant::now()).await;
    assert_eq!(rig.runtime.stream_due_for_tests(), None);
    assert_eq!(retired(&rig), 1, "the stream's matrix lane is released");
    assert_eq!(
        rig.runtime
            .stream_frame(Instant::now() + Duration::from_secs(1))
            .await
            .unwrap(),
        Wake
    );
    assert_eq!((frames(&rig).len(), sent(&rig).len()), (1, reports));
    assert!(!rig.runtime.lighting_latched_for_tests());
    rig.stop().await;
}

/// A frame that may have been submitted without completing latches the
/// doubt and ends the stream; the next request resolves read-only. One
/// refused before submission ends the stream without the latch.
#[tokio::test]
async fn an_uncertain_frame_latches_and_a_refused_one_stops_the_stream() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    rig.port.state.lock().unwrap().matrix_refuse = Some(2);
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 1, "refused before submission");
    assert_eq!(rig.runtime.stream_due_for_tests(), None);
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(set(&rig, 2, SPECTRUM).await, (1, RENDERED.into()));
    assert_eq!(frames(&rig).len(), 2, "drawn anew");
    rig.port.state.lock().unwrap().matrix_fail = Some(3);
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 3);
    assert!(rig.runtime.lighting_latched_for_tests());
    assert_eq!(retired(&rig), 2);
    let setters = sent(&rig).iter().filter(|s| s.1).count();
    assert_eq!(set(&rig, 3, SPECTRUM).await, (2, PENDING.into()));
    assert_eq!(
        sent(&rig).iter().filter(|s| s.1).count(),
        setters,
        "the resolution writes nothing"
    );
    assert_eq!(frames(&rig).len(), 3, "nothing is replayed");
    rig.stop().await;
}

/// The cooling pad mirrors the frames the keyboard took: a refused one is not
/// counted as one.
#[cfg(feature = "service-cooling-pad-v1")]
#[tokio::test]
async fn a_frame_that_was_not_written_is_not_mirrored() {
    let rig = Rig::new(MemoryFiles::default());
    let mirror = rig.runtime.mirror_tap();
    let sequence = || mirror.latest().unwrap().sequence;
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let first = sequence();
    rig.runtime.stream_frame(due(&rig).0).await.unwrap();
    assert_eq!(sequence(), first + 1);
    rig.port.state.lock().unwrap().matrix_refuse = Some(3);
    rig.runtime.stream_frame(due(&rig).0).await.unwrap();
    assert!(mirror.latest().is_none(), "the renderer ended");
    assert_eq!(set(&rig, 2, SPECTRUM).await.0, 1);
    assert_eq!(sequence(), first + 2);
    rig.stop().await;
}

/// While a request or the origin tick holds the operation gate, the frame
/// is skipped and tried again one interval later: a visible pause, which
/// managed's stream (outside its operation gate) does not have.
#[tokio::test]
async fn a_held_gate_skips_the_frame_one_interval_later_divergence() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let (next, _, _) = due(&rig);
    let interval =
        Duration::from_nanos(u64::try_from(RefreshRate::ThirtyHz.interval()).unwrap() * 100);
    {
        let _held = rig.runtime.hold_lighting_gate_for_tests();
        assert_eq!(
            rig.runtime.stream_frame(next).await.unwrap(),
            At(next + interval)
        );
    }
    assert_eq!(frames(&rig).len(), 1);
    assert_eq!(due(&rig).0, next, "the deadline is not consumed");
    rig.runtime.stream_frame(next + interval).await.unwrap();
    assert_eq!(frames(&rig).len(), 2);
    rig.stop().await;
}

/// An animated request refused at any checkpoint of its job leaves no
/// stream drawing over what it may have changed, and never replays: a
/// possible submission latches, and no Spectrum stream survives a refused
/// Wave request unless the Wave job sent nothing.
#[tokio::test]
async fn an_animated_request_refused_mid_sequence_leaves_no_stale_stream() {
    for at in 1..200 {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
        let before = (sent(&rig).len(), frames(&rig).len());
        rig.custody.refuse_at.store(at, Ordering::Release);
        let (status, message) = set(&rig, 2, WAVE).await;
        rig.custody.refuse_at.store(0, Ordering::Release);
        rig.custody.fresh_refuse.store(false, Ordering::Release);
        if status == 1 {
            assert_eq!(due(&rig).1, Effect::Wave { rightward: true });
            rig.stop().await;
            assert!(at > 1, "every checkpoint was exercised");
            return;
        }
        let wrote = sent(&rig).len() > before.0 && sent(&rig)[before.0..].iter().any(|s| s.1)
            || frames(&rig).len() > before.1;
        if let Some((_, effect, _)) = rig.runtime.stream_due_for_tests() {
            assert_eq!(effect, Effect::Spectrum, "{at}: {message}");
            assert!(
                !wrote,
                "{at}: a stream kept over a changed keyboard: {message}"
            );
        }
        if rig.runtime.lighting_latched_for_tests() {
            let counted = (sent(&rig).len(), frames(&rig).len());
            assert_eq!(set(&rig, 3, WAVE).await, (2, PENDING.into()), "{at}");
            assert_eq!(frames(&rig).len(), counted.1, "{at}: nothing is replayed");
            assert!(
                sent(&rig)[counted.0..].iter().all(|s| !s.1),
                "{at}: the resolution writes nothing"
            );
        }
        rig.stop().await;
    }
    panic!("the Wave request never completed");
}

/// A suspend during an animated effect ends the stream at its next frame
/// without a write, and nothing is drawn after the resume: the trigger
/// composition's low-power gate, or the Driver-mode composition's own
/// reading of it (`Runtime::driver_mode_low_power`).
#[cfg(any(
    feature = "service-profile-triggers-v1",
    feature = "service-keyboard-driver-mode-v1"
))]
#[tokio::test]
async fn a_low_power_boundary_retires_the_stream_without_a_write() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    const RESUME: u32 = 18;
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let reports = sent(&rig).len();
    let (next, _, _) = due(&rig);
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!((frames(&rig).len(), sent(&rig).len()), (1, reports));
    assert_eq!(retired(&rig), 1);
    rig.custody.lifecycle.ingress(POWER, RESUME);
    rig.custody.scoped_fresh.store(false, Ordering::Release);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(
        frames(&rig).len(),
        1,
        "nothing owns the matrix after resume"
    );
    rig.stop().await;
}

/// Polls `future` once: whether it is still pending.
fn pending<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> bool {
    future
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
        .is_pending()
}

/// Review medium 1: an origin tick that lands while a stream frame is in
/// flight waits for that frame instead of skipping its clean reading, so
/// in-flight frames at every tick never age the reading past 1 s. Before
/// the fix two such ticks in a row froze the animation for about 0.5 s.
#[tokio::test]
async fn ticks_during_in_flight_frames_keep_the_clean_reading_and_the_stream_running() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    rig.runtime
        .set_frame_budget_for_tests(Duration::from_secs(60));
    let release = Arc::new(AtomicBool::new(false));
    let (_, _, started) = due(&rig);
    // Four ticks 500 ms apart, each landing on a frame in flight: without
    // their readings the frame 2 s on would find none younger than 1 s.
    for n in 1..=4u32 {
        let at = started + Duration::from_millis(500) * n;
        release.store(false, Ordering::Release);
        rig.port.state.lock().unwrap().stream_held = Some(release.clone());
        let (next, _, _) = due(&rig);
        let mut frame = std::pin::pin!(rig.runtime.stream_frame(next.max(at)));
        assert!(pending(frame.as_mut()), "{n}: the frame is in flight");
        let mut ticked = std::pin::pin!(tick(&rig, at));
        assert!(
            pending(ticked.as_mut()),
            "{n}: the tick waits for the frame"
        );
        release.store(true, Ordering::Release);
        assert!(matches!(frame.await.unwrap(), At(_)));
        ticked.await;
        assert_eq!(rig.runtime.stream_clean_for_tests(), Some(at), "{n}");
    }
    rig.port.state.lock().unwrap().stream_held = None;
    let written = frames(&rig).len();
    let (next, _, _) = due(&rig);
    let last = started + Duration::from_millis(2_400);
    rig.runtime.stream_frame(next.max(last)).await.unwrap();
    assert_eq!(frames(&rig).len(), written + 1, "no freeze");
    // A request holding the gate is still skipped, not waited for.
    let held = rig.runtime.hold_lighting_gate_for_tests();
    tick(&rig, last).await;
    drop(held);
    assert_eq!(
        rig.runtime.stream_clean_for_tests(),
        Some(started + Duration::from_secs(2))
    );
    rig.stop().await;
}

/// Review medium 3: a frame that outlasts its budget is in doubt. The doubt
/// latches, the renderer ends, the stream's frames are recalled, and the
/// operation gate is free again; nothing is sent later.
#[tokio::test]
async fn a_frame_outlasting_its_budget_latches_recalls_and_frees_the_gate() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    rig.runtime
        .set_frame_budget_for_tests(Duration::from_millis(20));
    let release = Arc::new(AtomicBool::new(false));
    rig.port.state.lock().unwrap().stream_held = Some(release);
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert!(rig.runtime.lighting_latched_for_tests());
    assert_eq!(rig.runtime.stream_due_for_tests(), None);
    assert_eq!(retired(&rig), 1, "its frames are recalled");
    drop(rig.runtime.hold_lighting_gate_for_tests());
    assert_eq!(frames(&rig).len(), 2);
    rig.stop().await;
}

/// Review medium 4: each frame takes the clean reading's frame admission
/// (`Fresh::authorize_frame`), so a refusal after the request writes no
/// frame even within the reading's second.
#[tokio::test]
async fn a_refused_frame_admission_writes_no_frame_within_the_second() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 1);
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next).await.unwrap();
    assert_eq!(frames(&rig).len(), 2, "the same reading admits again");
    rig.stop().await;
}

/// Review medium 4: a Windows power-kind change after the clean reading
/// writes no frame until a tick confirms a reading at the new generation.
#[tokio::test]
async fn a_power_generation_change_writes_no_frame_until_a_new_reading() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let flipped = !Fresh::on_battery(rig.custody.as_ref()).unwrap();
    rig.port.state.lock().unwrap().windows_on_battery = Some(Some(flipped));
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 1);
    tick(&rig, next).await;
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next).await.unwrap();
    assert_eq!(frames(&rig).len(), 2, "a reading at the new generation");
    rig.stop().await;
}

/// Review low 7: the stream's collection opens inside the request. One that
/// does not open stores the intent and refuses the request before any
/// setter; an animated renderer replacing another keeps it open, and a
/// request that leaves no animated renderer closes it.
#[tokio::test]
async fn the_stream_collection_opens_inside_the_request_and_stays_open_across_effects() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.port.state.lock().unwrap().stream_unopened = true;
    let (status, message) = set(&rig, 1, SPECTRUM).await;
    assert_eq!(
        (status, message.as_str()),
        (
            3,
            "Lighting override intent was stored. Hardware result: Lighting write was not applied: The keyboard matrix collection is unavailable; no lighting setter was submitted."
        )
    );
    assert!(sent(&rig).iter().all(|s| !s.1), "no setter");
    assert!(frames(&rig).is_empty());
    assert_eq!(rig.runtime.stream_due_for_tests(), None);
    assert!(!rig.runtime.lighting_latched_for_tests());
    assert_eq!(retired(&rig), 1, "the unopened request closes it");
    rig.port.state.lock().unwrap().stream_unopened = false;
    assert_eq!(set(&rig, 2, SPECTRUM).await, (1, RENDERED.into()));
    assert_eq!(set(&rig, 3, WAVE).await, (1, RENDERED.into()));
    assert_eq!(due(&rig).1, Effect::Wave { rightward: true });
    assert_eq!(retired(&rig), 1, "kept open across the effects");
    assert_eq!(set(&rig, 4, STATIC).await, (1, RENDERED.into()));
    assert_eq!(retired(&rig), 2, "no animated renderer is left");
    rig.stop().await;
}

/// Stop recalls the stream's frames, once, and waits for it to settle
/// before the keyboard release and the fan handback.
#[tokio::test]
async fn stop_recalls_and_settles_the_stream() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let state = rig.port.state.clone();
    rig.stop().await;
    let s = state.lock().unwrap();
    // The renderer's retire, then Stop's own, which never relies on the
    // session's record of an open collection.
    assert_eq!((s.stream_retired, s.stream_settles), (2, 1));
    assert!(!s.stream_lease);
}

/// Waits, for at most 10 s, until `done` holds.
async fn until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "not reached within 10 s");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Stop's stream settle takes only its own share of the drain. A stream
/// that never confirms it latches the doubt, and the fan handback, with the
/// keyboard release where Driver mode is composed, still runs within the
/// drain.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn an_unsettled_stream_at_stop_still_hands_the_fans_back_within_the_drain() {
    // Fans owned, and the keyboard claimed where Driver mode is composed.
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    let rig = {
        let rig = super::driver_mode_owner::fan_owner_rig().await;
        assert_eq!(rig.port.state.lock().unwrap().device_mode, 3, "Driver mode");
        rig
    };
    #[cfg(not(feature = "service-keyboard-driver-mode-v1"))]
    let rig = {
        let rig = fan_rig(0, 0);
        rig.get().await;
        let applied = rig.request(fan_request(143, Some(1), 3700)).await;
        assert_eq!(applied["result"]["status"], 1, "{applied}");
        rig
    };
    rig.origin.stop();
    rig.port.state.lock().unwrap().stream_unsettled = true;
    let deadline = Instant::now() + Duration::from_secs(4);
    let stopped = tokio::time::timeout(Duration::from_secs(10), async {
        rig.source.lock().await.drain_by(deadline).await
    })
    .await
    .expect("the settle takes only its share");
    stopped.unwrap();
    let state = rig.port.state.lock().unwrap();
    assert_eq!(state.fans, [0, 0], "handed back to Automatic");
    assert_eq!(state.stream_settles, 1);
    #[cfg(feature = "service-keyboard-driver-mode-v1")]
    assert_eq!(state.device_mode, 0, "the keyboard is released");
    drop(state);
    assert!(rig.runtime.lighting_latched_for_tests(), "in doubt");
}

/// A request's open has its own bound within the request. One that never
/// answers is recalled, which cancels its selection, and the request stores
/// its intent and replies that the matrix collection is unavailable, before
/// any setter and well before the request's deadline.
#[tokio::test]
async fn a_hung_open_is_recalled_and_refuses_before_any_setter() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.port.state.lock().unwrap().stream_open_hang = true;
    let begun = Instant::now();
    let (status, message) = tokio::time::timeout(Duration::from_secs(10), set(&rig, 1, SPECTRUM))
        .await
        .expect("the open is bounded");
    assert_eq!(
        (status, message.as_str()),
        (
            3,
            "Lighting override intent was stored. Hardware result: Lighting write was not applied: The keyboard matrix collection is unavailable; no lighting setter was submitted."
        )
    );
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "{:?}",
        begun.elapsed()
    );
    assert!(sent(&rig).iter().all(|s| !s.1), "no setter");
    assert!(frames(&rig).is_empty());
    assert_eq!(retired(&rig), 1, "recalled once");
    assert!(!rig.runtime.lighting_latched_for_tests());
    rig.stop().await;
}

/// Spectrum streaming on after a Wave request whose open outlasted its
/// bound: the hung open was recalled, which closed the lease, the request
/// kept the previous renderer, and Spectrum's next frame reopened the lease
/// on the lane.
async fn spectrum_after_a_hung_wave_open(rig: &Rig) {
    lit(rig, [0x40, 1, 0]);
    assert_eq!(set(rig, 1, SPECTRUM).await.0, 1);
    rig.port.state.lock().unwrap().stream_open_hang = true;
    let (status, _) = tokio::time::timeout(Duration::from_secs(10), set(rig, 2, WAVE))
        .await
        .expect("the open is bounded");
    rig.port.state.lock().unwrap().stream_open_hang = false;
    assert_eq!(status, 3);
    assert_eq!(
        due(rig).1,
        Effect::Spectrum,
        "the previous renderer is kept"
    );
    assert_eq!(
        (retired(rig), lease(rig)),
        (1, false),
        "the open was recalled"
    );
    let (next, _, _) = due(rig);
    tick(rig, next).await;
    let (next, _, _) = due(rig);
    assert!(matches!(
        rig.runtime.stream_frame(next).await.unwrap(),
        At(_)
    ));
    assert!(lease(rig), "the frame reopened the lease");
}

/// Review F1: a lease a frame reopened after a recalled open still closes
/// with the next request that leaves no animated renderer.
#[tokio::test]
async fn a_static_request_after_a_hung_open_over_an_animation_closes_the_lease() {
    let rig = Rig::new(MemoryFiles::default());
    spectrum_after_a_hung_wave_open(&rig).await;
    assert_eq!(set(&rig, 3, STATIC).await.0, 1);
    assert!(rig.runtime.stream_due_for_tests().is_none());
    assert_eq!((retired(&rig), lease(&rig)), (2, false));
    rig.stop().await;
}

/// Review F1: Stop after the same sequence recalls a frame still queued on
/// the lane, which is never issued, and closes the lease.
#[tokio::test]
async fn stop_after_a_hung_open_over_an_animation_recalls_a_queued_frame() {
    let rig = Rig::new(MemoryFiles::default());
    spectrum_after_a_hung_wave_open(&rig).await;
    let (written, recalls) = (frames(&rig).len(), retired(&rig));
    let release = Arc::new(AtomicBool::new(false));
    rig.port.state.lock().unwrap().stream_queued = Some(release.clone());
    let (next, _, _) = due(&rig);
    let frame = rig.runtime.stream_frame(next);
    let unqueue = async {
        until(|| retired(&rig) > recalls).await;
        release.store(true, Ordering::Release);
    };
    let (step, (), ()) = tokio::join!(frame, rig.stop(), unqueue);
    assert_eq!(step.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), written, "the queued frame was recalled");
    assert!(!lease(&rig));
}

/// The origin tick waits for a gate a stream frame holds only until that
/// frame's deadline; past it, the tick ends without a reading.
#[tokio::test]
async fn the_tick_waits_for_a_frame_only_until_its_deadline() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let (_, _, started) = due(&rig);
    let clean = rig.runtime.stream_clean_for_tests();
    let held = rig.runtime.hold_lighting_gate_for_tests();
    rig.runtime
        .set_stream_hold_for_tests(Some(Instant::now() + Duration::from_millis(50)));
    let at = started + Duration::from_millis(500);
    let ticked = tokio::time::timeout(Duration::from_secs(10), tick(&rig, at)).await;
    assert!(ticked.is_ok(), "the tick ended at the frame's deadline");
    assert_eq!(rig.runtime.stream_clean_for_tests(), clean, "no reading");
    rig.runtime.set_stream_hold_for_tests(None);
    drop(held);
    rig.stop().await;
}

/// The effect starts at the new renderer's handshake (managed
/// `effectStartedTimestamp`): after the handshake's exchange was sent and
/// before the request's first frame, not when the request finished. The
/// Service and the jobs both run on the real clock here, as in production,
/// so their instants compare.
#[tokio::test]
async fn the_effect_starts_at_the_handshake_before_its_first_frame() {
    keep_real_clock();
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.port.state.lock().unwrap().lighting_real_clock = true;
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let (_, _, started) = due(&rig);
    let (handshake, first) = {
        let state = rig.port.state.lock().unwrap();
        let (sent, _) = state.matrix_frames[0];
        (state.sent_at[sent - 1], state.matrix_at[0])
    };
    assert!(
        handshake <= started,
        "started before the handshake was sent"
    );
    assert!(
        started <= first,
        "started {:?} after the first frame",
        started - first
    );
    rig.stop().await;
}

/// The stream loop itself: a frame refused for its admission leaves the
/// loop waiting, without a timer, until the origin tick confirms a clean
/// reading, whose notification resumes the frames. The test clock is paused
/// after the request, so the reading stays within its second whatever the
/// host's load: only the missing notification can stop the frames.
#[tokio::test]
async fn the_stream_loop_waits_for_the_tick_after_a_refused_reading() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    tokio::time::pause();
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    let runtime = rig.runtime.clone();
    let stream = async {
        let _ = runtime.run_lighting_stream().await;
    };
    let drive = async {
        // The loop's next frame, due within this, is refused.
        tokio::time::sleep(Duration::from_millis(300)).await;
        rig.custody.fresh_refuse.store(false, Ordering::Release);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(frames(&rig).len(), 1, "it waits for the tick");
        tick(&rig, Instant::now()).await;
        until(|| frames(&rig).len() > 1).await;
    };
    tokio::select! {
        () = stream => panic!("the stream loop ended"),
        () = drive => {}
    }
    rig.stop().await;
}

/// Each frame takes the custody's frame admission only. The full custody
/// authorization, whose loaded-origin, package and SCM verification the
/// production `ReadLease` runs, is the origin tick's, once.
#[tokio::test]
async fn frames_run_no_custody_verification_and_a_tick_runs_one() {
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let verified = || rig.custody.full_authorizations.load(Ordering::Acquire);
    let before = verified();
    for _ in 0..3 {
        let (next, _, _) = due(&rig);
        assert!(matches!(
            rig.runtime.stream_frame(next).await.unwrap(),
            At(_)
        ));
    }
    assert_eq!(frames(&rig).len(), 4);
    assert_eq!(verified(), before, "none per frame");
    let (next, _, _) = due(&rig);
    tick(&rig, next).await;
    assert_eq!(rig.runtime.stream_clean_for_tests(), Some(next));
    assert_eq!(verified(), before + 1, "one per tick");
    rig.stop().await;
}

/// Review F2: each frame checks the loaded origin's lifetime itself
/// (`mailbox_read::authorize_original_frame`), so once Stop or a lost trust
/// ends it, the next frame writes nothing though the tick's reading is
/// still fresh.
#[tokio::test]
async fn a_frame_after_the_origin_lifetime_ends_writes_nothing_within_the_second() {
    use crate::origin_lifetime::Lifetime;
    for end in [Lifetime::stop as fn(&Lifetime), Lifetime::lose_trust] {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
        let lifetime = Arc::new(Lifetime::default());
        *rig.custody.origin_for_fan.lock().unwrap() = Some(lifetime.clone());
        let (next, _, _) = due(&rig);
        assert!(matches!(
            rig.runtime.stream_frame(next).await.unwrap(),
            At(_)
        ));
        end(&lifetime);
        let (next, _, _) = due(&rig);
        assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
        assert_eq!(frames(&rig).len(), 2);
        *rig.custody.origin_for_fan.lock().unwrap() = None;
        rig.stop().await;
    }
}

/// Review F2: a session notice after the reading advances the lifecycle
/// epoch the frame admission pinned (`thermal_native::admit_frame`), so no
/// frame goes out until a tick takes a reading at the new epoch.
#[tokio::test]
async fn a_session_notice_refuses_frames_through_the_pinned_epoch() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_SESSIONCHANGE as SESSION;
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.custody.pinned_fresh.store(true, Ordering::Release);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    rig.custody.lifecycle.record(SESSION, None, 0);
    let (next, _, _) = due(&rig);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 1);
    tick(&rig, next).await;
    let (next, _, _) = due(&rig);
    assert!(matches!(
        rig.runtime.stream_frame(next).await.unwrap(),
        At(_)
    ));
    assert_eq!(frames(&rig).len(), 2, "a reading at the new epoch");
    rig.custody.pinned_fresh.store(false, Ordering::Release);
    rig.stop().await;
}

/// Without a low-power reading (no trigger or Driver-mode composition), a
/// suspend advances the lifecycle epoch the stream's admission pinned, so
/// no frame goes after it.
#[cfg(not(any(
    feature = "service-profile-triggers-v1",
    feature = "service-keyboard-driver-mode-v1"
)))]
#[tokio::test]
async fn a_suspend_refuses_every_frame_through_the_pinned_epoch() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    rig.custody.pinned_fresh.store(true, Ordering::Release);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    let (next, _, _) = due(&rig);
    rig.custody.lifecycle.ingress(POWER, SUSPEND);
    assert_eq!(rig.runtime.stream_frame(next).await.unwrap(), Wake);
    assert_eq!(frames(&rig).len(), 1);
    rig.custody.pinned_fresh.store(false, Ordering::Release);
    rig.stop().await;
}

/// `stepKeyboardBrightness` and `setLightingRefreshRate` decode only
/// managed's defined values.
#[test]
fn undefined_step_and_refresh_values_are_refused_by_the_codec() {
    use crate::service_status::StatusRequest;
    for request in [
        json!({"operation":"stepKeyboardBrightness","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000001","direction":2,"lifetime":0}),
        json!({"operation":"stepKeyboardBrightness","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000002","direction":0,"lifetime":2}),
        json!({"operation":"stepKeyboardBrightness","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000003","direction":-1,"lifetime":1}),
        json!({"operation":"setLightingRefreshRate","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000004","refreshRate":2}),
        json!({"operation":"setLightingRefreshRate","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000005","refreshRate":"60"}),
    ] {
        assert!(
            StatusRequest::decode(&serde_json::to_vec(&request).unwrap()).is_err(),
            "{request}"
        );
    }
    for request in [
        json!({"operation":"stepKeyboardBrightness","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000006","direction":1,"lifetime":1}),
        json!({"operation":"setLightingRefreshRate","version":93,"requestId":"cccccccc-bbbb-cccc-dddd-000000000007","refreshRate":1}),
    ] {
        let decoded = StatusRequest::decode(&serde_json::to_vec(&request).unwrap());
        assert_eq!(
            decoded.is_ok(),
            cfg!(feature = "service-profiles-v1"),
            "{request}"
        );
    }
}

#[cfg(feature = "service-profiles-v1")]
mod controls {
    use super::*;

    async fn step(rig: &Rig, n: u8, increase: bool, lifetime: u8) -> (i64, String) {
        let response = rig
            .request(json!({
                "operation": "stepKeyboardBrightness",
                "version": 93,
                "requestId": format!("dddddddd-bbbb-cccc-dddd-{n:012}"),
                "direction": u8::from(increase),
                "lifetime": lifetime,
            }))
            .await;
        reply(&response)
    }
    pub(super) async fn rate(rig: &Rig, n: u8, rate: u8) -> (i64, String) {
        let response = rig
            .request(json!({
                "operation": "setLightingRefreshRate",
                "version": 93,
                "requestId": format!("eeeeeeee-bbbb-cccc-dddd-{n:012}"),
                "refreshRate": rate,
            }))
            .await;
        reply(&response)
    }
    /// The lighting override in effect, as status publishes it.
    async fn override_member(rig: &Rig) -> Value {
        rig.get().await["status"]["lightingOverride"].clone()
    }
    fn brightness(rig: &Rig) -> u8 {
        rig.port.state.lock().unwrap().lighting[0]
    }

    /// A pending one-shot record refuses a brightness step with managed's
    /// pending message (ServiceControlRuntime.cs 15176), nothing sent; once
    /// the record is read, the step goes.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    #[tokio::test]
    async fn a_pending_one_shot_record_pauses_brightness_steps_until_read() {
        use super::super::one_shot::{PAUSED, pend, reconcile};
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, STATIC).await, (1, RENDERED.into()));
        pend(&rig).await;
        let reports = sent(&rig).len();
        assert_eq!(step(&rig, 2, true, 1).await, (2, PAUSED.into()));
        assert_eq!((sent(&rig).len(), brightness(&rig)), (reports, 0x1a));
        reconcile(&rig).await;
        assert_eq!(
            step(&rig, 3, true, 1).await,
            (1, "Keyboard brightness changed to 16%.".into())
        );
        assert_eq!(brightness(&rig), 0x2a);
        rig.stop().await;
    }

    /// A pending one-shot record refuses a refresh-rate change with
    /// managed's `WritesBlocked` reply (ServiceControlRuntime.cs 4764-4778),
    /// the rate unchanged; once the record is read, the change goes.
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    #[tokio::test]
    async fn a_pending_one_shot_record_pauses_refresh_rate_changes_until_read() {
        use super::super::one_shot::{pend, reconcile};
        const UNAVAILABLE: &str =
            "The lighting refresh rate cannot change while laptop controls are unavailable.";
        let rig = Rig::new(MemoryFiles::default());
        pend(&rig).await;
        assert_eq!(rate(&rig, 1, 1).await, (2, UNAVAILABLE.into()));
        assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::ThirtyHz);
        reconcile(&rig).await;
        assert_eq!(
            rate(&rig, 2, 1).await,
            (1, "Keyboard lighting is running at 60 Hz.".into())
        );
        assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::SixtyHz);
        rig.stop().await;
    }

    /// Managed's ±0x10 raw step on a lit keyboard: the 03/03 fast setter with
    /// no readback, the first step reading 03/83 and the next reusing the
    /// raw it set. Each step saves the override with the request's lifetime
    /// and replies the rounded percent. At zero the keyboard is Off with its
    /// logo; a decrease from Off replies managed's minimum and an increase
    /// draws managed's visible baseline at 6%.
    #[tokio::test]
    async fn steps_saturate_save_and_wake_from_off() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, STATIC).await, (1, RENDERED.into()));
        assert_eq!(brightness(&rig), 0x1a);
        let reports = sent(&rig).len();
        assert_eq!(
            step(&rig, 2, true, 1).await,
            (1, "Keyboard brightness changed to 16%.".into())
        );
        assert_eq!(brightness(&rig), 0x2a);
        assert_eq!(sent(&rig)[reports..], [(0x83, false), (0x03, true)]);
        assert_eq!(override_member(&rig).await["value"]["brightness"], 16);
        assert_eq!(override_member(&rig).await["value"]["effect"], 1);
        let reports = sent(&rig).len();
        assert_eq!(
            step(&rig, 3, false, 1).await,
            (1, "Keyboard brightness changed to 10%.".into())
        );
        assert_eq!(sent(&rig)[reports..], [(0x03, true)], "the raw is reused");
        assert_eq!(
            step(&rig, 4, false, 1).await,
            (1, "Keyboard brightness changed to 4%.".into())
        );
        assert_eq!(
            step(&rig, 5, false, 1).await,
            (1, "Keyboard brightness changed to 0%.".into())
        );
        assert_eq!(brightness(&rig), 0);
        assert_eq!(override_member(&rig).await["value"]["effect"], 0);
        assert_eq!(
            rig.runtime.keepalive_due_for_tests(),
            None,
            "no renderer at zero"
        );
        let reports = sent(&rig).len();
        assert_eq!(
            step(&rig, 6, false, 1).await,
            (1, "Keyboard brightness is already at its minimum.".into())
        );
        assert_eq!(sent(&rig).len(), reports, "nothing is read or written");
        // Increase from Off: LastKnownLighting is the Off just stepped to, so
        // the baseline is the default visible color.
        assert_eq!(step(&rig, 7, true, 1).await, (1, RENDERED.into()));
        let value = override_member(&rig).await["value"].clone();
        assert_eq!(value["effect"], 1);
        assert_eq!(value["brightness"], 6);
        assert_eq!(value["color"], json!({"red":71,"green":225,"blue":12}));
        assert_eq!(brightness(&rig), 0x10, "6% is raw 0x10 (managed rounds up)");
        rig.stop().await;
    }

    /// The top step saturates at 0xFF and replies 100%; a step that leaves
    /// the value unchanged writes nothing.
    #[tokio::test]
    async fn a_step_at_the_top_saturates_and_then_writes_nothing() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, STATIC).await.0, 1);
        rig.port.state.lock().unwrap().lighting[0] = 0xf8;
        assert_eq!(
            step(&rig, 2, true, 0).await,
            (1, "Keyboard brightness changed to 100%.".into())
        );
        assert_eq!(brightness(&rig), 0xff);
        assert_eq!(override_member(&rig).await["lifetime"], 0);
        let setters = sent(&rig).iter().filter(|s| s.1).count();
        assert_eq!(
            step(&rig, 3, true, 0).await,
            (1, "Keyboard brightness changed to 100%.".into())
        );
        assert_eq!(sent(&rig).iter().filter(|s| s.1).count(), setters);
        rig.stop().await;
    }

    /// A step setter whose acknowledgement is lost latches the doubt: the
    /// next step resolves read-only and replays nothing, and no override is
    /// saved for the uncertain value.
    #[tokio::test]
    async fn an_uncertain_step_write_latches_without_saving() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, STATIC).await.0, 1);
        let setters = sent(&rig).iter().filter(|s| s.1).count();
        rig.port.state.lock().unwrap().lighting_timeout = Some(setters + 1);
        let (status, _) = step(&rig, 2, true, 1).await;
        assert_eq!(status, 3);
        assert_eq!(override_member(&rig).await["value"]["brightness"], 10);
        assert!(rig.runtime.lighting_latched_for_tests());
        let counted = sent(&rig).len();
        assert_eq!(step(&rig, 3, true, 1).await, (2, PENDING.into()));
        assert!(
            sent(&rig)[counted..].iter().all(|s| !s.1),
            "nothing is replayed"
        );
        rig.stop().await;
    }

    /// A refresh change saves managed's preference and retimes the stream
    /// from the effect's current phase. A change requested while a frame is
    /// in flight waits for that frame on the operation gate.
    #[tokio::test]
    async fn a_refresh_change_during_a_frame_waits_and_retimes_the_stream() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
        assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::ThirtyHz);
        // No frame here ends at its budget: the test releases it.
        rig.runtime
            .set_frame_budget_for_tests(Duration::from_secs(60));
        let release = Arc::new(AtomicBool::new(false));
        rig.port.state.lock().unwrap().stream_held = Some(release.clone());
        let (next, _, started) = due(&rig);
        let replied = std::cell::Cell::new(false);
        let frame = rig.runtime.stream_frame(next);
        let change = async {
            let reply = rate(&rig, 2, 1).await;
            replied.set(true);
            reply
        };
        let watch = async {
            while frames(&rig).len() < 2 {
                tokio::task::yield_now().await;
            }
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
            assert!(!replied.get(), "the change waited for the frame");
            release.store(true, Ordering::Release);
        };
        let before = Instant::now();
        let (written, change, ()) = tokio::join!(frame, change, watch);
        let after = Instant::now();
        assert!(matches!(written.unwrap(), At(_)), "the frame completed");
        assert_eq!(change, (1, "Keyboard lighting is running at 60 Hz.".into()));
        assert!(!rig.runtime.lighting_latched_for_tests());
        assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::SixtyHz);
        let (retimed, _, same) = due(&rig);
        assert_eq!(same, started, "the effect's phase is kept");
        // Retimed from the phase at the change, one 60 Hz delay on.
        let sixty =
            Duration::from_nanos(u64::try_from(RefreshRate::SixtyHz.interval()).unwrap() * 100);
        assert!(retimed > before && retimed <= after + sixty);
        rig.port.state.lock().unwrap().stream_held = None;
        // The saved preference survives as managed's, and unchanged is Applied.
        assert_eq!(
            rate(&rig, 3, 1).await,
            (1, "Keyboard lighting is running at 60 Hz.".into())
        );
        assert_eq!(
            rate(&rig, 4, 0).await,
            (1, "Keyboard lighting is running at 30 Hz.".into())
        );
        rig.stop().await;
    }

    /// An applied lighting request is remembered as managed's
    /// `LastKnownLighting`; a stored Off that was not applied leaves it, so a
    /// step from that Off wakes the remembered effect at 6%.
    #[tokio::test]
    async fn an_applied_effect_is_remembered_for_a_wake_from_off() {
        const OFF: &str = r#"{"effect":0,"color":{"red":0,"green":0,"blue":0},"brightness":0,"parameters":{"kind":"off"},"logoMode":null}"#;
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
        // Too little time for the Off recipe: stored, nothing written, and
        // nothing remembered.
        rig.port.state.lock().unwrap().latency = Some(Duration::from_millis(400));
        assert_eq!(set(&rig, 2, OFF).await.0, 3);
        rig.port.state.lock().unwrap().latency = None;
        assert_eq!(override_member(&rig).await["value"]["effect"], 0);
        assert_eq!(step(&rig, 3, true, 1).await, (1, RENDERED.into()));
        let value = override_member(&rig).await["value"].clone();
        assert_eq!(value["effect"], 2);
        assert_eq!(value["brightness"], 6);
        assert_eq!(due(&rig).1, Effect::Spectrum);
        rig.stop().await;
    }

    /// Review low 9: a step that wakes the keyboard from Off draws managed's
    /// visible baseline from the base power profile
    /// (`Automation.Profiles.ForPowerSource`), not from the active
    /// application's layer, whose rule here turns lighting Off.
    #[tokio::test]
    async fn a_wake_from_off_draws_the_base_power_profile_not_the_application_layer() {
        const OFF: &str = r#"{"effect":0,"color":{"red":0,"green":0,"blue":0},"brightness":0,"parameters":{"kind":"off"},"logoMode":null}"#;
        let files = MemoryFiles::default();
        files.profiles(1);
        let mut document = files.document("profiles.json");
        for power in ["pluggedIn", "battery", "usbC"] {
            document["profiles"][power]["lighting"] = json!("@@BASE@@");
            document["profiles"]["applicationProfiles"][0]["overrides"][power]["lighting"] =
                json!("@@APPLICATION@@");
        }
        // Lighting parameters keep managed's member order, `kind` first.
        let text = serde_json::to_string(&document)
            .unwrap()
            .replace(r#""@@BASE@@""#, STATIC)
            .replace(r#""@@APPLICATION@@""#, OFF);
        files
            .bytes
            .lock()
            .unwrap()
            .insert("profiles.json".into(), text.into_bytes());
        files.commit_configuration();
        let rig = Rig::new(files);
        lit(&rig, [0, 1, 0]);
        let report = rig.request(json!({"operation":"reportApplicationContext","version":93,"requestId":"bbbbbbbb-bbbb-cccc-dddd-000000000001","instanceId":"cccccccc-bbbb-cccc-dddd-000000000003","sequence":1,"executablePath":r"C:\Games\Game.exe"})).await;
        // Recorded (0), or also applied where profile triggers run (1).
        assert!(
            matches!(report["result"]["status"].as_i64(), Some(0 | 1)),
            "{report}"
        );
        assert_eq!(step(&rig, 2, true, 1).await, (1, RENDERED.into()));
        let value = override_member(&rig).await["value"].clone();
        assert_eq!(value["effect"], 1);
        assert_eq!(value["brightness"], 6);
        assert_eq!(value["color"], json!({"red":200,"green":10,"blue":5}));
        rig.stop().await;
    }

    /// Managed refuses a refresh change on an unclassified adapter that
    /// fresh evidence does not admit for lighting
    /// (ServiceControlRuntime.cs 4770-4777); one it admits changes the rate.
    #[tokio::test]
    async fn a_refresh_change_on_an_unclassified_adapter_needs_its_lighting_admission() {
        const UNAVAILABLE: &str =
            "The lighting refresh rate cannot change while laptop controls are unavailable.";
        for (case, hyperboost, applies) in [("admitted", false, true), ("HyperBoost", true, false)]
        {
            let rig = Rig::new(MemoryFiles::default());
            {
                let mut s = rig.port.state.lock().unwrap();
                s.power_status = 3;
                if hyperboost {
                    (s.selectors, s.fans) = ([7; 2], [0; 2]);
                }
            }
            let reply = rate(&rig, 1, 1).await;
            if applies {
                assert_eq!(
                    reply,
                    (1, "Keyboard lighting is running at 60 Hz.".into()),
                    "{case}"
                );
                assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::SixtyHz);
            } else {
                assert_eq!(reply, (2, UNAVAILABLE.into()), "{case}");
                assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::ThirtyHz);
            }
            rig.stop().await;
        }
    }

    /// The guardian fence (`fan_stop_startup`) refuses a brightness step
    /// (`lighting_controls`) with the recovery message, nothing sent.
    #[cfg(feature = "service-fan-stop-v1")]
    #[tokio::test]
    async fn a_fenced_startup_refuses_brightness_steps() {
        use crate::service_status::fan_stop::RECOVERY;
        use openblade_domain::fan_stop::reservation::StartupDisposition;
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(set(&rig, 1, STATIC).await, (1, RENDERED.into()));
        super::super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
        let reports = sent(&rig).len();
        assert_eq!(step(&rig, 2, true, 1).await, (2, RECOVERY.into()));
        assert_eq!((sent(&rig).len(), brightness(&rig)), (reports, 0x1a));
        rig.stop().await;
    }

    /// The guardian fence refuses a refresh-rate change (`lighting_controls`)
    /// with managed's `WritesBlocked` reply, the rate unchanged.
    #[cfg(feature = "service-fan-stop-v1")]
    #[tokio::test]
    async fn a_fenced_startup_refuses_refresh_rate_changes() {
        use openblade_domain::fan_stop::reservation::StartupDisposition;
        const UNAVAILABLE: &str =
            "The lighting refresh rate cannot change while laptop controls are unavailable.";
        let rig = Rig::new(MemoryFiles::default());
        super::super::fan_stop::fence(&rig, StartupDisposition::Unknown);
        assert_eq!(rate(&rig, 1, 1).await, (2, UNAVAILABLE.into()));
        assert_eq!(rig.runtime.lighting_rate_for_tests(), RefreshRate::ThirtyHz);
        rig.stop().await;
    }
}

/// A pending one-shot record withdraws the animated stream's clean reading,
/// and an origin tick confirms none while it pauses (ServiceControlRuntime.cs
/// 14432): no frame goes until the record is read and a tick confirms one.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
#[tokio::test]
async fn a_pending_one_shot_record_pauses_the_stream_until_read() {
    use super::one_shot::{pend, reconcile};
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    pend(&rig).await;
    let count = frames(&rig).len();
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next).await.unwrap();
    assert_eq!(frames(&rig).len(), count, "the clean reading was withdrawn");
    let at = Instant::now();
    tick(&rig, at).await;
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next.max(at)).await.unwrap();
    assert_eq!(frames(&rig).len(), count, "a paused tick confirms nothing");
    reconcile(&rig).await;
    let at = Instant::now();
    tick(&rig, at).await;
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next.max(at)).await.unwrap();
    assert_eq!(frames(&rig).len(), count + 1);
    rig.stop().await;
}

/// Under the guardian fence (`fan_stop_startup`) an origin tick confirms no
/// clean reading for the animated stream (`lighting_stream`), so no frame
/// goes. The fence is set before the Service serves anything, so no clean
/// reading from before it exists; this rig sets it after a request only to
/// own a stream.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_pauses_the_stream() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = Rig::new(MemoryFiles::default());
    lit(&rig, [0x40, 1, 0]);
    assert_eq!(set(&rig, 1, SPECTRUM).await.0, 1);
    super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
    let count = frames(&rig).len();
    let at = Instant::now();
    tick(&rig, at).await;
    let (next, _, _) = due(&rig);
    rig.runtime.stream_frame(next.max(at)).await.unwrap();
    assert_eq!(frames(&rig).len(), count, "a fenced tick confirms nothing");
    rig.stop().await;
}

/// Slice L4c: the host-rendered effects behind `service-lighting-effects-v2`.
/// No key pulse or session frame exists until the input slice, so Reactive
/// and Ripple draw their idle black frame and the session frames draw
/// uniform black.
#[cfg(feature = "service-lighting-effects-v2")]
mod hosted {
    use super::*;

    const TICKS: i64 = 10_000_000;
    const SINGLE: &str = "T0JTUQEBAGQAAQEJCAc=";
    const TWO: &str = "T0JTUQECAGQAAQEJCAfIAAEBAQID";
    /// Three 100 ms frames, each changing key 1: (9,8,7), (1,2,3), (4,5,6).
    const THREE: &str = "T0JTUQEDAGQAAQEJCAdkAAEBAQIDZAABAQQFBg==";
    const LAYOUT: &str = "openblade.razer.rz09-0581.keyboard.6x17.v1";

    /// The settings color is black unless the effect's parameters carry the
    /// color, which the settings color must then equal.
    fn settings(effect: u8, color: [u8; 3], parameters: &str) -> String {
        let [red, green, blue] = color;
        format!(
            r#"{{"effect":{effect},"color":{{"red":{red},"green":{green},"blue":{blue}}},"brightness":50,"parameters":{parameters},"logoMode":null}}"#
        )
    }
    pub(super) fn reactive() -> String {
        settings(
            4,
            [1, 2, 3],
            r#"{"kind":"reactive","color":{"red":1,"green":2,"blue":3},"duration":0}"#,
        )
    }
    pub(super) fn ripple() -> String {
        settings(
            9,
            [1, 2, 3],
            r#"{"kind":"ripple","color":{"red":1,"green":2,"blue":3}}"#,
        )
    }
    pub(super) fn ambient() -> String {
        settings(10, [0; 3], r#"{"kind":"ambientAwareness","region":0}"#)
    }
    fn meter() -> String {
        settings(
            11,
            [0; 3],
            r#"{"kind":"audioMeter","colorBoost":1.0,"decayMilliseconds":0}"#,
        )
    }
    fn sequence(timeline: &str, looped: bool) -> String {
        settings(
            13,
            [0; 3],
            &format!(
                r#"{{"kind":"sequence","layoutId":"{LAYOUT}","timelineBase64":"{timeline}","loop":{looped}}}"#
            ),
        )
    }

    /// The first frame of a Reactive or Ripple renderer is its idle black
    /// frame; the stream keeps it alive on the 5 s idle
    /// interval of managed's `GetNextFrameDelay` at either refresh rate.
    #[tokio::test]
    async fn key_triggered_effects_draw_their_idle_frame_on_the_keepalive() {
        for (settings, effect) in [
            (
                reactive(),
                Effect::Reactive {
                    color: Rgb {
                        red: 1,
                        green: 2,
                        blue: 3,
                    },
                    fade: 5_000_000,
                },
            ),
            (
                ripple(),
                Effect::Ripple {
                    color: Rgb {
                        red: 1,
                        green: 2,
                        blue: 3,
                    },
                },
            ),
        ] {
            let rig = Rig::new(MemoryFiles::default());
            lit(&rig, [0x40, 1, 0]);
            assert_eq!(set(&rig, 1, &settings).await, (1, RENDERED.into()));
            let first = frames(&rig);
            assert_eq!(first.len(), 1);
            assert!(first[0].slots().iter().all(|slot| *slot == BLACK));
            let (next, owned, started) = due(&rig);
            assert_eq!(owned, effect);
            assert_eq!(ticks(started, next), 5 * TICKS);
            // The idle interval outlasts a clean reading: the origin tick that
            // precedes the frame confirms a fresh one.
            tick(&rig, next).await;
            let At(after) = rig.runtime.stream_frame(next).await.unwrap() else {
                panic!("the keepalive continues");
            };
            assert_eq!(frames(&rig).len(), 2);
            assert_eq!(ticks(started, after), 10 * TICKS);
            rig.stop().await;
        }
    }

    /// A session-frame renderer draws uniform black once and then holds:
    /// managed's `GetNextFrameDelay` is null, so its stream ends and nothing
    /// keeps the frame alive until a session frame arrives.
    #[tokio::test]
    async fn session_frame_effects_draw_uniform_black_and_hold() {
        for (settings, effect) in [
            (ambient(), Effect::AmbientAwareness),
            (meter(), Effect::AudioMeter),
        ] {
            let rig = Rig::new(MemoryFiles::default());
            lit(&rig, [0x40, 1, 0]);
            assert_eq!(set(&rig, 1, &settings).await, (1, RENDERED.into()));
            assert_eq!(frames(&rig), [MatrixFrame::uniform(BLACK)]);
            assert!(rig.runtime.stream_due_for_tests().is_none());
            assert_eq!(
                rig.runtime.stream_frame(Instant::now()).await.unwrap(),
                Wake
            );
            assert_eq!(frames(&rig).len(), 1);
            let owner = rig.runtime.stream_owner_effect_for_tests();
            assert_eq!(owner, Some(effect));
            rig.stop().await;
        }
    }

    /// A single-frame sequence holds like a session frame. A looped one
    /// follows its frame durations, and an unlooped one draws its last frame
    /// when the timeline ends and then has no deadline.
    #[tokio::test]
    async fn a_sequence_follows_its_timeline() {
        let rig = Rig::new(MemoryFiles::default());
        lit(&rig, [0x40, 1, 0]);
        assert_eq!(
            set(&rig, 1, &sequence(SINGLE, true)).await,
            (1, RENDERED.into())
        );
        assert_eq!(frames(&rig).len(), 1);
        assert_eq!(
            frames(&rig)[0].slots()[1],
            Rgb {
                red: 9,
                green: 8,
                blue: 7
            }
        );
        assert!(rig.runtime.stream_due_for_tests().is_none());

        // Two frames, looped: the second frame is due 100 ms in.
        assert_eq!(
            set(&rig, 2, &sequence(TWO, true)).await,
            (1, RENDERED.into())
        );
        let (next, _, started) = due(&rig);
        assert_eq!(ticks(started, next), 100 * 10_000);
        let At(after) = rig.runtime.stream_frame(next).await.unwrap() else {
            panic!("the loop continues");
        };
        let drawn = frames(&rig);
        assert_eq!(
            drawn.last().unwrap().slots()[1],
            Rgb {
                red: 1,
                green: 2,
                blue: 3
            }
        );
        assert_eq!(ticks(started, after), 300 * 10_000);

        // Not looped: the stream ends after the frame the end draws.
        assert_eq!(
            set(&rig, 3, &sequence(TWO, false)).await,
            (1, RENDERED.into())
        );
        let (next, _, started) = due(&rig);
        let At(end) = rig.runtime.stream_frame(next).await.unwrap() else {
            panic!("the second frame is still due");
        };
        assert_eq!(ticks(started, end), 300 * 10_000);
        assert_eq!(rig.runtime.stream_frame(end).await.unwrap(), Wake);
        assert!(rig.runtime.stream_due_for_tests().is_none());
        rig.stop().await;
    }

    const LAST: Rgb = Rgb {
        red: 4,
        green: 5,
        blue: 6,
    };

    /// An unlooped three-frame sequence after its second frame: the next
    /// deadline (the third frame's) and the instant a reading is stale.
    async fn refused_before_the_last_frame(rig: &Rig) -> (usize, Instant, Instant) {
        lit(rig, [0x40, 1, 0]);
        assert_eq!(
            set(rig, 1, &sequence(THREE, false)).await,
            (1, RENDERED.into())
        );
        let (next, _, _) = due(rig);
        let At(third) = rig.runtime.stream_frame(next).await.unwrap() else {
            panic!("the third frame is still due");
        };
        let drawn = frames(rig).len();
        // The reading is older than `CLEAN_READING_AGE` by then: refused.
        let late = third + Duration::from_millis(1_100);
        assert_eq!(rig.runtime.stream_frame(late).await.unwrap(), Wake);
        assert_eq!(frames(rig).len(), drawn, "nothing is drawn unadmitted");
        (drawn, third, late)
    }

    /// A chance refused past an unlooped sequence's end keeps its pending
    /// deadline: the last frame, new to the keyboard, is drawn once a tick
    /// confirms a reading, where it was once dropped with the stream.
    #[tokio::test]
    async fn a_refused_chance_at_the_sequence_end_still_draws_the_last_frame() {
        let rig = Rig::new(MemoryFiles::default());
        let (drawn, third, late) = refused_before_the_last_frame(&rig).await;
        let (pending, _, started) = due(&rig);
        assert_eq!(ticks(started, pending), ticks(started, third));
        tick(&rig, late).await;
        assert_eq!(rig.runtime.stream_frame(late).await.unwrap(), Wake);
        assert_eq!(frames(&rig).len(), drawn + 1, "the final frame is drawn");
        assert_eq!(frames(&rig).last().unwrap().slots()[1], LAST);
        assert!(rig.runtime.stream_due_for_tests().is_none());
        rig.stop().await;
    }

    /// A refresh-rate request retimes a stream with a further delay and keeps
    /// the pending deadline of one without (the refused last frame).
    #[cfg(feature = "service-profiles-v1")]
    #[tokio::test]
    async fn a_refresh_rate_request_keeps_the_refused_last_frame_pending() {
        let rig = Rig::new(MemoryFiles::default());
        let (drawn, third, late) = refused_before_the_last_frame(&rig).await;
        // The request retimes from the real clock: past the 300 ms timeline.
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(super::controls::rate(&rig, 1, 1).await.0, 1);
        let (pending, _, started) = due(&rig);
        assert_eq!(ticks(started, pending), ticks(started, third));
        tick(&rig, late).await;
        assert_eq!(rig.runtime.stream_frame(late).await.unwrap(), Wake);
        assert_eq!(frames(&rig).len(), drawn + 1, "the final frame is drawn");
        assert_eq!(frames(&rig).last().unwrap().slots()[1], LAST);
        rig.stop().await;
    }

    /// The manifest's list gates each hosted effect as it gates Off and
    /// Static: a request for an effect it omits is stored and refused with
    /// nothing sent.
    #[tokio::test]
    async fn a_hosted_effect_the_manifest_omits_sends_nothing() {
        for (name, settings) in [
            ("reactive", reactive()),
            ("ripple", ripple()),
            ("ambientAwareness", ambient()),
            ("audioMeter", meter()),
            ("sequence", sequence(TWO, true)),
        ] {
            let rig = Rig::new(MemoryFiles::default());
            lit(&rig, [0x40, 1, 0]);
            rig.runtime.unlist_lighting_effect_for_tests(name);
            let (status, _) = set(&rig, 1, &settings).await;
            assert_eq!(status, 2, "{name}");
            assert!(frames(&rig).is_empty(), "{name}");
            assert!(rig.runtime.stream_due_for_tests().is_none(), "{name}");
            rig.stop().await;
        }
    }

    /// A sequence for another layout is stored and refused: managed's
    /// effect constructor requires this model's layout.
    #[tokio::test]
    async fn a_sequence_for_another_layout_is_refused() {
        let rig = Rig::new(MemoryFiles::default());
        let other = settings(
            13,
            [0; 3],
            &format!(
                r#"{{"kind":"sequence","layoutId":"openblade.razer.rz09-0528.keyboard.6x17.v1","timelineBase64":"{SINGLE}","loop":true}}"#
            ),
        );
        let (status, _) = set(&rig, 1, &other).await;
        assert_ne!(status, 1);
        assert!(frames(&rig).is_empty());
        rig.stop().await;
    }
}

#[cfg(feature = "service-lighting-input-v1")]
#[path = "lighting_input.rs"]
mod input;
#[cfg(feature = "service-lighting-restore-v1")]
#[path = "lighting_restore.rs"]
mod restore;
