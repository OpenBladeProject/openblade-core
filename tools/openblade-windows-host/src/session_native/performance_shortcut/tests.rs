//! The composition over a scripted Service, a scripted clock and scripted
//! statuses. No test opens a pipe, registers Raw Input or posts a Tray
//! message. The selection, coalescing and outcome rules are pinned by the
//! domain's tests and managed-recorded vectors; these tests pin the order of
//! the requests, the refresh, the previews, the notifications, the resets and
//! the failure paths.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use openblade_domain::{
    function_row::Device,
    performance_shortcut::{
        chain::{APPLIED, BLOCKED, FAILED},
        input::Source,
    },
};
use openblade_platform_windows::agent_diagnostics::{
    Event, PerformanceShortcutNotice as Notice, ShortcutFailure,
};
use serde_json::{Value, json};
use tokio::{sync::watch, task::LocalSet};

use super::{
    Answer, Installed, Preview, STOP_DRAIN, Service, Shortcuts, Status,
    composition::{PREVIEWS, REFRESH},
    input::{Decoders, decode},
    notify::Broadcast,
    notify::Notifier,
    publish_status, serve,
    wire::Override,
    with_transport,
};
use crate::{
    service_status::Snapshot,
    session_native::{
        function_key::FunctionKey,
        service_client::{
            ReportChannel,
            tests::{fn_input_reset_updates, observed_state},
        },
    },
};

const FRAMES: &[u8] = include_bytes!("../../../tests/fixtures/get-status-v94.frames");
const QUIET: u64 = 100;

/// The managed v94 fixture status as a verified RZ09-0581 on AC with Driver
/// mode active, Balanced desired and confirmed, and Silent, Balanced,
/// Performance and Custom admitted; `patch` changes it further.
fn status(patch: impl FnOnce(&mut Value)) -> Status {
    let request = i32::from_le_bytes(FRAMES[..4].try_into().unwrap()) as usize;
    let mut frame: Value = serde_json::from_slice(&FRAMES[4 + request + 4..]).unwrap();
    let status = &mut frame["status"];
    status["deviceVerified"] = json!(true);
    status["firmware"] = json!({ "modelNumber": "RZ09-0581" });
    status["keyboardDriverModeActive"] = json!(true);
    status["capabilities"]["performancePresets"] = json!([0, 1, 2, 5]);
    status["capabilities"]["customPerformance"] = json!({
        "allowedCombinations": [{ "cpu": 1, "gpu": 2 }, { "cpu": 3, "gpu": 2 }],
        "supportsMaximumFans": true
    });
    status["confirmedState"]["performance"] = json!(1);
    status["confirmedState"]["fans"] = json!(0);
    status["confirmedState"]["hyperBoostActive"] = json!(false);
    status["profiles"]["pluggedIn"]["customPerformance"] =
        json!({ "cpu": 3, "gpu": 2, "maximumFans": true, "gpuClockOffsets": null });
    patch(status);
    let snapshot: Snapshot = serde_json::from_value(frame["status"].take()).unwrap();
    Status::decode(&snapshot.performance_shortcut())
}

fn confirmed(performance: i32) -> Status {
    status(|status| status["confirmedState"]["performance"] = json!(performance))
}

#[derive(Debug, PartialEq)]
enum Call {
    Override(Value),
    Cycle(i32),
    Refresh,
    Preview(i64, Option<i32>),
}

#[derive(Default)]
struct Script {
    calls: Vec<Call>,
    overrides: VecDeque<io::Result<Answer>>,
    cycles: VecDeque<io::Result<Answer>>,
    refreshes: VecDeque<io::Result<Status>>,
    /// A Service that takes a request and never answers it.
    hung_sends: bool,
    hung_refreshes: bool,
    hung_previews: bool,
}

/// What a hung Service never returns.
async fn hang<T>() -> T {
    std::future::pending().await
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Script>>);

fn applied(message: &str) -> io::Result<Answer> {
    Ok(Answer::Result(APPLIED, message.into()))
}

impl Service for Fake {
    async fn set_override(&mut self, value: &Override) -> io::Result<Answer> {
        let hung = {
            let mut script = self.0.borrow_mut();
            script
                .calls
                .push(Call::Override(serde_json::to_value(value).unwrap()));
            script.hung_sends
        };
        if hung {
            return hang().await;
        }
        self.0
            .borrow_mut()
            .overrides
            .pop_front()
            .unwrap_or_else(|| applied("Performance mode selected."))
    }

