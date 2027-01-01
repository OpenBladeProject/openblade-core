//! Ports of `CoolingPadControlRuntimeTests` over the firmware model, so every
//! case also runs the real exchange, codec and device.
use super::*;
use crate::cooling_pad::{
    pad_model::{
        Bench, Disk, Handle, NOTIFY, OTHER, RESTORE, RESTORE_FAN, Trouble, USER, plugged_in,
    },
    session::Guard,
};
use openblade_domain::cooling_pad::{AutoProfile, TemperatureSource};
use std::cell::Cell;

const FAN: (u8, u8) = (0x0D, 0x10);
const DEMAND: (u8, u8) = (0x0D, 0x01);
const MODE: (u8, u8) = (0x00, 0x04);
const EFFECT: (u8, u8) = (0x0F, 0x02);
const FRAME: (u8, u8) = (0x0F, 0x03);
const BRIGHTNESS: (u8, u8) = (0x0F, 0x04);
const FAN_READ: (u8, u8) = (0x0D, 0x90);
const EFFECT_READ: (u8, u8) = (0x0F, 0x82);

fn fixed(rpm: i32) -> Settings {
    Settings {
        fan_mode: FanMode::Fixed,
        fixed_rpm: rpm,
        ..Settings::default()
    }
}

fn lit(settings: Settings) -> Settings {
    Settings {
        lighting_mode: LightingMode::Static,
        brightness_percent: 80,
        ..settings
    }
}

fn curve() -> Settings {
    Settings {
        fan_mode: FanMode::HostCurve,
        ..Settings::default()
    }
}

fn on_battery(settings: Settings) -> Option<ProfileIntent> {
    Some(ProfileIntent {
        source: PowerSource::Battery,
        settings: Some(settings),
    })
}

/// A signed-in user whose pad has been seen.
fn ready() -> Bench {
    let mut bench = Bench::new();
    bench.sign_in(USER);
    bench.maintain(RESTORE);
    bench
}

fn controlling(settings: &Settings) -> Bench {
    let mut bench = ready();
    let reply = bench.apply_during(settings, Some(plugged_in(None)));
    assert_eq!(reply.outcome, Outcome::Applied, "{}", reply.message);
    assert!(bench.status().active);
    bench.writes();
    bench
}

/// The fan as another program leaves it in the record OpenBlade wrote.
fn change_fan(bench: &Bench, raw: u8) {
    bench.pad.pad().fans[1] = [1, raw];
}

fn saved(bench: &Bench) -> Settings {
    Store::new(Box::new(bench.disk.clone()))
        .load_settings(USER, &Cancel::default())
        .unwrap()
}

#[test]
fn saved_settings_start_nothing_without_an_apply() {
    let mut bench = Bench::new();
    Store::new(Box::new(bench.disk.clone()))
        .save_settings(USER, &fixed(1500), &Cancel::default())
        .unwrap();
    bench.sign_in(USER);
    assert_eq!(bench.status().requested, fixed(1500));
    bench.tick(0);
    bench.tick(10);
    assert!(!bench.status().active);
    assert_eq!(bench.pad.pad().opened, 0);
    assert_eq!(bench.pad.pad().commands, 0);
}

#[test]
fn a_fixed_speed_is_applied_and_released_to_the_exact_original() {
    let mut bench = ready();
    let original = bench.pad.pad().configuration();
    assert_eq!(bench.apply(&fixed(2000)).outcome, Outcome::Applied);
    let status = bench.status();
    assert!(status.active && !status.recovery_required && !status.writes_paused);
    assert_eq!(status.confirmed_target_rpm, Some(2000));
    assert_eq!(status.confirmed_fan_mode, Some(FanMode::Fixed));
    assert_eq!(status.message, "Cooling pad settings applied.");
    assert_eq!(bench.writes(), [FAN]);
    assert!(bench.disk.has("ownership") && bench.disk.has("settled") && bench.disk.has("resume"));

    let reply = bench.release(true);
    assert_eq!(reply.outcome, Outcome::Applied);
    assert_eq!(reply.message, "Saved cooling pad settings restored.");
    // The firmware's own preset, then the demand it was following.
    assert_eq!(bench.writes(), [FAN, DEMAND]);
    let pad = bench.pad.pad();
    assert_eq!(pad.fans[0], original.0[0]);
    assert_eq!((pad.speed, pad.brightness), (28, 128));
    drop(pad);
    for name in ["ownership", "settled", "resume"] {
        assert!(!bench.disk.has(name), "{name}");
    }
    assert!(!bench.status().recovery_required);
}

#[test]
fn a_release_that_is_not_admitted_writes_nothing_and_can_be_repeated() {
    let mut bench = controlling(&fixed(2000));
    bench.world.state().admitted = false;
    let reply = bench.release(true);
    assert_eq!(reply.outcome, Outcome::Blocked);
    assert_eq!(
        reply.message,
        "Cooling pad restoration is not currently admitted."
    );
    let status = bench.status();
    assert!(!status.active && status.recovery_required && !status.writes_paused);
    assert_eq!(bench.writes(), []);
    bench.world.state().admitted = true;
    assert_eq!(bench.release(true).outcome, Outcome::Applied);
    assert!(bench.disk.ownership().is_none());
}

#[test]
fn an_applied_setting_starts_again_after_a_handback_and_a_restart() {
    let mut bench = controlling(&fixed(1500));
    // Sleep: the pad is handed back and the wake applies the settings again.
    bench.shared.revoke_until_next_start();
    assert_eq!(bench.release(false).outcome, Outcome::Applied);
    assert!(!bench.status().active);
    bench.writes();
    bench.tick(0);
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN]);

    assert_eq!(bench.release(false).outcome, Outcome::Applied);
    let mut bench = bench.crash();
    bench.writes();
    bench.tick(0);
    assert!(bench.status().active);
    assert_eq!(bench.status().requested, fixed(1500));
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn an_explicit_release_ends_later_starts() {
    let mut bench = controlling(&fixed(1500));
    assert_eq!(bench.release(true).outcome, Outcome::Applied);
    bench.writes();
    bench.tick(5);
    let mut bench = bench.crash();
    bench.tick(5);
    assert!(!bench.status().active);
    assert_eq!(bench.writes(), []);
}

