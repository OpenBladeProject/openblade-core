//! The lighting input roles over scripted sources, a scripted Service and the
//! paused clock. No test reaches Windows, a pipe or Core Audio.
//!
//! Where managed's own test covers a case it is named
//! (`ServiceAudioMeterLightingLoopTests`, `ServicePlaybackMuteIndicatorLoopTests`).
//! The cadence, pacer and mute timing cases are the arithmetic of
//! `ServiceAmbientLightingLoop.cs` (`SessionLightingFrameCadence`,
//! `SessionLightingFramePacer`) and `ServiceMuteIndicatorLoop.cs`; the byte
//! vectors are managed's `RenderColumns` formula evaluated column by column
//! (comments name the arithmetic), because the managed loops run only against
//! Windows sources.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    io,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use openblade_platform_windows::{
    agent_diagnostics::{
        FramesIneligibility, LightingInputNotice as Notice, LightingInputRole as Role,
    },
    lighting_input::{mute::Event, screen::Region},
};
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use super::super::mute_indicator::{
    BLOCKED, FAILED, loops,
    machine::{Failure, Machine},
};
use super::{
    cadence::{Cadence, Decision, KEEPALIVE_INTERVAL, Pacer, Rate, STATIC_INTERVAL},
    feed::Feed,
    frames::{self, FAILURE_RETRY_DELAY, Source},
    render::{
        BYTES, COLUMNS, Frame, Smoother, black_holes, lit_columns, render_columns, render_peak,
    },
    status::{self, Frames, Status},
    wire::APPLIED,
};
use crate::{
    service_status::{AMBIENT_HOLES, FeatureRecord, LightingInputFields},
    session_native::service_client::{StatusUpdate, tests::fixture_initial},
};

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

// Eligibility from the status.

fn lighting(parameters: Value) -> FeatureRecord {
    // Brightness 50 and a black color: well formed for the host-rendered effects.
    let effect = if parameters["kind"] == "ambientAwareness" {
        10
    } else {
        11
    };
    serde_json::from_value(json!({
        "effect": effect,
        "color": {"red": 0, "green": 0, "blue": 0},
        "brightness": 50,
        "parameters": parameters,
        "logoMode": null,
    }))
    .unwrap()
}

fn ambient(region: i64) -> FeatureRecord {
    lighting(json!({"kind": "ambientAwareness", "region": region}))
}

fn meter(boost: f64, decay: i64) -> FeatureRecord {
    lighting(json!({"kind": "audioMeter", "colorBoost": boost, "decayMilliseconds": decay}))
}

struct Fixture {
    verified: bool,
    blocked: bool,
    capable: bool,
    uniform: bool,
    ownership: Value,
    rate: Value,
    lighting: FeatureRecord,
}

impl Fixture {
    fn ambient() -> Self {
        Self {
            verified: true,
            blocked: false,
            capable: true,
            uniform: false,
            ownership: json!(11),
            rate: json!(0),
            lighting: ambient(0),
        }
    }

    fn meter() -> Self {
        Self {
            ownership: json!(12),
            lighting: meter(2.0, 500),
            ..Self::ambient()
        }
    }

    fn decode(&self) -> Status {
        status::decode(&LightingInputFields {
            device_verified: self.verified,
            writes_blocked: self.blocked,
            supports_playback_mute_indicator: self.capable,
            supports_uniform_frames: self.uniform,
            ownership: Some(&self.ownership),
            refresh_rate: Some(&self.rate),
            lighting: &self.lighting,
        })
    }
}

#[test]
fn the_mute_role_needs_a_verified_unblocked_model_with_the_indicator() {
    // Managed `ServicePlaybackMuteIndicatorLoop`'s `canSend`.
    for verified in [false, true] {
        for blocked in [false, true] {
            for capable in [false, true] {
                let fixture = Fixture {
                    verified,
                    blocked,
                    capable,
                    ..Fixture::ambient()
                };
                assert_eq!(
                    fixture.decode().mute_delivery,
                    verified && !blocked && capable,
                    "{verified} {blocked} {capable}"
                );
            }
        }
    }
}

#[test]
fn ambient_renders_only_with_its_ownership_and_parameters() {
    assert_eq!(
        Fixture::ambient().decode().frames,
        Some(Frames::Ambient {
            region: Region::Full,
            rate: Rate::ThirtyHz
        })
    );
    for (wire, region) in [
        (1, Region::Left),
        (2, Region::Top),
        (3, Region::Right),
        (4, Region::Bottom),
    ] {
        let fixture = Fixture {
            lighting: ambient(wire),
            rate: json!(1),
            ..Fixture::ambient()
        };
        assert_eq!(
            fixture.decode().frames,
            Some(Frames::Ambient {
                region,
                rate: Rate::SixtyHz
            })
        );
    }
    // Ownership of something else, or none: no frame.
    for ownership in [
        json!(0),
        json!(1),
        json!(10),
        json!(12),
        json!("11"),
        Value::Null,
    ] {
        let fixture = Fixture {
            ownership,
            ..Fixture::ambient()
        };
        assert_eq!(fixture.decode().frames, None);
    }
    // Ownership without the matching parameters, and an undefined region.
    for lighting in [meter(1.0, 0), ambient(5), ambient(-1)] {
        let fixture = Fixture {
            lighting,
            ..Fixture::ambient()
        };
        assert_eq!(fixture.decode().frames, None);
    }
}

#[test]
fn the_meter_renders_only_with_its_ownership_and_parameters() {
    assert_eq!(
        Fixture::meter().decode().frames,
        Some(Frames::Meter {
            color_boost: 2.0,
            decay_milliseconds: 500,
            rate: Rate::ThirtyHz
        })
    );
    for ownership in [json!(0), json!(11), json!(13), Value::Null] {
        let fixture = Fixture {
            ownership,
            ..Fixture::meter()
        };
        assert_eq!(fixture.decode().frames, None);
    }
    // Managed's well-formed boost and decay: quarter steps from 1 to 4, and
    // quarter-second steps from 0 to 2000.
    for (boost, decay) in [
        (0.75, 0),
        (4.25, 0),
        (1.1, 0),
        (1.0, 100),
        (1.0, 2250),
        (1.0, -250),
    ] {
        let fixture = Fixture {
            lighting: meter(boost, decay),
            ..Fixture::meter()
        };
        assert_eq!(fixture.decode().frames, None, "{boost} {decay}");
    }
    let edge = Fixture {
        lighting: meter(4.0, 2000),
        ..Fixture::meter()
    };
    assert!(edge.decode().frames.is_some());
}

