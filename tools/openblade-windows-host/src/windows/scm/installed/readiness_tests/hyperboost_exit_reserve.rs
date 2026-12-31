//! The journal space an owned HyperBoost keeps for its exit
//! (`thermal_storage::EXIT_RESERVE`). Ownership is read from the active
//! journal alone, so these cases run near the end of a segment: rows of
//! another family neither roll an owned entry away nor use its exit's space,
//! also after a restart. The sizes are written as numbers here, so changing a
//! constant fails a case rather than moving with it.
use super::*;
use crate::thermal_history::SEGMENT;
use journal_space::{left, reservation, rolled, settled_rows, stopped_return, used};

/// The space only an exit may use, 64 KiB.
const RESERVE: usize = 65_536;
/// The space an entry finds or rolls for, 256 KiB.
const ENTRY_ROOM: usize = 262_144;
/// The selector of the preset the profiles save for battery.
const SAVED_BATTERY: u8 = 3;
const KEPT_FOR_EXIT: &str = "is kept for ending HyperBoost. Set the fans to Automatic, choose a different performance mode, then try again.";
const BESIDE_CHARGE: &str = "HyperBoost was not turned on, because OpenBlade's change record has too little space left while temporary full charge is on. Unplug the charger to end the full charge, plug it in again, then try again.";

fn charge_reserve(rig: &Rig) -> usize {
    rig.storage.temporary_capacity_for_tests().0
}
fn confirmed(reply: &Value) -> bool {
    reply["result"]["status"] == 1
}
/// A rig out of HyperBoost whose journal has `left` bytes left, its Game rule
/// applied and the cleanup admission wired.
async fn not_entered(left: usize) -> Rig {
    async fn over(filled: usize) -> Rig {
        let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
        files.roll_settled.store(true, Ordering::Release);
        let rows = settled_rows(filled);
        files.bytes.lock().unwrap().insert(JOURNAL.into(), rows);
        let rig = rig_at(files, 0);
        report(&rig, 1, Some(r"C:\Games\Game.exe")).await;
        wired(&rig).await;
        cleanup(&rig);
        rig
    }
    let measured = over(4096).await;
    let startup = used(&measured) - 4096;
    measured.stop().await;
    let rig = over(SEGMENT - left - startup).await;
    assert_eq!(SEGMENT - used(&rig), left);
    rig
}
/// A Service restarted over an owned entry whose journal then grew until
/// `left` bytes were left. Firmware went to `selector` since the Service read
/// it: once a reading shows the end, the next boundary settles the entry
/// (`Runtime::settle_ownership`). The file can roll once.
async fn restarted_with(left: usize, selector: u8) -> Rig {
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    files.roll_settled.store(true, Ordering::Release);
    {
        let mut bytes = files.bytes.lock().unwrap();
        let journal = bytes.get_mut(JOURNAL).unwrap();
        let more = settled_rows(SEGMENT - left - journal.len());
        journal.extend(more);
    }
    let rig = restarted_at(files, SELECTOR_HYPERBOOST).await;
    rig.port.state.lock().unwrap().selectors = [selector; 2];
    assert_eq!(SEGMENT - used(&rig), left);
    assert!(owns(&rig) && !rolled(&rig));
    rig
}
/// `restarted_with` while firmware is still in the owned HyperBoost.
async fn owned_with(left: usize) -> Rig {
    restarted_with(left, SELECTOR_HYPERBOOST).await
}
async fn limit(rig: &Rig, n: u32, percent: u8) -> Value {
    let value = json!({"chargeLimitPercent":percent});
    rig.request(battery_request(n, "setBatteryPolicy", value))
        .await
}
fn manual(n: u32) -> Value {
    fan_request(n, Some(1), 3700)
}
fn fans(rig: &Rig) -> [u8; 2] {
    rig.port.state.lock().unwrap().fans
}
/// Whether firmware's temporary full charge is on.
fn charging(rig: &Rig) -> bool {
    rig.port.state.lock().unwrap().temporary_raw & 4 != 0
}
async fn full_charge(rig: &Rig, n: u32, on: bool) -> Value {
    let request = battery_request(n, "setFullChargeOverride", json!(on));
    rig.request(request).await
}
/// Asserts that `reply` is the refusal for the exit's space, that `rows` bytes
/// of journal and `sent` setters are all there is, and that the entry stays.
fn assert_kept_for_exit(rig: &Rig, reply: &Value, rows: usize, sent: usize) {
    let message = reply["result"]["message"].as_str().unwrap();
    assert!(message.ends_with(KEPT_FOR_EXIT), "{message}");
    assert_eq!(reply["result"]["status"], 2, "{reply}");
    assert_eq!((used(rig), writes(rig)), (rows, sent), "{message}");
    assert!(owns(rig) && !rolled(rig) && !pending(rig), "{message}");
}
/// Stops `rig`, whose Stop exits the owned HyperBoost in the same segment.
async fn assert_stop_exits(rig: &Rig) {
    assert!(owns(rig));
    let rows = journal(rig).len();
    let stopped = stop(rig).await;
    assert!(stopped.is_ok(), "{stopped:?} {:?}", rows_after(rig, rows));
    assert_eq!(selectors(rig), [SELECTOR_BALANCED; 2]);
    assert!(!owns(rig) && !rolled(rig) && !pending(rig));
}

