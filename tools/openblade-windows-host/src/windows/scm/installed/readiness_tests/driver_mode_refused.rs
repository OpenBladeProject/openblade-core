//! Keyboard Driver mode an earlier process claimed, beside every saved
//! configuration managed quarantines and a valid one. The next process takes
//! the write lease at its first activation only for what is owed
//! (`Runtime::take_owed_lease`), hands the keyboard back at a suspend and at
//! the Stop, and claims nothing over a refused store. A Stop that left the
//! mode on says so. Managed's release checks no configuration
//! (`ReleaseDriverModeCoreAsync`).
use super::super::driver_mode_record_model::RECORD;
use super::super::refused_stores::{Damage, STORES, unknown_member};
use super::*;
use openblade_domain::driver_mode_history::{Record, State};
use openblade_domain::power_setting::PowerSetting;

const LEFT: &str = "The keyboard's Driver mode was not released at Stop; its record is retained.";
const UNREAD: &str = "The keyboard's Driver mode was not released at Stop: the record that says whether OpenBlade turned it on can't be read; evidence is retained.";

/// The files of a process that ended while it held Driver mode, after
/// `damage`.
async fn claimed(damage: Damage) -> MemoryFiles {
    let (rig, _) = owner_rig(NORMAL).await;
    tick(&rig).await;
    assert_eq!((mode(&rig), state(&rig)), (DRIVER, Some(State::Owned)));
    damage(&rig.files);
    rig.files.clone()
}
/// The next process over `files`, before its lifecycle's first pass.
async fn started(files: MemoryFiles) -> (Rig, Rc<Cell<bool>>) {
    wired(Rig::restarted(files), DRIVER).await
}
async fn next_process(damage: Damage) -> Rig {
    let (rig, _) = started(claimed(damage).await).await;
    wire_lifecycle(&rig).await;
    rig
}
/// The claiming process itself, whose next capture opens what `damage` left.
async fn same_process(damage: Damage) -> Rig {
    let (rig, _) = owner_rig(NORMAL).await;
    tick(&rig).await;
    damage(&rig.files);
    rig.custody.other_storage.store(true, Ordering::Release);
    wire_lifecycle(&rig).await;
    rig
}
fn state(rig: &Rig) -> Option<State> {
    let bytes = rig.files.read(RECORD).unwrap()?;
    Some(Record::parse(&bytes).unwrap().state())
}
fn commands(rig: &Rig, from: usize) -> Vec<u8> {
    let sent = keyboard(rig);
    sent[from..].iter().map(|(command, ..)| *command).collect()
}
fn activations(rig: &Rig) -> usize {
    rig.custody.activations.load(Ordering::Acquire)
}
/// The Stop's keyboard step: its outcome and what it reports.
async fn stop(rig: &Rig) -> (Option<Release>, Option<String>) {
    let stopped = rig.held(HeldClock::CatchUp, Box::pin(stopping(rig))).await;
    let error = stopped.err().map(|error| error.to_string());
    (rig.runtime.driver_mode_release(), error)
}
/// Windows reports battery, with its power notice.
fn unplug(rig: &Rig) {
    rig.port.state.lock().unwrap().actual = 0;
    rig.metadata.store(1, Ordering::Release);
    Fresh::power_generation(rig.custody.as_ref());
    rig.custody.lifecycle.ingress(POWER, 10);
}
fn display_off(rig: &Rig) {
    let off = PowerSetting::ConsoleDisplay(0);
    rig.custody.lifecycle.notice(POWER, 0x8013, Some(off));
}

/// The Stop restores Normal by the exact release, beside every store, in the
/// claiming process and in the next one.
#[tokio::test]
async fn a_stop_releases_the_keyboard_beside_every_store() {
    for (name, refused, damage) in STORES {
        for restart in [true, false] {
            let case = format!("{name}, restart {restart}");
            let rig = if restart {
                next_process(damage).await
            } else {
                same_process(damage).await
            };
            assert_eq!(activations(&rig), 1, "{case}");
            let from = keyboard(&rig).len();
            if restart {
                assert_eq!(from, 0, "{case}");
            }
            // Over a refused store the steps read and claim nothing.
            for _ in 0..2 {
                later(&rig).await;
            }
            if refused {
                assert_eq!(commands(&rig, from), [0u8; 0], "{case}");
            }
            let from = keyboard(&rig).len();
            assert_eq!(stop(&rig).await, (Some(Release::Restored), None), "{case}");
            assert_eq!(commands(&rig, from), [0x84, 0x04, 0x84], "{case}");
            assert_eq!((mode(&rig), state(&rig)), (NORMAL, Some(State::Clear)));
        }
    }
}

