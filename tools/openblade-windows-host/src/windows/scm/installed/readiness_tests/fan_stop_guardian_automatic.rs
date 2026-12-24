//! Automatic Stop's monitor (`Runtime::automatic_fan_stop`) through the
//! source's own run (`StatusSource::monitor_fan_stop`), with the guardian
//! controller over the scripted client and a scripted temperature source
//! on a scripted clock: the interval, every site that resets it, the
//! pauses an entry raises, and the entry itself. Ports of managed
//! `ServiceControlRuntimeTests.FanStopAutomation` scenarios. The loop that
//! starts the runs is `fan_stop_monitor_loop`'s; two tests here drive it in
//! real time over this source.
use super::automation::{armed, automation, enabled, resume, settings, view};
use super::*;
use crate::installed::readiness::thermal_mutation::{FanStopSample, FanStopTemperatures};
use openblade_domain::fan_stop::{
    TICKS_PER_SECOND,
    eligibility::{Mode, PauseReason},
    sampler::Reading,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};
use tokio::sync::oneshot;
use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;

const SECOND: i64 = TICKS_PER_SECOND;
const SUSPEND: u32 = 4;
const RESUME: u32 = 18;
/// `PBT_APMPOWERSTATUSCHANGE`.
const POWER_STATUS: u32 = 10;
const RESUME_WAITING: &str = "Automatic Stop is waiting for a new cool interval.";
const RETURNED: &str = "Firmware Auto, durable cleanup and native release confirmed.";
const COOL: Reading = Reading {
    cpu: Some(40),
    gpu: Some(40),
    gpu_inactive: true,
    gpu_powered_down: false,
};

/// What the next sample does.
enum Step {
    /// Completes `latency` ticks after it began.
    Read(Option<Reading>, i64),
    /// Its workers refuse it.
    Refused,
    /// Completes when the test sends its reading.
    Held(oneshot::Receiver<Option<Reading>>),
}

/// The monitor's temperatures and clock: a cool sample at once unless a
/// step says otherwise.
#[derive(Default)]
struct Script {
    clock: Cell<i64>,
    steps: RefCell<VecDeque<Step>>,
    samples: Cell<usize>,
}

impl FanStopTemperatures for Script {
    fn now(&self) -> i64 {
        self.clock.get()
    }

    fn sample(&self) -> Option<FanStopSample> {
        self.samples.set(self.samples.get() + 1);
        let step = self.steps.borrow_mut().pop_front();
        match step.unwrap_or(Step::Read(Some(COOL), 0)) {
            Step::Refused => None,
            Step::Read(reading, latency) => {
                self.clock.set(self.clock.get() + latency);
                Some(Box::pin(std::future::ready(reading)))
            }
            Step::Held(reading) => Some(Box::pin(async move { reading.await.ok().flatten() })),
        }
    }
}

/// A guarded rig whose monitor samples the script.
struct Monitored {
    guarded: Guarded,
    script: Rc<Script>,
}

impl std::ops::Deref for Monitored {
    type Target = Guarded;
    fn deref(&self) -> &Guarded {
        &self.guarded
    }
}

fn monitored(guarded: Guarded) -> Monitored {
    let script = Rc::new(Script::default());
    guarded
        .rig
        .runtime
        .script_fan_stop_temperatures(script.clone());
    Monitored { guarded, script }
}

/// Automatic Stop armed for the caller with managed's
/// `AutomaticCustomSettings` (three seconds), nothing sampled yet.
async fn waiting() -> Monitored {
    monitored(armed().await)
}

impl Monitored {
    fn step(&self, step: Step) {
        self.script.steps.borrow_mut().push_back(step);
    }

    fn advance(&self, seconds: i64) {
        self.script
            .clock
            .set(self.script.clock.get() + seconds * SECOND);
    }

    fn samples(&self) -> usize {
        self.script.samples.get()
    }

    /// Sets the script clock to the real time since `start`, for the loop's
    /// own interval.
    fn follow(&self, start: std::time::Instant) {
        let millis = i64::try_from(start.elapsed().as_millis()).unwrap();
        self.script.clock.set(millis * (SECOND / 1000));
    }

    /// When the current cool interval began, in seconds.
    fn cool_since(&self) -> Option<i64> {
        let timer = self.rig.runtime.fan_stop_timer_for_tests();
        timer.cool_since().map(|since| since / SECOND)
    }

    /// One monitor run as the readiness loop starts it.
    async fn begin(&self) -> impl Future<Output = io::Result<()>> + use<> {
        self.rig
            .source
            .lock()
            .await
            .monitor_fan_stop()
            .expect("a monitor run")
    }

    /// `run` to its end; an owner it starts confirms stopped fans.
    async fn confirming<T>(&self, run: impl Future<Output = T>) -> T {
        let starts = self.starts();
        tokio::pin!(run);
        let mut confirmed = false;
        loop {
            tokio::select! {
                biased;
                done = &mut run => return done,
                () = tokio::task::yield_now(), if !confirmed => {
                    if self.starts() > starts {
                        self.client.stopped(power::USB_C);
                        confirmed = true;
                    }
                }
            }
        }
    }