#[test]
fn a_restart_without_a_handback_applies_again_only_when_every_write_was_confirmed() {
    let bench = controlling(&fixed(1500));
    let baseline = bench.disk.ownership().unwrap().baseline;
    let mut bench = bench.crash();
    bench.tick(0);
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN]);
    // The original stays the one before the first apply.
    assert_eq!(bench.disk.ownership().unwrap().baseline, baseline);
    assert_eq!(baseline.fan.unwrap().preset, FanPreset::Performance);

    // A stop in the middle of a write leaves no settled marker.
    bench.disk.state().files.remove("settled.json");
    let mut bench = bench.crash();
    bench.tick(0);
    bench.tick(300);
    let status = bench.status();
    assert!(!status.active && status.writes_paused && status.recovery_required);
    assert_eq!(bench.writes(), []);
    assert_eq!(bench.apply(&fixed(900)).outcome, Outcome::Blocked);
    assert_eq!(bench.release(true).outcome, Outcome::Blocked);
    assert_eq!(bench.writes(), []);
    assert_eq!(bench.read().outcome, Outcome::Stored);
    assert!(!bench.status().writes_paused);
}

#[test]
fn damaged_records_never_permit_a_write() {
    for (name, text) in [
        ("settled.json", "{\"schemaVersion\":"),
        ("settled.json", ""),
        ("ownership.json", "{\"schemaVersion\":1,\"unknown\":0}"),
        ("ownership.json", "{}"),
    ] {
        let bench = controlling(&fixed(1500));
        bench
            .disk
            .state()
            .files
            .insert(name.to_owned(), text.into());
        let mut bench = bench.crash();
        bench.tick(0);
        bench.tick(300);
        assert!(bench.status().writes_paused, "{name} {text}");
        assert!(!bench.status().active);
        assert_ne!(bench.apply(&fixed(900)).outcome, Outcome::Applied);
        assert_eq!(bench.writes(), []);
        let read = bench.read();
        // The marker needs only a read; the journal itself blocks every use.
        let recovered = name == "settled.json";
        assert_eq!(read.outcome == Outcome::Stored, recovered, "{name} {text}");
        assert!(bench.disk.state().files.contains_key("ownership.json"));
        let released = bench.release(true).outcome;
        assert_eq!(released == Outcome::Applied, recovered, "{name} {text}");
    }
}

#[test]
fn an_uncertain_write_pauses_everything_until_a_read() {
    for trouble in [Trouble::SetLost, Trouble::GetLost, Trouble::Rejected] {
        let mut bench = ready();
        bench.pad.pad().fail(FAN, 0, trouble);
        let reply = bench.apply(&fixed(2000));
        assert_eq!(reply.outcome, Outcome::Failed);
        let status = bench.status();
        assert!(status.writes_paused && status.recovery_required && !status.active);
        assert!(!bench.disk.has("settled"), "{trouble:?}");
        assert_eq!(bench.writes(), [FAN]);
        bench.shared.revoke_until_next_start();
        for _ in 0..3 {
            bench.tick(300);
        }
        assert_eq!(bench.release(false).outcome, Outcome::Blocked);
        assert_eq!(bench.apply(&fixed(900)).outcome, Outcome::Blocked);
        assert_eq!(bench.writes(), [], "{trouble:?}");
        // The read opens a new session and submits nothing.
        assert_eq!(bench.read().outcome, Outcome::Stored);
        assert_eq!(bench.writes(), []);
        assert!(bench.disk.has("settled"));
        assert_eq!(bench.release(false).outcome, Outcome::Applied);
        assert_eq!(bench.pad.pad().fans[0], [5, 0]);
    }
}