/// An entry with less than 256 KiB left seals the older rows first; one that
/// has it does not. Stop exits both.
#[tokio::test]
async fn an_entry_rolls_unless_256_kib_are_left() {
    for (left, rolls) in [(ENTRY_ROOM, false), (ENTRY_ROOM - 1, true)] {
        let rig = not_entered(left).await;
        let entered = hyperboost(&rig, 1, true).await;
        assert!(confirmed(&entered), "{left}: {entered}");
        assert!(owns(&rig), "{left}");
        assert_eq!(rolled(&rig), rolls, "{left}");
        stop(&rig).await.unwrap();
        assert!(!owns(&rig), "{left}");
        assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2], "{left}");
    }
}

/// Battery changes after an entry use the space up to the exit's reserve and
/// are then refused, before a row or a setter. They used to roll the entry
/// into a sealed segment, and Stop then left HyperBoost on. Once HyperBoost is
/// off the same change is applied.
#[tokio::test]
async fn battery_changes_never_roll_an_owned_entry_away() {
    let rig = owned_with(RESERVE + 20_000).await;
    let mut n = 900;
    let refused = loop {
        n += 1;
        assert!(n < 910, "no change was refused");
        let (rows, sent) = (used(&rig), writes(&rig));
        let reply = limit(&rig, n, if n % 2 == 0 { 65 } else { 70 }).await;
        if !confirmed(&reply) {
            break (reply, rows, sent);
        }
        assert!(owns(&rig) && !rolled(&rig) && left(&rig) >= RESERVE);
    };
    assert!(n > 902, "no change was accepted first");
    let (reply, rows, sent) = refused;
    assert_kept_for_exit(&rig, &reply, rows, sent);
    // Asked again it is refused again and nothing piles up.
    let again = limit(&rig, 950, 55).await;
    assert_kept_for_exit(&rig, &again, rows, sent);
    let off = hyperboost(&rig, 7, false).await;
    assert!(confirmed(&off) && !owns(&rig) && !rolled(&rig), "{off}");
    let reply = limit(&rig, 960, 55).await;
    assert!(confirmed(&reply), "{reply}");
    stop(&rig).await.unwrap();
}