#[test]
fn one_ownership_selects_one_renderer() {
    // Ambient parameters under meter ownership, and the reverse, select nothing:
    // the two renderers are never eligible together.
    let crossed = Fixture {
        ownership: json!(12),
        ..Fixture::ambient()
    };
    assert_eq!(crossed.decode().frames, None);
    let crossed = Fixture {
        ownership: json!(11),
        ..Fixture::meter()
    };
    assert_eq!(crossed.decode().frames, None);
}

#[test]
fn uniform_models_and_undefined_refresh_rates_render_nothing() {
    for rate in [json!(2), json!(-1), json!("0"), Value::Null] {
        let fixture = Fixture {
            rate,
            ..Fixture::ambient()
        };
        assert_eq!(fixture.decode().frames, None);
    }
    for fixture in [Fixture::ambient(), Fixture::meter()] {
        let uniform = Fixture {
            uniform: true,
            ..fixture
        };
        assert_eq!(uniform.decode().frames, None);
    }
}

#[test]
fn an_ownership_a_frame_role_cannot_render_is_ineligible_with_its_reason() {
    use FramesIneligibility::{Malformed, UniformFrames};
    for (fixture, role) in [
        (Fixture::ambient(), Role::AmbientAwareness),
        (Fixture::meter(), Role::AudioMeter),
    ] {
        let uniform = Fixture {
            uniform: true,
            ..fixture
        };
        assert_eq!(uniform.decode().ineligible, Some((role, UniformFrames)));
    }
    let undefined_rate = Fixture {
        rate: json!(2),
        ..Fixture::ambient()
    };
    assert_eq!(
        undefined_rate.decode().ineligible,
        Some((Role::AmbientAwareness, Malformed))
    );
    // Managed sends only a well formed desired lighting: a color or a
    // brightness that is out of range blocks the frames as well.
    let mut bad_brightness = Fixture::meter();
    bad_brightness.lighting = serde_json::from_value(json!({
        "effect": 11,
        "color": {"red": 0, "green": 0, "blue": 0},
        "brightness": 101,
        "parameters": {"kind": "audioMeter", "colorBoost": 2.0, "decayMilliseconds": 500},
        "logoMode": null,
    }))
    .unwrap();
    let decoded = bad_brightness.decode();
    assert_eq!(decoded.frames, None);
    assert_eq!(decoded.ineligible, Some((Role::AudioMeter, Malformed)));
    // A renderer that is not a frame role's is not an ineligible role.
    let other = Fixture {
        ownership: json!(3),
        uniform: true,
        ..Fixture::ambient()
    };
    assert_eq!(other.decode().ineligible, None);
    assert_eq!(Fixture::ambient().decode().ineligible, None);
}

#[tokio::test(start_paused = true)]
async fn an_ineligible_ownership_is_reported_once_while_the_reason_lasts() {
    let rig = FrameRig::new();
    let feed = Feed::default();
    let uniform = || Fixture {
        uniform: true,
        ..Fixture::ambient()
    };
    let driver = async {
        feed.connected(uniform().decode(), true);
        settle().await;
        // Every status republishes the reason; the notice is one.
        feed.connected(uniform().decode(), false);
        feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.probe.notices.borrow().len(), 1);
        // Rendering resumes, and the reason is news again when it comes back.
        feed.connected(Fixture::ambient().decode(), false);
        settle().await;
        feed.connected(uniform().decode(), false);
        settle().await;
        assert_eq!(rig.probe.created.get(), 1);
    };
    tokio::select! {
        biased;
        () = driver => (),
        ended = rig.follow(&feed) => panic!("the role ended: {ended:?}"),
    }
    let notice =
        Notice::FramesIneligible(Role::AmbientAwareness, FramesIneligibility::UniformFrames);
    assert_eq!(*rig.probe.notices.borrow(), [notice, notice]);
}

#[test]
fn the_refresh_rate_selects_the_cadence() {
    let rate = |wire| {
        Fixture {
            rate: json!(wire),
            ..Fixture::meter()
        }
        .decode()
        .frames
        .map(Frames::rate)
    };
    assert_eq!(rate(0), Some(Rate::ThirtyHz));
    assert_eq!(rate(1), Some(Rate::SixtyHz));
}

#[test]
fn a_published_status_reaches_the_feed_and_a_reconnect_withdraws_it() {
    let feed = Feed::default();
    let (_pipes, initial) = fixture_initial().unwrap();
    let update = StatusUpdate::Opened(initial);
    super::publish_status(&feed, &update, || Ok(())).unwrap();
    // The fixture status carries no host-rendered ownership.
    assert_eq!(feed.frames(), None);
    feed.connected(Fixture::ambient().decode(), false);
    assert!(feed.frames().is_some());
    super::publish_status(&feed, &StatusUpdate::Reconnecting, || Ok(())).unwrap();
    assert_eq!(feed.frames(), None);
    // A status that fails verification is withdrawn too, and ends the watcher.
    feed.connected(Fixture::ambient().decode(), false);
    let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    assert!(super::publish_status(&feed, &update, denied).is_err());
    assert_eq!(feed.frames(), None);
}

// The cadence and the pacer.

fn frame(red: u8) -> Frame {
    black_holes([red; BYTES])
}

#[test]
fn the_active_intervals_are_managed_whole_ticks() {
    // TimeSpan.FromTicks(TicksPerSecond / 30) and (/ 60), in 100 ns ticks.
    assert_eq!(
        Rate::ThirtyHz.active_interval(),
        Duration::from_nanos(33_333_300)
    );
    assert_eq!(
        Rate::SixtyHz.active_interval(),
        Duration::from_nanos(16_666_600)
    );
}