#[test]
fn a_write_the_pad_ignored_is_uncertain_and_not_repeated() {
    let mut bench = ready();
    bench.pad.pad().fail(FAN, 0, Trouble::Ignored);
    assert_eq!(bench.apply(&fixed(2000)).outcome, Outcome::Failed);
    assert!(bench.status().writes_paused);
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn a_reconnected_pad_gets_the_settings_again_without_a_cleanup_write() {
    let mut bench = controlling(&fixed(1500));
    bench.pad.pad().connection = Connection::Absent;
    bench.tick(3);
    let status = bench.status();
    assert!(!status.active && !status.connected && status.recovery_required);
    assert_eq!(status.connection, Connection::Absent);
    assert_eq!(bench.writes(), []);
    // An unknown observation is not a new connection.
    bench.pad.pad().connection = Connection::ObservationFailed;
    bench.tick(3);
    assert!(!bench.status().connected);
    bench.pad.pad().connection = Connection::PresentExact;
    bench.tick(3);
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn an_unknown_observation_keeps_the_confirmed_connection() {
    let mut bench = controlling(&fixed(1500));
    for connection in [Connection::Ambiguous, Connection::ObservationFailed] {
        bench.pad.pad().connection = connection;
        bench.pass(2);
        bench.maintain(RESTORE);
        let status = bench.status();
        assert!(status.connected && status.active);
        assert_eq!(status.connection, connection);
    }
}

#[test]
fn a_session_that_left_starts_again_on_return() {
    let mut bench = controlling(&fixed(1500));
    bench.world.state().continued = false;
    bench.world.state().admitted = false;
    bench.tick(1);
    assert!(!bench.status().active && bench.status().recovery_required);
    assert!(bench.status().message.contains("paused because"));
    bench.world.state().continued = true;
    bench.world.state().admitted = true;
    bench.tick(1);
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn a_session_return_is_a_start_even_after_control_had_stopped() {
    let mut bench = controlling(&fixed(1500));
    change_fan(&bench, 40);
    bench.pass(5);
    bench.maintain(NOTIFY);
    bench.follow(Some(plugged_in(None)));
    assert!(!bench.status().active);
    bench.world.state().continued = false;
    bench.world.state().admitted = false;
    bench.follow(Some(plugged_in(None)));
    bench.world.state().continued = true;
    bench.world.state().admitted = true;
    bench.follow(Some(plugged_in(None)));
    assert!(bench.status().active);
}

#[test]
fn a_panic_withdraws_the_settled_marker_and_sends_nothing() {
    let mut bench = controlling(&fixed(2000));
    assert!(bench.disk.has("settled"));
    bench.runtime.recover_from_panic();
    let status = bench.status();
    assert!(status.writes_paused && status.recovery_required && !status.active);
    // The next Service reads first too.
    assert!(!bench.disk.has("settled"));
    bench.tick(300);
    assert_eq!(bench.writes(), []);
}

#[test]
fn an_ignored_mode_or_brightness_is_uncertain() {
    let mirror = Settings {
        lighting_mode: LightingMode::KeyboardMirror,
        ..Settings::default()
    };
    for (code, settings) in [(MODE, mirror), (BRIGHTNESS, lit(Settings::default()))] {
        let mut bench = ready();
        bench.pad.pad().fail(code, 0, Trouble::Ignored);
        assert_eq!(bench.apply(&settings).outcome, Outcome::Failed, "{code:?}");
        let status = bench.status();
        assert!(status.writes_paused && status.recovery_required && !status.active);
        assert_eq!(bench.writes().last(), Some(&code));
    }
}

#[test]
fn a_part_added_later_keeps_the_first_original() {
    for first in [fixed(2000), lit(Settings::default())] {
        let mut bench = controlling(&first);
        let original = bench.disk.ownership().unwrap().baseline;
        assert_eq!(bench.apply(&lit(fixed(1500))).outcome, Outcome::Applied);
        let owned = bench.disk.ownership().unwrap();
        assert!(owned.fan_changed && owned.lighting_changed);
        assert_eq!(owned.baseline, original, "{first:?}");
    }
}

#[test]
fn a_start_requested_during_an_apply_is_kept() {
    let mut bench = ready();
    let shared = bench.shared.clone();
    bench.pad.pad().hook = Some(Box::new(move |code| {
        // The laptop goes to sleep after the write, before its last read.
        if code == EFFECT_READ && shared.status().requested.fan_mode == FanMode::Fixed {
            shared.revoke_until_next_start();
        }
    }));
    assert_eq!(bench.apply(&fixed(1500)).outcome, Outcome::Applied);
    assert!(!bench.status().active);
    bench.pad.pad().hook = None;
    bench.follow(Some(plugged_in(None)));
    assert!(bench.status().active);
}

#[test]
fn failed_starts_back_off_to_five_minutes() {
    let mut bench = controlling(&fixed(1500)).crash();
    bench.pad.pad().unavailable = true;
    bench.tick(0);
    let mut attempts = Vec::new();
    let mut last = bench.status();
    for second in 1..=1500 {
        bench.shared.update(|status| status.message.clear());
        bench.tick(1);
        if !bench.status().message.is_empty() {
            attempts.push(second);
        }
        last = bench.status();
    }
    assert!(!last.active && !last.writes_paused);
    let waits: Vec<i32> = attempts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(attempts[0], 5);
    assert_eq!(waits, [10, 20, 40, 80, 160, 300, 300, 300]);
    assert_eq!(bench.writes(), []);
    bench.pad.pad().unavailable = false;
    bench.tick(300);
    assert!(bench.status().active);
}

#[test]
fn a_closed_admission_is_checked_each_second_and_opens_nothing() {
    let mut bench = controlling(&fixed(1500)).crash();
    let opened = bench.pad.pad().opened;
    bench.world.state().admitted = false;
    bench.tick(0);
    bench.world.state().admitted = true;
    bench.world.state().now += SECOND / 2;
    bench.follow(Some(plugged_in(None)));
    assert_eq!(bench.pad.pad().opened, opened);
    bench.world.state().now += SECOND / 2;
    bench.follow(Some(plugged_in(None)));
    assert_eq!(bench.pad.pad().opened, opened + 1);
    assert!(bench.status().active);
}

#[test]
fn profiles_replace_the_saved_settings_only_while_they_are_active() {
    let mut bench = ready();
    // A profile alone never takes control.
    bench.follow(on_battery(fixed(800)));
    assert_eq!(bench.writes(), []);
    let page = Settings {
        allow_demand_api: true,
        ..fixed(1500)
    };
    bench.apply_during(&page, Some(plugged_in(None)));
    bench.follow(on_battery(fixed(800)));
    assert_eq!(bench.status().requested.fixed_rpm, 800);
    // The app permission is the user's, not the profile's.
    assert!(bench.status().requested.allow_demand_api);
    // An unknown power source changes nothing.
    bench.follow(None);
    assert_eq!(bench.status().requested.fixed_rpm, 800);
    assert_eq!(saved(&bench), page);
    bench.follow(Some(plugged_in(None)));
    assert_eq!(bench.status().requested, page);
    assert_eq!(bench.writes(), [FAN, FAN, FAN]);
    // The same settings under another source are not written again.
    bench.follow(Some(ProfileIntent {
        source: PowerSource::UsbC,
        settings: None,
    }));
    assert_eq!(bench.writes(), []);
}

#[test]
fn a_page_change_lasts_until_the_profile_changes_or_the_next_start() {
    let mut bench = ready();
    bench.apply_during(&fixed(1500), on_battery(fixed(800)));
    bench.follow(on_battery(fixed(800)));
    assert_eq!(bench.status().requested.fixed_rpm, 1500);
    let mut bench = bench.crash();
    bench.maintain(RESTORE);
    bench.follow(on_battery(fixed(800)));
    assert_eq!(bench.status().requested.fixed_rpm, 800);
    assert_eq!(saved(&bench).fixed_rpm, 1500);
}

#[test]
fn a_page_change_during_a_profile_keeps_the_pages_saved_settings() {
    let mut bench = controlling(&fixed(1500));
    let game = on_battery(fixed(3200));
    bench.follow(game.clone());
    let edited = Settings {
        brightness_percent: 40,
        allow_demand_api: true,
        ..bench.status().requested
    };
    bench.apply_during(&edited, game);
    assert_eq!(bench.status().requested.fixed_rpm, 3200);
    let kept = Settings {
        allow_demand_api: true,
        ..fixed(1500)
    };
    assert_eq!(saved(&bench), kept);
    // Also while the power source is unknown.
    bench.apply_during(&fixed(900), None);
    assert_eq!(saved(&bench).fixed_rpm, 1500);
    bench.follow(Some(plugged_in(None)));
    assert_eq!(bench.status().requested.fixed_rpm, 1500);
    // A Release forgets the profile.
    bench.follow(on_battery(fixed(3200)));
    bench.release(true);
    bench.apply_during(&fixed(900), None);
    assert_eq!(saved(&bench).fixed_rpm, 900);
}

#[test]
fn a_part_a_profile_keeps_returns_to_the_pad() {
    let mut bench = controlling(&fixed(1500));
    let lighting = lit(Settings::default());
    bench.follow(on_battery(lighting));
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN, DEMAND, EFFECT, BRIGHTNESS]);
    let owned = bench.disk.ownership().unwrap();
    assert!(!owned.fan_changed && owned.lighting_changed);
    bench.follow(Some(plugged_in(None)));
    let owned = bench.disk.ownership().unwrap();
    assert!(owned.fan_changed && !owned.lighting_changed);
    let (_, _, brightness, effects) = bench.pad.pad().configuration();
    assert_eq!(brightness, 128);
    assert_eq!(effects, Handle::default().pad().effects);
}

#[test]
fn a_profile_switch_writes_only_the_changed_part_and_never_hides_an_outside_change() {
    let both = lit(fixed(1500));
    let mut bench = ready();
    let first = Some(plugged_in(Some(both.clone())));
    bench.apply_during(&both, first.clone());
    bench.writes();
    bench.follow(on_battery(lit(fixed(800))));
    assert_eq!(bench.writes(), [FAN]);
    let dim = Settings {
        brightness_percent: 30,
        ..lit(fixed(800))
    };
    bench.follow(Some(ProfileIntent {
        source: PowerSource::UsbC,
        settings: Some(dim),
    }));
    assert_eq!(bench.writes(), [EFFECT, BRIGHTNESS]);

    bench.pad.pad().brightness = 10;
    bench.follow(first.clone());
    assert_eq!(bench.writes(), []);
    bench.maintain(RESTORE_FAN);
    assert!(bench.status().lighting_kept);
    bench.pass(5);
    bench.follow(first);
    assert_eq!(bench.writes(), [FAN]);
    assert_eq!(bench.pad.pad().brightness, 10);
}

#[test]
fn a_refused_profile_switch_stops_control_until_the_next_start() {
    let mut bench = controlling(&fixed(1500));
    bench.pad.pad().guard = Guard::Conflict;
    bench.follow(on_battery(fixed(800)));
    assert!(!bench.status().active);
    assert_eq!(
        bench.status().message,
        "Cooling-pad operation failed: ConflictBlocked (0D/90, Guard)."
    );
    bench.pad.pad().guard = Guard::Clear;
    for _ in 0..5 {
        bench.pass(300);
        bench.maintain(NOTIFY);
        bench.follow(on_battery(fixed(800)));
    }
    assert_eq!(bench.writes(), []);
    bench.shared.revoke_until_next_start();
    bench.follow(on_battery(fixed(800)));
    assert_eq!(bench.status().requested.fixed_rpm, 800);
    assert!(bench.status().active);
}

#[test]
fn a_transient_switch_failure_keeps_control_and_tries_again() {
    let mut bench = controlling(&fixed(1500));
    bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
    bench.follow(on_battery(fixed(800)));
    assert!(bench.status().active);
    assert_eq!(bench.status().requested.fixed_rpm, 1500);
    assert_eq!(bench.writes(), []);
    bench.pass(5);
    bench.follow(on_battery(fixed(800)));
    // The session retired itself, so maintenance reopens it first.
    bench.maintain(RESTORE);
    bench.pass(5);
    bench.follow(on_battery(fixed(800)));
    assert!(bench.status().active);
    assert_eq!(bench.status().requested.fixed_rpm, 800);
}

#[test]
fn a_switch_deferred_between_its_writes_is_finished_as_a_switch() {
    let mut bench = controlling(&fixed(1500));
    let world = bench.world.clone();
    let pad = bench.pad.clone();
    bench.pad.pad().hook = Some(Box::new(move |code| {
        // The admission closes after the fan write, before the lighting's.
        if code == EFFECT_READ && pad.pad().fans[1] == [1, 16] {
            world.state().admitted = false;
        }
    }));
    let both = on_battery(lit(fixed(800)));
    bench.follow(both.clone());
    let status = bench.status();
    assert!(!status.writes_paused && !status.active);
    assert_eq!(bench.writes(), [FAN]);
    bench.pad.pad().hook = None;
    bench.world.state().admitted = true;
    bench.pass(5);
    // The power source is unknown for a moment; the switch is still finished.
    bench.follow(None);
    assert!(bench.status().active);
    assert_eq!(bench.status().requested.fixed_rpm, 800);
    assert_eq!(bench.writes(), [FAN, EFFECT, BRIGHTNESS]);
}

#[test]
fn a_switch_that_wrote_nothing_claims_no_new_part() {
    let mut bench = controlling(&fixed(1500));
    let checks = Cell::new(0);
    let admission = || {
        checks.set(checks.get() + 1);
        checks.get() <= 3
    };
    let continued = bench.continued();
    bench
        .runtime
        .follow(
            USER,
            on_battery(lit(fixed(800))),
            &admission,
            &continued,
            &Cancel::default(),
        )
        .unwrap();
    assert_eq!(checks.get(), 4, "the fourth check is the fan write's own");
    assert_eq!(bench.writes(), []);
    assert!(bench.status().active);
    let owned = bench.disk.ownership().unwrap();
    assert!(owned.fan_changed && !owned.lighting_changed);
}

#[test]
fn an_unreadable_or_custom_effect_is_left_alone_while_a_start_controls_the_fan() {
    for effect in [8, 7, 9] {
        let mut bench = controlling(&lit(fixed(1500)));
        bench.release(false);
        bench.writes();
        bench.pad.pad().effects[1][0] = effect;
        let mut bench = bench.crash();
        bench.tick(0);
        let status = bench.status();
        assert!(status.active && status.lighting_kept, "{effect}");
        assert!(status.message.contains("can't read"));
        assert_eq!(bench.writes(), [FAN]);
        assert!(!bench.disk.ownership().unwrap().lighting_changed);
        // The user's own change is refused with the reason.
        let reply = bench.apply(&lit(fixed(1500)));
        assert_eq!(reply.outcome, Outcome::Blocked);
        assert!(
            reply
                .message
                .contains("lighting effect OpenBlade can't read")
        );
        assert_eq!(bench.writes(), []);
        bench.pad.pad().effects[1][0] = 4;
        assert_eq!(bench.apply(&lit(fixed(1500))).outcome, Outcome::Applied);
        assert!(!bench.status().lighting_kept);
        assert_eq!(bench.writes(), [FAN, EFFECT, BRIGHTNESS]);
    }
}

#[test]
fn the_settled_marker_covers_an_apply_and_not_a_maintenance_update() {
    let mut bench = ready();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (disk, marks) = (bench.disk.clone(), seen.clone());
    bench.pad.pad().hook = Some(Box::new(move |code| {
        if code == FAN {
            marks.lock().unwrap().push(disk.has("settled"));
        }
    }));
    let settings = Settings {
        allow_demand_api: true,
        ..fixed(1500)
    };
    bench.apply(&settings);
    bench.apply(&fixed(2000));
    bench.apply(&settings);
    lease(&mut bench, 7, "client", 2500, 30);
    bench.pass(2);
    bench.maintain(RESTORE);
    assert_eq!(bench.pad.pad().fans[1], [1, 50]);
    assert_eq!(*seen.lock().unwrap(), [false, false, false, true]);
}

fn lease(bench: &mut Bench, id: u8, client: &str, rpm: i32, seconds: i32) -> Reply {
    let demand = Demand {
        id: [id; 16],
        client: client.to_owned(),
        rpm,
        seconds,
        alive: Arc::new(|| true),
    };
    bench.runtime.set_lease(demand, &Cancel::default()).unwrap()
}

#[test]
fn demands_need_the_permission_and_control_and_are_bounded_and_owned() {
    let mut bench = controlling(&fixed(1500));
    assert_eq!(
        lease(&mut bench, 1, "a", 2500, 30).outcome,
        Outcome::Blocked
    );
    let allowed = Settings {
        allow_demand_api: true,
        ..fixed(1500)
    };
    bench.apply(&allowed);
    bench.writes();
    for (id, rpm, seconds) in [
        (0, 2500, 30),
        (1, 2510, 30),
        (1, 450, 30),
        (1, 2500, 0),
        (1, 2500, 31),
    ] {
        let reply = lease(&mut bench, id, "a", rpm, seconds);
        assert_eq!(reply.outcome, Outcome::Blocked, "{id} {rpm} {seconds}");
    }
    for id in 1..=8 {
        assert_eq!(
            lease(&mut bench, id, "a", 2000, 30).outcome,
            Outcome::Stored
        );
    }
    assert_eq!(
        lease(&mut bench, 9, "a", 2000, 30).outcome,
        Outcome::Blocked
    );
    let other = lease(&mut bench, 1, "b", 3000, 30);
    assert_eq!(other.message, OTHER_CLIENT);
    let removed = bench
        .runtime
        .remove_lease([1; 16], "b", &Cancel::default())
        .unwrap();
    assert_eq!(removed.outcome, Outcome::Blocked);
    assert_eq!(lease(&mut bench, 1, "a", 3000, 2).outcome, Outcome::Stored);
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(3000));
    // The highest lease expires, then the rest are removed.
    bench.pass(2);
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(2000));
    for id in 1..=8 {
        let reply = bench
            .runtime
            .remove_lease([id; 16], "a", &Cancel::default())
            .unwrap();
        assert_eq!(reply.outcome, Outcome::Stored);
    }
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(1500));
    // Opting out clears what is left.
    lease(&mut bench, 1, "a", 2500, 30);
    bench.apply(&fixed(1500));
    bench.apply(&allowed);
    bench.pass(2);
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(1500));
}