/// A change of another family is accepted while exactly 64 KiB stay left after
/// all it reserves, and refused one byte short of that.
#[tokio::test]
async fn every_battery_change_leaves_the_exit_64_kib() {
    type Change = (&'static str, fn() -> Value);
    let changes: [Change; 4] = [
        ("setBatteryPolicy", || json!({"chargeLimitPercent":70})),
        ("setBatteryProtection", || json!(false)),
        // Already on: its no-op rows are refused as well.
        ("setBatteryProtection", || json!(true)),
        ("setFullChargeOverride", || json!(true)),
    ];
    for (operation, value) in changes {
        let request = || battery_request(901, operation, value());
        let measured = owned_with(RESERVE * 2).await;
        let reply = measured.request(request()).await;
        assert!(confirmed(&reply), "{operation}: {reply}");
        let needed = reservation(&measured);
        let short = owned_with(RESERVE + needed - 1).await;
        let (rows, sent) = (used(&short), writes(&short));
        let reply = short.request(request()).await;
        assert_kept_for_exit(&short, &reply, rows, sent);
        assert_stop_exits(&short).await;
        let fits = owned_with(RESERVE + needed).await;
        let reply = fits.request(request()).await;
        assert!(confirmed(&reply), "{operation}: {reply}");
        assert!(left(&fits) - charge_reserve(&fits) >= RESERVE);
        assert_stop_exits(&fits).await;
    }
}

/// With only the reserve left after a restart, every boundary still exits, and
/// explicit exits that lose their admission before their first setter do not
/// use it up.
#[tokio::test]
async fn the_reserve_lets_every_boundary_exit_after_a_restart() {
    for refused in [0, 6] {
        let rig = owned_with(RESERVE).await;
        for n in 0..refused {
            at_power_read(&rig, 2, |custody| {
                custody.controller.store(true, Ordering::Release);
            });
            let reply = hyperboost(&rig, 10 + n, false).await;
            rig.custody.controller.store(false, Ordering::Release);
            rig.port.state.lock().unwrap().on_power = None;
            assert!(!confirmed(&reply) && owns(&rig), "{reply}");
        }
        // Each leaves its Prepared and known-not-submitted rows.
        assert_eq!(left(&rig) < RESERVE, refused > 0);
        assert_stop_exits(&rig).await;
    }
    let rig = owned_with(RESERVE).await;
    unplug(&rig);
    tick(&rig).await;
    assert!(!owns(&rig) && !rolled(&rig) && !pending(&rig));
    assert_eq!(selectors(&rig), [SAVED_BATTERY; 2]);
    stop(&rig).await.unwrap();
}

/// The space an exit asks for holds the row a later look closes it with, also
/// when it stopped at its last step. One byte less refuses the exit before
/// its first setter.
#[cfg(all(
    feature = "service-fan-mutation-v2",
    feature = "service-keyboard-driver-mode-v1"
))]
#[tokio::test]
async fn an_exit_has_room_for_the_row_that_closes_it() {
    /// The reservation counts two digits for the closed progress and three for
    /// each selector, where this exit's row needs one.
    const SLACK: usize = 5;
    async fn stopped(left: usize) -> (Rig, usize) {
        let rig = owned_with(left).await;
        let (before, sent) = (used(&rig), writes(&rig));
        rig.port.state.lock().unwrap().final_read_timeout = true;
        suspend(&rig);
        exit_for_suspend(&rig).await;
        rig.port.state.lock().unwrap().final_read_timeout = false;
        resume(&rig);
        if writes(&rig) != sent {
            assert_eq!(journal(&rig).last().unwrap()["progress"], 4);
            assert!(pending(&rig));
            fan_settlement::look(&rig).await;
            assert_eq!(journal(&rig).last().unwrap()["progress"], 90);
            assert!(!pending(&rig) && !owns(&rig));
        }
        let grown = used(&rig) - before;
        (rig, grown)
    }
    let (roomy, needed) = stopped(RESERVE).await;
    let (exact, grown) = stopped(needed + SLACK).await;
    assert_eq!((grown, left(&exact)), (needed, SLACK));
    let (short, grown) = stopped(needed + SLACK - 1).await;
    assert_eq!(grown, 0);
    assert!(owns(&short) && !rolled(&short) && !pending(&short));
    for rig in [roomy, exact] {
        stop(&rig).await.unwrap();
    }
}

/// An explicit exit without its space, as in a journal an earlier version
/// filled, may roll as any other request does: the reserve is not asked of it.
#[tokio::test]
async fn an_explicit_exit_without_room_still_rolls() {
    let rig = owned_with(1024).await;
    let reply = hyperboost(&rig, 7, false).await;
    assert!(confirmed(&reply), "{reply}");
    assert!(rolled(&rig) && !owns(&rig));
    assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
    stop(&rig).await.unwrap();
}

/// A live temporary full charge beside an owned HyperBoost, turned on with the
/// last space the exit does not keep: turning it on again is refused, but
/// turning it off by hand is accepted, since a confirmed off gives back more
/// than it takes, and the cancel an unplug owes keeps the space its enable
/// reserved. Both leave the entry where it is, and the exit works after them.
#[tokio::test]
async fn a_live_charge_always_ends_beside_an_owned_entry() {
    let measured = owned_with(RESERVE * 2).await;
    let on = full_charge(&measured, 901, true).await;
    assert!(confirmed(&on), "{on}");
    let needed = reservation(&measured);
    for unplugged in [false, true] {
        let rig = owned_with(RESERVE + needed).await;
        let on = full_charge(&rig, 901, true).await;
        assert!(confirmed(&on), "{on}");
        assert!(charge_reserve(&rig) > 0 && charging(&rig));
        let (rows, sent) = (used(&rig), writes(&rig));
        let again = full_charge(&rig, 902, true).await;
        assert_kept_for_exit(&rig, &again, rows, sent);
        if unplugged {
            unplug(&rig);
            rig.process_power_source().await.unwrap();
            assert!(charge_reserve(&rig) == 0 && !charging(&rig));
            assert!(owns(&rig) && !rolled(&rig) && !pending(&rig));
            tick(&rig).await;
            assert!(!owns(&rig) && !rolled(&rig) && !pending(&rig));
            stop(&rig).await.unwrap();
        } else {
            let off = full_charge(&rig, 903, false).await;
            assert!(confirmed(&off), "{off}");
            assert!(charge_reserve(&rig) == 0 && !charging(&rig));
            assert!(left(&rig) >= RESERVE);
            assert_stop_exits(&rig).await;
        }
    }
}