/// A suspend releases it too. Over a refused store nothing takes the mode
/// back after the resume.
#[tokio::test]
async fn a_suspend_releases_the_keyboard_beside_every_store() {
    for (name, refused, damage) in STORES {
        for restart in [true, false] {
            let case = format!("{name}, restart {restart}");
            let rig = if restart {
                next_process(damage).await
            } else {
                same_process(damage).await
            };
            suspend(&rig);
            tick(&rig).await;
            assert_eq!(prepared(&rig), Some(Release::Restored), "{case}");
            assert_eq!((mode(&rig), state(&rig)), (NORMAL, Some(State::Clear)));
            rig.custody.lifecycle.ingress(POWER, RESUME);
            lifecycle_tick(&rig).await;
            later(&rig).await;
            let expected = if refused { NORMAL } else { DRIVER };
            assert_eq!(mode(&rig), expected, "{case}");
            assert_eq!(stop(&rig).await.1, None, "{case}");
            assert_eq!(mode(&rig), NORMAL, "{case}");
        }
    }
}

/// Neither the battery boundary nor a display-off releases the keyboard, as
/// in managed, and the Stop after them still does.
#[tokio::test]
async fn battery_and_display_off_leave_the_release_to_the_stop() {
    for (name, refused, damage) in STORES {
        if !refused {
            continue;
        }
        for boundary in [unplug, display_off] {
            let rig = next_process(damage).await;
            boundary(&rig);
            lifecycle_tick(&rig).await;
            later(&rig).await;
            assert_eq!(commands(&rig, 0), [0u8; 0], "{name}");
            assert_eq!((mode(&rig), state(&rig)), (DRIVER, Some(State::Owned)));
            assert_eq!(stop(&rig).await, (Some(Release::Restored), None), "{name}");
            assert_eq!(mode(&rig), NORMAL, "{name}");
        }
    }
}

/// The lease is taken for an owed handback and nothing else: with no record,
/// or one an earlier process settled, a process over a refused store opens no
/// owner run at any boundary, and its Stop has nothing to name.
#[tokio::test]
async fn nothing_owed_takes_no_lease_beside_a_refused_store() {
    for (name, _, damage) in STORES.into_iter().filter(|(_, refused, _)| *refused) {
        for settled in [false, true] {
            let case = format!("{name}, settled {settled}");
            let files = MemoryFiles::default();
            files.profiles(1);
            if settled {
                let (earlier, _) = owner_rig(NORMAL).await;
                tick(&earlier).await;
                assert_eq!(release(&earlier).await, Some(Release::Restored));
                assert_eq!(state(&earlier), Some(State::Clear));
                let record = earlier.files.read(RECORD).unwrap().unwrap();
                files.bytes.lock().unwrap().insert(RECORD.into(), record);
            }
            damage(&files);
            let (rig, _) = started(files).await;
            wire_lifecycle(&rig).await;
            for boundary in [unplug, display_off] {
                boundary(&rig);
                lifecycle_tick(&rig).await;
                later(&rig).await;
            }
            assert_eq!(activations(&rig), 0, "{case}");
            assert_eq!(stop(&rig).await.1, None, "{case}");
            assert!(keyboard(&rig).is_empty(), "{case}");
            assert_eq!(rig.port.state.lock().unwrap().writes, 0, "{case}");
        }
    }
}