    async fn cycle(&mut self, source: Source) -> io::Result<Answer> {
        let mut script = self.0.borrow_mut();
        script.calls.push(Call::Cycle(source.wire()));
        script
            .cycles
            .pop_front()
            .unwrap_or_else(|| applied("Performance mode selected Balanced."))
    }

    async fn refresh(&mut self) -> io::Result<Status> {
        let hung = {
            let mut script = self.0.borrow_mut();
            script.calls.push(Call::Refresh);
            script.hung_refreshes
        };
        if hung {
            return hang().await;
        }
        self.0
            .borrow_mut()
            .refreshes
            .pop_front()
            .unwrap_or_else(|| Err(io::ErrorKind::Unsupported.into()))
    }

    async fn preview(&mut self, generation: i64, preset: Option<i32>) -> io::Result<Answer> {
        let hung = {
            let mut script = self.0.borrow_mut();
            script.calls.push(Call::Preview(generation, preset));
            script.hung_previews
        };
        if hung {
            return hang().await;
        }
        applied("Performance shortcut preview was published.")
    }
}

struct Posts(Arc<Mutex<Vec<usize>>>);

impl Broadcast for Posts {
    fn post(&self, value: usize) -> Result<(), u32> {
        self.0.lock().unwrap().push(value);
        Ok(())
    }
}

/// Tray `wParam`s: `CurrentMode` with a preset, `Failed`.
const fn current(preset: usize) -> usize {
    1 | (preset + 1) << 8
}
const FAILED_POST: usize = 2;

struct Harness {
    shortcuts: Arc<Shortcuts>,
    queued: Option<tokio::sync::mpsc::Receiver<Preview>>,
    service: Fake,
    posts: Arc<Mutex<Vec<usize>>>,
    notices: Arc<Mutex<Vec<Notice>>>,
    function_key: Arc<FunctionKey>,
    stop: watch::Sender<bool>,
}

fn ignore(_: Event) {}

fn harness() -> Harness {
    let posts = Arc::new(Mutex::new(Vec::new()));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let function_key = Arc::new(FunctionKey::default());
    function_key.started();
    let notifier = Notifier::best_effort(Ok(Box::new(Posts(Arc::clone(&posts)))), ignore);
    let (shortcuts, queued) = Shortcuts::new(QUIET, notifier, Arc::clone(&function_key), {
        let notices = Arc::clone(&notices);
        Box::new(move |notice| notices.lock().unwrap().push(notice))
    });
    Harness {
        shortcuts,
        queued: Some(queued),
        service: Fake::default(),
        posts,
        notices,
        function_key,
        stop: watch::channel(false).0,
    }
}

impl Harness {
    /// Run the role's transport loops on this thread.
    fn serve(&mut self) -> tokio::task::JoinHandle<io::Result<()>> {
        let (shortcuts, mut queued, mut sends, mut previews, mut stop) = (
            Arc::clone(&self.shortcuts),
            self.queued.take().unwrap(),
            self.service.clone(),
            self.service.clone(),
            self.stop.subscribe(),
        );
        tokio::task::spawn_local(async move {
            serve(
                &shortcuts,
                &mut queued,
                &mut sends,
                &mut previews,
                &|| Ok(()),
                &mut stop,
            )
            .await
        })
    }

    fn calls(&self) -> Vec<Call> {
        std::mem::take(&mut self.service.0.borrow_mut().calls)
    }

    fn posts(&self) -> Vec<usize> {
        std::mem::take(&mut self.posts.lock().unwrap())
    }

    fn notices(&self) -> Vec<Notice> {
        std::mem::take(&mut self.notices.lock().unwrap())
    }
}

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

/// Let the loops take what is queued, as managed.s worker does when it is
/// signaled, then move the clock.
async fn elapse(ms: u64) {
    settle().await;
    tokio::time::advance(Duration::from_millis(ms)).await;
    settle().await;
}

/// Run `test` with the loops of a fresh harness, on a paused clock.
fn with_harness<F: Future<Output = ()>>(test: impl FnOnce(Harness) -> F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(LocalSet::new().run_until(test(harness())));
}