/// Only a charge with space reserved in this process gives any back. Without
/// one, as after a restart, an off is a change like any other: each would take
/// 1.4 KB for good and the 47th would roll the entry away. Once the entry ends
/// the off is accepted.
#[tokio::test]
async fn an_off_without_a_live_charge_leaves_the_reserve() {
    for on_in_firmware in [false, true] {
        let rig = owned_with(RESERVE + 1000).await;
        if on_in_firmware {
            rig.port.state.lock().unwrap().temporary_raw = 4;
        }
        let (rows, sent) = (used(&rig), writes(&rig));
        for n in 901..904 {
            let off = full_charge(&rig, n, false).await;
            assert_kept_for_exit(&rig, &off, rows, sent);
        }
        let exit = hyperboost(&rig, 7, false).await;
        assert!(confirmed(&exit) && !owns(&rig), "{exit}");
        let off = full_charge(&rig, 910, false).await;
        assert!(confirmed(&off) && !charging(&rig), "{off}");
        stop(&rig).await.unwrap();
    }
}

/// An entry beside a live temporary full charge cannot roll the journal the
/// charge's reserved cancel is in, so it needs its rows, the cancel and the
/// exit's 64 KiB as they are. One byte short of that it is refused before
/// anything is sent. With them it is accepted
/// without the 256 KiB an entry otherwise asks for.
#[tokio::test]
async fn an_entry_beside_a_live_charge_needs_the_exits_room_too() {
    async fn charged(left: usize) -> Rig {
        let rig = not_entered(left).await;
        let on = full_charge(&rig, 801, true).await;
        assert!(confirmed(&on), "{on}");
        rig
    }
    let measured = charged(ENTRY_ROOM * 2).await;
    let charge = ENTRY_ROOM * 2 - left(&measured);
    let cancel = charge_reserve(&measured);
    let before = used(&measured);
    let entered = hyperboost(&measured, 1, true).await;
    assert!(confirmed(&entered), "{entered}");
    let entry = used(&measured) - before;
    // Beside its own rows, the entry asks for what a Reconciled row that
    // closes it takes more than its last one.
    let wider = reservation(&measured) - (entry + cancel + RESERVE);
    assert!((1..100).contains(&wider), "{wider}");
    let needed = charge + entry + wider + cancel + RESERVE;

    let short = charged(needed - 1).await;
    let (rows, sent) = (used(&short), writes(&short));
    let entered = hyperboost(&short, 1, true).await;
    assert_eq!(entered["result"]["message"], BESIDE_CHARGE, "{entered}");
    assert_eq!(entered["result"]["status"], 2, "{entered}");
    assert_eq!((used(&short), writes(&short)), (rows, sent));
    assert!(!owns(&short) && !rolled(&short) && !pending(&short));
    assert_eq!(charge_reserve(&short), cancel);
    stop(&short).await.unwrap();

    // The reply names the unplug, not an off by hand: with little more than
    // the reserved cancel left an off is refused, and the unplug still works.
    let little = charged(charge + cancel + 1000).await;
    let entered = hyperboost(&little, 1, true).await;
    assert_eq!(entered["result"]["message"], BESIDE_CHARGE, "{entered}");
    let off = full_charge(&little, 802, false).await;
    assert!(!confirmed(&off) && charging(&little), "{off}");
    unplug(&little);
    little.process_power_source().await.unwrap();
    assert!(!charging(&little) && !pending(&little));
    tick(&little).await;
    replug(&little, 15);
    tick(&little).await;
    let entered = hyperboost(&little, 2, true).await;
    assert!(confirmed(&entered) && owns(&little), "{entered}");
    stop(&little).await.unwrap();

    for unplugged in [false, true] {
        let fits = charged(needed).await;
        let entered = hyperboost(&fits, 1, true).await;
        assert!(confirmed(&entered) && !rolled(&fits), "{entered}");
        assert_eq!(charge_reserve(&fits), cancel);
        assert_eq!(left(&fits), RESERVE + cancel + wider);
        if unplugged {
            unplug(&fits);
            fits.process_power_source().await.unwrap();
            assert!(!charging(&fits));
            tick(&fits).await;
            assert!(!owns(&fits) && !rolled(&fits) && !pending(&fits));
            stop(&fits).await.unwrap();
        } else {
            assert_stop_exits(&fits).await;
        }
    }
}

