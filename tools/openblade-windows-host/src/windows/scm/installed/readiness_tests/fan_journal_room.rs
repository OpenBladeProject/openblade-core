//! The journal space held manual fans keep for their return
//! (`thermal_storage::RETURN_RESERVE`), and what the curve loop does once its
//! next step has none (`curve_loop::Runtime::hand_back_curve`). Held fans keep
//! the journal from rolling, so these cases run near the end of a segment. The
//! reserve is written as a number here, so changing the constant fails a case
//! rather than moving with it.
use super::*;
use crate::installed::readiness::thermal_mutation::{
    FAN_CURVE_CHANGED, FAN_CURVE_HANDED_BACK, FAN_CURVE_HANDING_BACK, FAN_CURVE_NOT_HANDED_BACK,
    FAN_CURVE_REFUSED, FAN_CURVE_UNCONFIRMED,
};
use crate::thermal_history::SEGMENT;
use journal_space::{at_power_read, left, reservation, rolled, settled_rows, stopped_return, used};

const JOURNAL: &str = "thermal-mutation.journal";
/// The space only a return and Stop may use, 64 KiB.
const RESERVE: usize = 65_536;
/// More room than any case here uses.
const PLENTY: usize = 400_000;
const KEPT_FOR_RETURN: &str = "Nothing was sent to the laptop, because the space left in OpenBlade's change record is kept for returning the fans to Automatic. Set the fans to Automatic, then try again.";
const THERMAL_READ: &str = "Thermal settings read";

/// Where a case's curve is saved.
#[derive(Clone, Copy)]
enum Saved {
    Override,
    /// `Override` with ten points for each fan, the widest rows.
    Wide,
    /// In the plugged-in profile, under a Game rule of 4,500 RPM.
    Profile,
    /// `Profile` with these fan settings in the battery profile.
    Battery(u8, u16),
}
impl Saved {
    fn by_request(self) -> bool {
        matches!(self, Self::Override | Self::Wide)
    }
}
/// `curve` with eight more points for each fan below the first.
fn wide_curve() -> Value {
    let mut settings = curve();
    for fan in ["cpu", "gpu"] {
        let points = settings["manualCurve"][fan].as_array_mut().unwrap();
        points.splice(
            0..0,
            (20..28).map(|at| json!({"temperatureCelsius":at,"speedRpm":2000})),
        );
    }
    settings
}
fn files(saved: Saved) -> MemoryFiles {
    if saved.by_request() {
        let files = MemoryFiles::default();
        files.profiles(1);
        return files;
    }
    let files = files_with_game(json!({"pluggedIn":{"fans":1,"fanControl":fixed(4500)}}));
    let mut document = files.document("profiles.json");
    document["profiles"]["pluggedIn"]["fans"] = json!(2);
    document["profiles"]["pluggedIn"]["fanControl"] = curve();
    if let Saved::Battery(mode, rpm) = saved {
        document["profiles"]["battery"]["fans"] = json!(mode);
        document["profiles"]["battery"]["fanControl"] = battery_fans(mode, rpm);
    }
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}
fn battery_fans(mode: u8, rpm: u16) -> Value {
    let mut settings = fixed(rpm);
    settings["mode"] = json!(mode);
    settings
}
/// A Balanced rig on AC whose journal starts with `filled` settled bytes and
/// can roll once, with the loop and Stop's cleanup admission wired.
async fn started(saved: Saved, filled: usize) -> (Rig, Script) {
    let files = files(saved);
    files.roll_settled.store(true, Ordering::Release);
    let rows = settled_rows(filled);
    files.bytes.lock().unwrap().insert(JOURNAL.into(), rows);
    let rig = rig_at(files, 0);
    let script = Script::default();
    rig.runtime.run_fan_curve(Box::new(script.clone()));
    report(&rig, 1, Some(r"C:\Tools\Other.exe")).await;
    wired(&rig).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
    (rig, script)
}
/// `entered` with `left` bytes left in the journal after the curve's entry.
async fn entered_with(left: usize) -> (Rig, Script) {
    entered_by(Saved::Override, left).await
}
async fn entered_by(saved: Saved, left: usize) -> (Rig, Script) {
    async fn over(saved: Saved, filled: usize) -> (Rig, Script) {
        let (rig, script) = started(saved, filled).await;
        // A profile's curve is entered by the first report.
        if saved.by_request() {
            let settings = match saved {
                Saved::Wide => wide_curve(),
                _ => curve(),
            };
            let reply = rig.request(fan_override(101, Some(2), settings)).await;
            assert!(confirmed(&reply), "{reply}");
        }
        assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some([54; 2])));
        observe(&rig, 1).await;
        (rig, script)
    }
    let (measured, _) = over(saved, 4096).await;
    let entry = used(&measured) - 4096;
    measured.stop().await;
    let (rig, script) = over(saved, SEGMENT - left - entry).await;
    assert_eq!(SEGMENT - used(&rig), left);
    assert!(!rolled(&rig) && fans(&rig) == [1; 2]);
    (rig, script)
}
/// The fans follow the curve at 45 C, with room left for no further step.
async fn full() -> (Rig, Script) {
    full_by(Saved::Override).await
}
/// The first step repeats the entry's rows, which are wider than a step's own
/// for a long curve, so the space it needs may still fit a second step. The
/// steps here are as many as leave no room, by what each wrote and reserved.
async fn full_by(saved: Saved) -> (Rig, Script) {
    const MOST: usize = 4;
    let turn = |at: usize| Some(if at.is_multiple_of(2) { 45 } else { 55 });
    let (measured, script) = entered_by(saved, PLENTY).await;
    let mut took = Vec::new();
    for at in 0..=MOST {
        let before = left(&measured);
        step(&measured, &script, turn(at), turn(at)).await;
        assert!(left(&measured) < before);
        took.push((before - left(&measured), reservation(&measured)));
        // The next step has its own time to wait for.
        skip(60).await;
    }
    measured.stop().await;
    let wrote = |steps: usize| took[..steps].iter().map(|took| took.0).sum::<usize>();
    // Two steps' rows differ by a few digits.
    let (steps, room) = (1..=MOST)
        .map(|steps| {
            let fits = (0..steps).map(|at| wrote(at) + took[at].1).max();
            (steps, fits.unwrap())
        })
        .find(|(steps, room)| room - wrote(*steps) + 256 < took[*steps].1)
        .unwrap();
    let (rig, script) = entered_by(saved, room).await;
    for at in 0..steps {
        let turn = turn(steps - 1 - at);
        step(&rig, &script, turn, turn).await;
        skip(60).await;
    }
    assert_eq!(last_pair(&rig), Some(COOL));
    assert!(left(&rig) >= RESERVE && !rolled(&rig));
    (rig, script)
}
/// The targets at 45 C.
const COOL: [u8; 2] = [29, 26];
/// What the first step after an entry reserves.
async fn step_needs(saved: Saved) -> usize {
    let (rig, script) = entered_by(saved, PLENTY).await;
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!(last_pair(&rig), Some(COOL));
    let needed = reservation(&rig);
    rig.stop().await;
    needed
}
fn confirmed(reply: &Value) -> bool {
    reply["result"]["status"] == 1
}
fn fans(rig: &Rig) -> [u8; 2] {
    rig.port.state.lock().unwrap().fans
}
/// Every report sent to the laptop, reads included.
fn exchanges(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().sent.len()
}
async fn text(rig: &Rig) -> String {
    message(rig).await.as_str().unwrap().to_owned()
}
fn automatic_request(n: u32) -> Value {
    fan_override(n, None, Value::Null)
}
async fn automatic(rig: &Rig, n: u32) -> Value {
    rig.request(automatic_request(n)).await
}
async fn limit(rig: &Rig, n: u32, percent: u8) -> Value {
    let value = json!({"chargeLimitPercent":percent});
    rig.request(battery_request(n, "setBatteryPolicy", value))
        .await
}
async fn full_charge(rig: &Rig, n: u32, on: bool) -> Value {
    let request = battery_request(n, "setFullChargeOverride", json!(on));
    rig.request(request).await
}
/// Asserts that `reply` refused a change for the return's space, and that the
/// journal stays `rows` bytes with no setter after `sent`.
fn assert_kept(rig: &Rig, reply: &Value, (rows, sent): (usize, usize)) {
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(KEPT_FOR_RETURN), "{message}");
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!((used(rig), writes(rig)), (rows, sent), "{message}");
    assert!(!rolled(rig) && !rig.storage.pending() && fans(rig) == [1; 2]);
}
/// Three more runs of the loop at 99 C exchange nothing with the laptop.
async fn assert_idle(rig: &Rig, script: &Script) {
    let (exchanged, rows) = (exchanges(rig), used(rig));
    for _ in 0..3 {
        step(rig, script, Some(99), Some(80)).await;
    }
    assert_eq!((exchanges(rig), used(rig)), (exchanged, rows));
}

