//! The action effects over a scripted injector and Service: what each action
//! sends, how each reply maps to the executor's outcome, and what is recorded.
//! No `SendInput`, pipe or Service is used.
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex},
};

use openblade_domain::function_row::{Action, Actions};
use openblade_platform_windows::{
    agent_diagnostics::{Event, FunctionRowNotice, NotApplied},
    function_row_hook::{
        Navigation,
        executor::{ActionEffects, Direction, DisplayBrightnessUsage, EffectOutcome, MediaEffect},
    },
    key_input::{Inject, Sent, Sequence, Stroke},
};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream, duplex};

use super::{events, record};
use crate::{
    service_frame::read_payload,
    service_status::PROTOCOL_VERSION,
    session_native::{
        function_row::{
            PerformancePort,
            effects::{self, Served, StageEffects},
            media,
            service::{self, APPLIED, BLOCKED, Reply, Request, STORED, Service},
        },
        service_client::{
            ReportChannel,
            tests::{Authority, PID},
        },
    },
};

use Direction::{Decrease, Increase};
use DisplayBrightnessUsage::{Held, Released};

const FAILED: u8 = 3;

/// What `SendInput` was given, answering each sequence with `answer`.
#[derive(Clone)]
struct Keys {
    sent: Arc<Mutex<Vec<Vec<Stroke>>>>,
    answer: Arc<Mutex<Sent>>,
}

impl Keys {
    fn new() -> Self {
        Self {
            sent: Arc::default(),
            answer: Arc::new(Mutex::new(Sent::All)),
        }
    }
    fn answer(&self, sent: Sent) {
        *self.answer.lock().unwrap() = sent;
    }
    fn take(&self) -> Vec<Vec<Stroke>> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

impl Inject for Keys {
    fn send(&mut self, sequence: &Sequence) -> Sent {
        self.sent.lock().unwrap().push(sequence.strokes().to_vec());
        *self.answer.lock().unwrap()
    }
}

/// The Service, answering each request from a script.
#[derive(Default)]
struct Scripted {
    replies: VecDeque<Reply>,
    sent: Vec<Request>,
}

impl Scripted {
    fn answer(&mut self, reply: Reply) {
        self.replies.push_back(reply);
    }
    fn take(&mut self) -> Vec<Request> {
        assert!(self.replies.is_empty(), "unused replies");
        std::mem::take(&mut self.sent)
    }
}

impl Service for Scripted {
    fn send(&mut self, request: Request) -> Reply {
        self.sent.push(request);
        self.replies.pop_front().expect("unexpected request")
    }
}

#[cfg(openblade_function_row_brightness)]
fn display() -> crate::session_native::function_row::display_brightness::KeyEffects {
    use crate::session_native::function_row::display_brightness::{DisplayBrightness, Osd};
    // No route is published, so a step reaches no display.
    let osd = Osd::best_effort(Err(5), record);
    DisplayBrightness::new(Arc::new(NoStep), Arc::new(osd)).effects(Arc::default(), record)
}

#[cfg(openblade_function_row_brightness)]
struct NoStep;

#[cfg(openblade_function_row_brightness)]
impl crate::session_native::function_row::display_brightness::Stepper for NoStep {
    fn step(
        &self,
        _: Direction,
        _: &std::sync::atomic::AtomicBool,
    ) -> crate::session_native::display_query::StepOutcome {
        panic!("no step is taken in these tests")
    }
}

fn effects<'a>(
    keys: &Keys,
    service: &'a mut Scripted,
    usage: bool,
) -> (
    StageEffects<&'a mut Scripted>,
    Arc<std::sync::atomic::AtomicBool>,
) {
    // Built first: the null OSD records that it could not register.
    #[cfg(openblade_function_row_brightness)]
    let display = display();
    events();
    let available = Arc::new(std::sync::atomic::AtomicBool::new(usage));
    let effects = StageEffects::new(
        record,
        Box::new(keys.clone()),
        service,
        Arc::clone(&available),
        #[cfg(openblade_function_row_brightness)]
        display,
    );
    (effects, available)
}

fn not_applied(action: Action, reason: NotApplied) -> Event {
    Event::FunctionRow(FunctionRowNotice::ActionNotApplied { action, reason })
}

// ---- Which actions are performable ----

const MEDIA: [Action; 8] = [
    Action::VolumeMute,
    Action::VolumeDown,
    Action::VolumeUp,
    Action::Project,
    Action::PreviousTrack,
    Action::PlayPause,
    Action::NextTrack,
    Action::PrintScreen,
];