#[test]
fn a_burst_chains_its_presets_and_sends_only_the_last_after_the_quiet_period() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        // Balanced is desired: Silent, Performance, then Custom.
        for _ in 0..3 {
            h.shortcuts.queue(Source::DedicatedButton);
            elapse(QUIET / 2).await;
        }
        assert_eq!(h.posts(), [current(0), current(2), current(5)]);
        assert_eq!(
            h.calls(),
            [
                Call::Preview(1, Some(0)),
                Call::Preview(2, Some(2)),
                Call::Preview(3, Some(5)),
            ]
        );
        elapse(QUIET).await;
        // Custom on a classified source carries the profile's saved levels,
        // as published; the Applied reply showed its selection already.
        assert_eq!(
            h.calls(),
            [
                Call::Override(json!({
                    "value": 5,
                    "lifetime": 0,
                    "customPerformance": {
                        "cpu": 3, "gpu": 2, "maximumFans": true, "gpuClockOffsets": null
                    },
                    "gpuClockTuning": null,
                })),
                Call::Preview(3, None),
            ]
        );
        assert!(h.posts().is_empty());
        assert!(h.notices().is_empty());
        // The applied chain keeps its preset until a status replaces it.
        h.shortcuts.queue(Source::FunctionP);
        assert_eq!(h.posts(), [current(1)]);
        h.shortcuts.observe(Some(status(|_| ())));
        h.shortcuts.queue(Source::FunctionP);
        assert_eq!(h.posts(), [current(0)]);
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

/// Managed `ResetFunctionPInput` cancels a pending Fn+P: it is never sent and
/// its preview is cleared. A pending press of the dedicated button survives
/// the same reset.
#[test]
fn a_fn_input_reset_cancels_only_a_pending_fn_p() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.shortcuts.queue(Source::FunctionP);
        settle().await;
        let selected = h.calls();
        // A reconnect resets the Fn input before the quiet period ends.
        h.shortcuts.observe(None);
        elapse(QUIET * 2).await;
        let canceled = h.calls();
        h.shortcuts.queue(Source::DedicatedButton);
        settle().await;
        h.calls();
        h.shortcuts.observe(None);
        elapse(QUIET * 2).await;
        let kept = h.calls();
        assert_eq!(selected, [Call::Preview(1, Some(0))]);
        // Never sent; only its preview is cleared.
        assert_eq!(canceled, [Call::Preview(1, None)]);
        assert!(
            matches!(&kept[..], [Call::Override(_), Call::Preview(2, None)]),
            "{kept:?}"
        );
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