/// The fans run 2,800 RPM when the CPU reaches 96 C and the journal has no
/// room for the step to 5,400 RPM. They used to stay there while the status
/// said that thermal settings were read. The loop returns them to Automatic
/// in the same run, once, and says so; the saved curve is kept, and choosing
/// it again starts it over in a new segment.
#[tokio::test]
async fn a_hot_laptop_without_room_for_a_step_gets_automatic_fans() {
    let (rig, script) = full().await;
    let written = writes(&rig);
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!(fans(&rig), [0; 2]);
    // The return's one state pair, under the selector the fans ran.
    assert_eq!(writes(&rig), written + 2);
    assert_eq!(device(&rig), ([0; 2], [0; 2]));
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending() && !rolled(&rig));
    assert_eq!(saved_fan_control(&rig), curve());
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    assert!(!said.contains(THERMAL_READ), "{said}");
    assert_idle(&rig, &script).await;
    observe(&rig, 2).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    assert!(!said.contains(THERMAL_READ), "{said}");
    assert_idle(&rig, &script).await;
    // Only the curve's own user is told.
    let others = {
        let source = rig.source.lock().await;
        let active = source.publications().unwrap().borrow().active.clone();
        serde_json::to_value(active.redact_private()).unwrap()["message"].to_string()
    };
    assert!(!others.contains("fan curve"), "{others}");

    let again = rig.request(fan_override(102, Some(2), curve())).await;
    assert!(confirmed(&again) && rolled(&rig), "{again}");
    observe(&rig, 3).await;
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!(last_pair(&rig), Some(COOL));
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
}

/// The same with the widest rows, of a curve with ten points for each fan.
#[tokio::test]
async fn a_long_curve_without_room_for_a_step_gets_automatic_fans() {
    let (rig, script) = full_by(Saved::Wide).await;
    let written = writes(&rig);
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!((fans(&rig), writes(&rig)), ([0; 2], written + 2));
    assert_handed_back(&rig, &script).await;
    rig.stop().await;
}

/// A step is written while 64 KiB stay left after all it reserves, and is
/// refused, and the fans handed back, one byte short of that.
#[tokio::test]
async fn a_step_leaves_the_return_64_kib() {
    let needed = step_needs(Saved::Override).await;
    let (fits, script) = entered_with(needed).await;
    let held = serde_json::to_vec(fan_rows(&fits).last().unwrap()).unwrap();
    step(&fits, &script, Some(45), Some(45)).await;
    assert_eq!((last_pair(&fits), fans(&fits)), (Some(COOL), [1; 2]));
    // Its rows and Stop's, of which it wrote six; the rest is the reserve.
    let wrote = needed - left(&fits);
    let row = wrote / 6;
    assert!(needed - RESERVE >= 18 * row, "{needed} {row}");
    assert!(
        needed - RESERVE < 18 * row + 6 * held.len(),
        "{needed} {row}"
    );
    fits.stop().await;

    let (short, script) = entered_with(needed - 1).await;
    step(&short, &script, Some(45), Some(45)).await;
    assert_eq!((last_pair(&short), fans(&short)), (Some([54; 2]), [0; 2]));
    let said = text(&short).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    short.stop().await;
}