fn set(actions: &[Action]) -> Actions {
    actions
        .iter()
        .fold(Actions::NONE, |set, &action| set.with(action))
}

#[test]
fn the_injected_keys_are_always_performable_and_the_service_keys_only_when_served() {
    let display = [Action::DisplayBrightnessDown, Action::DisplayBrightnessUp];
    let keyboard = [Action::KeyboardBrightnessDown, Action::KeyboardBrightnessUp];
    assert_eq!(effects::performable(false), set(&MEDIA));
    let routed = if cfg!(openblade_function_row_brightness) {
        set(&[MEDIA.as_slice(), &display].concat())
    } else {
        set(&MEDIA)
    };
    assert_eq!(effects::performable(true), routed);
    assert_eq!(effects::served(Served::default()), Actions::NONE);
    assert_eq!(
        effects::served(Served {
            keyboard_brightness: true,
            display_usage: false
        }),
        set(&keyboard)
    );
    assert_eq!(
        effects::served(Served {
            keyboard_brightness: false,
            display_usage: true
        }),
        set(&display)
    );
}

// ---- Media keys, Project and Print Screen ----

/// Managed `WindowsSpecialKeyInputSender` (src/OpenBlade.SessionAgent/
/// SpecialKeyActionExecutor.cs): `SendMediaAction` taps one virtual key, and
/// `SendKeyboardShortcut` presses the modifiers, taps the key and releases
/// the modifiers in reverse, all in one `SendInput` call.
#[test]
fn each_media_effect_sends_the_managed_keys_in_one_call() {
    let tap = |key: u16| vec![Stroke::down(key), Stroke::up(key)];
    let vectors = [
        (MediaEffect::VolumeMute, tap(0xAD)),
        (MediaEffect::VolumeDown, tap(0xAE)),
        (MediaEffect::VolumeUp, tap(0xAF)),
        (
            MediaEffect::Project,
            vec![
                Stroke::down(0x5B),
                Stroke::down(0x50),
                Stroke::up(0x50),
                Stroke::up(0x5B),
            ],
        ),
        (MediaEffect::PreviousTrack, tap(0xB1)),
        (MediaEffect::PlayPause, tap(0xB3)),
        (MediaEffect::NextTrack, tap(0xB0)),
        (MediaEffect::PrintScreen, tap(0x2C)),
    ];
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (mut effects, _) = effects(&keys, &mut service, false);
    for (effect, strokes) in vectors {
        assert_eq!(effects.media(effect), EffectOutcome::Confirmed(()));
        assert_eq!(keys.take(), [strokes], "{effect:?}");
    }
    assert_eq!(events(), []);
    drop(effects);
    assert_eq!(service.take(), []);
    // Each effect performs its own row action.
    for (effect, action) in [
        MediaEffect::VolumeMute,
        MediaEffect::VolumeDown,
        MediaEffect::VolumeUp,
        MediaEffect::Project,
        MediaEffect::PreviousTrack,
        MediaEffect::PlayPause,
        MediaEffect::NextTrack,
        MediaEffect::PrintScreen,
    ]
    .into_iter()
    .zip(MEDIA)
    {
        assert_eq!(media::action(effect), action);
    }
}