#[tokio::test(start_paused = true)]
async fn a_changed_frame_is_sent_at_the_active_interval() {
    for rate in [Rate::ThirtyHz, Rate::SixtyHz] {
        let mut cadence = Cadence::new(rate);
        let now = Instant::now();
        let expected = Decision {
            send: true,
            next_interval: rate.active_interval(),
        };
        assert_eq!(cadence.evaluate(&frame(1), now), expected);
        cadence.record_sent(frame(1), now);
        assert_eq!(cadence.evaluate(&frame(2), now), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_frame_slows_to_the_static_interval_after_the_threshold() {
    // Managed `StaticFrameThreshold` is 15 frames, doubled at 60 Hz.
    for (rate, threshold) in [(Rate::ThirtyHz, 15), (Rate::SixtyHz, 30)] {
        let mut cadence = Cadence::new(rate);
        let now = Instant::now();
        cadence.record_sent(frame(1), now);
        for unchanged in 1..threshold {
            let decision = cadence.evaluate(&frame(1), now);
            assert_eq!(
                decision.next_interval,
                rate.active_interval(),
                "{unchanged}"
            );
            assert!(!decision.send);
        }
        for _ in 0..3 {
            assert_eq!(
                cadence.evaluate(&frame(1), now).next_interval,
                STATIC_INTERVAL
            );
        }
        // The next changed frame restores the active cadence at once.
        let changed = cadence.evaluate(&frame(2), now);
        assert_eq!(changed.next_interval, rate.active_interval());
        assert!(changed.send);
    }
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_frame_is_sent_again_when_the_keepalive_is_due() {
    let mut cadence = Cadence::new(Rate::ThirtyHz);
    let start = Instant::now();
    cadence.record_sent(frame(1), start);
    let almost = start + KEEPALIVE_INTERVAL - ms(1);
    assert!(!cadence.evaluate(&frame(1), almost).send);
    assert!(cadence.evaluate(&frame(1), start + KEEPALIVE_INTERVAL).send);
    // A frame that was never accepted is sent whatever it looks like.
    assert!(Cadence::new(Rate::ThirtyHz).evaluate(&frame(0), start).send);
    assert_eq!(KEEPALIVE_INTERVAL, Duration::from_secs(5));
    assert_eq!(STATIC_INTERVAL, ms(200));
}

#[tokio::test(start_paused = true)]
async fn the_pacers_wait_each_interval_at_30_hz_and_keep_deadlines_at_60_hz() {
    let start = Instant::now();
    let interval = Rate::SixtyHz.active_interval();
    let mut thirty = Pacer::new(Rate::ThirtyHz, start);
    assert_eq!(thirty.wait(ms(33), start + ms(500)), Some(ms(33)));
    // 60 Hz: the first wait is one interval; a frame that took 5 ms is made
    // up, so the next wait is shorter.
    let mut pacer = Pacer::new(Rate::SixtyHz, start);
    assert_eq!(pacer.wait(interval, start), Some(interval));
    assert_eq!(
        pacer.wait(interval, start + interval + ms(5)),
        Some(interval - ms(5))
    );
    // 40 ms late: the deadlines passed are skipped, the next one is waited for.
    let late = start + interval * 2 + ms(40);
    let wait = pacer.wait(interval, late).unwrap();
    assert!(wait > Duration::ZERO && wait <= interval, "{wait:?}");
    assert_eq!((late - start + wait).as_nanos() % interval.as_nanos(), 0);
    // A new interval restarts from now, and a reset from a new origin.
    assert_eq!(pacer.wait(STATIC_INTERVAL, late), Some(STATIC_INTERVAL));
    pacer.reset(late);
    assert_eq!(pacer.wait(interval, late), Some(interval));
}

// Rendering. Managed `RenderColumns`: column c of 17 lights at
// position = c / 16; position < 0.5 is (round(position * 2 * 255), 255, 0)
// and otherwise (255, round((1 - position) * 2 * 255), 0), rounding half to
// even, so column 4 and column 12 (127.5) are 128.

const GREEN_TO_RED: [[u8; 3]; 17] = [
    [0, 255, 0],
    [32, 255, 0],
    [64, 255, 0],
    [96, 255, 0],
    [128, 255, 0],
    [159, 255, 0],
    [191, 255, 0],
    [223, 255, 0],
    [255, 255, 0],
    [255, 223, 0],
    [255, 191, 0],
    [255, 159, 0],
    [255, 128, 0],
    [255, 96, 0],
    [255, 64, 0],
    [255, 32, 0],
    [255, 0, 0],
];

fn slot(frame: &Frame, row: usize, column: usize) -> [u8; 3] {
    let at = (row * COLUMNS + column) * 3;
    frame[at..at + 3].try_into().unwrap()
}

#[test]
fn columns_render_the_managed_green_to_red_ramp_and_keep_the_holes_black() {
    let all = render_columns(17);
    for row in 0..6 {
        for (column, color) in GREEN_TO_RED.iter().enumerate() {
            let expected = if AMBIENT_HOLES.contains(&(row * COLUMNS + column)) {
                [0; 3]
            } else {
                *color
            };
            assert_eq!(slot(&all, row, column), expected, "{row} {column}");
        }
    }
    assert_eq!(render_columns(0), [0; BYTES]);
    // Only the first columns light.
    let few = render_columns(3);
    assert_eq!(slot(&few, 1, 2), GREEN_TO_RED[2]);
    assert_eq!(slot(&few, 1, 3), [0; 3]);
}

#[test]
fn a_peak_lights_the_share_of_columns_it_reaches_rounding_up() {
    // Managed `RenderFrame_MapsPeakAcrossColumnsAndPreservesHoles`: 0.5 lights
    // slots 1 and 8 and not 9.
    let half = render_peak(0.5, 1.0).unwrap();
    assert_ne!(slot(&half, 0, 1), [0; 3]);
    assert_ne!(slot(&half, 0, 8), [0; 3]);
    assert_eq!(slot(&half, 0, 9), [0; 3]);
    // ceil(level * 17) columns: 0 is dark, anything above it lights one more.
    let lit = |peak: f32, boost: f64| lit_columns(&render_peak(peak, boost).unwrap());
    assert_eq!(lit(0.0, 1.0), 0);
    assert_eq!(lit(1.0, 1.0), 17);
    assert_eq!(lit(0.5, 1.0), 9);
    // Managed `RenderFrame_ColorBoostIncreasesLitColumns`, and the clamp at 1.
    assert!(lit(0.1, 1.25) > lit(0.1, 1.0));
    assert_eq!(lit(0.5, 4.0), 17);
    // Column 0 is all holes, so one lit column still counts as none.
    assert_eq!(lit_columns(&render_columns(1)), 0);
    assert_eq!(lit_columns(&render_columns(2)), 2);
}

#[test]
fn a_peak_or_boost_outside_managed_ranges_is_refused() {
    // Managed `RenderFrame_RejectsInvalidInputs`.
    for (peak, boost) in [
        (-0.1, 1.0),
        (1.1, 1.0),
        (f32::NAN, 1.0),
        (0.5, 0.0),
        (0.5, 4.25),
        (0.5, 1.1),
    ] {
        assert!(render_peak(peak, boost).is_err(), "{peak} {boost}");
    }
}

fn smoothed(smoother: &mut Smoother, columns: usize, elapsed: u64, decay: i32) -> usize {
    let frame = smoother
        .apply(render_columns(columns), ms(elapsed), decay)
        .unwrap();
    lit_columns(&frame)
}

#[test]
fn the_meter_attack_is_immediate() {
    // Managed `Decay_AttackRemainsImmediate`.
    let mut smoother = Smoother::default();
    smoothed(&mut smoother, 4, 0, 1000);
    assert_eq!(smoothed(&mut smoother, 15, 100, 1000), 15);
}

#[test]
fn the_meter_falls_by_the_whole_width_over_the_decay_time() {
    // Managed `Decay_SmoothsOnlyFallingFrames`: 17 - 17 * 100 / 1000 = 15.3.
    let mut smoother = Smoother::default();
    smoothed(&mut smoother, 17, 0, 1000);
    assert_eq!(smoothed(&mut smoother, 4, 100, 1000), 16);
    // 17 - 17 * 300 / 2000 = 14.45 lights 15 columns, and 14.45 - 17 * 400 /
    // 2000 = 11.05 lights 12.
    let mut slow = Smoother::default();
    smoothed(&mut slow, 17, 0, 2000);
    assert_eq!(smoothed(&mut slow, 0, 300, 2000), 15);
    assert_eq!(smoothed(&mut slow, 0, 400, 2000), 12);
}

#[test]
fn silence_fades_to_black_and_clears_the_state() {
    // Managed `Decay_SilenceFadesToBlackAndClearsState`.
    let mut smoother = Smoother::default();
    smoothed(&mut smoother, 17, 0, 1000);
    assert_eq!(smoothed(&mut smoother, 0, 100, 1000), 16);
    assert_eq!(smoothed(&mut smoother, 0, 1000, 1000), 0);
    assert_eq!(smoothed(&mut smoother, 4, 100, 1000), 4);
}

#[test]
fn without_decay_silence_clears_at_once_and_reset_forgets_the_peak() {
    // Managed `Decay_OffClearsSilenceImmediately` and `Decay_ResetDoesNotRetainPriorPeak`.
    let mut smoother = Smoother::default();
    smoothed(&mut smoother, 17, 0, 1000);
    assert_eq!(smoothed(&mut smoother, 0, 100, 0), 0);
    let mut smoother = Smoother::default();
    smoothed(&mut smoother, 17, 0, 1000);
    smoother.reset();
    assert_eq!(smoothed(&mut smoother, 4, 100, 1000), 4);
    for decay in [-250, 100, 2250] {
        let refused = Smoother::default().apply(render_columns(4), ms(1), decay);
        assert!(refused.is_err());
    }
}

#[test]
fn a_captured_frame_has_black_holes_whatever_the_screen_showed() {
    let captured = black_holes([200; BYTES]);
    for hole in AMBIENT_HOLES {
        assert_eq!(captured[hole * 3..hole * 3 + 3], [0; 3], "{hole}");
    }
    assert_eq!(captured[3..6], [200; 3]);
    assert!(super::wire::ambient_frame([1; 16], captured).is_ok());
}

#[test]
fn the_requests_carry_managed_member_names_and_the_base64_frame() {
    let (id, payload) = super::wire::mute_indicator([1; 16], true).unwrap();
    let value: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(value["operation"], "setPlaybackMuteIndicator");
    assert_eq!(value["muted"], true);
    assert_eq!(value["requestId"], id);
    assert_eq!(value["version"], crate::service_status::PROTOCOL_VERSION);
    let (_, payload) = super::wire::ambient_frame([1; 16], render_columns(17)).unwrap();
    let value: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(value["operation"], "pushAmbientLightingFrame");
    // 306 bytes are 408 base64 characters with no padding.
    assert_eq!(value["rgbBytes"].as_str().unwrap().len(), 408);
    assert!(super::wire::mute_indicator([0; 16], true).is_err());
    assert!(super::wire::ambient_frame([0; 16], render_columns(1)).is_err());
    let mut dirty = render_columns(1);
    dirty[0] = 9;
    assert!(super::wire::ambient_frame([1; 16], dirty).is_err());
}

// The mute machine.

fn connected(machine: &mut Machine) {
    machine.status(true, true);
}

#[test]
fn a_mute_state_is_sent_once_and_again_when_it_changes() {
    let mut machine = Machine::default();
    connected(&mut machine);
    assert_eq!(machine.pending(), None, "no state yet");
    machine.muted(Some(true));
    let pending = machine.pending().unwrap();
    assert!(pending.muted);
    machine.sent(pending);
    assert_eq!(machine.pending(), None);
    // A plain status with the same capability does not repeat it.
    machine.status(true, false);
    assert_eq!(machine.pending(), None);
    machine.muted(Some(false));
    assert!(!machine.pending().unwrap().muted);
    // An unknown state is never sent.
    machine.muted(None);
    assert_eq!(machine.pending(), None);
}

#[test]
fn the_state_is_sent_again_after_every_reconnect() {
    let mut machine = Machine::default();
    connected(&mut machine);
    machine.muted(Some(true));
    let pending = machine.pending().unwrap();
    machine.sent(pending);
    machine.reconnecting();
    assert_eq!(
        machine.pending(),
        None,
        "nothing is sent while disconnected"
    );
    machine.status(true, false);
    assert!(
        machine.pending().unwrap().muted,
        "sent again once connected"
    );
}

#[test]
fn the_state_is_sent_again_when_delivery_returns_or_a_subscription_opens() {
    let mut machine = Machine::default();
    connected(&mut machine);
    machine.muted(Some(false));
    let pending = machine.pending().unwrap();
    machine.sent(pending);
    machine.status(false, false);
    assert_eq!(machine.pending(), None, "the model cannot show it");
    machine.status(true, false);
    let pending = machine.pending().unwrap();
    machine.sent(pending);
    machine.status(true, true);
    assert!(
        machine.pending().is_some(),
        "a new subscription is a new Service"
    );
}

#[test]
fn an_acceptance_that_arrives_after_a_reconnect_is_not_recorded() {
    let mut machine = Machine::default();
    connected(&mut machine);
    machine.muted(Some(true));
    let pending = machine.pending().unwrap();
    machine.reconnecting();
    machine.status(true, true);
    machine.sent(pending);
    assert!(
        machine.pending().is_some(),
        "the new connection was never told"
    );
}

#[test]
fn a_blocked_state_waits_for_the_next_status() {
    let mut machine = Machine::default();
    connected(&mut machine);
    machine.muted(Some(true));
    let pending = machine.pending().unwrap();
    machine.blocked(pending);
    assert_eq!(machine.pending(), None);
    machine.muted(Some(false));
    assert_eq!(machine.pending(), None, "blocked under this status");
    machine.status(true, false);
    assert!(machine.pending().is_some());
}

#[test]
fn a_state_that_keeps_failing_is_given_up_after_three_attempts() {
    let mut machine = Machine::default();
    connected(&mut machine);
    machine.muted(Some(true));
    for attempt in 1..=3 {
        let pending = machine.pending().unwrap();
        let expected = if attempt < 3 {
            Failure::Retry
        } else {
            Failure::Exhausted
        };
        assert_eq!(machine.failed(pending), expected);
    }
    assert_eq!(machine.pending(), None, "exhausted");
    // It stays given up on until the state changes or the connection renews.
    assert_eq!(machine.pending(), None);
    machine.muted(Some(false));
    assert!(machine.pending().is_some());
    machine.muted(Some(true));
    machine.status(true, true);
    assert!(machine.pending().is_some());
    // The Service stays given up on while neither happens.
    let pending = machine.pending().unwrap();
    for _ in 0..2 {
        assert_eq!(machine.failed(pending), Failure::Retry);
    }
    assert_eq!(machine.failed(pending), Failure::Exhausted);
    machine.status(true, false);
    assert_eq!(machine.pending(), None);
    // Failures of different states do not add up.
    let mut machine = Machine::default();
    connected(&mut machine);
    for muted in [true, false, true, false] {
        machine.muted(Some(muted));
        let pending = machine.pending().unwrap();
        assert_eq!(machine.failed(pending), Failure::Retry);
    }
}

#[test]
fn a_failure_of_a_connection_that_is_gone_counts_for_nothing() {
    let mut machine = Machine::default();
    machine.status(true, true);
    machine.muted(Some(true));
    let old = machine.pending().unwrap();
    // The connection is replaced while the request is in flight.
    machine.reconnecting();
    machine.status(true, true);
    assert_eq!(machine.failed(old), Failure::Stale);
    // It did not forget what the new connection sent, or count against it.
    let pending = machine.pending().unwrap();
    machine.sent(pending);
    assert_eq!(machine.pending(), None);
    machine.reconnecting();
    machine.status(true, true);
    let fresh = machine.pending().unwrap();
    assert_eq!(machine.failed(fresh), Failure::Retry);
    assert_eq!(machine.failed(old), Failure::Stale);
    assert_eq!(machine.failed(fresh), Failure::Retry);
    assert_eq!(machine.failed(fresh), Failure::Exhausted);
}

// The mute loop.

#[derive(Clone)]
struct MuteRig {
    feed: Arc<Feed>,
    sends: Rc<RefCell<Vec<(bool, Duration)>>>,
    replies: Rc<RefCell<VecDeque<io::Result<u8>>>>,
    notices: Rc<RefCell<Vec<Notice>>>,
    started: Instant,
}

impl MuteRig {
    fn new() -> Self {
        Self {
            feed: Arc::default(),
            sends: Rc::default(),
            replies: Rc::default(),
            notices: Rc::default(),
            started: Instant::now(),
        }
    }

    fn sent(&self) -> Vec<bool> {
        self.sends
            .borrow()
            .iter()
            .map(|&(muted, _)| muted)
            .collect()
    }

    async fn run<T>(&self, driver: impl Future<Output = T>) -> T {
        let (rig, notices) = (self.clone(), Rc::clone(&self.notices));
        let looping = loops::poll(
            self.feed.as_ref(),
            Role::PlaybackMute,
            async move |muted| {
                rig.sends.borrow_mut().push((muted, rig.started.elapsed()));
                rig.replies.borrow_mut().pop_front().unwrap_or(Ok(APPLIED))
            },
            || Ok(()),
            move |notice| notices.borrow_mut().push(notice),
        );
        tokio::select! {
            biased;
            value = driver => value,
            ended = looping => panic!("the loop ended: {ended:?}"),
        }
    }
}

fn mute_status(delivery: bool) -> Status {
    Status {
        mute_delivery: delivery,
        ..Status::default()
    }
}

#[tokio::test(start_paused = true)]
async fn the_mute_state_is_sent_on_every_change_and_after_each_reconnect() {
    let rig = MuteRig::new();
    rig.run(async {
        rig.feed.connected(mute_status(true), true);
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true]);
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
        // The default device changes to one with another state.
        rig.feed.muted(None);
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true, false, true]);
        // The same state again after a reconnect.
        rig.feed.unavailable();
        settle().await;
        assert_eq!(rig.sent().len(), 3, "nothing while disconnected");
        rig.feed.connected(mute_status(true), true);
        settle().await;
        assert_eq!(rig.sent(), [true, false, true, true]);
        // Not while the model cannot show it.
        rig.feed.connected(mute_status(false), false);
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent().len(), 4);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_send_is_retried_after_two_seconds_and_three_failures_stop_it() {
    let rig = MuteRig::new();
    rig.replies.borrow_mut().extend([
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        Ok(FAILED),
        Err(io::Error::from(io::ErrorKind::BrokenPipe)),
    ]);
    rig.run(async {
        rig.feed.connected(mute_status(true), true);
        rig.feed.muted(Some(true));
        sleep(Duration::from_secs(10)).await;
        let times: Vec<_> = rig.sends.borrow().iter().map(|&(_, at)| at).collect();
        let expected = [
            Duration::ZERO,
            Duration::from_secs(2),
            Duration::from_secs(4),
        ];
        assert_eq!(times, expected);
        // Given up on this state until it changes.
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true, true, true, false]);
    })
    .await;
    assert_eq!(
        *rig.notices.borrow(),
        [
            Notice::RequestFailed(Role::PlaybackMute, io::ErrorKind::BrokenPipe),
            Notice::NotAccepted(Role::PlaybackMute, FAILED),
            Notice::RequestFailed(Role::PlaybackMute, io::ErrorKind::BrokenPipe),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_blocked_state_is_not_sent_again_until_the_next_status() {
    let rig = MuteRig::new();
    rig.replies.borrow_mut().push_back(Ok(BLOCKED));
    rig.run(async {
        rig.feed.connected(mute_status(true), true);
        rig.feed.muted(Some(true));
        sleep(Duration::from_secs(10)).await;
        assert_eq!(rig.sent(), [true]);
        rig.feed.connected(mute_status(true), false);
        settle().await;
        assert_eq!(rig.sent(), [true, true]);
    })
    .await;
    assert_eq!(
        *rig.notices.borrow(),
        [Notice::NotAccepted(Role::PlaybackMute, BLOCKED)]
    );
}

#[tokio::test(start_paused = true)]
async fn losing_the_origin_ends_the_mute_role_before_anything_is_sent() {
    let feed = Feed::default();
    feed.connected(mute_status(true), true);
    feed.muted(Some(true));
    let sends = Cell::new(0_u32);
    let ended = tokio::time::timeout(
        Duration::from_secs(10),
        loops::poll(
            &feed,
            Role::PlaybackMute,
            async |_| {
                sends.set(sends.get() + 1);
                Ok(APPLIED)
            },
            || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            |_| (),
        ),
    )
    .await
    .expect("the mute role ended");
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(sends.get(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_state_that_changes_while_disconnected_is_sent_after_the_reconnect() {
    let rig = MuteRig::new();
    rig.run(async {
        rig.feed.connected(mute_status(true), true);
        rig.feed.muted(Some(true));
        settle().await;
        rig.feed.unavailable();
        rig.feed.muted(Some(false));
        settle().await;
        assert_eq!(rig.sent(), [true], "nothing while disconnected");
        rig.feed.connected(mute_status(true), true);
        settle().await;
        assert_eq!(rig.sent(), [true, false]);
    })
    .await;
}

#[test]
fn the_role_is_the_playbacks_in_its_notices_request_and_watch() {
    assert_eq!(super::MUTE_SPEC.role, Role::PlaybackMute);
    assert_eq!(
        super::MUTE_SPEC.source,
        openblade_platform_windows::lighting_input::mute::Source::Playback
    );
    assert_eq!(super::MUTE_SPEC.name, "OpenBlade playback mute indicator");
    for muted in [true, false] {
        assert_eq!(
            (super::MUTE_SPEC.request)([0x44; 16], muted).unwrap(),
            super::wire::mute_indicator([0x44; 16], muted).unwrap()
        );
    }
}

// A new subscription sends the state again even when the delivery did not
// change and nothing reconnected in between.
#[tokio::test(start_paused = true)]
async fn an_opened_status_with_the_same_delivery_sends_the_mute_state_again() {
    let rig = MuteRig::new();
    rig.run(async {
        rig.feed.connected(mute_status(true), true);
        rig.feed.muted(Some(true));
        settle().await;
        assert_eq!(rig.sent(), [true]);
        rig.feed.connected(mute_status(true), false);
        settle().await;
        assert_eq!(rig.sent(), [true]);
        rig.feed.connected(mute_status(true), true);
        settle().await;
        assert_eq!(rig.sent(), [true, true]);
    })
    .await;
}

// The mute watch's supervisor.

type Sinks = Rc<RefCell<Vec<Box<dyn Fn(Event) + Send>>>>;

#[tokio::test(start_paused = true)]
async fn the_mute_watch_feeds_the_state_and_is_started_again_after_it_fails_or_ends() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let starts = Rc::new(Cell::new(0_u32));
    let sinks = Sinks::default();
    let failures = RefCell::new(VecDeque::from([0x8889_0004_u32]));
    let notices = Rc::new(RefCell::new(Vec::new()));
    let supervising = loops::supervise(
        &feed,
        Role::PlaybackMute,
        |sink, opened| {
            starts.set(starts.get() + 1);
            match failures.borrow_mut().pop_front() {
                Some(code) => Err(code),
                None => {
                    sinks.borrow_mut().push(sink);
                    opened(Ok(()));
                    Ok(())
                }
            }
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    let driver = async {
        // The first start failed; the retry comes two seconds later.
        settle().await;
        assert_eq!(starts.get(), 1);
        sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(starts.get(), 2);
        let sink = sinks.borrow_mut().pop().unwrap();
        // The watch's states reach the feed.
        feed.connected(mute_status(true), true);
        sink(Event::State(Some(true)));
        assert_eq!(feed.pending().map(|pending| pending.muted), Some(true));
        sink(Event::BindFailed(7));
        settle().await;
        // An unexpected end is reported and the watch starts again.
        sink(Event::Ended);
        settle().await;
        assert_eq!(starts.get(), 2);
        sleep(Duration::from_secs(2)).await;
        settle().await;
        assert_eq!(starts.get(), 3);
        stop_tx.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(supervising, driver);
    result.unwrap();
    assert_eq!(
        *notices.borrow(),
        [
            Notice::MuteWatchFailed(Role::PlaybackMute, 0x8889_0004),
            Notice::MuteBindFailed(Role::PlaybackMute, 7),
            Notice::MuteWatchEnded(Role::PlaybackMute)
        ]
    );
}

type Opened = Rc<RefCell<Vec<Box<dyn FnOnce(Result<(), u32>) + Send>>>>;

#[tokio::test(start_paused = true)]
async fn the_stop_does_not_wait_for_a_watch_whose_setup_never_finishes() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let held = Opened::default();
    let supervising = loops::supervise(
        &feed,
        Role::PlaybackMute,
        |_sink, opened| {
            held.borrow_mut().push(opened);
            Ok(())
        },
        &mut stop,
        |_| (),
    );
    let driver = async {
        sleep(Duration::from_secs(60)).await;
        assert_eq!(held.borrow().len(), 1, "no second start while waiting");
        stop_tx.send(true).unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(120), async {
        tokio::join!(supervising, driver)
    })
    .await
    .expect("the stop was not held up");
    result.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_watch_whose_setup_fails_is_reported_and_started_again() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let starts = Cell::new(0_u32);
    let notices = RefCell::new(Vec::new());
    let supervising = loops::supervise(
        &feed,
        Role::PlaybackMute,
        |_sink, opened| {
            starts.set(starts.get() + 1);
            // The thread starts, then Core Audio refuses; a third start works.
            opened(if starts.get() < 3 {
                Err(0x8889_0004)
            } else {
                Ok(())
            });
            Ok(())
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    let driver = async {
        sleep(Duration::from_secs(5)).await;
        assert_eq!(starts.get(), 3);
        stop_tx.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(supervising, driver);
    result.unwrap();
    // The same refusal twice is one notice.
    assert_eq!(
        *notices.borrow(),
        [Notice::MuteWatchFailed(Role::PlaybackMute, 0x8889_0004)]
    );
}

#[tokio::test(start_paused = true)]
async fn each_end_of_a_running_watch_is_reported_even_when_it_ends_the_same_way() {
    let feed = Arc::new(Feed::default());
    let (stop_tx, mut stop) = watch::channel(false);
    let sinks = Sinks::default();
    let notices = RefCell::new(Vec::new());
    let supervising = loops::supervise(
        &feed,
        Role::PlaybackMute,
        |sink, opened| {
            sinks.borrow_mut().push(sink);
            opened(Ok(()));
            Ok(())
        },
        &mut stop,
        |notice| notices.borrow_mut().push(notice),
    );
    let driver = async {
        for round in 1..=2 {
            settle().await;
            assert_eq!(sinks.borrow().len(), round);
            sinks.borrow()[round - 1](Event::Ended);
            settle().await;
            sleep(Duration::from_secs(2)).await;
        }
        settle().await;
        stop_tx.send(true).unwrap();
    };
    let (result, ()) = tokio::join!(supervising, driver);
    result.unwrap();
    assert_eq!(
        *notices.borrow(),
        [
            Notice::MuteWatchEnded(Role::PlaybackMute),
            Notice::MuteWatchEnded(Role::PlaybackMute)
        ]
    );
}

// The frame loops.

#[derive(Default)]
struct Probe {
    /// When each sample was taken, from the start of the test.
    samples: RefCell<Vec<Duration>>,
    sends: RefCell<Vec<(Frame, Duration)>>,
    created: Cell<u32>,
    live: Cell<u32>,
    most_live: Cell<u32>,
    /// What `sample` answers next; the steady frame once empty.
    script: RefCell<VecDeque<Result<Frame, u32>>>,
    replies: RefCell<VecDeque<io::Result<u8>>>,
    notices: RefCell<Vec<Notice>>,
}

struct Fake {
    probe: Rc<Probe>,
    started: Instant,
    steady: Frame,
}

impl Source for Fake {
    fn sample(&mut self) -> Result<Frame, u32> {
        self.probe.samples.borrow_mut().push(self.started.elapsed());
        self.probe
            .script
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(self.steady))
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.probe.live.set(self.probe.live.get() - 1);
    }
}

struct FrameRig {
    probe: Rc<Probe>,
    started: Instant,
}

impl FrameRig {
    fn new() -> Self {
        Self {
            probe: Rc::default(),
            started: Instant::now(),
        }
    }

    fn source(&self, steady: Frame) -> Result<Fake, u32> {
        let probe = &self.probe;
        probe.created.set(probe.created.get() + 1);
        probe.live.set(probe.live.get() + 1);
        probe
            .most_live
            .set(probe.most_live.get().max(probe.live.get()));
        Ok(Fake {
            probe: Rc::clone(probe),
            started: self.started,
            steady,
        })
    }

    /// The loop of one configuration, over a steady frame.
    async fn render(&self, frames: Frames, steady: Frame) -> io::Result<()> {
        let probe = &self.probe;
        frames::render(
            frames,
            || self.source(steady),
            async |frame| {
                probe
                    .sends
                    .borrow_mut()
                    .push((frame, self.started.elapsed()));
                probe
                    .replies
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(Ok(APPLIED))
            },
            || Ok(()),
            |notice| probe.notices.borrow_mut().push(notice),
        )
        .await
    }

    /// The role over a feed: the screen's steady frame, then the meter's.
    async fn follow(&self, feed: &Feed) -> io::Result<()> {
        frames::run(
            feed,
            async |frames| {
                let steady = match frames {
                    Frames::Ambient { .. } => frame(10),
                    Frames::Meter { .. } => frame(20),
                };
                self.render(frames, steady).await
            },
            |notice| self.probe.notices.borrow_mut().push(notice),
        )
        .await
    }

    fn sample_gaps(&self) -> Vec<Duration> {
        let samples = self.probe.samples.borrow();
        samples.windows(2).map(|pair| pair[1] - pair[0]).collect()
    }

    fn send_times(&self) -> Vec<Duration> {
        self.probe
            .sends
            .borrow()
            .iter()
            .map(|&(_, at)| at)
            .collect()
    }

    /// Run one configuration beside `driver`; the loop ending first is a failure.
    async fn until<T>(&self, frames: Frames, driver: impl Future<Output = T>) -> T {
        tokio::select! {
            biased;
            value = driver => value,
            ended = self.render(frames, frame(10)) => panic!("the loop ended: {ended:?}"),
        }
    }
}

const AMBIENT_30: Frames = Frames::Ambient {
    region: Region::Full,
    rate: Rate::ThirtyHz,
};
const AMBIENT_60: Frames = Frames::Ambient {
    region: Region::Full,
    rate: Rate::SixtyHz,
};

#[tokio::test(start_paused = true)]
async fn a_changing_frame_is_sampled_and_sent_at_the_refresh_interval() {
    // The clock ticks in whole milliseconds, so a wait is rounded up: 30 Hz
    // waits 34 ms each frame, and 60 Hz keeps its absolute deadlines, so
    // sample k lands at the rounded-up k * 16.6666 ms.
    for frames in [AMBIENT_30, AMBIENT_60] {
        let rig = FrameRig::new();
        for red in 1..=40 {
            rig.probe.script.borrow_mut().push_back(Ok(frame(red)));
        }
        rig.until(frames, sleep(Duration::from_secs(2))).await;
        let samples = rig.probe.samples.borrow().clone();
        match frames {
            Frames::Ambient {
                rate: Rate::ThirtyHz,
                ..
            } => {
                assert!(rig.sample_gaps()[..20].iter().all(|gap| *gap == ms(34)));
            }
            _ => {
                assert_eq!(samples[30], ms(500));
                assert_eq!(samples[60], ms(1000));
                assert!(
                    rig.sample_gaps()[..60]
                        .iter()
                        .all(|gap| (ms(16)..=ms(17)).contains(gap))
                );
            }
        }
        // Every changed frame is sent, the first without waiting: the 40
        // scripted ones and the steady frame that follows them.
        let sends = rig.send_times();
        assert_eq!(sends.len(), 41, "{frames:?}");
        assert_eq!(sends[0], Duration::ZERO);
    }
}

#[tokio::test(start_paused = true)]
async fn a_static_frame_slows_down_and_is_kept_alive_every_five_seconds() {
    let rig = FrameRig::new();
    rig.until(AMBIENT_30, sleep(ms(5300))).await;
    // Sent once at the start; the unchanged frame waits for the keepalive.
    let sends = rig.send_times();
    assert_eq!(sends[0], Duration::ZERO);
    assert_eq!(sends.len(), 2, "{sends:?}");
    assert!(
        sends[1] >= Duration::from_secs(5) && sends[1] < ms(5200),
        "{sends:?}"
    );
    // After 15 samples the cadence is the static 200 ms.
    let gaps = rig.sample_gaps();
    assert_eq!(gaps[0], ms(34), "33.3333 ms rounded up to the clock tick");
    assert!(gaps[..15].iter().all(|gap| *gap == ms(34)));
    assert!(gaps[15..].iter().all(|gap| *gap == ms(200)), "{gaps:?}");
}

#[tokio::test(start_paused = true)]
async fn a_failed_source_is_recreated_after_a_second_and_a_failed_send_keeps_it() {
    let rig = FrameRig::new();
    rig.probe.script.borrow_mut().push_back(Err(5));
    rig.probe
        .replies
        .borrow_mut()
        .extend([Ok(FAILED), Err(io::Error::from(io::ErrorKind::BrokenPipe))]);
    rig.until(AMBIENT_30, sleep(Duration::from_secs(4))).await;
    // The source failed once and was created again; the failed sends did not.
    assert_eq!(rig.probe.created.get(), 2);
    let sends = rig.send_times();
    let seconds = [
        Duration::from_secs(1),
        Duration::from_secs(2),
        Duration::from_secs(3),
    ];
    assert_eq!(sends[..3], seconds);
    assert_eq!(
        rig.probe.notices.borrow()[..],
        [
            Notice::SourceFailed(Role::AmbientAwareness, 5),
            Notice::NotAccepted(Role::AmbientAwareness, FAILED),
            Notice::RequestFailed(Role::AmbientAwareness, io::ErrorKind::BrokenPipe),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn frames_follow_the_ownership_and_stop_when_it_is_withdrawn() {
    let rig = FrameRig::new();
    let feed = Feed::default();
    let driver = async {
        // No ownership: nothing is created, sampled or sent.
        feed.connected(Status::default(), true);
        sleep(Duration::from_secs(10)).await;
        assert_eq!(rig.probe.created.get(), 0);
        assert!(rig.probe.sends.borrow().is_empty());
        feed.connected(Fixture::ambient().decode(), false);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.probe.live.get(), 1);
        let sent = rig.probe.sends.borrow().len();
        assert!(sent >= 1);
        // The ownership is withdrawn: the source is dropped at once and
        // nothing more is sent.
        feed.connected(Status::default(), false);
        settle().await;
        assert_eq!(rig.probe.live.get(), 0);
        sleep(Duration::from_secs(20)).await;
        assert_eq!(rig.probe.sends.borrow().len(), sent);
        // A reconnect withdraws it as well.
        feed.connected(Fixture::ambient().decode(), false);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.probe.live.get(), 1);
        feed.unavailable();
        settle().await;
        assert_eq!(rig.probe.live.get(), 0);
    };
    tokio::select! {
        biased;
        () = driver => (),
        ended = rig.follow(&feed) => panic!("the role ended: {ended:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn ambient_and_the_meter_never_run_at_the_same_time() {
    let rig = FrameRig::new();
    let feed = Feed::default();
    let driver = async {
        feed.connected(Fixture::ambient().decode(), false);
        sleep(Duration::from_secs(1)).await;
        let ambient_sends = rig.probe.sends.borrow().len();
        // The ownership moves to the meter: the screen source is replaced.
        feed.connected(Fixture::meter().decode(), false);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.probe.live.get(), 1);
        assert!(rig.probe.sends.borrow().len() > ambient_sends);
        // The two renders send different steady frames: the screen's, then the meter's.
        assert_eq!(rig.probe.sends.borrow()[0].0, frame(10));
        assert_eq!(rig.probe.sends.borrow().last().unwrap().0, frame(20));
        // A changed region replaces the render too.
        feed.connected(Fixture::ambient().decode(), false);
        sleep(Duration::from_secs(1)).await;
        let top = Fixture {
            lighting: ambient(2),
            ..Fixture::ambient()
        };
        feed.connected(top.decode(), false);
        sleep(Duration::from_secs(1)).await;
        assert_eq!(rig.probe.most_live.get(), 1, "never two sources at once");
        assert_eq!(rig.probe.created.get(), 4);
    };
    tokio::select! {
        biased;
        () = driver => (),
        ended = rig.follow(&feed) => panic!("the role ended: {ended:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_configuration_keeps_its_render() {
    let rig = FrameRig::new();
    let feed = Feed::default();
    let driver = async {
        feed.connected(Fixture::ambient().decode(), false);
        sleep(Duration::from_secs(1)).await;
        // Every status republishes the same configuration.
        for _ in 0..5 {
            feed.connected(Fixture::ambient().decode(), false);
            sleep(ms(100)).await;
        }
        assert_eq!(rig.probe.created.get(), 1);
    };
    tokio::select! {
        biased;
        () = driver => (),
        ended = rig.follow(&feed) => panic!("the role ended: {ended:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn losing_the_origin_ends_the_render() {
    let rig = FrameRig::new();
    let probe = &rig.probe;
    let result = frames::render(
        AMBIENT_30,
        || rig.source(frame(1)),
        async |_| Ok(APPLIED),
        || Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        |notice| probe.notices.borrow_mut().push(notice),
    )
    .await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(rig.probe.created.get(), 0);
    assert_eq!(FAILURE_RETRY_DELAY, Duration::from_secs(1));
}