/// The fans follow the curve while the journal has no room for the 4,500 RPM a
/// Game rule asks for, so the loop is to hand them back at its next run.
async fn returning() -> (Rig, Script) {
    let (rig, script) = full_by(Saved::Profile).await;
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    (rig, script)
}
/// `returning` beside a live temporary full charge. The curve is still at its
/// entry's maximum.
async fn returning_beside_a_charge() -> (Rig, Script) {
    let (measured, _) = entered_by(Saved::Profile, PLENTY).await;
    let on = full_charge(&measured, 900, true).await;
    assert!(confirmed(&on), "{on}");
    let needed = reservation(&measured);
    measured.stop().await;
    let (rig, script) = entered_by(Saved::Profile, needed).await;
    let on = full_charge(&rig, 900, true).await;
    assert!(confirmed(&on), "{on}");
    report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some([54; 2])));
    (rig, script)
}
/// One run whose hand-back a controller stops, before its first setter with
/// `rows` or before any row. The bytes it left in the journal.
async fn refused(rig: &Rig, script: &Script, rows: bool) -> usize {
    let before = (used(rig), writes(rig));
    let exchanged = exchanges(rig);
    if rows {
        at_power_read(rig, 2, |custody| {
            custody.controller.store(true, Ordering::Release);
        });
    } else {
        rig.custody.controller.store(true, Ordering::Release);
    }
    step(rig, script, Some(96), Some(80)).await;
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().on_power = None;
    assert_eq!((fans(rig), writes(rig)), ([1; 2], before.1));
    assert!(
        !rows || exchanges(rig) > exchanged,
        "the hand-back was not tried"
    );
    assert!(rig.storage.outstanding_fan() && !rig.storage.pending());
    used(rig) - before.0
}
/// What the loop still waits for its next attempt, rounded up to seconds.
fn wait(rig: &Rig) -> u64 {
    let wait = rig.runtime.hand_back_wait().unwrap();
    wait.as_millis().div_ceil(1000) as u64
}
async fn assert_handed_back(rig: &Rig, script: &Script) {
    assert_eq!(fans(rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
    let said = text(rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    skip(60).await;
    assert_idle(rig, script).await;
}

/// A hand-back refused before its first setter is tried again, here in the
/// step's own run and once more after a second. The status says that the fans
/// are not back until they are.
#[tokio::test]
async fn a_hand_back_refused_twice_is_tried_again() {
    let (rig, script) = full().await;
    let written = writes(&rig);
    // The step reads the adapter before its row is refused; the first
    // reading after that is the hand-back's.
    let (probe, probed) = full().await;
    let reads = probe.port.state.lock().unwrap().power_reads;
    at_power_read(&probe, 2, |custody| {
        custody.controller.store(true, Ordering::Release);
    });
    step(&probe, &probed, Some(96), Some(80)).await;
    let used_reads = probe.port.state.lock().unwrap().power_reads - reads;
    assert!(used_reads >= 2, "{used_reads}");
    probe.custody.controller.store(false, Ordering::Release);

    at_power_read(&rig, used_reads, |custody| {
        custody.controller.store(true, Ordering::Release);
    });
    step(&rig, &script, Some(96), Some(80)).await;
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().on_power = None;
    assert_eq!((fans(&rig), writes(&rig)), ([1; 2], written));
    assert!(rig.storage.outstanding_fan() && !rig.storage.pending());
    observe(&rig, 2).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{said}");
    assert!(!said.contains(THERMAL_READ), "{said}");

    skip(1).await;
    assert!(refused(&rig, &script, true).await > 0);
    observe(&rig, 3).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{said}");
    skip(2).await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!(writes(&rig), written + 2);
    assert_handed_back(&rig, &script).await;
    let again = rig.request(fan_override(103, Some(2), curve())).await;
    assert!(confirmed(&again) && fans(&rig) == [1; 2], "{again}");
    rig.stop().await;
    probe.stop().await;
}

/// Attempts refused before any row cost no space, so they go on, first after
/// 1, 2, 5 and 10 s and then every 30 s. A run before that asks the laptop
/// nothing.
#[tokio::test]
async fn a_hand_back_refused_before_its_rows_is_tried_every_30_seconds() {
    let (rig, script) = returning().await;
    for seconds in [1, 2, 5, 10, 30, 30, 30, 30] {
        assert_eq!(refused(&rig, &script, false).await, 0);
        assert_eq!(wait(&rig), seconds);
        if seconds > 2 {
            skip(seconds - 2).await;
            assert_idle(&rig, &script).await;
            assert!(wait(&rig) > 0);
            skip(2).await;
        } else {
            skip(seconds).await;
        }
    }
    observe(&rig, 3).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{said}");
    step(&rig, &script, Some(96), Some(80)).await;
    assert_handed_back(&rig, &script).await;
    rig.stop().await;
}

/// Attempts that leave rows end while half of the 64 KiB is left. The status
/// then says that the fans keep a fixed speed and what to do. A request, an
/// unplug, with a live charge to end too, and Stop still return them.
#[tokio::test]
async fn refused_hand_backs_leave_the_user_s_own_return_its_space() {
    for (end, charging) in [
        ("a request", false),
        ("an unplug", false),
        ("an unplug", true),
        ("Stop", false),
    ] {
        let (rig, script) = if charging {
            returning_beside_a_charge().await
        } else {
            returning().await
        };
        let mut tried = 0;
        loop {
            assert!(refused(&rig, &script, true).await > 0, "{end}: {tried}");
            tried += 1;
            observe(&rig, 10 + tried).await;
            let said = text(&rig).await;
            if said.starts_with(FAN_CURVE_NOT_HANDED_BACK) {
                break;
            }
            assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{end}: {said}");
            assert!(tried < 60, "{end}: the attempts never ended");
            skip(30).await;
        }
        assert!(tried > 5, "{end}: {tried}");
        // The charge's reserved cancel is kept beside the half.
        let charge = rig.storage.temporary_capacity_for_tests().0;
        assert_eq!(charge > 0, charging, "{end}");
        assert!(
            left(&rig) >= RESERVE / 2 + charge,
            "{end}: {} {charge}",
            left(&rig)
        );
        skip(60).await;
        assert_idle(&rig, &script).await;
        match end {
            "a request" => {
                let back = rig.request(fan_override(902, Some(0), Value::Null)).await;
                assert!(confirmed(&back), "{back}");
                let said = text(&rig).await;
                assert!(!said.contains("fan curve stopped"), "{said}");
            }
            "an unplug" => {
                unplug(&rig);
                rig.process_power_source().await.unwrap();
                tick(&rig).await;
            }
            _ => rig.stop().await,
        }
        assert_eq!(fans(&rig), [0; 2], "{end}");
        assert!(!rig.storage.outstanding_fan() && !rolled(&rig), "{end}");
        assert_eq!(rig.storage.temporary_capacity_for_tests().0, 0, "{end}");
        rig.stop().await;
    }
}

/// Entering the game again finds no room either and moves no attempt. The
/// space is judged again before each one: here the user's own refused returns
/// used up the attempts' half of it.
#[tokio::test]
async fn a_user_s_refused_returns_end_the_attempts() {
    let (rig, script) = returning().await;
    for seconds in [1, 2, 5, 10, 30] {
        assert!(refused(&rig, &script, true).await > 0);
        assert_eq!(wait(&rig), seconds);
        if seconds < 30 {
            skip(seconds).await;
        }
    }
    observe(&rig, 3).await;
    let before = (used(&rig), writes(&rig));
    report(&rig, 4, Some(r"C:\Tools\Other.exe")).await;
    report(&rig, 5, Some(r"C:\Games\Game.exe")).await;
    assert_eq!((used(&rig), writes(&rig)), before);
    assert!(wait(&rig) > 20);
    let mut n = 910;
    while left(&rig) >= RESERVE / 2 {
        let before = left(&rig);
        at_power_read(&rig, 2, |custody| {
            custody.controller.store(true, Ordering::Release);
        });
        let back = rig.request(fan_override(n, Some(0), Value::Null)).await;
        rig.custody.controller.store(false, Ordering::Release);
        rig.port.state.lock().unwrap().on_power = None;
        assert!(!confirmed(&back) && left(&rig) < before, "{back}");
        observe(&rig, u8::try_from(n - 890).unwrap()).await;
        n += 1;
    }
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{said}");
    skip(60).await;
    assert_idle(&rig, &script).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_NOT_HANDED_BACK), "{said}");
    let back = rig.request(fan_override(n, Some(0), Value::Null)).await;
    assert!(confirmed(&back) && fans(&rig) == [0; 2], "{back}");
    rig.stop().await;
}

/// A hand-back whose first setter was not acknowledged is not sent again,
/// neither by the loop nor for a request, and the status says that the fans
/// may keep their speed. So is one that was refused before.
#[tokio::test]
async fn an_unconfirmed_hand_back_is_not_replayed() {
    for refused_before in [false, true] {
        let (rig, script) = returning().await;
        if refused_before {
            assert!(refused(&rig, &script, true).await > 0);
            skip(1).await;
        }
        let written = writes(&rig);
        rig.port.state.lock().unwrap().fail_write = Some(written + 1);
        step(&rig, &script, Some(96), Some(80)).await;
        assert_eq!(writes(&rig), written + 1);
        assert!(rig.storage.pending());
        let said = text(&rig).await;
        assert!(said.starts_with(FAN_CURVE_UNCONFIRMED), "{said}");
        assert!(!said.contains(THERMAL_READ), "{said}");
        skip(60).await;
        assert_idle(&rig, &script).await;
        let back = automatic(&rig, 102).await;
        assert!(!confirmed(&back), "{back}");
        assert_eq!(writes(&rig), written + 1);
    }
}

/// The attempts are for one owner. The user returned its fans and chose the
/// curve again in between, so the loop steps the new one.
#[tokio::test]
async fn a_new_owner_ends_the_attempts() {
    let (rig, script) = returning().await;
    assert!(refused(&rig, &script, true).await > 0);
    let back = rig.request(fan_override(102, Some(0), Value::Null)).await;
    assert!(confirmed(&back), "{back}");
    observe(&rig, 3).await;
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    let again = rig.request(fan_override(103, Some(2), curve())).await;
    assert!(confirmed(&again) && rolled(&rig), "{again}");
    observe(&rig, 4).await;
    skip(60).await;
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    rig.stop().await;
}

/// Stop ends the attempts and returns the fans itself.
#[tokio::test]
async fn stop_ends_the_attempts() {
    let (rig, script) = returning().await;
    assert!(refused(&rig, &script, true).await > 0);
    skip(60).await;
    rig.runtime.stop_fan_curve();
    assert_idle(&rig, &script).await;
    assert_eq!(fans(&rig), [1; 2]);
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
}

/// While another controller is present, or the laptop sleeps, the loop tries
/// nothing. It goes on once the curve would be admitted again.
#[tokio::test]
async fn the_attempts_wait_while_the_curve_is_not_admitted() {
    for asleep in [false, true] {
        let (rig, script) = returning().await;
        assert!(refused(&rig, &script, true).await > 0);
        if asleep {
            suspend(&rig);
        } else {
            rig.custody.controller.store(true, Ordering::Release);
            observe(&rig, 3).await;
        }
        skip(60).await;
        assert_idle(&rig, &script).await;
        assert_eq!(fans(&rig), [1; 2], "{asleep}");
        if !asleep {
            // The status is the controller's then and promises no attempt.
            let said = text(&rig).await;
            assert!(!said.contains("try again"), "{said}");
        }
        if asleep {
            resume(&rig);
            tick(&rig).await;
        } else {
            rig.custody.controller.store(false, Ordering::Release);
        }
        observe(&rig, 4).await;
        // A run that met the controller at its own admission was an attempt.
        skip(30).await;
        step(&rig, &script, Some(96), Some(80)).await;
        assert_handed_back(&rig, &script).await;
        rig.stop().await;
    }
}

/// A hand-back that stopped after its first setter was acknowledged. A look
/// reads what became of it: the fans are Automatic, and the status then says
/// that. Nothing is sent again.
#[tokio::test]
async fn an_interrupted_hand_back_is_settled_by_a_look() {
    let (rig, script) = full().await;
    let written = writes(&rig);
    let ac = {
        let mut s = rig.port.state.lock().unwrap();
        s.shared_flag = true;
        s.change_power_past_write = Some((s.writes + 1, 0));
        s.actual
    };
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!(writes(&rig), written + 1);
    assert!(rig.storage.pending());
    {
        let mut s = rig.port.state.lock().unwrap();
        (s.change_power_past_write, s.actual) = (None, ac);
    }
    let settle = rig.source.lock().await.settle_fans().unwrap();
    rig.held(HeldClock::Keep, settle).await.unwrap();
    assert!(!rig.storage.pending() && !rig.storage.outstanding_fan());
    observe(&rig, 2).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    assert_idle(&rig, &script).await;
    assert_eq!((writes(&rig), fans(&rig)), (written + 1, [0; 2]));
    rig.stop().await;
}

/// Every change a client can make over held fans: a request, the operation it
/// is, and whether the journal must already hold a live temporary charge.
fn changes() -> Vec<(&'static str, Value, bool)> {
    let battery = |operation, value| battery_request(901, operation, value);
    vec![
        (
            "a fixed speed",
            fan_override(901, Some(1), fixed(3000)),
            false,
        ),
        ("maximum", fan_request(901, Some(3), 3700), false),
        (
            "the curve again",
            fan_override(901, Some(2), curve()),
            false,
        ),
        (
            "a charge limit",
            battery("setBatteryPolicy", json!({"chargeLimitPercent":70})),
            false,
        ),
        (
            "battery protection off",
            battery("setBatteryProtection", json!(false)),
            false,
        ),
        (
            "full charge",
            battery("setFullChargeOverride", json!(true)),
            false,
        ),
        (
            "full charge off",
            battery("setFullChargeOverride", json!(false)),
            true,
        ),
    ]
}

/// Every change over held fans is accepted with room for all it reserves,
/// 64 KiB for the return included, and refused without any row, setter or
/// saved change once it would use those 64 KiB. The fans then still return to
/// Automatic, by request, at an unplug and at Stop.
#[tokio::test]
async fn every_change_over_held_fans_leaves_room_for_their_return() {
    for (at, (name, request, charging)) in changes().into_iter().enumerate() {
        let begin = async |left: usize| {
            let (rig, script) = entered_with(left).await;
            if charging {
                let on = full_charge(&rig, 900, true).await;
                assert!(confirmed(&on), "{name}: {on}");
            }
            (rig, script)
        };
        let (measured, _) = begin(PLENTY).await;
        let before = PLENTY - left(&measured);
        let reply = measured.request(request.clone()).await;
        assert!(confirmed(&reply), "{name}: {reply}");
        let needed = before + reservation(&measured);
        measured.stop().await;
        assert!(needed > RESERVE, "{name}");

        // Fan requests are asked with a margin, so that none is stored and
        // then refused.
        let (fits, _) = begin(needed + 16_384).await;
        let reply = fits.request(request.clone()).await;
        assert!(
            confirmed(&reply) && left(&fits) >= RESERVE,
            "{name}: {reply}"
        );
        fits.stop().await;
        assert_eq!(fans(&fits), [0; 2], "{name}");

        // Every refused change leaves the same journal, but a charge owes a
        // cancel at the unplug too.
        let ends: &[&str] = if at == 0 || charging {
            &["a request", "an unplug", "Stop"]
        } else {
            &["a request"]
        };
        for end in ends.iter().copied() {
            let (short, _) = begin(needed - 1).await;
            let saved = saved_fan_control(&short);
            let at = (used(&short), writes(&short));
            for _ in 0..2 {
                let reply = short.request(request.clone()).await;
                assert_kept(&short, &reply, at);
            }
            assert_eq!(saved_fan_control(&short), saved, "{name}");
            match end {
                "a request" => {
                    let back = automatic(&short, 902).await;
                    assert!(confirmed(&back), "{name}: {back}");
                }
                "an unplug" => {
                    unplug(&short);
                    short.process_power_source().await.unwrap();
                    tick(&short).await;
                }
                _ => short.stop().await,
            }
            assert_eq!(fans(&short), [0; 2], "{name}, {end}");
            assert!(!short.storage.outstanding_fan(), "{name}, {end}");
            assert!(!rolled(&short) && !short.storage.pending(), "{name}, {end}");
        }
    }
}

/// Charge-limit changes fill the journal beside the held curve until one is
/// refused. Automatic used to be refused after the first of them near the end,
/// and cleared the saved curve all the same.
#[tokio::test]
async fn automatic_works_after_charge_limit_changes_filled_the_journal() {
    let (rig, script) = entered_with(step_needs(Saved::Override).await + 20_000).await;
    let mut accepted = 0;
    loop {
        let at = (used(&rig), writes(&rig));
        let percent = if accepted % 2 == 0 { 55 } else { 60 };
        let reply = limit(&rig, 900 + accepted, percent).await;
        if !confirmed(&reply) {
            assert_kept(&rig, &reply, at);
            break;
        }
        accepted += 1;
        assert!(accepted < 40, "no change was refused");
    }
    assert!(accepted > 1, "{accepted}");
    let back = automatic(&rig, 102).await;
    assert!(confirmed(&back), "{back}");
    assert_eq!(fans(&rig), [0; 2]);
    assert_eq!(saved_fan_control(&rig), Value::Null);
    // The refused change is accepted now.
    let reply = limit(&rig, 990, 70).await;
    assert!(confirmed(&reply), "{reply}");
    drop(script);
    rig.stop().await;
}

/// Returns refused for another reason leave two rows each and in the end use
/// up the space kept for one. Automatic is then refused before it is saved, so
/// a request that sends nothing changes no saved setting either. Stop's rows
/// are never used, so Stop hands the fans back.
#[tokio::test]
async fn automatic_without_room_is_not_saved() {
    let (rig, script) = full().await;
    let written = writes(&rig);
    let mut n = 102;
    while stopped_return(&rig, automatic_request(n)).await {
        n += 1;
        assert!(n < 400, "the reserve was not used up");
    }
    // Each of those cleared the saved override; this one would save another.
    assert_eq!(saved_fan_control(&rig), Value::Null);
    let mut settings = curve();
    settings["mode"] = json!(0);
    let rows = used(&rig);
    let refused = rig.request(fan_override(401, Some(0), settings)).await;
    assert_eq!(saved_fan_control(&rig), Value::Null, "{refused}");
    assert_eq!((used(&rig), writes(&rig)), (rows, written), "{refused}");
    assert_eq!(refused["result"]["status"], 2, "{refused}");
    assert_eq!(
        refused["result"]["message"],
        "The saved fan setting was not changed. The fans keep their speed, because OpenBlade's change record has no space left for returning them to Automatic. Restart the laptop to return them."
    );
    assert!(left(&rig) < RESERVE && !rolled(&rig) && fans(&rig) == [1; 2]);
    drop(script);
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
}

/// Returns stopped before their first setter have used up the 64 KiB beside a
/// live temporary charge. The cancel an unplug owes still has the space its
/// enable reserved, and the fans return with it.
#[tokio::test]
async fn an_unplug_ends_the_charge_once_the_return_s_space_is_used_up() {
    let (rig, _) = entered_with(RESERVE + 60_000).await;
    let on = full_charge(&rig, 900, true).await;
    assert!(confirmed(&on), "{on}");
    let mut n = 102;
    while left(&rig) >= RESERVE {
        assert!(stopped_return(&rig, automatic_request(n)).await);
        n += 1;
        assert!(n < 400);
    }
    unplug(&rig);
    let sent = writes(&rig);
    rig.process_power_source().await.unwrap();
    let cancel = fan_rows(&rig).last().unwrap().clone();
    assert_eq!((writes(&rig), &cancel["progress"]), (sent + 1, &json!(72)));
    assert_eq!(fans(&rig), [1; 2]);
    tick(&rig).await;
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending() && !rolled(&rig));
    rig.stop().await;
}