/// The rows that settle an ownership firmware already left are not an entry
/// and take no entry's room, so they roll nothing.
#[tokio::test]
async fn settling_an_ended_ownership_rolls_nothing() {
    let rig = restarted_with(100_000, SELECTOR_BALANCED).await;
    let (rows, asked) = (journal(&rig).len(), reservation(&rig));
    let off = hyperboost(&rig, 7, false).await;
    assert_eq!(off["result"]["message"], "HyperBoost is already off.");
    assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
    assert!(!owns(&rig) && !rolled(&rig));
    // It asks for no room beyond its own rows.
    assert_eq!(reservation(&rig), asked);
    stop(&rig).await.unwrap();
}

/// A reading finds that firmware left the owned HyperBoost, after the largest
/// change that is accepted beside the entry. It left the exit's space whole, so
/// the Stop settles the entry in the same segment, once the fans that
/// change took are returned. A settlement is two rows of at most 16 KiB.
#[tokio::test]
async fn a_settlement_always_fits_after_an_accepted_change() {
    const { assert!(2 * crate::thermal_history::ROW <= RESERVE) };
    async fn change(rig: &Rig, family: usize) {
        let reply = match family {
            0 => limit(rig, 901, 70).await,
            1 => full_charge(rig, 901, true).await,
            _ => rig.request(manual(180)).await,
        };
        assert!(confirmed(&reply), "{family}: {reply}");
    }
    for family in 0..3 {
        // Manual fans also ask for their return's space.
        let measured = restarted_with(RESERVE * 4, SELECTOR_BALANCED).await;
        change(&measured, family).await;
        let needed = reservation(&measured);
        let rig = restarted_with(RESERVE + needed, SELECTOR_BALANCED).await;
        change(&rig, family).await;
        if family == 2 {
            let back = rig.request(fan_request(190, None, 0)).await;
            assert!(confirmed(&back), "{back}");
        }
        let rows = journal(&rig).len();
        observed(&rig, 95).await;
        assert!(owns(&rig), "{family}");
        stop(&rig).await.unwrap();
        // The charge's cancel is no performance row.
        let settled = rows_after(&rig, rows)
            .into_iter()
            .filter(|row| row.0 == 100);
        assert_eq!(
            settled.collect::<Vec<_>>(),
            [(100, 0), (100, 6)],
            "{family}"
        );
        assert!(!owns(&rig) && !rolled(&rig) && !pending(&rig), "{family}");
    }
}

/// The settlement takes the exit's place, so it may use the exit's space to
/// the last byte that a live charge's reserved cancel leaves. One byte short
/// it records nothing, rolls nothing and leaves the store usable.
#[tokio::test]
async fn a_settlement_uses_the_exits_space_to_the_last_byte() {
    let id = "aaaaaaaa-bbbb-cccc-dddd-000000000096";
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    files.roll_settled.store(true, Ordering::Release);
    let journal = files.read(JOURNAL).unwrap().unwrap();
    let with = |length: usize| {
        let mut bytes = journal.clone();
        bytes.extend(settled_rows(length - journal.len()));
        files.bytes.lock().unwrap().insert(JOURNAL.into(), bytes);
        Storage::open(Box::new(files.clone()), SID).unwrap()
    };
    let length = || files.read(JOURNAL).unwrap().unwrap().len();
    let settle = |storage: &Storage| {
        let entry = storage.hyperboost_entry().unwrap();
        storage.settle_hyperboost(&entry, id).unwrap()
    };
    assert!(settle(&with(SEGMENT / 2)));
    let rows = length() - SEGMENT / 2;
    for reserved in [0, 1400] {
        let limit = SEGMENT - reserved;
        for (used, fits) in [(limit - rows, true), (limit - rows + 1, false)] {
            let storage = with(used);
            storage.reserve_for_tests(reserved);
            assert_eq!(settle(&storage), fits, "{reserved}");
            assert_eq!(length(), if fits { limit } else { used });
            assert_eq!(storage.owns_hyperboost(), !fits);
            assert!(!storage.pending());
            assert!(!files.bytes.lock().unwrap().contains_key("retained-segment"));
        }
    }
}