/// A suspend or resume runs the same managed reset, which no status brings: a
/// Fn+P from before it is not sent after it.
#[test]
fn a_suspend_cancels_only_a_pending_fn_p() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.shortcuts.queue(Source::FunctionP);
        settle().await;
        assert_eq!(h.calls(), [Call::Preview(1, Some(0))]);
        h.shortcuts.cancel_function_p();
        h.shortcuts.cancel_function_p();
        settle().await;
        assert_eq!(h.calls(), [Call::Preview(1, None)]);
        elapse(3000).await;
        assert_eq!(h.calls(), []);
        // The dedicated button's press survives, as managed keeps it.
        h.shortcuts.queue(Source::DedicatedButton);
        settle().await;
        h.shortcuts.cancel_function_p();
        settle().await;
        assert!(matches!(h.calls()[..], [Call::Preview(2, Some(_))]));
        elapse(3000).await;
        assert!(matches!(h.calls()[..], [Call::Override(_), ..]));
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn nothing_selected_cycles_and_shows_the_service_s_message() {
    with_harness(|mut h| async move {
        let server = h.serve();
        // No status yet: no selection, no preview of it.
        h.shortcuts.queue(Source::FunctionP);
        assert!(h.posts().is_empty());
        elapse(QUIET * 2).await;
        // Managed clears the press's preview whatever it selected.
        assert_eq!(h.calls(), [Call::Cycle(1), Call::Preview(1, None)]);
        assert_eq!(h.posts(), [current(1)]);
        // An unverified status selects nothing either.
        h.shortcuts.observe(Some(status(|status| {
            status["deviceVerified"] = json!(false)
        })));
        h.service
            .0
            .borrow_mut()
            .cycles
            .push_back(applied("Performance mode selected Maximum Power."));
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        assert_eq!(h.calls(), [Call::Cycle(0), Call::Preview(2, None)]);
        assert_eq!(h.posts(), [current(7)]);
        assert!(h.notices().is_empty());
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn a_service_that_is_down_fails_the_press_once_and_never_sends_it_again() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.service
            .0
            .borrow_mut()
            .overrides
            .push_back(Err(io::ErrorKind::NotFound.into()));
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        let calls = h.calls();
        assert_eq!(calls.len(), 4, "{calls:?}");
        assert_eq!(calls[0], Call::Preview(1, Some(0)));
        assert!(matches!(calls[1], Call::Override(_)));
        // A Service that is down offers no readback either.
        assert_eq!(calls[2..], [Call::Refresh, Call::Preview(1, None)]);
        assert_eq!(h.posts(), [current(0), FAILED_POST]);
        assert_eq!(
            h.notices(),
            [
                Notice::RefreshFailed(io::ErrorKind::Unsupported),
                Notice::Failed(ShortcutFailure::RequestFailed(io::ErrorKind::NotFound)),
            ]
        );
        // The failed chain forgets its preset: the next press starts from
        // the desired one again, and nothing is resent meanwhile.
        elapse(QUIET * 10).await;
        assert!(h.calls().is_empty());
        h.shortcuts.queue(Source::DedicatedButton);
        assert_eq!(h.posts(), [current(0)]);
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn an_uncertain_override_is_settled_only_by_its_readback() {
    for (refreshed, notified) in [
        // The readback confirms the target: no failure is shown, but the
        // uncertain exchange is still reported, as managed does.
        (Some(confirmed(0)), vec![current(0)]),
        // The readback shows another preset: the failure is shown.
        (Some(confirmed(1)), vec![current(0), FAILED_POST]),
        // A readback on another power source confirms nothing.
        (
            Some(status(|status| {
                status["confirmedState"]["performance"] = json!(0);
                status["activePowerSource"] = json!(1);
            })),
            vec![current(0), FAILED_POST],
        ),
    ] {
        with_harness(|mut h| async move {
            let server = h.serve();
            h.shortcuts.observe(Some(status(|_| ())));
            {
                let mut script = h.service.0.borrow_mut();
                script
                    .overrides
                    .push_back(Err(io::ErrorKind::TimedOut.into()));
                script.refreshes.extend(refreshed.map(Ok));
            }
            h.shortcuts.queue(Source::DedicatedButton);
            elapse(QUIET * 2).await;
            let calls = h.calls();
            assert_eq!(calls.len(), 4, "{calls:?}");
            assert_eq!(calls[2], Call::Refresh);
            assert_eq!(h.posts(), notified);
            assert_eq!(
                h.notices(),
                [Notice::Failed(ShortcutFailure::RequestFailed(
                    io::ErrorKind::TimedOut
                ))]
            );
            h.stop.send(true).unwrap();
            server.await.unwrap().unwrap();
        });
    }
}

/// The installed port settles a press whose request got no clear answer by one
/// `observeState`, and asks for nothing else: the readback alone decides, even
/// one `ConfirmedPerformance` would not count because the performance write is
/// still marked unconfirmed, as in managed `PerformanceShortcutReadbackMatches`.
#[test]
fn the_installed_service_settles_an_unclear_press_by_one_observation() {
    let read = |performance: i32| {
        move |frame: &mut Value| {
            frame["status"]["confirmedState"]["performance"] = json!(performance);
            frame["status"]["unconfirmedWrites"] = json!([0]);
        }
    };
    let refused = |frame: &mut Value| {
        frame["success"] = json!(false);
        frame["error"] = json!("Fresh performance observation is unavailable.");
        frame["status"] = Value::Null;
    };
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: [(Edit, _, _); 3] = [
        (Box::new(read(0)), vec![current(0)], None),
        (Box::new(read(1)), vec![current(0), FAILED_POST], None),
        (
            Box::new(refused),
            vec![current(0), FAILED_POST],
            Some(Notice::RefreshFailed(io::ErrorKind::Unsupported)),
        ),
    ];
    for (edit, posts, refresh_failed) in cases {
        with_harness(|mut h| async move {
            let reads = Cell::new(0);
            let observe = async || {
                reads.set(reads.get() + 1);
                observed_state(&edit).await
            };
            // No authority: the request ends without an answer.
            let (mut sends, mut previews) = (ReportChannel::new(None), ReportChannel::new(None));
            let mut queued = h.queued.take().unwrap();
            let mut stop = h.stop.subscribe();
            let mut sends = Installed {
                channel: &mut sends,
                session: "",
                observe: &observe,
            };
            let mut previews = Installed {
                channel: &mut previews,
                session: "",
                observe: &observe,
            };
            let role = serve(
                &h.shortcuts,
                &mut queued,
                &mut sends,
                &mut previews,
                &|| Ok(()),
                &mut stop,
            );
            let press = async {
                h.shortcuts.observe(Some(status(|_| ())));
                h.shortcuts.queue(Source::DedicatedButton);
                elapse(QUIET * 2).await;
                elapse(QUIET * 50).await;
                assert_eq!(reads.get(), 1);
                assert_eq!(h.posts(), posts);
                let mut notices = h.notices();
                notices.retain(|notice| !matches!(notice, Notice::PreviewFailed(_)));
                let failed =
                    Notice::Failed(ShortcutFailure::RequestFailed(io::ErrorKind::Unsupported));
                assert_eq!(
                    notices,
                    refresh_failed
                        .into_iter()
                        .chain([failed])
                        .collect::<Vec<_>>()
                );
                h.stop.send(true).unwrap();
            };
            let (role, ()) = tokio::join!(role, press);
            role.unwrap();
        });
    }
}

#[test]
fn a_blocked_or_failed_reply_is_refreshed_and_shown() {
    for (status_code, reported) in [(BLOCKED, false), (FAILED, true)] {
        with_harness(|mut h| async move {
            let server = h.serve();
            h.shortcuts.observe(Some(status(|_| ())));
            h.service
                .0
                .borrow_mut()
                .overrides
                .push_back(Ok(Answer::Result(status_code, "Not now.".into())));
            h.shortcuts.queue(Source::DedicatedButton);
            elapse(QUIET * 2).await;
            assert_eq!(h.calls()[2], Call::Refresh);
            assert_eq!(h.posts(), [current(0), FAILED_POST]);
            let failed = Notice::Failed(ShortcutFailure::NotApplied);
            let notices = h.notices();
            assert_eq!(notices.contains(&failed), reported, "{notices:?}");
            h.stop.send(true).unwrap();
            server.await.unwrap().unwrap();
        });
    }
}

#[test]
fn a_status_change_in_the_quiet_period_stages_against_the_latest_status() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        let generation = h.function_key.started();
        h.function_key.observe(
            generation,
            &openblade_platform_windows::reactive_input::Event::Hid(
                openblade_platform_windows::reactive_input::Hid {
                    device: openblade_domain::function_row::Device::Rz09_0581,
                    handle: 1,
                    report: openblade_platform_windows::reactive_input::Report::new(&[
                        0x04, 0x0A, 0x00,
                    ]),
                },
            ),
        );
        assert!(h.function_key.pressed());
        h.shortcuts.queue(Source::DedicatedButton);
        // The power source changes before the send: managed refuses the
        // override, sends nothing, and resets the Fn+P input.
        h.shortcuts.observe(Some(status(|status| {
            status["activePowerSource"] = json!(1)
        })));
        assert!(!h.function_key.pressed());
        elapse(QUIET * 2).await;
        assert_eq!(
            h.calls(),
            [
                Call::Preview(1, Some(0)),
                Call::Refresh,
                Call::Preview(1, None)
            ]
        );
        assert_eq!(h.posts(), [current(0), FAILED_POST]);
        assert_eq!(
            h.notices(),
            [
                Notice::RefreshFailed(io::ErrorKind::Unsupported),
                Notice::Failed(ShortcutFailure::NotStaged),
            ]
        );
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn a_reconnect_releases_fn_and_keeps_the_pending_press() {
    with_harness(|mut h| async move {
        let server = h.serve();
        let generation = h.function_key.started();
        h.shortcuts.observe(Some(status(|_| ())));
        h.function_key.observe(generation, &fn_held());
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET / 2).await;
        h.shortcuts.observe(None);
        assert_eq!(h.function_key.read(), Some(false));
        // Managed's reset cancels no pending shortcut: it is sent against the
        // status kept across the reconnect.
        elapse(QUIET).await;
        let calls = h.calls();
        assert!(matches!(&calls[1], Call::Override(value) if value["value"] == json!(0)));
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn a_stop_in_the_quiet_period_cancels_the_press_and_clears_its_preview() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET / 2).await;
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
        assert_eq!(
            h.calls(),
            [Call::Preview(1, Some(0)), Call::Preview(1, None)]
        );
        // A press after the stop is refused and leaves no preview behind.
        h.shortcuts.queue(Source::DedicatedButton);
        assert_eq!(h.notices(), [Notice::QueueRejected]);
    });
}

#[test]
fn a_failed_verification_ends_the_sends_before_the_request() {
    with_harness(|mut h| async move {
        let (shortcuts, mut queued, mut sends, mut previews, mut stop) = (
            Arc::clone(&h.shortcuts),
            h.queued.take().unwrap(),
            h.service.clone(),
            h.service.clone(),
            h.stop.subscribe(),
        );
        let server = tokio::task::spawn_local(async move {
            serve(
                &shortcuts,
                &mut queued,
                &mut sends,
                &mut previews,
                &|| Err(io::ErrorKind::PermissionDenied.into()),
                &mut stop,
            )
            .await
        });
        h.shortcuts.observe(Some(status(|_| ())));
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        let error = server.await.unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        // The interrupted send's preview is cleared on the way out.
        assert_eq!(
            h.calls(),
            [Call::Preview(1, Some(0)), Call::Preview(1, None)]
        );
    });
}

/// Fn held on the RZ09-0581's function report.
fn fn_held() -> openblade_platform_windows::reactive_input::Event<Device> {
    use openblade_platform_windows::reactive_input::{Event, Hid, Report};
    Event::Hid(Hid {
        device: Device::Rz09_0581,
        handle: 1,
        report: Report::new(&[0x04, 0x0A, 0x00]),
    })
}

/// The shared Fn observation is released exactly where the recorded managed
/// loop runs `ResetFunctionPInput`, through the role's own status handling:
/// statuses, reconnects and a status that fails its checks.
#[test]
fn the_managed_loop_s_recorded_fn_resets_match() {
    for (name, steps) in fn_input_reset_updates() {
        with_harness(|h| async move {
            let generation = h.function_key.started();
            for (index, step) in steps.iter().enumerate() {
                h.function_key.observe(generation, &fn_held());
                let published = publish_status(&h.shortcuts, &step.update, || {
                    if step.verified {
                        Ok(())
                    } else {
                        Err(io::Error::other("origin lost"))
                    }
                });
                assert_eq!(published.is_ok(), step.verified, "{name} step {index}");
                assert_eq!(
                    h.function_key.read(),
                    Some(!step.reset),
                    "{name} step {index}"
                );
            }
        });
    }
}

/// The RZ09-0581's own Fn (managed `performanceFunctionKeyPressed`) is no
/// reset's: after a status releases the shared observation, Fn with the
/// performance button is still M4, which the special keys may override.
#[test]
fn a_status_reset_keeps_the_rz09_0581_s_own_fn() {
    use openblade_platform_windows::reactive_input::{Event as Input, Hid, Report};
    let hid = |bytes: &[u8]| {
        Input::Hid(Hid {
            device: Device::Rz09_0581,
            handle: 1,
            report: Report::new(bytes),
        })
    };
    with_harness(|h| async move {
        let generation = h.function_key.started();
        let m4_overridden: super::M4Override = Arc::new(|device| device == Device::Rz09_0581);
        let mut decoders = Decoders::default();
        let mut feed = |event: Input<Device>| {
            h.function_key.observe(generation, &event);
            decode(&mut decoders, &m4_overridden, &event)
        };
        h.shortcuts.observe(Some(status(|_| ())));
        feed(fn_held());
        h.shortcuts.observe(Some(status(|status| {
            status["keyboardDriverModeActive"] = json!(false);
        })));
        assert_eq!(h.function_key.read(), Some(false));
        assert_eq!(feed(hid(&[0x04, 0x0A, 0xD3])), None);
        feed(hid(&[0x04, 0x00, 0x00]));
        assert_eq!(
            feed(hid(&[0x04, 0xD3, 0x00])),
            Some(Source::DedicatedButton)
        );
    });
}

#[test]
fn a_stop_during_a_send_drops_it_and_clears_its_preview() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.service.0.borrow_mut().hung_sends = true;
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        let calls = h.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(matches!(calls[1], Call::Override(_)));
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
        // The interrupted send is never resent, and shows no outcome.
        assert_eq!(h.calls(), [Call::Preview(1, None)]);
        assert_eq!(h.posts(), [current(0)]);
        assert!(h.notices().is_empty());
    });
}