/// A preset chosen while the curve holds the fans is stored without a row, and
/// HyperBoost is refused, so neither uses the return's space.
#[tokio::test]
async fn performance_changes_write_no_row_over_held_fans() {
    let (rig, _script) = full().await;
    let at = (used(&rig), writes(&rig));
    let reply = rig.set(92, value(2, 1)).await;
    assert_eq!((used(&rig), writes(&rig)), at, "{reply}");
    #[cfg(feature = "service-hyperboost-v1")]
    {
        let on = rig.request(json!({"operation":"setHyperBoost","version":crate::service_status::PROTOCOL_VERSION,"requestId":"aaaaaaaa-bbbb-cccc-eeee-000000000001","enabled":true})).await;
        assert!(!confirmed(&on), "{on}");
        assert_eq!((used(&rig), writes(&rig)), at, "{on}");
    }
    let back = automatic(&rig, 903).await;
    assert!(confirmed(&back), "{back}");
    // The return applies the preset chosen before it.
    assert_eq!(device(&rig), ([2; 2], [0; 2]));
    rig.stop().await;
}

/// A rule switches to a fixed speed the journal has no room for. No step
/// follows the curve once another setting is saved, so the fans would keep its
/// last speed whatever the temperature: the loop hands them back.
#[tokio::test]
async fn a_saved_change_without_room_hands_the_curve_back() {
    let (rig, script) = full_by(Saved::Profile).await;
    let at = (used(&rig), writes(&rig));
    let switched = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    let message = switched["result"]["message"].as_str().unwrap();
    assert!(message.contains(KEPT_FOR_RETURN), "{message}");
    assert_eq!((used(&rig), writes(&rig)), at, "{switched}");
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rolled(&rig));
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDED_BACK), "{said}");
    assert_idle(&rig, &script).await;
    let again = rig.request(fan_override(103, Some(1), fixed(4500))).await;
    assert!(confirmed(&again) && rolled(&rig), "{again}");
    observe(&rig, 2).await;
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    rig.stop().await;
}