/// A release that is not admitted keeps the claim, sends nothing, and fails
/// the Stop with what was left on. A process that activated its lease beside a
/// valid store maintains the mode itself, and its refusal stays a diagnostic
/// (`a_refused_release_does_not_fail_the_stop`).
#[tokio::test]
async fn a_stop_names_the_driver_mode_it_left_on() {
    type Refuse = fn(&Rig, &Cell<bool>);
    // (case, before the first activation, beside a valid store as well)
    let refusals: &[(&str, bool, bool, Refuse)] = &[
        ("a controller at the start", true, true, |rig, _| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("a controller at the Stop", false, false, |rig, _| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("a controller after the capture", true, true, |rig, _| {
            rig.custody.refuse_at.store(1, Ordering::Release);
        }),
        ("a refused activation", true, true, |rig, _| {
            rig.custody.activation_refusal.store(1, Ordering::Release);
        }),
        ("a recovery-only lease", true, true, |rig, _| {
            rig.custody.activation_refusal.store(3, Ordering::Release);
        }),
        ("nobody signed in", true, true, |_, named| named.set(false)),
        ("an unread journal", true, false, |rig, _| {
            rig.files.put("thermal-mutation.journal.pending", json!({}));
            rig.custody.other_storage.store(true, Ordering::Release);
        }),
        #[cfg(feature = "service-fan-stop-v1")]
        ("a Fan Stop fence", true, true, |rig, _| {
            use openblade_domain::fan_stop::reservation::StartupDisposition;
            super::super::fan_stop::fence(rig, StartupDisposition::Unresolved);
        }),
    ];
    for &(case, at_start, with_valid, refuse) in refusals {
        for valid in [true, false] {
            if valid && !with_valid {
                continue;
            }
            let damage = if valid { STORES[0].2 } else { unknown_member() };
            let files = claimed(damage).await;
            let record = files.read(RECORD).unwrap();
            let (rig, named) = started(files).await;
            if at_start {
                refuse(&rig, &named);
            }
            wire_lifecycle(&rig).await;
            if !at_start {
                refuse(&rig, &named);
            }
            assert_eq!(activations(&rig), usize::from(!at_start), "{case}");
            let stopped = stop(&rig).await;
            let expected = match case {
                "a Fan Stop fence" | "an unread journal" => Release::Unsettled,
                _ => Release::Unadmitted,
            };
            let left = (Some(expected), Some(LEFT.to_string()));
            assert_eq!(stopped, left, "{case}, valid {valid}");
            assert!(keyboard(&rig).is_empty(), "{case}");
            assert_eq!(mode(&rig), DRIVER, "{case}");
            assert_eq!(rig.files.read(RECORD).unwrap(), record, "{case}");
        }
    }
}

/// A release whose claim could not be written closes the record over the mode
/// it left on, which the Stop names beside a refused store.
#[tokio::test]
async fn a_release_that_could_not_write_its_claim_fails_the_stop() {
    let rig = next_process(unknown_member()).await;
    let refused = super::super::driver_mode_record_model::Fault::Refused;
    rig.custody.driver_mode.fail(1, refused);
    let left = (Some(Release::Unrecorded), Some(LEFT.to_string()));
    assert_eq!(stop(&rig).await, left);
    assert_eq!(commands(&rig, 0), [0x84]);
    assert_eq!((mode(&rig), state(&rig)), (DRIVER, Some(State::Owned)));
}

const UNREADABLE: &[u8] = b"not a record";
/// Replaces the Driver-mode record of `files` with one that cannot be read.
fn unreadable(files: &MemoryFiles) {
    let mut held = files.bytes.lock().unwrap();
    held.insert(RECORD.into(), UNREADABLE.to_vec());
}

/// A record that cannot be read may hide a claim, so the Stop reads the mode
/// itself, once, and never writes it. Normal leaves nothing to hand back.
/// Driver, a failed read and a refused one fail the Stop with the reason. The
/// file stays as it is, for Setup. The reading neither waits for the pause after
/// unanswered thermal reads nor counts as one (`thermal_pause`).
#[tokio::test]
async fn a_stop_beside_an_unread_record_reads_the_mode_and_writes_nothing() {
    type Arrange = fn(&Rig);
    let cases: [(&str, Arrange, Release, &[u8]); 4] = [
        ("Normal", |_| {}, Release::NotDriver, &[0x84]),
        (
            "Driver",
            |rig| rig.port.state.lock().unwrap().device_mode = DRIVER,
            Release::Unrecorded,
            &[0x84],
        ),
        (
            "a failed read",
            |rig| rig.port.state.lock().unwrap().device_mode_mute = true,
            Release::Unconfirmed,
            &[0x84],
        ),
        (
            "a controller",
            |rig| rig.custody.controller.store(true, Ordering::Release),
            Release::Unadmitted,
            &[],
        ),
    ];
    for (damage, paused) in [(STORES[0].2, false), (unknown_member(), true)] {
        for (case, arrange, release, sent) in cases {
            let files = claimed(damage).await;
            unreadable(&files);
            let (rig, _) = started(files).await;
            wire_lifecycle(&rig).await;
            // Its reading needs the lease, as a release does. A suspend reads
            // nothing beside such a record: only the Stop reports.
            assert_eq!(activations(&rig), 1, "{case}");
            suspend(&rig);
            tick(&rig).await;
            assert_eq!(prepared(&rig), Some(Release::Unrecorded), "{case}");
            rig.custody.lifecycle.ingress(POWER, RESUME);
            assert!(keyboard(&rig).is_empty(), "{case}");
            rig.port.state.lock().unwrap().device_mode = NORMAL;
            arrange(&rig);
            if paused {
                rig.reader.pause_thermal_reads_for_tests();
            }
            let left = (release != Release::NotDriver).then(|| UNREAD.to_string());
            assert_eq!(stop(&rig).await, (Some(release), left), "{case}");
            assert_eq!(commands(&rig, 0), sent, "{case}");
            assert_eq!(rig.reader.thermal_pause_holds_for_tests(), paused, "{case}");
            let unanswered = rig.reader.thermal_read_unanswered_for_tests();
            assert_eq!(unanswered, paused, "{case}");
            assert_eq!(rig.files.read(RECORD).unwrap(), Some(UNREADABLE.to_vec()));
        }
    }
}

/// Lost origin trust can authorize neither the release nor the reading beside
/// an unread record: both keep the files and fail the Stop.
#[tokio::test]
async fn a_lost_origin_fails_the_stop() {
    let files = claimed(unknown_member()).await;
    unreadable(&files);
    let (rig, _) = started(files).await;
    let lost = rig.runtime.refuse_release_driver_mode(&mailbox(&rig));
    assert_eq!(lost.unwrap_err().to_string(), UNREAD);
    assert!(keyboard(&rig).is_empty());
    let rig = next_process(unknown_member()).await;
    let lost = rig.runtime.refuse_release_driver_mode(&mailbox(&rig));
    assert_eq!(lost.unwrap_err().to_string(), LEFT);
    assert_eq!(mode(&rig), DRIVER);
    assert_eq!(rig.runtime.driver_mode_release(), Some(Release::OriginLost));
}

/// An acquire an earlier process left in doubt is owed as a claim is: the
/// release's own reading resolves it, and Driver mode is released.
#[tokio::test]
async fn an_acquire_in_doubt_is_released_beside_a_refused_store() {
    let (earlier, _) = owner_rig(NORMAL).await;
    earlier.port.state.lock().unwrap().device_mode_fail_set = true;
    tick(&earlier).await;
    assert_eq!(state(&earlier), Some(State::AcquireIntent));
    unknown_member()(&earlier.files);
    let (rig, _) = started(earlier.files.clone()).await;
    wire_lifecycle(&rig).await;
    assert_eq!(activations(&rig), 1);
    assert_eq!(stop(&rig).await, (Some(Release::Restored), None));
    assert_eq!((mode(&rig), state(&rig)), (NORMAL, Some(State::Clear)));
}

/// A release an earlier process left in doubt stays in doubt until a read
/// resolves it, and that read needs no console capture: a Stop before it
/// sends nothing and says so, one after it restores Normal.
#[tokio::test]
async fn a_release_in_doubt_is_resolved_beside_a_refused_store() {
    for resolved in [false, true] {
        let (earlier, _) = owner_rig(NORMAL).await;
        tick(&earlier).await;
        earlier.port.state.lock().unwrap().device_mode_bad_ack = true;
        assert_eq!(release(&earlier).await, Some(Release::Unconfirmed));
        assert_eq!(state(&earlier), Some(State::ReleaseIntent));
        unknown_member()(&earlier.files);
        let (rig, _) = started(earlier.files.clone()).await;
        wire_lifecycle(&rig).await;
        assert_eq!(activations(&rig), 1);
        if resolved {
            observe(&rig).await;
            record(&rig, DeviceMode::Driver);
            step(&rig).await;
            assert_eq!(state(&rig), Some(State::Owned));
            assert!(keyboard(&rig).is_empty());
            assert_eq!(stop(&rig).await, (Some(Release::Restored), None));
            assert_eq!(mode(&rig), NORMAL);
        } else {
            let left = (Some(Release::Uncertain), Some(LEFT.to_string()));
            assert_eq!(stop(&rig).await, left);
            assert!(keyboard(&rig).is_empty());
            assert_eq!(state(&rig), Some(State::ReleaseIntent));
        }
    }
}