#[test]
fn a_hung_service_holds_the_next_press_until_the_stop() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.service.0.borrow_mut().hung_sends = true;
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        // The next press chains on and is shown, but waits for the send.
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 10).await;
        let calls = h.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Override(_)))
                .count(),
            1
        );
        assert_eq!(calls.last(), Some(&Call::Preview(2, Some(2))));
        assert_eq!(h.posts(), [current(0), current(2)]);
        // The stop cancels the waiting press and clears both previews.
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
        let mut clears = h.calls();
        clears.sort_by_key(|call| match call {
            Call::Preview(generation, _) => *generation,
            _ => 0,
        });
        assert_eq!(clears, [Call::Preview(1, None), Call::Preview(2, None)]);
    });
}

#[test]
fn a_hung_refresh_ends_after_its_budget_and_shows_the_failure() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        {
            let mut script = h.service.0.borrow_mut();
            script.hung_refreshes = true;
            script
                .overrides
                .push_back(Ok(Answer::Result(BLOCKED, "Not now.".into())));
        }
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET * 2).await;
        assert_eq!(h.calls().last(), Some(&Call::Refresh));
        assert_eq!(h.posts(), [current(0)]);
        let budget = u64::try_from(REFRESH.as_millis()).unwrap();
        elapse(budget).await;
        assert_eq!(h.calls(), [Call::Preview(1, None)]);
        assert_eq!(h.posts(), [FAILED_POST]);
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