/// The battery profile's fans in the unplug cases, and the speed they run.
const BATTERY_FANS: [(Saved, [u8; 2]); 2] = [
    (Saved::Battery(1, 3000), [30; 2]),
    (Saved::Battery(3, 3700), [54; 2]),
];
/// The unplug and all it starts at once.
async fn unplugged(rig: &Rig) {
    unplug(rig);
    rig.process_power_source().await.unwrap();
    tick(rig).await;
    observe(rig, 2).await;
}
/// The curve keeps the fans at `COOL` on battery, whose own setting found no
/// room, and nothing was sent for it.
async fn unplugged_without_room(saved: Saved) -> (Rig, Script) {
    let (rig, script) = full_by(saved).await;
    let at = (used(&rig), writes(&rig));
    unplugged(&rig).await;
    assert_eq!((used(&rig), writes(&rig)), at);
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_HANDING_BACK), "{said}");
    (rig, script)
}
/// The fans returned by the loop's run on battery, in the battery profile's
/// Battery Saver, and then follow that profile in a new segment.
async fn assert_battery_applies(rig: &Rig, script: &Script, speed: [u8; 2]) {
    assert_eq!(device(rig), ([3; 2], [0; 2]));
    assert!(!rig.storage.outstanding_fan() && !rolled(rig));
    tick(rig).await;
    assert_eq!((fans(rig), last_pair(rig)), ([1; 2], Some(speed)));
    assert!(rolled(rig) && rig.storage.outstanding_fan() && !rig.storage.pending());
    observe(rig, 40).await;
    let said = text(rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    skip(60).await;
    assert_idle(rig, script).await;
    let sent = writes(rig);
    tick(rig).await;
    assert_eq!((writes(rig), last_pair(rig)), (sent, Some(speed)));
}

/// The battery profile's fixed speed or Maximum finds no room over the held
/// curve, and on battery nothing else would change the fans. They go back to
/// Automatic first, for one reason: held fans keep the record from rolling.
/// Then it rolls and the battery setting applies. With room the change is
/// direct, with no Automatic fans in between.
#[tokio::test]
async fn an_unplug_without_room_still_applies_the_battery_fans() {
    for (saved, speed) in BATTERY_FANS {
        let (rig, script) = unplugged_without_room(saved).await;
        let written = writes(&rig);
        step(&rig, &script, Some(96), Some(80)).await;
        assert_eq!(writes(&rig), written + 2);
        assert_battery_applies(&rig, &script, speed).await;
        rig.stop().await;
        assert_eq!(fans(&rig), [0; 2]);

        let (rig, script) = entered_by(saved, PLENTY).await;
        let (written, pairs) = (writes(&rig), state_pairs(&rig));
        unplugged(&rig).await;
        assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(speed)));
        assert_eq!((writes(&rig), state_pairs(&rig)), (written + 2, pairs));
        assert!(!rolled(&rig));
        assert_idle(&rig, &script).await;
        rig.stop().await;
        assert_eq!(fans(&rig), [0; 2]);
    }
}