    async fn run(&self) {
        let run = self.begin().await;
        self.confirming(run).await.unwrap();
    }

    /// Polls `run` until the owner has been asked to start.
    async fn until_started(&self, mut run: Pin<&mut impl Future<Output = io::Result<()>>>) {
        let starts = self.starts();
        loop {
            tokio::select! {
                biased;
                done = &mut run => panic!("the run ended before a start: {done:?}"),
                () = tokio::task::yield_now() => if self.starts() > starts { return },
            }
        }
    }

    /// Managed `SampleAutomaticFanStopAsync(n)`: a run, then `n` more a
    /// second apart.
    async fn sample(&self, n: usize) {
        self.run().await;
        for _ in 0..n {
            self.advance(1);
            self.run().await;
        }
    }

    /// The settings of every Start, in order.
    fn started(&self) -> Vec<openblade_domain::fan_stop::FanStopSettings> {
        self.client
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Start(_, settings) => Some(settings),
                _ => None,
            })
            .collect()
    }
}

/// Managed `AutomaticFanStopIsOptInAndUsesThirtySecondDefault`: nothing is
/// sampled until the caller enables automatic Stop, and the saved defaults
/// wait thirty seconds before the Stop starts with those settings.
#[tokio::test]
async fn automatic_stop_is_opt_in_and_waits_thirty_seconds_by_default() {
    let m = monitored(guarded());
    fresh_observe(&m.rig).await;
    m.sample(40).await;
    assert_eq!((m.samples(), m.starts()), (0, 0));
    assert_eq!(automation(&m).await, (json!(0), json!(0)));

    let reply = m
        .rig
        .request(settings(1, json!({"automaticEnabled": true})))
        .await;
    assert_eq!(reply["result"]["status"], 0, "{reply}");
    m.advance(1);
    m.sample(29).await;
    assert_eq!((m.samples(), m.starts()), (30, 0));
    m.advance(1);
    m.run().await;
    let started = m.started();
    assert_eq!(started.len(), 1);
    assert!(started[0].automatic_enabled);
    assert_eq!(started[0].seconds_below_limits, 30);
    m.maintain().await;
    assert_eq!(automation(&m).await, (json!(3), json!(0)));
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopStartsPausedAfterRestart`: a Service that finds
/// automatic Stop saved enabled starts paused `Restarted` and samples
/// nothing until the caller resumes it.
#[tokio::test]
async fn a_restarted_service_samples_nothing_until_resumed() {
    let files = {
        let guarded = armed().await;
        let files = guarded.rig.files.clone();
        guarded.rig.stop().await;
        files
    };
    let m = monitored(guarded_over(files));
    fresh_observe(&m.rig).await;
    // Paused `Restarted`; the view also applies the pair's activation pause.
    assert_eq!(view(&m).0, Mode::Paused);
    m.sample(5).await;
    assert_eq!((m.samples(), m.starts()), (0, 0));
    let reply = m.rig.request(resume(1)).await;
    assert_eq!(reply["result"]["message"], RESUME_WAITING);
    m.sample(3).await;
    assert_eq!(m.starts(), 1);
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopRequiresContinuousCoolInterval`: cool samples
/// at most two seconds apart keep the interval, a longer gap restarts it,
/// and a full interval starts the Stop with the saved settings.
#[tokio::test]
async fn a_gap_longer_than_a_sample_s_age_restarts_the_interval() {
    let m = waiting().await;
    m.run().await;
    m.advance(2);
    m.run().await;
    assert_eq!(m.cool_since(), Some(0));
    m.advance(3);
    m.run().await;
    assert_eq!(m.cool_since(), Some(5));
    m.advance(2);
    m.run().await;
    assert_eq!(m.starts(), 0);
    m.advance(1);
    m.run().await;
    assert_eq!(m.started().len(), 1);
    assert_eq!(m.started()[0].seconds_below_limits, 3);
    m.rig.stop().await;
}

/// A clock that steps back restarts the interval at the sample that saw
/// it: one second back from two lands on one, not on the interval's start,
/// so the Stop needs three more seconds from there.
#[tokio::test]
async fn a_clock_that_steps_back_restarts_the_interval_there() {
    let m = waiting().await;
    m.sample(2).await;
    assert_eq!(m.cool_since(), Some(0));
    m.advance(-1);
    m.run().await;
    assert_eq!(m.cool_since(), Some(1));
    m.advance(1);
    m.run().await;
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 0);
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 1);
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopTransientReadFailureRestartsInterval`: a sample
/// its workers refuse, one that came back late or canceled, one out of
/// range and a warm one each restart the interval without pausing.
#[tokio::test]
async fn a_sample_that_is_not_cool_and_valid_restarts_the_interval() {
    type Row = (&'static str, fn() -> Step);
    let rows: [Row; 5] = [
        ("refused", || Step::Refused),
        ("canceled", || Step::Read(None, 0)),
        ("late", || Step::Read(Some(COOL), 3 * SECOND)),
        ("invalid", || {
            Step::Read(Some(Reading { cpu: None, ..COOL }), 0)
        }),
        ("warm", || {
            Step::Read(
                Some(Reading {
                    cpu: Some(70),
                    ..COOL
                }),
                0,
            )
        }),
    ];
    for (name, step) in rows {
        let m = waiting().await;
        m.sample(2).await;
        assert_eq!(m.cool_since(), Some(0), "{name}");
        m.advance(1);
        m.step(step());
        m.run().await;
        assert_eq!(m.cool_since(), None, "{name}");
        assert_eq!(view(&m), (Mode::Armed, PauseReason::None), "{name}");
        m.advance(1);
        m.sample(2).await;
        assert_eq!(m.starts(), 0, "{name}");
        m.advance(1);
        m.run().await;
        assert_eq!(m.starts(), 1, "{name}");
        m.rig.stop().await;
    }
}

/// Managed `AutomaticFanStopManualAutoPausesUntilResume`: a manual Auto
/// pauses the interval, a paused Stop samples nothing, and a resume waits
/// for a new full interval.
#[tokio::test]
async fn a_manual_auto_pauses_and_a_resume_needs_a_new_interval() {
    let m = waiting().await;
    m.sample(2).await;
    m.rig.request(mode(1, 0)).await;
    assert_eq!(view(&m), (Mode::Paused, PauseReason::ManualAuto));
    m.advance(1);
    m.run().await;
    assert_eq!(m.samples(), 3);
    let reply = m.rig.request(resume(2)).await;
    assert_eq!(reply["result"]["message"], RESUME_WAITING);
    m.advance(1);
    m.sample(2).await;
    assert_eq!(m.starts(), 0);
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 1);
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopResumeAfterManualAutoRequiresNewInterval`: an
/// automatic Stop the caller returns to Auto pauses `ManualAuto`; once its
/// completion is observed a resume arms again, and the next Stop needs a
/// new full interval.
#[tokio::test]
async fn a_resume_after_a_manual_auto_of_an_automatic_stop_waits_a_new_interval() {
    let m = waiting().await;
    m.sample(3).await;
    assert_eq!(m.starts(), 1);
    m.client.complete_on_auto(true);
    let reply = m.rig.request(mode(1, 0)).await;
    assert_eq!(reply["result"], json!({"status": 1, "message": RETURNED}));
    assert_eq!(view(&m), (Mode::Paused, PauseReason::ManualAuto));
    m.maintain().await;
    let reply = m.rig.request(resume(2)).await;
    assert_eq!(reply["result"]["message"], RESUME_WAITING);
    // The delegation dropped the kept class; the next read keeps one.
    m.age_supply(INTERVAL);
    assert!(m.observes().await);
    m.advance(1);
    m.sample(2).await;
    assert_eq!(m.starts(), 1);
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 2);
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopManualAutoDuringSampleCannotStartStop`: a
/// boundary raised while a sample is in flight voids it, whether it resets
/// the timer and pauses (a manual Auto), only resets it (a save of new
/// limits that keeps automatic Stop armed) or only pauses (a stronger
/// adapter), so the run starts nothing even when the interval was due.
#[tokio::test]
async fn a_boundary_raised_during_the_sample_voids_it() {
    for boundary in ["manual", "save", "power"] {
        let m = waiting().await;
        m.sample(2).await;
        let (send, held) = oneshot::channel();
        m.step(Step::Held(held));
        m.advance(1);
        let run = m.begin().await;
        tokio::pin!(run);
        tokio::select! {
            biased;
            done = &mut run => panic!("{boundary}: the run did not wait: {done:?}"),
            () = tokio::task::yield_now() => {}
        }
        let expected = match boundary {
            "manual" => {
                m.rig.request(mode(1, 0)).await;
                (Mode::Paused, PauseReason::ManualAuto)
            }
            "save" => {
                let limit = json!({"automaticCpuBelowCelsius": 45});
                m.rig.request(settings(1, enabled(limit))).await;
                (Mode::Armed, PauseReason::None)
            }
            _ => {
                m.adapter(FULL);
                m.age_supply(INTERVAL);
                assert!(m.observes().await, "{boundary}");
                m.maintain().await;
                (Mode::Paused, PauseReason::PowerChanged)
            }
        };
        assert_eq!(view(&m), expected, "{boundary}");
        send.send(Some(COOL)).unwrap();
        run.await.unwrap();
        assert_eq!(m.cool_since(), None, "{boundary}");
        assert_eq!(m.starts(), 0, "{boundary}");
        m.rig.stop().await;
    }
}

/// Managed's recheck after the sample (`FanStopEntryAdmitted`): a session
/// that stops authorizing while the sample is in flight voids it, so the
/// interval restarts rather than counting it.
#[tokio::test]
async fn a_session_lost_during_the_sample_voids_it() {
    let m = waiting().await;
    m.sample(1).await;
    assert_eq!(m.cool_since(), Some(0));
    let (send, held) = oneshot::channel();
    m.step(Step::Held(held));
    m.advance(1);
    let run = m.begin().await;
    tokio::pin!(run);
    tokio::select! {
        biased;
        done = &mut run => panic!("the run did not wait: {done:?}"),
        () = tokio::task::yield_now() => {}
    }
    m.rig.custody.fresh_refuse.store(true, Ordering::Release);
    send.send(Some(COOL)).unwrap();
    run.await.unwrap();
    assert_eq!(m.cool_since(), None);
    assert_eq!(view(&m), (Mode::Armed, PauseReason::None));
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopManualAutoDuringConfirmationReturnsToAuto`: a
/// manual Auto while the owner has not yet confirmed the automatic Stop
/// returns the fans to Auto at once and pauses; nothing restarts.
#[tokio::test]
async fn a_manual_auto_during_the_confirmation_returns_to_auto_and_pauses() {
    let m = waiting().await;
    m.client.complete_on_auto(true);
    m.sample(2).await;
    m.advance(1);
    let run = m.begin().await;
    tokio::pin!(run);
    m.until_started(run.as_mut()).await;
    let (ran, reply) = tokio::join!(run, m.rig.request(mode(1, 0)));
    ran.unwrap();
    // The run handed back first, so the request finds nothing owned.
    assert_eq!(
        reply["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
    assert_eq!(m.autos(), 1);
    assert_eq!(view(&m), (Mode::Paused, PauseReason::ManualAuto));
    m.maintain().await;
    m.advance(1);
    m.sample(4).await;
    assert_eq!(m.starts(), 1);
    assert_eq!(view(&m), (Mode::Paused, PauseReason::ManualAuto));
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopOnlyThermalCompletionRearms` through the
/// monitor: an automatic Stop that ends at its thermal threshold re-arms
/// and the next one needs a new full interval; any other end pauses by
/// its reason and samples nothing.
#[tokio::test]
async fn only_a_thermal_completion_re_arms_the_monitor() {
    for (end, state, reason) in [
        (EndReason::ThermalThreshold, 1, 0),
        (EndReason::CallerRequest, 2, 1),
        (EndReason::PowerChanged, 2, 4),
        (EndReason::SafetyCondition, 2, 5),
    ] {
        let m = waiting().await;
        m.sample(3).await;
        assert_eq!(m.starts(), 1, "{end:?}");
        m.maintain().await;
        assert_eq!(automation(&m).await, (json!(3), json!(0)), "{end:?}");
        m.client.complete(end);
        m.maintain().await;
        assert_eq!(
            automation(&m).await,
            (json!(state), json!(reason)),
            "{end:?}"
        );
        // The delegation dropped the kept class; the next read keeps one.
        m.age_supply(INTERVAL);
        assert!(m.observes().await, "{end:?}");
        let samples = m.samples();
        m.advance(1);
        m.sample(2).await;
        assert_eq!(m.starts(), 1, "{end:?}");
        m.advance(1);
        m.run().await;
        if state == 1 {
            assert_eq!(m.samples(), samples + 4, "{end:?}");
            assert_eq!(m.starts(), 2, "{end:?}");
        } else {
            assert_eq!((m.samples(), m.starts()), (samples, 1), "{end:?}");
        }
        m.rig.stop().await;
    }
}

/// Managed `AutomaticFanStopFailedAttemptDoesNotRetry`: a Start the client
/// does not submit, or one whose submission is uncertain, pauses
/// `AttemptFailed`, and the monitor never starts again by itself.
#[tokio::test]
async fn a_failed_or_uncertain_attempt_is_never_retried() {
    for submission in [Submission::NotSubmitted, Submission::Uncertain] {
        let m = waiting().await;
        m.client.script_start(submission);
        m.sample(3).await;
        assert_eq!(m.starts(), 1, "{submission:?}");
        assert_eq!(
            view(&m),
            (Mode::Paused, PauseReason::AttemptFailed),
            "{submission:?}"
        );
        m.maintain().await;
        m.advance(1);
        m.sample(5).await;
        assert_eq!(m.starts(), 1, "{submission:?}");
        assert_eq!(m.samples(), 4, "{submission:?}");
        m.rig.stop().await;
    }
}

/// The maintenance pass and a client notification never sample or enter:
/// only the monitor's run does.
#[tokio::test]
async fn maintenance_and_notifications_never_sample() {
    let m = waiting().await;
    for _ in 0..5 {
        m.client.notify_only();
        m.maintain().await;
        m.advance(1);
    }
    assert_eq!((m.samples(), m.starts()), (0, 0));
    assert_eq!(m.cool_since(), None);
    m.rig.stop().await;
}

/// Managed `AutomaticFanStopSessionAndPowerPreconditionsResetWithoutPausing`:
/// low power, a locked session and another console session each refuse a
/// run's capture; the interval restarts and automatic Stop stays armed.
#[tokio::test]
async fn a_refused_session_restarts_the_interval_without_pausing() {
    for refusal in ["low power", "locked", "console"] {
        let m = waiting().await;
        m.sample(2).await;
        let custody = &m.rig.custody;
        match refusal {
            "low power" => custody.lifecycle.ingress(POWER, SUSPEND),
            "locked" => custody.fresh_refuse.store(true, Ordering::Release),
            _ => custody.current_session.store(8, Ordering::Release),
        }
        m.advance(1);
        m.run().await;
        assert_eq!(m.samples(), 3, "{refusal}");
        assert_eq!(m.cool_since(), None, "{refusal}");
        assert_eq!(view(&m), (Mode::Armed, PauseReason::None), "{refusal}");
        match refusal {
            "low power" => custody.lifecycle.ingress(POWER, RESUME),
            "locked" => custody.fresh_refuse.store(false, Ordering::Release),
            _ => custody.current_session.store(7, Ordering::Release),
        }
        m.advance(1);
        m.sample(2).await;
        assert_eq!(m.starts(), 0, "{refusal}");
        m.advance(1);
        m.run().await;
        assert_eq!(m.starts(), 1, "{refusal}");
        m.rig.stop().await;
    }
}

/// The owner's pump input stays fresh past its staleness bound while the
/// monitor's Stop waits for its confirmation under the operation gate: the
/// maintenance passes keep publishing it without the gate.
#[tokio::test]
async fn continuity_stays_fresh_while_the_automatic_stop_confirms() {
    let m = waiting().await;
    m.sample(2).await;
    m.advance(1);
    let run = m.begin().await;
    tokio::pin!(run);
    m.until_started(run.as_mut()).await;
    // Past the three-second bound the last lease's publication would have.
    for _ in 0..8 {
        tokio::select! {
            biased;
            done = &mut run => panic!("the run ended unconfirmed: {done:?}"),
            () = async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                m.maintain().await;
            } => {}
        }
        assert!(m.continuity.admission().is_some_and(|a| a.can_stop()));
    }
    m.client.stopped(power::USB_C);
    run.await.unwrap();
    assert_eq!(m.starts(), 1);
    assert_eq!(view(&m), (Mode::Armed, PauseReason::None));
    m.rig.stop().await;
}

/// Managed's `catch` around the automatic `SetModeAsync`: a run dropped
/// while its Stop confirms latches the owner's Auto and pauses
/// `AttemptFailed`.
#[tokio::test]
async fn a_dropped_run_latches_auto_and_pauses() {
    let m = waiting().await;
    m.sample(2).await;
    m.advance(1);
    {
        let run = m.begin().await;
        tokio::pin!(run);
        m.until_started(run.as_mut()).await;
    }
    assert!(m.client.auto_latched());
    assert_eq!(view(&m), (Mode::Paused, PauseReason::AttemptFailed));
    m.rig.stop().await;
}

/// The entry reading at Due finds an unclassified supply: the entry is
/// refused before anything is dispatched, the interval restarts, and
/// automatic Stop stays armed for the next one.
#[tokio::test]
async fn an_entry_the_reading_at_due_refuses_restarts_the_interval() {
    let m = waiting().await;
    m.sample(2).await;
    m.levels((LIMITED, 0));
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 0);
    assert_eq!(m.cool_since(), None);
    assert_eq!(view(&m), (Mode::Armed, PauseReason::None));
    m.levels((LIMITED, 15));
    m.advance(1);
    m.sample(3).await;
    assert_eq!(m.starts(), 1);
    m.rig.stop().await;
}

/// The entry reading at Due finds a stronger adapter: the power boundary
/// pauses automatic Stop before anything is dispatched.
#[tokio::test]
async fn a_stronger_adapter_at_due_pauses_without_a_start() {
    let m = waiting().await;
    m.sample(2).await;
    m.adapter(FULL);
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 0);
    assert_eq!(automation(&m).await, (json!(2), json!(4)));
    m.rig.stop().await;
}

/// No run samples while the guardian is fenced, which pauses for safety,
/// or while a Stop the caller requested holds the delegation.
#[tokio::test]
async fn nothing_is_sampled_while_fenced_or_delegated() {
    let m = waiting().await;
    m.stop(1).await;
    assert_eq!(view(&m), (Mode::Armed, PauseReason::None));
    m.sample(5).await;
    assert_eq!((m.samples(), m.starts()), (0, 1));
    m.rig.stop().await;

    let m = waiting().await;
    m.sample(1).await;
    m.hold().set(StartupDisposition::Unresolved);
    m.advance(1);
    m.sample(3).await;
    assert_eq!((m.samples(), m.starts()), (2, 0));
    assert_eq!(view(&m), (Mode::Paused, PauseReason::SafetyCondition));
    m.rig.stop().await;
}

/// Managed `SetFanStopSettingsAsync` and `SetFanStopModeAsync` reset the
/// interval: a save of new limits that keeps automatic Stop enabled, and a
/// Stop request its entry refuses, each leave it armed with a new interval
/// to wait.
#[tokio::test]
async fn a_settings_save_or_a_refused_stop_restarts_the_interval() {
    for reset in ["cpu", "gpu", "stop"] {
        let m = waiting().await;
        m.sample(2).await;
        if reset == "stop" {
            m.levels((LIMITED, 0));
            let reply = m.rig.request(mode(1, 1)).await;
            assert_eq!(reply["result"]["status"], 2, "{reply}");
            m.levels((LIMITED, 15));
        } else {
            let changes = if reset == "cpu" {
                json!({"automaticCpuBelowCelsius": 45})
            } else {
                json!({"automaticGpuBelowCelsius": 45})
            };
            let reply = m.rig.request(settings(1, enabled(changes))).await;
            assert_eq!(reply["result"]["status"], 0, "{reply}");
        }
        assert_eq!(m.cool_since(), None, "{reset}");
        assert_eq!(view(&m), (Mode::Armed, PauseReason::None), "{reset}");
        m.advance(1);
        m.sample(2).await;
        assert_eq!(m.starts(), 0, "{reset}");
        m.advance(1);
        m.run().await;
        assert_eq!(m.starts(), 1, "{reset}");
        m.rig.stop().await;
    }
}

/// Q8: with a lifecycle epoch the runs reuse the owner's capture while it
/// is current; a power notice moves it and the next run captures again.
#[tokio::test]
async fn runs_reuse_the_capture_while_the_lifecycle_epoch_holds() {
    let m = waiting().await;
    let custody = m.rig.custody.clone();
    m.rig
        .runtime
        .read_admission_epoch(move || custody.lifecycle.active());
    let captures = || m.rig.factory_calls.load(Ordering::Acquire);
    m.run().await;
    let after_first = captures();
    m.advance(1);
    m.run().await;
    assert_eq!(captures(), after_first);
    m.rig.custody.lifecycle.ingress(POWER, SUSPEND);
    m.rig.custody.lifecycle.ingress(POWER, RESUME);
    m.advance(1);
    m.run().await;
    assert!(captures() > after_first);
    assert_eq!(m.starts(), 0);
    m.rig.stop().await;
}

/// Managed `SetFanStopSettingsAsync` returns before its reset when the
/// settings are already saved: an unchanged save keeps the interval
/// counting, and the Stop starts when it would have.
#[tokio::test]
async fn an_unchanged_save_keeps_the_interval() {
    let m = waiting().await;
    m.sample(2).await;
    let reply = m.rig.request(settings(1, enabled(json!({})))).await;
    assert_eq!(
        reply["result"],
        json!({"status": 0, "message": "Fan Stop settings are already saved."})
    );
    assert_eq!(m.cool_since(), Some(0));
    m.advance(1);
    m.run().await;
    assert_eq!(m.starts(), 1);
    m.rig.stop().await;
}

/// Managed refuses a Stop whose entry read fails (`FanStopController.cs`
/// 535-537). An entry reading at Due that does not complete refuses the
/// entry: a mismatched or unknown pair, an adapter query past the entry's
/// budget, or a capture that stops authorizing while the reading runs
/// (a refusing capture, a power notice). The run ends without an error, so
/// the loop and the Service go on, automatic Stop stays armed with a new
/// interval, and nothing starts.
#[tokio::test]
async fn an_entry_reading_that_does_not_complete_refuses_the_entry() {
    for fault in ["mismatch", "unknown", "late", "refusing", "power"] {
        let m = waiting().await;
        m.sample(2).await;
        let held = Arc::new(AtomicBool::new(false));
        let sent = {
            let mut s = m.rig.port.state.lock().unwrap();
            match fault {
                "mismatch" => s.selectors = [0, 2],
                "unknown" => s.selectors = [1, 1],
                // Past the entry's 5 s (`ENTRY_BUDGET`).
                "late" => {
                    let next = s.power_reads + 1;
                    s.power_stall = Some((next, Duration::from_secs(6)));
                }
                // The reading's first exchange waits for the notice.
                _ => s.held_read = Some(held.clone()),
            }
            s.sent.len()
        };
        m.advance(1);
        let run = m.begin().await;
        let notice = async {
            if !matches!(fault, "refusing" | "power") {
                return;
            }
            let hung = std::time::Instant::now() + HANG_GUARD;
            while m.mailbox_exchanges() == sent {
                assert!(
                    std::time::Instant::now() < hung,
                    "{fault}: the entry reading never reached the mailbox"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if fault == "refusing" {
                m.rig.custody.fresh_refuse.store(true, Ordering::Release);
            } else {
                m.rig.custody.lifecycle.ingress(POWER, POWER_STATUS);
            }
            held.store(true, Ordering::Release);
            m.rig.port.state.lock().unwrap().held_read = None;
        };
        let (ran, ()) = tokio::join!(m.confirming(run), notice);
        assert!(ran.is_ok(), "{fault}: {ran:?}");
        assert_eq!(view(&m), (Mode::Armed, PauseReason::None), "{fault}");
        assert_eq!((m.starts(), m.cool_since()), (0, None), "{fault}");
        m.rig.custody.fresh_refuse.store(false, Ordering::Release);
        m.rig.stop().await;
    }
}

/// The passes beside a run that holds the operation gate through the
/// owner's confirmation publish what the controller shows, as managed's
/// status reads it live: the Stop starting, with a return to Auto
/// available.
#[tokio::test]
async fn the_status_shows_the_stop_starting_while_it_confirms() {
    let m = waiting().await;
    m.sample(2).await;
    m.advance(1);
    let run = m.begin().await;
    tokio::pin!(run);
    m.until_started(run.as_mut()).await;
    let during = tokio::select! {
        biased;
        done = &mut run => panic!("the run ended unconfirmed: {done:?}"),
        status = async {
            m.maintain().await;
            m.fan_stop().await
        } => status,
    };
    assert_eq!(during["state"], 5, "{during}");
    assert_eq!(during["requestedMode"], 1, "{during}");
    assert_eq!(during["canReturnToAutomatic"], true, "{during}");
    m.client.stopped(power::USB_C);
    run.await.unwrap();
    assert_eq!(m.fan_stop().await["state"], 2);
    m.rig.stop().await;
}

/// A manual Stop the owner confirms while a run's sample is in flight
/// blocks the thermal writers. Its request reset the timer before the run
/// was admitted, so only the run's recheck after the sample (the writers'
/// block) discards that sample.
#[tokio::test]
async fn a_stop_confirmed_during_the_sample_voids_it() {
    let m = waiting().await;
    m.sample(1).await;
    let held = Arc::new(AtomicBool::new(false));
    let sent = {
        let mut s = m.rig.port.state.lock().unwrap();
        s.held_read = Some(held.clone());
        s.sent.len()
    };
    let stop = m.stop(1);
    tokio::pin!(stop);
    // The request holds the gate in its entry reading.
    while m.mailbox_exchanges() == sent {
        tokio::select! {
            biased;
            reply = &mut stop => panic!("the Stop was answered: {reply}"),
            () = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    let (send, sample) = oneshot::channel();
    m.step(Step::Held(sample));
    m.advance(1);
    let run = m.begin().await;
    tokio::pin!(run);
    tokio::select! {
        biased;
        done = &mut run => panic!("the run did not sample: {done:?}"),
        () = tokio::time::sleep(Duration::from_millis(50)) => {}
    }
    assert_eq!(m.samples(), 3);
    held.store(true, Ordering::Release);
    m.rig.port.state.lock().unwrap().held_read = None;
    assert_eq!(stop.await, json!({"status": 1, "message": STOPPED}));
    send.send(Some(COOL)).unwrap();
    tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .expect("the run ended")
        .unwrap();
    assert_eq!((m.cool_since(), m.starts()), (None, 1));
    m.rig.stop().await;
}

/// A stream frame or a brightness step holds the operation gate for one
/// write, at a cadence the monitor's interval is a multiple of: the
/// decision waits for it briefly (`DECISION_WAIT`), so it is decided on. A
/// holder longer than that skips the decision, and so does one longer than
/// what the sample's maximum age leaves after a 1.8 s sample (0.2 s).
#[tokio::test]
async fn the_decision_waits_briefly_for_the_gate() {
    let warm = Reading {
        cpu: Some(90),
        ..COOL
    };
    // (sample latency in tenths of a second, gate held in ms, decided)
    for (latency, held, decided) in [(0, 50, true), (0, 900, false), (18, 350, false)] {
        let m = waiting().await;
        m.sample(1).await;
        assert_eq!(m.cool_since(), Some(0));
        m.step(Step::Read(Some(warm), latency * SECOND / 10));
        m.advance(1);
        let gate = m.rig.runtime.hold_mutation_gate();
        let run = m.begin().await;
        let (ran, ()) = tokio::join!(run, async move {
            tokio::time::sleep(Duration::from_millis(held)).await;
            drop(gate);
        });
        ran.unwrap();
        assert_eq!(m.samples(), 3, "{held}");
        let expected = if decided { None } else { Some(0) };
        assert_eq!(m.cool_since(), expected, "{held}");
        m.rig.stop().await;
    }
}

/// The decision's wait for the gate counts toward the sample's age: its
/// completion is stamped once the gate is held, so a sample whose wait
/// took it past `MAXIMUM_SAMPLE_AGE` is judged late and restarts the
/// interval.
#[tokio::test]
async fn the_wait_for_the_gate_counts_toward_the_sample_s_age() {
    let m = waiting().await;
    m.sample(1).await;
    m.advance(1);
    let gate = m.rig.runtime.hold_mutation_gate();
    let run = m.begin().await;
    let script = m.script.clone();
    let (ran, ()) = tokio::join!(run, async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        // 2.5 s pass on the monitor's clock while the run waits.
        script.clock.set(script.clock.get() + 25 * SECOND / 10);
        drop(gate);
    });
    ran.unwrap();
    assert_eq!((m.samples(), m.cool_since()), (3, None));
    m.rig.stop().await;
}

/// Fatal admission evidence the entry reading at Due finds ends the run
/// with that error, as it ends a request: nothing is dispatched.
#[tokio::test]
async fn fatal_evidence_found_by_the_entry_at_due_ends_the_run() {
    let m = waiting().await;
    m.sample(2).await;
    let custody = m.rig.custody.clone();
    m.rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |_| {
        custody.fatal_health.store(true, Ordering::Release);
    }));
    m.advance(1);
    let run = m.begin().await;
    let Err(error) = m.confirming(run).await else {
        panic!("the run ended without an error");
    };
    assert!(is_fatal_admission(&error), "{error}");
    assert_eq!(m.starts(), 0);
}

/// The readiness loop over this source: an entry reading at Due that does
/// not complete (a mismatched pair) ends neither the run with an error nor
/// the loop, which goes on sampling with automatic Stop armed.
#[tokio::test]
async fn the_loop_goes_on_after_an_entry_reading_that_does_not_complete() {
    use crate::installed::readiness::maintain_fan_stop_loop;
    let m = waiting().await;
    let start = std::time::Instant::now();
    let looped = maintain_fan_stop_loop(&m.rig.source);
    tokio::pin!(looped);
    let mut faulted = false;
    // Due at the fourth run, three seconds after the first; two after it.
    while m.samples() < 6 {
        tokio::select! {
            biased;
            ended = &mut looped => panic!("the loop ended: {ended:?}"),
            () = tokio::time::sleep(Duration::from_millis(20)) => {
                m.follow(start);
                if !faulted && start.elapsed() > Duration::from_millis(1500) {
                    m.rig.port.state.lock().unwrap().selectors = [0, 2];
                    faulted = true;
                }
                assert!(start.elapsed() < Duration::from_secs(15), "{}", m.samples());
            }
        }
    }
    assert_eq!(m.starts(), 0);
    assert_eq!(view(&m), (Mode::Armed, PauseReason::None));
    m.rig.stop().await;
}

/// The origin tick holds the status source while its power step waits for
/// the operation gate, which a run at Due holds through its entry reading.
/// With a temporary full charge the Service owns, the charger goes while
/// that reading is in flight. The loop keeps polling the run while it
/// waits for the source, so the reading ends, the run releases the gate,
/// the tick completes and the loop goes on.
#[tokio::test]
async fn the_origin_tick_completes_while_a_run_holds_the_gate_at_due() {
    use crate::installed::readiness::maintain_fan_stop_loop;
    let m = waiting().await;
    let reply = m
        .rig
        .request(battery_request(750, "setFullChargeOverride", json!(true)))
        .await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    // The write dropped the kept class; the next read keeps one.
    m.age_supply(INTERVAL);
    assert!(m.observes().await);
    let start = std::time::Instant::now();
    let looped = maintain_fan_stop_loop(&m.rig.source);
    tokio::pin!(looped);
    let held = Arc::new(AtomicBool::new(false));
    let mut tick: Option<Pin<Box<dyn Future<Output = io::Result<()>>>>> = None;
    let (mut phase, mut sent, mut at) = (0, 0, Duration::ZERO);
    let ticked = loop {
        tokio::select! {
            biased;
            done = async { tick.as_mut().unwrap().await }, if tick.is_some() => break done,
            ended = &mut looped => panic!("the loop ended in phase {phase}: {ended:?}"),
            () = tokio::time::sleep(Duration::from_millis(10)) => {
                m.follow(start);
                let elapsed = start.elapsed();
                match phase {
                    // A fresh read now, so no maintenance read is owed
                    // before the entry reading; then the next exchange,
                    // the entry reading's, is held.
                    0 if m.samples() == 3 => {
                        m.age_supply(INTERVAL);
                        assert!(m.observes().await);
                        let mut s = m.rig.port.state.lock().unwrap();
                        sent = s.sent.len();
                        s.held_read = Some(held.clone());
                        phase = 1;
                    }
                    // The entry reading is in flight under the gate: the
                    // charger goes and the origin tick begins. The loop
                    // follows the real clock, so on a loaded host the cool
                    // interval may close a sample late; any held exchange
                    // after the third sample is the entry reading's.
                    1 if m.samples() >= 4 && m.mailbox_exchanges() > sent => {
                        m.rig.port.state.lock().unwrap().actual = 0;
                        m.rig.metadata.store(1, Ordering::Release);
                        m.rig.custody.lifecycle.ingress(POWER, POWER_STATUS);
                        let source = m.rig.source.clone();
                        tick = Some(Box::pin(async move {
                            source.lock().await.process_power_source().await
                        }));
                        phase = 2;
                        at = elapsed;
                    }
                    2 if elapsed > at + Duration::from_millis(1500) => {
                        held.store(true, Ordering::Release);
                        m.rig.port.state.lock().unwrap().held_read = None;
                        phase = 3;
                    }
                    _ => {}
                }
                assert!(
                    elapsed < Duration::from_secs(20),
                    "phase {phase}: {} samples, {} exchanges after {sent}",
                    m.samples(),
                    m.mailbox_exchanges(),
                );
            }
        }
    };
    ticked.unwrap();
    assert_eq!(phase, 3, "the tick completed before the reading did");
    // The loop goes on for two more monitor intervals; without the charger
    // its runs refuse before sampling.
    let after = start.elapsed();
    while start.elapsed() < after + Duration::from_secs(2) {
        tokio::select! {
            biased;
            ended = &mut looped => panic!("the loop ended after the tick: {ended:?}"),
            () = tokio::time::sleep(Duration::from_millis(10)) => m.follow(start),
        }
    }
    assert_eq!(m.starts(), 0);
    m.rig.stop().await;
}