#[test]
fn the_stop_drain_ends_at_its_budget_under_a_hung_preview() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        h.service.0.borrow_mut().hung_previews = true;
        h.shortcuts.queue(Source::DedicatedButton);
        elapse(QUIET / 2).await;
        let started = tokio::time::Instant::now();
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
        assert_eq!(started.elapsed(), STOP_DRAIN);
        // The clear was attempted once and dropped with the drain.
        assert_eq!(
            h.calls(),
            [Call::Preview(1, Some(0)), Call::Preview(1, None)]
        );
    });
}

#[test]
fn a_full_preview_queue_skips_the_preview_and_keeps_the_press() {
    with_harness(|mut h| async move {
        h.shortcuts.observe(Some(status(|_| ())));
        // Nothing drains the queue yet.
        for _ in 0..=PREVIEWS {
            h.shortcuts.queue(Source::DedicatedButton);
        }
        assert_eq!(h.notices(), [Notice::PreviewOverflowed]);
        assert_eq!(h.posts().len(), PREVIEWS + 1);
        let server = h.serve();
        elapse(QUIET * 2).await;
        let calls = h.calls();
        let previews = calls
            .iter()
            .filter(|call| matches!(call, Call::Preview(_, Some(_))))
            .count();
        assert_eq!(previews, PREVIEWS);
        // The last press is still sent. Its clear names generation 33, whose
        // preview was skipped, so the Service keeps generation 32's preview
        // until the next press: the overflow policy skips the newest.
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, Call::Override(_)))
                .count(),
            1
        );
        assert_eq!(calls.last(), Some(&Call::Preview(33, None)));
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}