#[test]
fn a_demand_ends_with_its_client() {
    let allowed = Settings {
        allow_demand_api: true,
        ..fixed(1500)
    };
    let mut bench = controlling(&allowed);
    let alive = Arc::new(AtomicBool::new(true));
    let process = alive.clone();
    let demand = Demand {
        id: [1; 16],
        client: "a".to_owned(),
        rpm: 2500,
        seconds: 30,
        alive: Arc::new(move || process.load(SeqCst)),
    };
    bench.runtime.set_lease(demand, &Cancel::default()).unwrap();
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(2500));
    alive.store(false, SeqCst);
    bench.pass(1);
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(1500));
}

#[test]
fn another_user_neither_overwrites_nor_reads_the_retained_state() {
    let mut bench = controlling(&fixed(1500));
    bench.sign_in(OTHER);
    assert_eq!(bench.status().requested, Settings::default());
    assert!(!bench.status().active);
    let reply = bench.apply(&fixed(2000));
    assert_eq!(reply.outcome, Outcome::Blocked);
    assert_eq!(
        reply.message,
        "Cooling pad control belongs to another Windows user."
    );
    assert_eq!(bench.writes(), []);
    // The restoration belongs to the service.
    assert_eq!(bench.release(false).outcome, Outcome::Applied);
    assert_eq!(bench.apply(&fixed(2000)).outcome, Outcome::Applied);
}