/// Firmware left the owned HyperBoost outside OpenBlade, and the user takes
/// manual fans. The entry keeps its space until the journal settles it, so the
/// fans are refused one byte short of it. Fans that were accepted may only
/// return to Automatic: another manual change is refused.
#[tokio::test]
async fn manual_fans_leave_the_reserve_and_always_return() {
    let measured = restarted_with(RESERVE * 3, SELECTOR_BALANCED).await;
    let fan = measured.request(manual(180)).await;
    assert!(confirmed(&fan), "{fan}");
    let needed = reservation(&measured);

    let short = restarted_with(RESERVE + needed - 1, SELECTOR_BALANCED).await;
    let (rows, sent) = (used(&short), writes(&short));
    let fan = short.request(manual(180)).await;
    assert_kept_for_exit(&short, &fan, rows, sent);
    stop(&short).await.unwrap();

    let fits = restarted_with(RESERVE + needed, SELECTOR_BALANCED).await;
    let fan = fits.request(manual(180)).await;
    assert!(confirmed(&fan), "{fan}");
    assert_eq!(fans(&fits), [1; 2]);
    let (rows, sent) = (used(&fits), writes(&fits));
    let faster = fits.request(fan_request(181, Some(1), 3900)).await;
    assert_kept_for_exit(&fits, &faster, rows, sent);
    let back = fits.request(fan_request(190, None, 0)).await;
    assert!(confirmed(&back), "{back}");
    assert_eq!(fans(&fits), [0; 2]);
    assert!(!fits.storage.outstanding_fan() && !rolled(&fits));
    stop(&fits).await.unwrap();
    assert!(!owns(&fits));
}

/// Returns that were stopped before their first setter have used up the fans'
/// own 64 KiB. The next one still works: it may take the exit's space too.
#[tokio::test]
async fn a_return_may_use_the_exit_s_space() {
    let rig = restarted_with(RESERVE * 3, SELECTOR_BALANCED).await;
    let fan = rig.request(manual(180)).await;
    assert!(confirmed(&fan), "{fan}");
    let mut n = 190;
    while left(&rig) >= RESERVE {
        assert!(stopped_return(&rig, fan_request(n, None, 0)).await);
        n += 1;
        assert!(n < 500);
    }
    let back = rig.request(fan_request(n, None, 0)).await;
    assert!(confirmed(&back), "{back}");
    assert_eq!(fans(&rig), [0; 2]);
    assert!(!rig.storage.outstanding_fan() && !rolled(&rig));
    stop(&rig).await.unwrap();
    assert!(!owns(&rig));
}

/// The curve loop's own return is not free to use it: its refused attempts could
/// take what the exit needs, so they leave the exit's 64 KiB beside the space
/// of the user's return.
#[cfg(feature = "service-fan-curve-v1")]
#[tokio::test]
async fn the_loop_s_attempts_leave_the_exit_s_space() {
    let rig = restarted_with(RESERVE * 5 / 2, SELECTOR_BALANCED).await;
    let fan = rig.request(manual(180)).await;
    assert!(confirmed(&fan), "{fan}");
    let fits = |first| rig.storage.another_return_fits(first).unwrap();
    assert!(fits(true) && fits(false));
    let mut n = 190;
    while fits(false) {
        assert!(stopped_return(&rig, fan_request(n, None, 0)).await);
        n += 1;
        assert!(n < 500);
    }
    // The last attempt it allowed left both.
    assert!(left(&rig) >= RESERVE + RESERVE / 2 && fits(true));
    while fits(true) {
        assert!(stopped_return(&rig, fan_request(n, None, 0)).await);
        n += 1;
        assert!(n < 500);
    }
    assert!(left(&rig) >= RESERVE + 12_000, "{}", left(&rig));
    stop(&rig).await.unwrap();
    assert!(!owns(&rig));
}

/// Automatic is a return only of fans OpenBlade holds. Fans something else
/// made manual are not, and with no held fans the journal could roll, so that
/// request leaves the reserve as any other does.
#[tokio::test]
async fn automatic_for_fans_openblade_does_not_hold_leaves_the_reserve() {
    let rig = restarted_with(RESERVE + 1000, SELECTOR_BALANCED).await;
    rig.port.state.lock().unwrap().fans = [1; 2];
    let (rows, sent) = (used(&rig), writes(&rig));
    let back = rig.request(fan_request(190, None, 0)).await;
    assert_kept_for_exit(&rig, &back, rows, sent);
    assert_eq!(fans(&rig), [1; 2]);
    stop(&rig).await.unwrap();
}