/// The same with less left than the 64 KiB, which only returns that were
/// refused bring about. The loop tries once while the user's own return still
/// fits after two rows of a refused attempt, and again while half of the
/// 64 KiB does. Below that it leaves the space to the user and says so.
#[tokio::test]
async fn an_unplug_with_part_of_the_return_s_space_used_up() {
    for (room, refuse) in [
        (50_000, false),
        (24_000, false),
        (24_000, true),
        (15_000, false),
    ] {
        let (rig, script) = full_by(Saved::Battery(1, 3000)).await;
        let mut n = 200;
        while left(&rig) >= room {
            // Until the unplug: the battery profile's fans apply on battery.
            let mut back = fan_override(n, Some(0), Value::Null);
            back["value"]["lifetime"] = json!(0);
            assert!(stopped_return(&rig, back).await);
            n += 1;
            assert!(n < 300);
        }
        unplugged(&rig).await;
        let at = (used(&rig), writes(&rig));
        if refuse {
            assert!(self::refused(&rig, &script, true).await > 0);
        } else {
            step(&rig, &script, Some(96), Some(80)).await;
        }
        if room > 20_000 && !refuse {
            assert_battery_applies(&rig, &script, [30; 2]).await;
        } else {
            assert_eq!((fans(&rig), writes(&rig)), ([1; 2], at.1));
            assert_eq!(used(&rig) > at.0, refuse);
            observe(&rig, 3).await;
            let said = text(&rig).await;
            assert!(said.starts_with(FAN_CURVE_NOT_HANDED_BACK), "{said}");
            skip(60).await;
            assert_idle(&rig, &script).await;
            let back = rig.request(fan_override(902, Some(0), Value::Null)).await;
            assert!(confirmed(&back), "{room} {refuse}: {back}");
            assert_eq!(fans(&rig), [0; 2]);
        }
        rig.stop().await;
        assert_eq!(fans(&rig), [0; 2]);
    }
}

/// On battery too a hand-back that sent nothing is made again, one that may
/// have sent is not, and Stop returns the fans itself.
#[tokio::test]
async fn a_hand_back_on_battery_is_refused_uncertain_or_stopped() {
    let saved = Saved::Battery(1, 3000);
    let (rig, script) = unplugged_without_room(saved).await;
    assert!(refused(&rig, &script, true).await > 0);
    tick(&rig).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    assert_eq!(wait(&rig), 1);
    skip(1).await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_battery_applies(&rig, &script, [30; 2]).await;
    rig.stop().await;

    let (rig, script) = unplugged_without_room(saved).await;
    let written = writes(&rig);
    rig.port.state.lock().unwrap().fail_write = Some(written + 1);
    step(&rig, &script, Some(96), Some(80)).await;
    assert!(rig.storage.pending());
    for _ in 0..3 {
        skip(60).await;
        assert_idle(&rig, &script).await;
        tick(&rig).await;
    }
    assert_eq!(writes(&rig), written + 1);
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_UNCONFIRMED), "{said}");

    let (rig, script) = unplugged_without_room(saved).await;
    assert!(refused(&rig, &script, true).await > 0);
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
}

/// External power returns before the hand-back, or between it and the battery
/// setting. The first leaves the curve held, and the loop returns its fans. The
/// second finds nothing held and enters the saved curve again.
#[tokio::test]
async fn a_replug_in_the_middle_of_a_hand_back() {
    let saved = Saved::Battery(1, 3000);
    let (rig, script) = full_by(saved).await;
    let ac = rig.port.state.lock().unwrap().actual;
    unplugged(&rig).await;
    assert!(refused(&rig, &script, true).await > 0);
    replug(&rig, ac);
    tick(&rig).await;
    observe(&rig, 3).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(COOL)));
    skip(1).await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_handed_back(&rig, &script).await;
    rig.stop().await;

    let (rig, script) = full_by(saved).await;
    unplugged(&rig).await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!(fans(&rig), [0; 2]);
    replug(&rig, ac);
    tick(&rig).await;
    observe(&rig, 3).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some([54; 2])));
    assert!(rolled(&rig));
    skip(60).await;
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!(last_pair(&rig), Some(COOL));
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
}

/// A mode chosen over held fans is stored for their return to Automatic. The
/// loop's return is one, whether the mode was chosen before it or during it.
#[tokio::test]
async fn a_mode_chosen_over_the_curve_applies_with_the_loop_s_return() {
    let custom =
        json!({"value":5,"lifetime":1,"customPerformance":{"cpu":2,"gpu":0},"gpuClockTuning":null});
    for (during, mode, selector) in [
        (false, value(2, 1), 2),
        (true, value(2, 1), 2),
        (true, custom, 4),
    ] {
        let (rig, script) = if during {
            let (rig, script) = returning().await;
            assert_eq!(refused(&rig, &script, false).await, 0);
            skip(1).await;
            (rig, script)
        } else {
            full().await
        };
        let written = writes(&rig);
        let reply = rig.set(94, mode).await;
        let said = reply["result"]["message"].as_str().unwrap();
        assert!(
            said.contains("will be applied when fans return to Automatic"),
            "{said}"
        );
        assert_eq!(writes(&rig), written);
        step(&rig, &script, Some(96), Some(80)).await;
        assert_eq!(device(&rig), ([selector; 2], [0; 2]));
        assert_handed_back(&rig, &script).await;
        rig.stop().await;
    }
}