#[test]
fn a_missing_reading_starts_nothing_and_later_only_pauses_the_curve() {
    let mut bench = ready();
    bench.world.state().readings.gpu = None;
    let reply = bench.apply(&curve());
    assert_eq!(reply.outcome, Outcome::Blocked);
    assert_eq!(reply.message, WAITING_FOR_TEMPERATURE);
    assert_eq!(bench.writes(), []);
    assert!(bench.disk.ownership().is_none());
    assert_eq!(saved(&bench), Settings::default());

    bench.world.state().readings.gpu = Some(60);
    assert_eq!(bench.apply(&curve()).outcome, Outcome::Applied);
    assert_eq!(bench.status().confirmed_target_rpm, Some(1150));
    // The pad already ran a Smart preset, so only the demand is written.
    assert_eq!(bench.writes(), [DEMAND]);
    bench.world.state().readings.cpu = None;
    for _ in 0..3 {
        bench.pass(1);
        bench.maintain(RESTORE);
    }
    assert!(bench.status().active);
    assert_eq!(bench.status().message, WAITING_FOR_TEMPERATURE);
    assert_eq!(bench.writes(), []);
    bench.world.state().readings.cpu = Some(90);
    bench.pass(1);
    bench.maintain(RESTORE);
    assert_eq!(bench.status().confirmed_target_rpm, Some(3200));
    assert!(bench.status().message.contains("again"));
    assert_eq!(bench.writes(), [DEMAND]);
}

#[test]
fn a_curve_asks_only_for_its_own_sources() {
    for (source, asked) in [
        (TemperatureSource::Cpu, (true, false)),
        (TemperatureSource::Gpu, (false, true)),
        (TemperatureSource::Both, (true, true)),
    ] {
        let mut bench = ready();
        let settings = Settings {
            temperature_source: source,
            ..curve()
        };
        assert_eq!(bench.apply(&settings).outcome, Outcome::Applied);
        assert_eq!(bench.world.state().asked, [asked]);
    }
}

#[test]
fn an_automatic_profile_selects_its_preset_once() {
    for (profile, preset) in [
        (AutoProfile::Quiet, 3),
        (AutoProfile::Balanced, 4),
        (AutoProfile::Performance, 5),
    ] {
        let mut bench = ready();
        let settings = Settings {
            fan_mode: FanMode::Auto,
            auto_profile: profile,
            ..Settings::default()
        };
        assert_eq!(bench.apply(&settings).outcome, Outcome::Applied);
        // The preset is selected even where the pad already shows it: which
        // owner wrote last cannot be read.
        assert_eq!(bench.writes(), [FAN, DEMAND]);
        assert_eq!(bench.pad.pad().fans[0], [preset, 0]);
        bench.world.state().readings.cpu = Some(95);
        for _ in 0..30 {
            bench.pass(1);
            bench.maintain(RESTORE);
        }
        let writes = bench.writes();
        assert!(!writes.is_empty() && writes.iter().all(|code| *code == DEMAND));
        assert_eq!(bench.release(true).outcome, Outcome::Applied);
        assert_eq!(bench.pad.pad().fans[0], [5, 0]);
        assert_eq!(bench.pad.pad().speed, 28);
    }
}