/// What another change holds in the journal counts beside its own rows: the
/// cancel of a live charge for a fan change, and the return of held fans for a
/// battery change. One byte short of both and the reserve it is refused.
#[tokio::test]
async fn a_change_counts_what_another_one_reserved() {
    for charge_first in [true, false] {
        let first = async |rig: &Rig| {
            let reply = if charge_first {
                full_charge(rig, 901, true).await
            } else {
                rig.request(manual(180)).await
            };
            assert!(confirmed(&reply), "{reply}");
        };
        let second = async |rig: &Rig| {
            if charge_first {
                rig.request(manual(181)).await
            } else {
                limit(rig, 902, 55).await
            }
        };
        let measured = restarted_with(RESERVE * 3, SELECTOR_BALANCED).await;
        first(&measured).await;
        let held = RESERVE * 3 - left(&measured);
        let reply = second(&measured).await;
        assert!(confirmed(&reply), "{reply}");
        // The fans' own 64 KiB are part of what the second change reserves.
        assert!(reservation(&measured) > RESERVE, "{charge_first}");
        let needed = held + reservation(&measured) + RESERVE;

        let short = restarted_with(needed - 1, SELECTOR_BALANCED).await;
        first(&short).await;
        let (rows, sent) = (used(&short), writes(&short));
        let reply = second(&short).await;
        assert_kept_for_exit(&short, &reply, rows, sent);

        let fits = restarted_with(needed, SELECTOR_BALANCED).await;
        first(&fits).await;
        let reply = second(&fits).await;
        assert!(confirmed(&reply), "{charge_first}: {reply}");
    }
}

/// The steps the refusal names end the entry in every state it is given in, so
/// the refused change is then accepted: HyperBoost is on, firmware already left
/// it, and firmware left it and the fans are manual, held by OpenBlade or not.
#[tokio::test]
async fn the_refusals_steps_work_in_every_state() {
    #[derive(Clone, Copy, Debug)]
    enum State {
        On,
        Left,
        FansHeld,
        FansForeign,
    }
    let measured = restarted_with(RESERVE * 3, SELECTOR_BALANCED).await;
    let fan = measured.request(manual(180)).await;
    assert!(confirmed(&fan), "{fan}");
    let take = reservation(&measured);
    for state in [State::On, State::Left, State::FansHeld, State::FansForeign] {
        let rig = match state {
            State::On => owned_with(RESERVE + 1000).await,
            State::FansHeld => restarted_with(RESERVE + take, SELECTOR_BALANCED).await,
            _ => restarted_with(RESERVE + 1000, SELECTOR_BALANCED).await,
        };
        match state {
            State::FansHeld => {
                let fan = rig.request(manual(180)).await;
                assert!(confirmed(&fan), "{fan}");
            }
            State::FansForeign => rig.port.state.lock().unwrap().fans = [1; 2],
            _ => {}
        }
        let (rows, sent) = (used(&rig), writes(&rig));
        let refused = limit(&rig, 901, 55).await;
        assert_kept_for_exit(&rig, &refused, rows, sent);
        // Automatic returns the fans OpenBlade holds. For others it only saves
        // the choice, and the performance mode sets them.
        rig.request(fan_request(190, None, 0)).await;
        let performance = rig.set(20, value(2, 1)).await;
        assert!(confirmed(&performance), "{state:?}: {performance}");
        assert_eq!((selectors(&rig), fans(&rig)), ([2; 2], [0; 2]), "{state:?}");
        assert!(!owns(&rig) && !rolled(&rig), "{state:?}");
        let change = limit(&rig, 902, 55).await;
        assert!(confirmed(&change), "{state:?}: {change}");
        stop(&rig).await.unwrap();
    }
}