/// A transport that ends, cleanly or not, ends the input with it and is the
/// role's result: no press is taken that nothing would send.
#[test]
fn the_role_ends_with_its_transport() {
    struct Dropped(Rc<RefCell<bool>>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            *self.0.borrow_mut() = true;
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    for failed in [true, false] {
        let dropped = Rc::new(RefCell::new(false));
        let input = {
            let guard = Dropped(Rc::clone(&dropped));
            async move {
                let _guard = guard;
                std::future::pending::<io::Result<()>>().await
            }
        };
        let transport = async move {
            if failed {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        };
        // A regression to a plain join would park on the pending input, so
        // the timeout turns it into a failure instead of a hung job.
        let result = runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), with_transport(input, transport)).await
            })
            .expect("the role ends with its transport");
        assert_eq!(result.is_err(), failed);
        assert!(*dropped.borrow());
    }
}

/// What the native composition does with each native Service status the
/// real managed loop was recorded with
/// (`ServiceReactiveLightingLoopTests.NativePerformanceShortcutVectors`):
/// the presets it shows, the one request it sends, its previews in order,
/// and what it shows for the reply.
#[test]
fn the_managed_loop_s_recorded_shortcuts_match() {
    let recorded: Value = serde_json::from_str(include_str!(
        "../../../tests/data/performance-shortcut-composition-vectors.json"
    ))
    .unwrap();
    let rows = recorded["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 29);
    for row in rows {
        let name = row["name"].as_str().unwrap().to_owned();
        let mut frame: Value = serde_json::from_str(row["frame"].as_str().unwrap()).unwrap();
        let snapshot: Snapshot = serde_json::from_value(frame["status"].take()).unwrap();
        let status = Status::decode(&snapshot.performance_shortcut());
        // The managed loop records only the button: its Fn+P is the shared
        // default Fn layer's.
        assert_eq!(row["source"], json!(0), "{name}");
        let source = Source::DedicatedButton;
        let presses = row["presses"].as_u64().unwrap();
        let expected = json!({
            "selected": row["selected"],
            "applied": row["applied"].as_array().unwrap().len(),
            "failed": row["failed"],
            "request": row["request"],
            "previews": row["previews"],
        });
        with_harness(|mut h| async move {
            {
                let mut script = h.service.0.borrow_mut();
                script.overrides.push_back(applied("Applied"));
                script.cycles.push_back(applied("Applied"));
            }
            let server = h.serve();
            h.shortcuts.observe(Some(status));
            for _ in 0..presses {
                h.shortcuts.queue(source);
            }
            let selected: Vec<usize> = h.posts().iter().map(|post| (post >> 8) - 1).collect();
            elapse(QUIET * 3).await;
            let shown = h.posts();
            let mut requests = Vec::new();
            let mut previews = Vec::new();
            for call in h.calls() {
                match call {
                    Call::Override(value) => requests.push(json!({ "override": {
                        "value": value["value"],
                        "lifetime": value["lifetime"],
                        "customPerformance": match &value["customPerformance"] {
                            Value::Null => Value::Null,
                            custom => json!({
                                "cpu": custom["cpu"],
                                "gpu": custom["gpu"],
                                "maximumFans": custom["maximumFans"],
                                "gpuClockOffsets": if custom["gpuClockOffsets"].is_null() {
                                    Value::Null
                                } else {
                                    json!("set")
                                },
                            }),
                        },
                    }})),
                    Call::Cycle(source) => requests.push(json!({ "cycle": source })),
                    Call::Preview(_, preset) => previews.push(json!(preset)),
                    Call::Refresh => requests.push(json!("refresh")),
                }
            }
            assert_eq!(requests.len(), 1, "{name}: {requests:?}");
            let observed = json!({
                "selected": selected,
                // A reply with no preset in its message shows the current
                // mode without one.
                "applied": shown.iter().filter(|post| **post == 1).count(),
                "failed": shown.iter().filter(|post| **post == FAILED_POST).count(),
                "request": requests[0],
                "previews": previews,
            });
            assert_eq!(observed, expected, "{name}");
            assert!(h.notices().is_empty(), "{name}");
            h.stop.send(true).unwrap();
            server.await.unwrap().unwrap();
        });
    }
}

/// The function-row hook's Fn+P port queues `FunctionP`: a Fn input reset
/// cancels it before it is sent, as it cancels only Fn+P.
#[cfg(feature = "agent-function-row-v1")]
#[test]
fn the_function_row_port_queues_fn_p() {
    with_harness(|mut h| async move {
        let server = h.serve();
        h.shortcuts.observe(Some(status(|_| ())));
        let port = super::function_p(Arc::clone(&h.shortcuts));
        port();
        settle().await;
        assert_eq!(h.calls(), [Call::Preview(1, Some(0))]);
        h.shortcuts.observe(None);
        elapse(QUIET * 2).await;
        assert_eq!(h.calls(), [Call::Preview(1, None)]);
        h.stop.send(true).unwrap();
        server.await.unwrap().unwrap();
    });
}