/// A mode changed outside OpenBlade is not written over by the hand-back. Its
/// attempts read and send nothing, end as others do, and the status names the
/// reason instead of another try. The user's own Automatic still works.
#[tokio::test]
async fn a_mode_changed_outside_ends_the_attempts() {
    let (rig, script) = returning().await;
    moved(&rig, 2, 1);
    observe(&rig, 3).await;
    let at = (used(&rig), writes(&rig));
    let mut tried = 0;
    loop {
        let exchanged = exchanges(&rig);
        step(&rig, &script, Some(96), Some(80)).await;
        if exchanges(&rig) == exchanged {
            break;
        }
        tried += 1;
        assert!(tried <= 40, "the attempts never ended");
        let said = text(&rig).await;
        assert!(said.starts_with(FAN_CURVE_CHANGED), "{said}");
        assert!(!said.contains("try again"), "{said}");
        skip(30).await;
    }
    assert_eq!(tried, 40);
    assert_eq!((used(&rig), writes(&rig)), at);
    assert_eq!(device(&rig), ([2; 2], [1; 2]));
    skip(60).await;
    assert_idle(&rig, &script).await;
    observe(&rig, 4).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_CHANGED), "{said}");
    let back = rig.request(fan_override(902, Some(0), Value::Null)).await;
    assert!(confirmed(&back) && fans(&rig) == [0; 2], "{back}");
    rig.stop().await;
}

/// Fans something else returned to Automatic are not OpenBlade's any more: the
/// loop reads and sends nothing, and the status does not promise another try.
#[tokio::test]
async fn fans_changed_outside_are_left_alone() {
    let (rig, script) = returning().await;
    let selector = device(&rig).0[0];
    let written = writes(&rig);
    moved(&rig, selector, 0);
    observe(&rig, 3).await;
    skip(30).await;
    assert_idle(&rig, &script).await;
    assert_eq!(writes(&rig), written);
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_CHANGED), "{said}");
    rig.stop().await;
}

/// The user's own Automatic after a hand-back ends its message for good: a
/// later curve that is refused for another reason does not bring it back.
#[tokio::test]
async fn a_later_choice_ends_the_hand_back_s_message() {
    let (rig, script) = full_by(Saved::Profile).await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_handed_back(&rig, &script).await;
    let back = rig.request(fan_override(902, Some(0), Value::Null)).await;
    assert!(confirmed(&back), "{back}");
    // Clearing that override leaves the profile's curve, which is not entered.
    at_power_read(&rig, 2, |custody| {
        custody.controller.store(true, Ordering::Release);
    });
    let cleared = automatic(&rig, 903).await;
    assert!(!confirmed(&cleared), "{cleared}");
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().on_power = None;
    assert_eq!(fans(&rig), [0; 2]);
    observe(&rig, 5).await;
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    rig.stop().await;
}

/// After a hand-back the saved curve still applies when external power
/// returns: it is entered again in a new segment, and the loop steps it.
#[tokio::test]
async fn a_replug_enters_the_handed_back_curve_again() {
    let (rig, script) = full().await;
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!(fans(&rig), [0; 2]);
    let ac = rig.port.state.lock().unwrap().actual;
    unplug(&rig);
    tick(&rig).await;
    observe(&rig, 2).await;
    assert_eq!(fans(&rig), [0; 2]);
    // The battery profile's fans are Automatic, so nothing is missing there.
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    replug(&rig, ac);
    tick(&rig).await;
    observe(&rig, 3).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some([54; 2])));
    assert!(rolled(&rig));
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    step(&rig, &script, Some(45), Some(45)).await;
    assert_eq!(last_pair(&rig), Some(COOL));
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
}

/// Beside a live temporary full charge the journal cannot roll, so manual fans
/// need their own rows, the charge's cancel and the return's 64 KiB as they
/// are. One byte short of that nothing is sent, and the steps the reply names
/// work.
#[tokio::test]
async fn manual_fans_beside_a_live_charge_need_the_returns_room_too() {
    let (idle, _) = started(Saved::Override, 4096).await;
    let startup = used(&idle) - 4096;
    let charged = async |left: usize| {
        let (rig, script) = started(Saved::Override, SEGMENT - left - startup).await;
        assert_eq!(SEGMENT - used(&rig), left);
        let on = full_charge(&rig, 900, true).await;
        assert!(confirmed(&on), "{on}");
        (rig, script)
    };
    let enter = |n| fan_override(n, Some(2), curve());
    let (measured, _) = charged(PLENTY).await;
    let charge = PLENTY - left(&measured);
    let reply = measured.request(enter(101)).await;
    assert!(confirmed(&reply), "{reply}");
    let needed = charge + reservation(&measured);
    let (fits, _) = charged(needed).await;
    let reply = fits.request(enter(101)).await;
    assert!(confirmed(&reply) && !rolled(&fits), "{reply}");
    assert!(left(&fits) >= RESERVE);

    let (short, _) = charged(needed - 1).await;
    let at = (used(&short), writes(&short));
    let reply = short.request(enter(101)).await;
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with("OpenBlade's change record has too little space left while temporary full charge is on. Unplug the charger to end the full charge, plug it in again, then try again."), "{message}");
    assert_eq!((used(&short), writes(&short)), at);
    assert!(!short.storage.outstanding_fan() && !rolled(&short));
    let ac = short.port.state.lock().unwrap().actual;
    unplug(&short);
    short.process_power_source().await.unwrap();
    tick(&short).await;
    // The curve was saved, so external power enters it.
    replug(&short, ac);
    tick(&short).await;
    assert_eq!((fans(&short), last_pair(&short)), ([1; 2], Some([54; 2])));
    for rig in [idle, measured, fits, short] {
        rig.stop().await;
        assert_eq!(fans(&rig), [0; 2]);
    }
}

/// A step refused for another reason is tried again. Until one is applied the
/// status leads with it and never reads as if the fans were in order.
#[tokio::test]
async fn a_refused_step_leads_the_status_until_one_applies() {
    let (rig, script) = entered().await;
    let written = writes(&rig);
    at_power_read(&rig, 1, |custody| {
        custody.controller.store(true, Ordering::Release);
    });
    step(&rig, &script, Some(60), Some(55)).await;
    rig.custody.controller.store(false, Ordering::Release);
    rig.port.state.lock().unwrap().on_power = None;
    assert_eq!((writes(&rig), fans(&rig)), (written, [1; 2]));
    observe(&rig, 2).await;
    let said = text(&rig).await;
    assert!(said.starts_with(FAN_CURVE_REFUSED), "{said}");
    assert!(!said.contains(THERMAL_READ), "{said}");
    step(&rig, &script, Some(60), Some(55)).await;
    assert_eq!(last_pair(&rig), Some([37, 30]));
    let said = text(&rig).await;
    assert!(!said.contains(FAN_CURVE_REFUSED), "{said}");
    rig.stop().await;
}