/// The automatic battery step leaves the exit its space as an explicit change
/// does, and a saved limit it refuses is applied once after HyperBoost is off:
/// by the next renewal while its two retries (`RETRIES`) last. In a longer
/// session no further renewal reads firmware for it, and the next change of
/// the active application applies it.
#[tokio::test]
async fn a_saved_limit_refused_for_the_exit_is_applied_once_hyperboost_is_off() {
    let path = Some(r"C:\Games\Game.exe");
    for long in [false, true] {
        let rig = owned_with(RESERVE + 1000).await;
        let reported = report(&rig, 1, path).await;
        assert_eq!(owed(&rig), None, "{reported}");
        assert!(owns(&rig));
        let policies = || {
            let state = rig.port.state.lock().unwrap();
            let policy = state.sent.iter().filter(|s| (s.0, s.1) == (7, 0x12));
            policy.count()
        };
        let (rows, sent) = (used(&rig), writes(&rig));
        // A save and a renewal answer for the whole report, so the refusal is
        // in the message.
        let refused = |reply: &Value| {
            let message = reply["result"]["message"].as_str().unwrap();
            assert!(message.contains(KEPT_FOR_EXIT), "{reply}");
            assert_eq!((used(&rig), writes(&rig)), (rows, sent), "{reply}");
            assert!(owns(&rig) && !rolled(&rig) && !pending(&rig));
        };
        let mut profiles = rig.files.document("profiles.json")["profiles"].clone();
        profiles["batteryPolicy"]["chargeLimitPercent"] = json!(70);
        refused(&rig.request(update(2, &profiles)).await);
        assert_eq!(owed(&rig), Some(1));
        refused(&report(&rig, 2, path).await);
        assert_eq!(owed(&rig), Some(2));
        if long {
            refused(&report(&rig, 3, path).await);
            assert_eq!(owed(&rig), None);
            let read = super::sent(&rig);
            report(&rig, 4, path).await;
            assert_eq!((super::sent(&rig), used(&rig)), (read, rows));
        }
        let off = hyperboost(&rig, 7, false).await;
        assert!(confirmed(&off) && !owns(&rig), "{off}");
        assert_eq!(policies(), 0);
        for sequence in 5..8 {
            let path = if long && sequence < 7 { None } else { path };
            let reply = report(&rig, sequence, path).await;
            assert_eq!((owed(&rig), policies()), (None, 1), "{long} {reply}");
        }
        assert_eq!(rig.port.state.lock().unwrap().battery_raw, 0x80 | 70);
        assert!(!rolled(&rig) && !pending(&rig));
        stop(&rig).await.unwrap();
    }
}

/// A cancel that sent no setter keeps the room of its enable while it waits
/// (`cancel_retry`), here at the last space the exit does not keep: whether it
/// was refused before anything was sent, after its first readings, or after its
/// Prepared row, which gives the room of the fresh-ID retry back
/// (`Storage::restore_spent_claim`). The later cancel fits in it, and the exit
/// keeps its own and still works.
#[tokio::test]
async fn a_waiting_cancel_and_the_exit_both_keep_their_room() {
    let measured = owned_with(RESERVE * 2).await;
    let on = full_charge(&measured, 901, true).await;
    assert!(confirmed(&on), "{on}");
    let needed = reservation(&measured);
    for refusal in ["admission", "adapter", "prepared"] {
        let rig = owned_with(RESERVE + needed).await;
        let on = full_charge(&rig, 901, true).await;
        assert!(confirmed(&on), "{on}");
        let (reserved, rows, sent) = (charge_reserve(&rig), used(&rig), writes(&rig));
        unplug(&rig);
        match refusal {
            "admission" => rig.custody.controller.store(true, Ordering::Release),
            "adapter" => rig.port.state.lock().unwrap().actual = 15,
            _ => {
                let (custody, reads) = (rig.custody.clone(), AtomicUsize::new(0));
                rig.port.state.lock().unwrap().battery_getter_hook =
                    Some(Arc::new(move |command, _| {
                        if command == 0x8f && reads.fetch_add(1, Ordering::AcqRel) == 1 {
                            custody.controller.store(true, Ordering::Release);
                        }
                    }));
            }
        }
        rig.port.state.lock().unwrap().windows_on_battery = Some(Some(true));
        rig.process_power_source().await.unwrap();
        rig.custody.controller.store(false, Ordering::Release);
        {
            let mut port = rig.port.state.lock().unwrap();
            port.battery_getter_hook = None;
            port.actual = 0;
        }
        assert!(charging(&rig) && owns(&rig) && !rolled(&rig) && !pending(&rig));
        assert_eq!(writes(&rig), sent, "{refusal}");
        // Its own two rows are all that it used.
        let used_by_cancel = used(&rig) - rows;
        assert_eq!(used_by_cancel > 0, refusal == "prepared", "{refusal}");
        let kept = charge_reserve(&rig);
        assert!(kept > 0 && used_by_cancel + kept <= reserved, "{refusal}");
        assert!(left(&rig) - kept >= RESERVE, "{refusal}");
        rig.runtime.end_cancel_pace_for_tests();
        rig.process_power_source().await.unwrap();
        assert!(!charging(&rig) && charge_reserve(&rig) == 0, "{refusal}");
        assert_eq!(writes(&rig), sent + 1, "{refusal}");
        assert!(used(&rig) - rows <= reserved, "{refusal}");
        assert!(owns(&rig) && !rolled(&rig) && !pending(&rig));
        tick(&rig).await;
        assert!(!owns(&rig) && !rolled(&rig) && !pending(&rig));
        stop(&rig).await.unwrap();
    }
}