#[test]
fn an_old_reading_never_reaches_the_pad() {
    let mut bench = controlling(&curve());
    bench.world.state().readings.cpu = Some(90);
    let world = bench.world.clone();
    let mut slow = true;
    bench.pad.pad().hook = Some(Box::new(move |code| {
        // The comparison read before the write takes six seconds.
        if code == FAN_READ && std::mem::take(&mut slow) {
            world.state().now += 6 * SECOND;
        }
    }));
    bench.pass(2);
    bench.maintain(RESTORE);
    assert_eq!(bench.writes(), []);
    assert!(!bench.status().writes_paused);
}

#[test]
fn a_closed_submission_window_defers_the_tick_and_keeps_control() {
    let mut bench = controlling(&curve());
    bench.world.state().readings.cpu = Some(90);
    bench.world.state().admitted = false;
    bench.pass(1);
    bench.maintain(RESTORE);
    assert!(bench.status().active);
    // It closes between the comparison and the write.
    bench.world.state().admitted = true;
    let world = bench.world.clone();
    bench.pad.pad().hook = Some(Box::new(move |code| {
        if code == FAN_READ {
            world.state().admitted = false;
        }
    }));
    bench.pass(1);
    bench.maintain(RESTORE);
    assert!(bench.status().active && !bench.status().writes_paused);
    assert_eq!(bench.writes(), []);
    bench.pad.pad().hook = None;
    bench.world.state().admitted = true;
    bench.pass(1);
    bench.maintain(RESTORE);
    assert_eq!(bench.writes(), [DEMAND]);
}

#[test]
fn a_controller_found_before_a_write_ends_control() {
    let mut bench = controlling(&curve());
    bench.world.state().readings.cpu = Some(90);
    bench.pad.pad().guard = Guard::DetectionFailed;
    bench.pass(1);
    bench.maintain(RESTORE);
    let status = bench.status();
    assert!(!status.active && status.recovery_required && !status.writes_paused);
    assert!(status.message.contains("ConflictDetectionFailed"));
    assert_eq!(bench.writes(), []);
}

#[test]
fn control_revoked_during_the_authority_check_does_not_write() {
    let mut bench = ready();
    let shared = bench.shared.clone();
    let revoke = Arc::new(AtomicBool::new(false));
    let armed = revoke.clone();
    let continued: Authority = Arc::new(move || {
        if armed.swap(false, SeqCst) {
            shared.revoke();
        }
        true
    });
    let admission = bench.admission();
    bench
        .runtime
        .apply(curve(), &admission, continued, None, &Cancel::default())
        .unwrap();
    bench.writes();
    bench.world.state().readings.cpu = Some(90);
    revoke.store(true, SeqCst);
    bench.pass(1);
    bench.maintain(RESTORE);
    assert!(!bench.status().active);
    assert_eq!(bench.writes(), []);
}

/// Another thread may revoke between the apply's last comparison and its
/// status.
#[test]
fn control_revoked_as_an_apply_ends_stays_revoked() {
    let mut bench = ready();
    let shared = bench.shared.clone();
    let continued: Authority = Arc::new(move || {
        shared.revoke();
        true
    });
    let admission = bench.admission();
    let reply = bench
        .runtime
        .apply(fixed(2000), &admission, continued, None, &Cancel::default())
        .unwrap();
    assert_eq!(reply.outcome, Outcome::Applied);
    let status = bench.status();
    assert!(!status.active && status.recovery_required && !status.writes_paused);
    assert_eq!(bench.writes(), [FAN]);
    // The settings apply again when control can return.
    bench.follow(Some(plugged_in(None)));
    assert!(bench.status().active);
    assert_eq!(bench.writes(), [FAN]);
}

/// Revokes control as the pad gets its next fan write.
fn revoke_at_the_fan(bench: &Bench) {
    let shared = bench.shared.clone();
    bench.pad.pad().hook = Some(Box::new(move |code| {
        if code == FAN {
            shared.revoke();
        }
    }));
}