/// Lets the journal's writer make room from now on, as an installed Service's
/// does. Without it these cases show what a journal that nothing helps still
/// gives.
fn makes_room(rig: &Rig) {
    *rig.files.room.lock().unwrap() = Some(Vec::new());
}
/// The journal's length before and after each change since `makes_room`.
fn made_room(rig: &Rig) -> Vec<[usize; 2]> {
    rig.files.room.lock().unwrap().clone().unwrap()
}
/// The journal's Prepared rows.
fn prepared(rig: &Rig) -> Vec<Value> {
    let rows = rig.files.read(JOURNAL).unwrap().unwrap();
    let rows = rows
        .split(|b| *b == b'\n')
        .filter(|row| !row.is_empty())
        .map(|row| serde_json::from_slice::<Value>(row).unwrap());
    rows.filter(|row| row["progress"] == 0).collect()
}

/// The hot laptop of the first case with a writer that makes room: the rows
/// before the curve are sealed before the step's own, so the step is applied
/// and the 64 KiB for the return stay unused. The run writes little from then
/// on, and Stop returns the fans.
#[tokio::test]
async fn a_hot_laptop_gets_its_step_where_room_can_be_made() {
    let (rig, script) = full().await;
    makes_room(&rig);
    step(&rig, &script, Some(96), Some(80)).await;
    assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some([54; 2])));
    let changes = made_room(&rig);
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert!(changes[0][1] < 20_000, "{changes:?}");
    assert!(left(&rig) > SEGMENT - 40_000 && !rolled(&rig));
    let said = text(&rig).await;
    assert!(!said.contains("fan curve stopped"), "{said}");
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
}

/// A curve over a nearly full journal seals the old rows after its first step
/// and then drops its replaced ones, so no step ever finds the journal short,
/// the entry's row stays, and the last step is the one Stop returns.
#[tokio::test]
async fn a_long_curve_keeps_a_small_journal() {
    let (rig, script) = entered_by(Saved::Override, PLENTY).await;
    makes_room(&rig);
    let entry = prepared(&rig).pop().unwrap();
    let mut most = 0;
    for n in 0..60 {
        let (cpu, gpu) = if n % 2 == 0 { (45, 45) } else { (96, 80) };
        step(&rig, &script, Some(cpu), Some(gpu)).await;
        let pair = if n % 2 == 0 { COOL } else { [54; 2] };
        assert_eq!((fans(&rig), last_pair(&rig)), ([1; 2], Some(pair)), "{n}");
        skip(60).await;
        most = most.max(used(&rig));
    }
    let changes = made_room(&rig);
    assert!(changes[0][0] > SEGMENT - PLENTY, "{changes:?}");
    assert!((5..12).contains(&changes.len()), "{changes:?}");
    assert!(most < 60_000, "{most} {changes:?}");
    let rows = prepared(&rig);
    assert_eq!(rows[0], entry);
    assert!(rows.len() < 14, "{}", rows.len());
    rig.stop().await;
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
}

/// Every change over held fans that a full journal used to refuse is accepted,
/// and the fans stay held by the same step.
#[tokio::test]
async fn changes_over_held_fans_make_room() {
    let (rig, script) = full().await;
    let holder = prepared(&rig).pop().unwrap();
    let mut n = 901;
    loop {
        let at = (used(&rig), writes(&rig));
        let reply = limit(&rig, n, if n % 2 == 0 { 55 } else { 60 }).await;
        n += 1;
        if !confirmed(&reply) {
            assert_kept(&rig, &reply, at);
            break;
        }
        assert!(n < 940, "no change was refused");
    }
    makes_room(&rig);
    let accepted = limit(&rig, n, 70).await;
    assert!(confirmed(&accepted), "{accepted}");
    assert_eq!(made_room(&rig).len(), 1);
    assert!(prepared(&rig).contains(&holder) && fans(&rig) == [1; 2]);
    // The limits' rows name the step, so later steps never drop that one.
    for n in 0..30 {
        let (cpu, gpu) = if n % 2 == 0 { (96, 80) } else { (45, 45) };
        step(&rig, &script, Some(cpu), Some(gpu)).await;
        skip(60).await;
    }
    assert!(made_room(&rig).len() > 2);
    assert!(prepared(&rig).contains(&holder));
    let back = automatic(&rig, 990).await;
    assert!(confirmed(&back) && fans(&rig) == [0; 2], "{back}");
    rig.stop().await;
}

/// Beside a live temporary full charge the journal could not roll, so a curve
/// was refused near its end. The rows before the charge are sealed now. The
/// charge's row stays as it was, and the cancel that an unplug sends names it
/// and has the IDs that it reserved.
#[tokio::test]
async fn a_curve_beside_a_live_charge_makes_room() {
    let (idle, _) = started(Saved::Override, 4096).await;
    let startup = used(&idle) - 4096;
    idle.stop().await;
    let short = 80_000;
    let (rig, script) = started(Saved::Override, SEGMENT - short - startup).await;
    let on = full_charge(&rig, 900, true).await;
    assert!(confirmed(&on), "{on}");
    let enable = prepared(&rig).pop().unwrap();
    assert!(enable["tfc"]["desired"]["temporary"] == true, "{enable}");
    let refused = rig.request(fan_override(101, Some(2), curve())).await;
    assert!(!confirmed(&refused), "{refused}");
    assert_eq!(fans(&rig), [0; 2]);

    makes_room(&rig);
    let entered = rig.request(fan_override(102, Some(2), curve())).await;
    assert!(confirmed(&entered) && fans(&rig) == [1; 2], "{entered}");
    assert_eq!(made_room(&rig).len(), 1);
    assert_eq!(prepared(&rig)[0], enable);
    for n in 0..30 {
        let (cpu, gpu) = if n % 2 == 0 { (45, 45) } else { (96, 80) };
        step(&rig, &script, Some(cpu), Some(gpu)).await;
        skip(60).await;
    }
    assert!(made_room(&rig).len() > 2 && !rolled(&rig));
    assert_eq!(prepared(&rig)[0], enable);
    unplug(&rig);
    rig.process_power_source().await.unwrap();
    tick(&rig).await;
    assert_eq!(fans(&rig), [0; 2]);
    assert_eq!(rig.storage.temporary_capacity_for_tests().0, 0);
    let cancel = prepared(&rig)
        .into_iter()
        .find(|row| row["tfc"]["desired"]["temporary"] == false)
        .unwrap();
    assert_eq!(
        cancel["tfc"]["origin"]["request"], enable["request"],
        "{cancel}"
    );
    assert_eq!(cancel["tfc"]["ids"], enable["tfc"]["cancel_ids"]);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
    rig.stop().await;
}

/// Returns stopped before their first setter have used up the 64 KiB, and the
/// next one was refused. It makes room now, so the fans return without a
/// restart.
#[tokio::test]
async fn a_return_makes_room_once_its_reserve_is_used_up() {
    let (rig, script) = full().await;
    let mut n = 102;
    while stopped_return(&rig, automatic_request(n)).await {
        n += 1;
        assert!(n < 400, "the reserve was not used up");
    }
    assert!(left(&rig) < RESERVE / 2 && !rolled(&rig));
    makes_room(&rig);
    let back = automatic(&rig, 401).await;
    assert!(confirmed(&back) && fans(&rig) == [0; 2], "{back}");
    assert_eq!(made_room(&rig).len(), 1);
    assert!(!rig.storage.outstanding_fan() && !rig.storage.pending());
    drop(script);
    rig.stop().await;
}