/// The shortcut keys agree with managed `SpecialKeyShortcutParser` as
/// `SpecialKeyActionExecutorTests.NativeVectors` recorded it: "PrintScreen"
/// is 0x2C alone and "Win" is 0x5B. P is its letter.
/// The recorded managed `SpecialKeyShortcutParser` result for `value`.
fn parsed(value: &str) -> (u16, Vec<u16>) {
    const VECTORS: &str = include_str!("../../../../tests/data/special-keys-vectors.json");
    let vectors: Value = serde_json::from_str(VECTORS).unwrap();
    let row = vectors["shortcut"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["value"] == value)
        .unwrap_or_else(|| panic!("{value} is recorded"));
    let expect = &row["expect"];
    let key = expect["key"].as_u64().unwrap() as u16;
    let modifiers: Vec<u16> = expect["modifiers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key.as_u64().unwrap() as u16)
        .collect();
    (key, modifiers)
}

#[test]
fn the_shortcut_keys_match_the_recorded_managed_parser() {
    let (print_screen, none) = parsed("PrintScreen");
    assert!(none.is_empty());
    assert_eq!(
        media::sequence(MediaEffect::PrintScreen).strokes(),
        Sequence::shortcut(print_screen, &[]).strokes()
    );
    let (escape, win) = parsed(" Win + Esc ");
    assert_eq!(escape, 0x1B);
    assert_eq!(
        media::sequence(MediaEffect::Project).strokes(),
        Sequence::shortcut(u16::from(b'P'), &win).strokes()
    );
}

/// The default Fn layer's keys send what managed parses from the action's
/// name and from `WindowsBladeTouchpadController`'s "Ctrl+Win+F24".
#[test]
fn the_layer_keys_match_the_recorded_managed_parser() {
    for (key, name) in [
        (Navigation::PageUp, "Page Up"),
        (Navigation::Home, "Home"),
        (Navigation::PageDown, "PageDown"),
        (Navigation::End, "End"),
        (Navigation::Insert, "Insert"),
    ] {
        let (code, none) = parsed(name);
        assert!(none.is_empty());
        assert_eq!(
            media::navigation(key).strokes(),
            Sequence::shortcut(code, &[]).strokes(),
            "{name}"
        );
    }
    // The parser's modifier order, with F24 as its F-key rule maps it.
    let (_, control_win) = parsed("Control+Win+Left");
    let (f12, _) = parsed("Alt+F12");
    assert_eq!(
        media::TOUCHPAD.strokes(),
        Sequence::shortcut(f12 + 12, &control_win).strokes()
    );
}

#[test]
fn the_layer_shortcuts_go_where_this_build_sends_them() {
    use openblade_domain::default_fn_layer::Shortcut;
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (effects, _) = effects(&keys, &mut service, false);
    let queued = Arc::new(Mutex::new(Vec::new()));
    let port = |name: &'static str| -> PerformancePort {
        let queued = Arc::clone(&queued);
        Arc::new(move || queued.lock().unwrap().push(name))
    };
    let mut effects = effects.with_shortcuts(Some(port("Fn+P")), Some(port("Fn+R")));
    assert_eq!(
        effects.layer_shortcut(Shortcut::Touchpad),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(keys.take(), [media::TOUCHPAD.strokes().to_vec()]);
    assert_eq!(
        effects.layer_shortcut(Shortcut::Performance),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(
        effects.layer_shortcut(Shortcut::RefreshRate),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(*queued.lock().unwrap(), ["Fn+P", "Fn+R"]);
    assert!(keys.take().is_empty());
    assert_eq!(
        effects.navigation(Navigation::End),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(
        keys.take(),
        [media::navigation(Navigation::End).strokes().to_vec()]
    );
    // Input Windows refused, or took only part of, is reported as the media
    // keys report it.
    keys.answer(Sent::Nothing(5));
    assert_eq!(
        effects.navigation(Navigation::End),
        EffectOutcome::Unsupported
    );
    keys.answer(Sent::Partly {
        inserted: 1,
        error: 5,
    });
    assert_eq!(
        effects.layer_shortcut(Shortcut::Touchpad),
        EffectOutcome::PossiblySubmitted
    );
    drop(effects);
    assert!(service.take().is_empty());
    // Without the performance role, Fn+P is not this build's.
    let mut service = Scripted::default();
    let (mut effects, _) = self::effects(&keys, &mut service, false);
    assert_eq!(
        effects.layer_shortcut(Shortcut::Performance),
        EffectOutcome::Unsupported
    );
}

#[test]
fn a_refused_input_goes_on_and_a_partial_one_may_have_left_a_key_down() {
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (mut effects, _) = effects(&keys, &mut service, false);
    // Nothing inserted: nothing was submitted, and managed's pump goes on.
    keys.answer(Sent::Nothing(5));
    for _ in 0..2 {
        assert_eq!(
            effects.media(MediaEffect::VolumeUp),
            EffectOutcome::Unsupported
        );
    }
    // A repeated failure is recorded once; a new one is recorded.
    keys.answer(Sent::Partly {
        inserted: 1,
        error: 5,
    });
    assert_eq!(
        effects.media(MediaEffect::Project),
        EffectOutcome::PossiblySubmitted
    );
    keys.answer(Sent::All);
    assert_eq!(
        effects.media(MediaEffect::VolumeUp),
        EffectOutcome::Confirmed(())
    );
    keys.answer(Sent::Nothing(5));
    assert_eq!(
        effects.media(MediaEffect::VolumeUp),
        EffectOutcome::Unsupported
    );
    assert_eq!(keys.take().len(), 5);
    assert_eq!(
        events(),
        [
            not_applied(Action::VolumeUp, NotApplied::InputRefused(5)),
            not_applied(
                Action::Project,
                NotApplied::InputPartial {
                    inserted: 1,
                    error: 5
                }
            ),
            not_applied(Action::VolumeUp, NotApplied::InputRefused(5)),
        ]
    );
}

// ---- Keyboard brightness ----

#[test]
fn keyboard_brightness_steps_through_the_service_and_maps_each_reply() {
    let keys = Keys::new();
    let mut service = Scripted::default();
    // Managed `EnsureAccepted`: Stored and Applied are done. Anything else ends
    // the step with its notice and the run goes on, as managed's pump does,
    // including a written request without a verified reply: the Service owns
    // that doubt, and a step leaves nothing held.
    let vectors = [
        (Reply::Answered(STORED), EffectOutcome::Confirmed(()), None),
        (Reply::Answered(APPLIED), EffectOutcome::Confirmed(()), None),
        (
            Reply::Answered(BLOCKED),
            EffectOutcome::Unsupported,
            Some(NotApplied::NotAccepted(BLOCKED)),
        ),
        (
            Reply::Answered(FAILED),
            EffectOutcome::Unsupported,
            Some(NotApplied::NotAccepted(FAILED)),
        ),
        (
            Reply::Refused,
            EffectOutcome::Unsupported,
            Some(NotApplied::RequestRefused),
        ),
        (
            Reply::NotSent(io::ErrorKind::NotFound),
            EffectOutcome::Unsupported,
            Some(NotApplied::RequestNotSent(io::ErrorKind::NotFound)),
        ),
        (
            Reply::Uncertain(io::ErrorKind::TimedOut),
            EffectOutcome::Unsupported,
            Some(NotApplied::RequestUncertain(io::ErrorKind::TimedOut)),
        ),
    ];
    for (reply, outcome, reason) in vectors {
        for direction in [Decrease, Increase] {
            service.answer(reply);
            let (mut effects, _) = effects(&keys, &mut service, false);
            assert_eq!(
                effects.step_keyboard_brightness_until_power_source_change(direction),
                outcome,
                "{reply:?}"
            );
            drop(effects);
            assert_eq!(
                service.take(),
                [Request::KeyboardBrightness(direction)],
                "{reply:?}"
            );
            let action = match direction {
                Decrease => Action::KeyboardBrightnessDown,
                Increase => Action::KeyboardBrightnessUp,
            };
            assert_eq!(
                events(),
                reason
                    .map(|reason| not_applied(action, reason))
                    .into_iter()
                    .collect::<Vec<_>>(),
                "{reply:?}"
            );
        }
    }
    assert_eq!(keys.take(), Vec::<Vec<Stroke>>::new());
}

// ---- Display brightness usage ----

#[test]
fn each_display_usage_reply_maps_as_managed_reads_it() {
    use EffectOutcome::{Confirmed, NotSubmitted, PossiblySubmitted, Unsupported};
    let kind = io::ErrorKind::BrokenPipe;
    for (usage, reply, outcome) in [
        // A press: Applied holds it and Blocked selects WMI. An unsent request
        // ends it; anything else may have left it held.
        (Held(Increase), Reply::Answered(APPLIED), Confirmed(())),
        (Held(Increase), Reply::Answered(BLOCKED), NotSubmitted),
        (Held(Increase), Reply::NotSent(kind), Unsupported),
        (Held(Increase), Reply::Answered(STORED), PossiblySubmitted),
        (Held(Increase), Reply::Answered(FAILED), PossiblySubmitted),
        (Held(Increase), Reply::Refused, PossiblySubmitted),
        (Held(Increase), Reply::Uncertain(kind), PossiblySubmitted),
        // A release stays owed unless it may have been sent.
        (Released, Reply::Answered(APPLIED), Confirmed(())),
        (Released, Reply::Answered(BLOCKED), NotSubmitted),
        (Released, Reply::NotSent(kind), NotSubmitted),
        (Released, Reply::Answered(STORED), PossiblySubmitted),
        (Released, Reply::Answered(FAILED), PossiblySubmitted),
        (Released, Reply::Refused, PossiblySubmitted),
        (Released, Reply::Uncertain(kind), PossiblySubmitted),
    ] {
        assert_eq!(
            service::display_usage(usage, reply).0,
            outcome,
            "{usage:?} {reply:?}"
        );
    }
}

/// What a press the Service does not take returns: the WMI route with the
/// brightness write, and no route without it.
fn without_usage() -> EffectOutcome<()> {
    if cfg!(openblade_function_row_brightness) {
        EffectOutcome::NotSubmitted
    } else {
        EffectOutcome::Unsupported
    }
}

#[test]
fn a_press_the_status_does_not_offer_sends_nothing() {
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (mut effects, _) = effects(&keys, &mut service, false);
    for direction in [Decrease, Increase] {
        assert_eq!(
            effects.display_brightness_usage(Held(direction)),
            without_usage()
        );
    }
    drop(effects);
    assert_eq!(service.take(), []);
    let recorded = if cfg!(openblade_function_row_brightness) {
        vec![]
    } else {
        [Action::DisplayBrightnessDown, Action::DisplayBrightnessUp]
            .map(|action| Event::FunctionRow(FunctionRowNotice::EffectNotAdmitted(action)))
            .to_vec()
    };
    assert_eq!(events(), recorded);
}

#[test]
fn an_offered_usage_is_held_refreshed_and_released_through_the_service() {
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (mut effects, available) = effects(&keys, &mut service, true);
    effects.service_answers([APPLIED; 5]);
    assert_eq!(
        effects.display_brightness_usage(Held(Decrease)),
        EffectOutcome::Confirmed(())
    );
    // A held usage is refreshed and released whatever the status says now.
    available.store(false, std::sync::atomic::Ordering::Release);
    assert_eq!(
        effects.display_brightness_usage(Held(Decrease)),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(
        effects.display_brightness_usage(Released),
        EffectOutcome::Confirmed(())
    );
    // Released, a press again follows the status.
    assert_eq!(
        effects.display_brightness_usage(Held(Increase)),
        without_usage()
    );
    available.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        effects.display_brightness_usage(Held(Increase)),
        EffectOutcome::Confirmed(())
    );
    assert_eq!(
        effects.display_brightness_usage(Released),
        EffectOutcome::Confirmed(())
    );
    drop(effects);
    assert_eq!(
        service.take(),
        [
            Request::DisplayUsage(Held(Decrease)),
            Request::DisplayUsage(Held(Decrease)),
            Request::DisplayUsage(Released),
            Request::DisplayUsage(Held(Increase)),
            Request::DisplayUsage(Released),
        ]
    );
}

#[test]
fn a_blocked_press_takes_the_wmi_route_and_an_uncertain_one_stays_held() {
    let keys = Keys::new();
    let mut service = Scripted::default();
    let (mut effects, _) = effects(&keys, &mut service, true);
    // Blocked: the Service submitted nothing, so the press steps instead.
    effects.service_replies([Reply::Answered(BLOCKED)]);
    assert_eq!(
        effects.display_brightness_usage(Held(Increase)),
        without_usage()
    );
    // Possibly applied: held until the executor's one release.
    effects.service_replies([Reply::Uncertain(io::ErrorKind::TimedOut)]);
    assert_eq!(
        effects.display_brightness_usage(Held(Decrease)),
        EffectOutcome::PossiblySubmitted
    );
    // An unsent release stays owed, and a refused one is never sent again.
    effects.service_replies([Reply::NotSent(io::ErrorKind::NotFound), Reply::Refused]);
    assert_eq!(
        effects.display_brightness_usage(Released),
        EffectOutcome::NotSubmitted
    );
    assert_eq!(
        effects.display_brightness_usage(Released),
        EffectOutcome::PossiblySubmitted
    );
    drop(effects);
    assert_eq!(
        service.take(),
        [
            Request::DisplayUsage(Held(Increase)),
            Request::DisplayUsage(Held(Decrease)),
            Request::DisplayUsage(Released),
            Request::DisplayUsage(Released),
        ]
    );
    let mut recorded = vec![];
    if !cfg!(openblade_function_row_brightness) {
        recorded.push(Event::FunctionRow(FunctionRowNotice::EffectNotAdmitted(
            Action::DisplayBrightnessUp,
        )));
    }
    recorded.extend([
        not_applied(
            Action::DisplayBrightnessDown,
            NotApplied::RequestUncertain(io::ErrorKind::TimedOut),
        ),
        not_applied(
            Action::DisplayBrightnessDown,
            NotApplied::RequestNotSent(io::ErrorKind::NotFound),
        ),
        not_applied(Action::DisplayBrightnessDown, NotApplied::RequestRefused),
    ]);
    assert_eq!(events(), recorded);
}

/// Script a `StageEffects` borrowing a `Scripted` service.
trait ScriptService {
    fn service_replies(&mut self, replies: impl IntoIterator<Item = Reply>);
    fn service_answers(&mut self, statuses: impl IntoIterator<Item = u8>) {
        self.service_replies(statuses.into_iter().map(Reply::Answered));
    }
}

impl ScriptService for StageEffects<&mut Scripted> {
    fn service_replies(&mut self, replies: impl IntoIterator<Item = Reply>) {
        self.service_mut().replies.extend(replies);
    }
}

// ---- The requests on the wire ----

const ID: [u8; 16] = [
    0x11, 0x11, 0x11, 0x11, 0x22, 0x22, 0x33, 0x43, 0x84, 0x44, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55,
];

#[test]
fn each_request_encodes_as_managed_sends_it() {
    let encoded = |request: Request| {
        let (id, payload) = request.encode(ID).unwrap();
        (id, String::from_utf8(payload).unwrap())
    };
    let id = encoded(Request::KeyboardBrightness(Increase)).0;
    let step = |direction: i32| {
        format!(
            r#"{{"operation":"stepKeyboardBrightness","direction":{direction},"lifetime":0,"version":{PROTOCOL_VERSION},"requestId":"{id}"}}"#
        )
    };
    let usage = |usage: i32| {
        format!(
            r#"{{"operation":"setDisplayBrightnessHidUsage","usage":{usage},"version":{PROTOCOL_VERSION},"requestId":"{id}"}}"#
        )
    };
    assert_eq!(encoded(Request::KeyboardBrightness(Decrease)).1, step(0));
    assert_eq!(encoded(Request::KeyboardBrightness(Increase)).1, step(1));
    assert_eq!(encoded(Request::DisplayUsage(Released)).1, usage(0));
    assert_eq!(
        encoded(Request::DisplayUsage(Held(Increase))).1,
        usage(0x6F)
    );
    assert_eq!(
        encoded(Request::DisplayUsage(Held(Decrease))).1,
        usage(0x70)
    );
    assert_eq!(
        Request::DisplayUsage(Released)
            .encode([0; 16])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
}

// ---- One exchange ----

fn response(request_id: &str, body: Value) -> Vec<u8> {
    let mut frame = json!({
        "frame": "response", "version": PROTOCOL_VERSION, "requestId": request_id,
        "success": true, "error": null, "status": null, "result": null, "archive": null,
        "errorCode": null,
    });
    for (name, value) in body.as_object().unwrap() {
        frame[name] = value.clone();
    }
    serde_json::to_vec(&frame).unwrap()
}

/// One exchange of `request` with a server that answers with `answer` for the
/// request it read, or closes without one. Returns the reply and the request
/// the server read, if any.
async fn exchange_with(
    request: Request,
    canceled: bool,
    peer: (u32, u32),
    answer: Option<fn(&str) -> Vec<u8>>,
) -> (Reply, Option<Value>) {
    let authority = Authority::live();
    let mut channel = ReportChannel::new(Some(&authority));
    let canceled = std::sync::atomic::AtomicBool::new(canceled);
    let (client, mut server) = duplex(16_384);
    let exchange = service::exchange(
        &mut channel,
        request,
        &canceled,
        async || Ok(client),
        move |_: &DuplexStream| Ok(peer),
    );
    let serving = async move {
        let read = read_payload(&mut server).await.ok();
        let read: Option<Value> = read.map(|read| serde_json::from_slice(&read).unwrap());
        if let (Some(read), Some(answer)) = (&read, answer) {
            let reply = answer(read["requestId"].as_str().unwrap());
            let frame = [(reply.len() as i32).to_le_bytes().as_slice(), &reply].concat();
            server.write_all(&frame).await.unwrap();
        }
        read
    };
    tokio::join!(exchange, serving)
}

#[tokio::test(start_paused = true)]
async fn an_exchange_reports_where_it_stopped() {
    let press = Request::DisplayUsage(Held(Increase));
    let applied = |id: &str| response(id, json!({"result": {"status": 1, "message": ""}}));
    let blocked = |id: &str| response(id, json!({"result": {"status": 2, "message": "No."}}));
    let refused = |id: &str| response(id, json!({"success": false, "error": "Unsupported."}));
    let other_id = |_: &str| {
        response(
            "11111111-2222-4333-8444-555555555555",
            json!({"result": {"status": 1, "message": ""}}),
        )
    };
    let malformed = |_: &str| b"{}".to_vec();

    let (reply, read) = exchange_with(press, false, (PID, 0), Some(applied)).await;
    assert_eq!(reply, Reply::Answered(APPLIED));
    let read = read.unwrap();
    assert_eq!(read["operation"], "setDisplayBrightnessHidUsage");
    assert_eq!(read["usage"], 0x6F);
    let (reply, _) = exchange_with(press, false, (PID, 0), Some(blocked)).await;
    assert_eq!(reply, Reply::Answered(BLOCKED));
    let (reply, _) = exchange_with(press, false, (PID, 0), Some(refused)).await;
    assert_eq!(reply, Reply::Refused);
    // Written, with no verified reply: it may have been applied.
    for answer in [other_id as fn(&str) -> Vec<u8>, malformed] {
        let (reply, read) = exchange_with(press, false, (PID, 0), Some(answer)).await;
        assert_eq!(reply, Reply::Uncertain(io::ErrorKind::InvalidData));
        assert!(read.is_some());
    }
    let (reply, read) = exchange_with(press, false, (PID, 0), None).await;
    assert!(matches!(reply, Reply::Uncertain(_)), "{reply:?}");
    assert!(read.is_some());
    // An unverified peer is never written to.
    let (reply, read) = exchange_with(press, false, (PID + 1, 0), Some(applied)).await;
    assert_eq!(reply, Reply::NotSent(io::ErrorKind::PermissionDenied));
    assert_eq!(read, None);
    // A stopping run withdraws a press and a keyboard step, not a release.
    for request in [press, Request::KeyboardBrightness(Decrease)] {
        let (reply, read) = exchange_with(request, true, (PID, 0), Some(applied)).await;
        assert_eq!(reply, Reply::NotSent(io::ErrorKind::Interrupted));
        assert_eq!(read, None);
    }
    let (reply, read) = exchange_with(
        Request::DisplayUsage(Released),
        true,
        (PID, 0),
        Some(applied),
    )
    .await;
    assert_eq!(reply, Reply::Answered(APPLIED));
    assert_eq!(read.unwrap()["usage"], 0);
}

#[tokio::test(start_paused = true)]
async fn a_written_request_whose_reply_times_out_is_uncertain() {
    let authority = Authority::live();
    let mut channel = ReportChannel::new(Some(&authority));
    let canceled = std::sync::atomic::AtomicBool::new(false);
    let (client, mut server) = duplex(16_384);
    let exchange = service::exchange(
        &mut channel,
        Request::KeyboardBrightness(Increase),
        &canceled,
        async || Ok(client),
        |_: &DuplexStream| Ok((PID, 0)),
    );
    // The server reads the request and answers only after the reply budget.
    let serving = async move {
        let read = read_payload(&mut server).await.ok();
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        drop(server);
        read
    };
    let (reply, read) = tokio::join!(exchange, serving);
    assert!(read.is_some());
    assert_eq!(reply, Reply::Uncertain(io::ErrorKind::TimedOut));
}

#[tokio::test(start_paused = true)]
async fn a_service_that_cannot_be_reached_is_sent_nothing() {
    let authority = Authority::live();
    let mut channel = ReportChannel::new(Some(&authority));
    let canceled = std::sync::atomic::AtomicBool::new(false);
    let reply = service::exchange(
        &mut channel,
        Request::KeyboardBrightness(Increase),
        &canceled,
        async || Err::<DuplexStream, _>(io::ErrorKind::NotFound.into()),
        |_: &DuplexStream| Ok((PID, 0)),
    )
    .await;
    assert_eq!(reply, Reply::NotSent(io::ErrorKind::NotFound));
}

/// A Service that reads a request and never answers it, for as long as the
/// test runs. Returns the reply, the time the exchange took and whether the
/// request was read. `stop_after` is when the run is canceled, if at all.
async fn exchange_with_hung_service(
    request: Request,
    stop_after: Option<std::time::Duration>,
) -> (Reply, std::time::Duration, bool) {
    use std::sync::atomic::Ordering::SeqCst;
    let authority = Authority::live();
    let mut channel = ReportChannel::new(Some(&authority));
    let canceled =
        std::sync::atomic::AtomicBool::new(stop_after == Some(std::time::Duration::ZERO));
    let (client, mut server) = duplex(16_384);
    let started = tokio::time::Instant::now();
    let exchange = async {
        let reply = service::exchange(
            &mut channel,
            request,
            &canceled,
            async || Ok(client),
            |_: &DuplexStream| Ok((PID, 0)),
        )
        .await;
        (reply, started.elapsed())
    };
    let serving = async move {
        let read = read_payload(&mut server).await.is_ok();
        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
        drop(server);
        read
    };
    let stopping = async {
        if let Some(after) = stop_after {
            tokio::time::sleep(after).await;
            canceled.store(true, SeqCst);
        }
    };
    let ((reply, elapsed), read, ()) = tokio::join!(exchange, serving, stopping);
    (reply, elapsed, read)
}

#[tokio::test(start_paused = true)]
async fn a_stop_cuts_the_wait_for_a_hung_service_to_a_grace_and_never_resends() {
    let grace = service::STOP_REPLY_GRACE;
    let slack = std::time::Duration::from_millis(100);
    // Written before the stop: the wait ends one grace after it, uncertain.
    let stop = std::time::Duration::from_secs(1);
    for request in [
        Request::DisplayUsage(Held(Increase)),
        Request::DisplayUsage(Released),
        Request::KeyboardBrightness(Decrease),
    ] {
        let (reply, elapsed, read) = exchange_with_hung_service(request, Some(stop)).await;
        assert!(read, "{request:?} was not written");
        assert_eq!(reply, Reply::Uncertain(io::ErrorKind::Interrupted));
        assert!(elapsed >= stop + grace && elapsed < stop + grace + slack);
    }
    // A release after the stop is still written, and waits one grace.
    let release = Request::DisplayUsage(Released);
    let (reply, elapsed, read) =
        exchange_with_hung_service(release, Some(std::time::Duration::ZERO)).await;
    assert!(read);
    assert_eq!(reply, Reply::Uncertain(io::ErrorKind::Interrupted));
    assert!(elapsed >= grace && elapsed < grace + slack);
    // Without a stop the wait is the reply budget, as before.
    let (reply, elapsed, _) = exchange_with_hung_service(release, None).await;
    assert_eq!(reply, Reply::Uncertain(io::ErrorKind::TimedOut));
    assert!(
        elapsed >= crate::session_native::service_client::REPORT_REPLY_BUDGET,
        "{elapsed:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_release_after_the_stop_is_written_after_a_slow_connect_and_then_cut() {
    use std::time::Duration;
    let grace = service::STOP_REPLY_GRACE;
    let connect_delay = Duration::from_secs(1);
    // The grace runs from the write, not the stop: a slow connect does not
    // cut a release unsent. A press or step is withdrawn at its write.
    for (request, sent) in [
        (Request::DisplayUsage(Released), true),
        (Request::DisplayUsage(Held(Increase)), false),
        (Request::KeyboardBrightness(Decrease), false),
    ] {
        let authority = Authority::live();
        let mut channel = ReportChannel::new(Some(&authority));
        let canceled = std::sync::atomic::AtomicBool::new(true);
        let (client, mut server) = duplex(16_384);
        let started = tokio::time::Instant::now();
        let exchange = async {
            let reply = service::exchange(
                &mut channel,
                request,
                &canceled,
                async || {
                    tokio::time::sleep(connect_delay).await;
                    Ok(client)
                },
                |_: &DuplexStream| Ok((PID, 0)),
            )
            .await;
            (reply, started.elapsed())
        };
        let serving = async move {
            let read = read_payload(&mut server).await.is_ok();
            if read {
                tokio::time::sleep(Duration::from_secs(600)).await;
            }
            drop(server);
            read
        };
        let ((reply, elapsed), read) = tokio::join!(exchange, serving);
        assert_eq!(read, sent, "{request:?}");
        if sent {
            assert_eq!(reply, Reply::Uncertain(io::ErrorKind::Interrupted));
            assert!(
                elapsed >= connect_delay + grace
                    && elapsed < connect_delay + grace + Duration::from_millis(100),
                "{elapsed:?}"
            );
        } else {
            assert_eq!(reply, Reply::NotSent(io::ErrorKind::Interrupted));
            assert!(elapsed >= connect_delay, "{elapsed:?}");
        }
    }
}