#[test]
fn a_revoke_closes_the_next_write_of_an_apply() {
    let mut bench = ready();
    revoke_at_the_fan(&bench);
    assert_eq!(bench.apply(&lit(fixed(2000))).outcome, Outcome::Failed);
    let status = bench.status();
    assert!(!status.active && status.recovery_required && !status.writes_paused);
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn a_revoke_closes_the_next_write_of_a_restoration() {
    let mut bench = controlling(&lit(fixed(2000)));
    revoke_at_the_fan(&bench);
    assert_eq!(bench.release(false).outcome, Outcome::Failed);
    // The fan is restored in part, so the record waits for a read.
    assert!(bench.status().writes_paused);
    assert!(bench.disk.ownership().is_some());
    assert_eq!(bench.writes(), [FAN]);

    // The part left after a change made elsewhere goes back the same way.
    let mut bench = controlling(&lit(fixed(2000)));
    bench.pad.pad().brightness = 10;
    revoke_at_the_fan(&bench);
    bench.pass(5);
    bench.maintain(NOTIFY);
    assert!(bench.status().writes_paused);
    assert!(bench.disk.ownership().is_some());
    assert_eq!(bench.writes(), [FAN]);
}

#[test]
fn control_that_ends_during_the_comparison_does_not_write() {
    let mut bench = controlling(&curve());
    bench.world.state().readings.cpu = Some(90);
    let world = bench.world.clone();
    bench.pad.pad().hook = Some(Box::new(move |code| {
        if code == FAN_READ {
            world.state().continued = false;
        }
    }));
    bench.pass(1);
    bench.maintain(RESTORE);
    assert!(!bench.status().active && !bench.status().writes_paused);
    assert_eq!(bench.writes(), []);
}

#[test]
fn an_apply_refused_before_submission_saves_nothing() {
    let mut bench = ready();
    let checks = Cell::new(0);
    let admission = || {
        checks.set(checks.get() + 1);
        checks.get() == 1
    };
    let continued = bench.continued();
    let reply = bench
        .runtime
        .apply(fixed(2000), &admission, continued, None, &Cancel::default())
        .unwrap();
    assert_eq!(reply.outcome, Outcome::Blocked);
    assert!(bench.disk.state().files.is_empty());
    assert_eq!(bench.status().requested, Settings::default());
    bench.tick(5);
    assert_eq!(bench.writes(), []);
}

#[test]
fn a_journal_that_cannot_be_saved_stops_the_write() {
    let mut bench = ready();
    bench.disk.state().refuse_writes = Some("ownership");
    let reply = bench.apply(&fixed(2000));
    assert_eq!(reply.outcome, Outcome::Failed);
    assert_eq!(bench.writes(), []);
    assert!(!bench.shared.retains_ownership());
    assert!(!bench.status().writes_paused);
    // The settled marker must go before the write, too.
    let mut bench = controlling(&fixed(1500));
    bench.disk.state().refuse_writes = Some("settled");
    assert_eq!(bench.apply(&fixed(2000)).outcome, Outcome::Failed);
    assert_eq!(bench.writes(), []);
}

#[test]
fn a_canceled_write_pauses_and_a_canceled_read_does_not() {
    let mut bench = ready();
    let cancel = Cancel::default();
    let (stop, admission, continued) = (cancel.clone(), bench.admission(), bench.continued());
    bench.pad.pad().hook = Some(Box::new(move |code| {
        if code == FAN {
            stop.request();
        }
    }));
    let applied = bench
        .runtime
        .apply(fixed(2000), &admission, continued, None, &cancel);
    let status = bench.status();
    assert!(status.writes_paused, "{applied:?}");
    assert_eq!(bench.writes(), [FAN]);

    let mut bench = controlling(&fixed(1500));
    let cancel = Cancel::default();
    cancel.request();
    assert_eq!(bench.runtime.read(&cancel), Err(Fault::Canceled));
    assert!(bench.status().active && !bench.status().writes_paused);
}

#[test]
fn an_outside_change_is_restored_three_times_and_then_left() {
    let mut bench = controlling(&fixed(1500));
    for _ in 0..3 {
        bench.pass(5);
        bench.maintain(RESTORE);
    }
    assert_eq!(bench.writes(), []);
    for raw in [20, 21, 22] {
        change_fan(&bench, raw);
        bench.pass(5);
        bench.maintain(RESTORE);
        assert!(bench.status().active);
        assert_eq!(bench.pad.pad().fans[1], [1, 30]);
        assert_eq!(
            bench.status().message,
            "Cooling pad settings changed outside OpenBlade and were restored."
        );
    }
    assert_eq!(bench.writes(), [FAN; 3]);
    change_fan(&bench, 23);
    bench.pass(5);
    bench.maintain(RESTORE);
    let status = bench.status();
    assert!(!status.active && !status.recovery_required);
    assert_eq!(
        status.message,
        "Another app keeps changing the cooling pad. OpenBlade stopped controlling it."
    );
    assert_eq!(bench.writes(), []);
    assert!(bench.disk.ownership().is_none());
    bench.follow(Some(plugged_in(None)));
    assert!(!bench.status().active);
    let mut bench = bench.crash();
    bench.tick(0);
    assert!(bench.status().active);
}

#[test]
fn the_restoration_allowance_returns_after_ten_minutes() {
    let mut bench = controlling(&fixed(1500));
    for raw in [20, 21, 22, 23] {
        change_fan(&bench, raw);
        bench.pass(300);
        bench.maintain(RESTORE);
        assert!(bench.status().active, "{raw}");
    }
}

#[test]
fn notify_me_restores_only_the_unchanged_part() {
    let mut bench = controlling(&lit(fixed(1500)));
    bench.pad.pad().brightness = 10;
    bench.pass(5);
    bench.maintain(NOTIFY);
    assert_eq!(bench.writes(), [FAN, DEMAND]);
    assert_eq!(bench.pad.pad().brightness, 10);
    let status = bench.status();
    assert!(!status.active && !status.recovery_required);
    assert_eq!(
        status.message,
        "Cooling pad settings changed outside OpenBlade. OpenBlade stopped controlling it."
    );
    assert!(bench.disk.ownership().is_none() && bench.disk.has("resume"));
    bench.follow(on_battery(fixed(900)));
    assert!(!bench.status().active);
    // A page's reads, failed or not, keep the reason.
    bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
    assert_eq!(bench.read().outcome, Outcome::Failed);
    assert_eq!(bench.status().message, status.message);
    assert_eq!(bench.read().outcome, Outcome::Stored);
    assert_eq!(bench.status().message, status.message);
}

#[test]
fn without_the_lighting_opt_in_changed_lighting_stays_and_the_fan_is_restored() {
    let mut bench = controlling(&lit(fixed(1500)));
    change_fan(&bench, 40);
    bench.pad.pad().brightness = 255;
    bench.pass(5);
    bench.maintain(RESTORE_FAN);
    assert_eq!(bench.writes(), [FAN]);
    assert_eq!(bench.pad.pad().brightness, 255);
    let status = bench.status();
    assert!(status.active && status.lighting_kept);
    assert_eq!(
        status.message,
        "The cooling pad fan was changed outside OpenBlade and restored. Its lighting changed too and is left as it is."
    );
    let owned = bench.disk.ownership().unwrap();
    assert!(owned.fan_changed && !owned.lighting_changed);
    // A handback leaves it too, and the next start applies everything.
    bench.shared.revoke_until_next_start();
    bench.release(false);
    assert_eq!(bench.writes(), [FAN, DEMAND]);
    bench.follow(Some(plugged_in(None)));
    assert_eq!(bench.writes(), [FAN, EFFECT, BRIGHTNESS]);
    assert!(!bench.status().lighting_kept);

    // A lighting change alone writes nothing.
    bench.pad.pad().effects[1][4] ^= 1;
    bench.pass(5);
    bench.maintain(RESTORE_FAN);
    assert_eq!(bench.writes(), []);
    assert!(bench.status().active && bench.status().lighting_kept);
    assert_eq!(
        bench.status().message,
        "The cooling pad lighting was changed outside OpenBlade and is left as it is. Apply lighting again to manage it."
    );
}

#[test]
fn changed_lighting_without_a_controlled_fan_ends_control() {
    let mut bench = controlling(&lit(Settings::default()));
    bench.pad.pad().brightness = 10;
    bench.pass(5);
    bench.maintain(RESTORE_FAN);
    assert!(!bench.status().active);
    assert_eq!(bench.writes(), []);
}

#[test]
fn failed_comparison_reads_reopen_the_pad_and_apply_again() {
    let mut bench = controlling(&fixed(1500));
    let opened = bench.pad.pad().opened;
    bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
    bench.pass(5);
    bench.maintain(RESTORE);
    // The timed-out exchange retired the session; the next check reopens it.
    assert!(bench.status().active);
    assert_eq!(bench.writes(), []);
    bench.pass(5);
    bench.maintain(RESTORE);
    assert_eq!(bench.pad.pad().opened, opened + 1);
    assert_eq!(bench.writes(), [FAN]);
    assert_eq!(
        bench.status().message,
        "The cooling pad connection was reopened and its settings were applied again."
    );
    // Under "Notify me" the same ends control.
    bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
    bench.pass(5);
    bench.maintain(NOTIFY);
    bench.pass(5);
    bench.maintain(NOTIFY);
    assert!(!bench.status().active);
    assert_eq!(
        bench.status().message,
        "The connection to the cooling pad was lost. OpenBlade stopped controlling it; apply settings again to continue."
    );
    assert_eq!(bench.writes(), []);
    assert_eq!(bench.apply(&fixed(1500)).outcome, Outcome::Applied);
}

#[test]
fn a_connection_that_keeps_failing_stops_control() {
    let mut bench = controlling(&fixed(1500));
    for reopen in 0..4 {
        bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
        bench.pass(5);
        bench.maintain(RESTORE);
        bench.pass(5);
        bench.maintain(RESTORE);
        assert_eq!(bench.status().active, reopen < 3, "{reopen}");
    }
    assert_eq!(bench.writes(), [FAN; 3]);
    assert_eq!(
        bench.status().message,
        "The connection to the cooling pad keeps failing. OpenBlade stopped controlling it."
    );
}

#[test]
fn a_pad_that_cannot_be_reopened_stops_control_after_three_tries() {
    let mut bench = controlling(&fixed(1500));
    bench.pad.pad().fail(FAN_READ, 0, Trouble::GetLost);
    bench.pass(5);
    bench.maintain(RESTORE);
    bench.pad.pad().unavailable = true;
    let mut ticks = 0;
    while bench.status().active {
        bench.pass(5);
        bench.maintain(RESTORE);
        ticks += 1;
        assert!(ticks < 5);
    }
    assert_eq!(bench.writes(), []);
    assert!(bench.status().message.contains("could not be reopened"));
}

#[test]
fn a_pad_on_another_port_is_never_written() {
    let bench = controlling(&fixed(1500));
    bench.pad.pad().identity = "F".repeat(64);
    let mut bench = bench.crash();
    bench.tick(0);
    assert_eq!(bench.status().message, DIFFERENT_PAD);
    assert_eq!(bench.release(true).outcome, Outcome::Blocked);
    assert_eq!(bench.apply(&fixed(2000)).outcome, Outcome::Blocked);
    assert_eq!(bench.writes(), []);
    assert!(bench.disk.ownership().is_some());
}

#[test]
fn keyboard_frames_follow_the_newest_sequence_and_end_with_the_original_lighting() {
    let mirror = Settings {
        lighting_mode: LightingMode::KeyboardMirror,
        ..Settings::default()
    };
    let mut bench = ready();
    let original = bench.pad.pad().configuration();
    assert_eq!(bench.apply(&mirror).outcome, Outcome::Applied);
    assert_eq!(bench.writes(), [MODE, EFFECT, BRIGHTNESS]);
    bench.maintain(RESTORE);
    assert_eq!(bench.writes(), []);
    bench.world.state().frame = Some((1, [1, 2, 3]));
    bench.maintain(RESTORE);
    bench.maintain(RESTORE);
    assert_eq!(bench.writes(), [FRAME]);
    assert_eq!(bench.pad.pad().frame.unwrap()[..3], [1, 2, 3]);
    bench.world.state().frame = Some((2, [4, 5, 6]));
    bench.maintain(RESTORE);
    assert_eq!(bench.writes(), [FRAME]);
    assert_eq!(bench.release(true).outcome, Outcome::Applied);
    assert_eq!(bench.pad.pad().configuration(), original);

    // A restart finds its own custom frame and may replace it.
    bench.apply(&mirror);
    let mut bench = bench.crash();
    bench.writes();
    bench.tick(0);
    assert!(bench.status().active);
    assert_eq!(bench.release(true).outcome, Outcome::Applied);
    assert_eq!(bench.pad.pad().configuration(), original);
}

#[test]
fn a_frame_that_is_lost_pauses_writes() {
    let mirror = Settings {
        lighting_mode: LightingMode::KeyboardMirror,
        ..Settings::default()
    };
    let mut bench = controlling(&mirror);
    bench.world.state().frame = Some((1, [1, 2, 3]));
    bench.pad.pad().fail(FRAME, 0, Trouble::SetLost);
    bench.maintain(RESTORE);
    assert!(bench.status().writes_paused);
    assert_eq!(bench.writes(), [FRAME]);
    bench.tick(10);
    assert_eq!(bench.writes(), []);
}

#[test]
fn an_interrupted_restoration_waits_for_a_read() {
    let mut bench = controlling(&lit(fixed(1500)));
    bench.pad.pad().fail(BRIGHTNESS, 0, Trouble::SetLost);
    assert_eq!(bench.release(true).outcome, Outcome::Failed);
    assert!(bench.status().writes_paused);
    assert!(bench.disk.ownership().is_some());
    bench.writes();
    assert_eq!(bench.release(true).outcome, Outcome::Blocked);
    assert_eq!(bench.writes(), []);
    bench.read();
    let original = Handle::default().pad().configuration();
    assert_eq!(bench.release(true).outcome, Outcome::Applied);
    let restored = bench.pad.pad().configuration();
    assert_eq!((restored.2, restored.3), (original.2, original.3));
}

#[test]
fn unreadable_storage_is_reported_and_blocks_control() {
    let disk = Disk::default();
    disk.state().refuse_reads = Some("settings");
    let mut bench = Bench::over(Handle::default(), disk);
    bench.sign_in(USER);
    let status = bench.status();
    assert!(status.writes_paused && status.recovery_required);
    assert_eq!(
        status.message,
        "Cooling pad settings could not be loaded: the disk is unavailable"
    );
    assert_eq!(bench.apply(&fixed(1500)).outcome, Outcome::Blocked);
    assert_eq!(bench.read().outcome, Outcome::Blocked);
    assert_eq!(bench.pad.pad().commands, 0);
    // The next activation loads it again.
    bench.disk.state().refuse_reads = None;
    bench.sign_in(USER);
    assert_eq!(bench.apply(&fixed(1500)).outcome, Outcome::Applied);
}

#[test]
fn messages_stay_within_the_status_contract() {
    assert_eq!(bounded(&"x".repeat(5000)).len(), 2048);
    // Two UTF-16 units each.
    assert_eq!(bounded(&"\u{1F300}".repeat(2000)).chars().count(), 1024);
}
