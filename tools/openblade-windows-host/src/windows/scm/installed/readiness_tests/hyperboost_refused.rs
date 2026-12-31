//! Owned HyperBoost beside a saved configuration managed quarantines. No
//! request writes then, and the Service's own exits at the battery boundary,
//! a suspend and the Stop still end the session the journal names, in the
//! process that entered it and in one that started over the refused store.
//! Managed ends it at the same points (`QuarantinedConfiguration_AllowsOnlyOwnedHyperBoostLifecycleRestore`,
//! `ReconcileUnexpectedExitAsync`). The destination is always Balanced with
//! Automatic fans, managed's fallback (`HyperBoostRestoreIntent.BalancedAutomatic`):
//! no refused setting is read for it. Managed restores the settings its own
//! journal kept from before HyperBoost when it has them; the native journal
//! keeps none.
use super::*;
use crate::installed::readiness::tests::mutation::refused_stores::{
    Damage, STORES, unknown_member,
};

const REFUSED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";
const DEFAULTS_SHOWN: &str =
    "The saved profiles can't be read, so the profiles shown are OpenBlade's defaults.";
const STAGE: &str = "thermal-mutation.journal.pending";
const UNREAD: &str = "HyperBoost was not exited at Stop: the journal that says whether OpenBlade turned it on can't be read; evidence is retained.";

fn store(files: &MemoryFiles) -> Arc<Storage> {
    Storage::open_with(Box::new(files.clone()), SID, str::eq_ignore_ascii_case).unwrap()
}
/// Every file but the journal, which the exit's own rows extend.
fn kept(files: &MemoryFiles) -> Vec<(String, Vec<u8>)> {
    let files = files.bytes.lock().unwrap();
    let kept = files.iter().filter(|(name, _)| *name != JOURNAL);
    kept.map(|(name, bytes)| (name.clone(), bytes.clone()))
        .collect()
}
const JOURNAL: &str = "thermal-mutation.journal";

/// A process that ended in the HyperBoost it owns, and the next one over what
/// `damage` left, whose firmware reads `selector`. Its first tick activates
/// the console user.
async fn next_process(damage: Damage, selector: u8) -> Rig {
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    damage(&files);
    let rig = restarted_at(files, selector).await;
    tick(&rig).await;
    rig
}
/// The session's own process, whose store `damage` changed beside it.
async fn same_process(damage: Damage) -> Rig {
    let rig = owned_with_cleanup().await;
    damage(&rig.files);
    tick(&rig).await;
    rig
}
async fn owning(damage: Damage, restart: bool) -> Rig {
    let rig = if restart {
        next_process(damage, SELECTOR_HYPERBOOST).await
    } else {
        same_process(damage).await
    };
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    assert!(store(&rig.files).owns_hyperboost());
    rig
}
/// What the exit left: the Balanced pair alone, sent and journaled once, and
/// every other file as it was.
fn assert_exited(
    rig: &Rig,
    case: &str,
    (rows, from): (usize, usize),
    before: &[(String, Vec<u8>)],
) {
    assert_eq!(
        mode_setters(rig, from),
        BALANCED_PAIR.map(|p| p.to_vec()),
        "{case}"
    );
    assert_eq!(selectors(rig), [SELECTOR_BALANCED; 2], "{case}");
    assert_eq!(rig.port.state.lock().unwrap().fans, [0; 2], "{case}");
    assert_eq!(
        rows_after(rig, rows),
        [0, 1, 2, 3, 4, 5].map(|progress| (BALANCED, progress)),
        "{case}"
    );
    assert!(!store(&rig.files).owns_hyperboost(), "{case}");
    assert!(!store(&rig.files).pending(), "{case}");
    assert_eq!(kept(&rig.files), before, "{case}");
}

/// Both requests a user could end or enter it with are refused with
/// managed's text beside every refused store, and neither reads or sends
/// anything. In the session's own process, which admitted its store, the entry
/// it is already in stays a reply without a write.
#[tokio::test]
async fn no_request_changes_hyperboost_beside_a_refused_store() {
    for (name, refused, damage) in STORES {
        for restart in [true, false] {
            if !refused {
                continue;
            }
            let case = format!("{name}, restart {restart}");
            let rig = owning(damage, restart).await;
            let (rows, before) = (journal(&rig).len(), writes(&rig));
            for (n, enabled) in [(21, false), (22, true)] {
                let reply = hyperboost(&rig, n, enabled).await;
                let active = !restart && enabled;
                let expected = if active { 1 } else { 2 };
                assert_eq!(reply["result"]["status"], expected, "{case}: {reply}");
                if restart {
                    assert_eq!(reply["result"]["message"], REFUSED, "{case}");
                }
            }
            assert_eq!(
                (journal(&rig).len(), writes(&rig)),
                (rows, before),
                "{case}"
            );
            assert!(store(&rig.files).owns_hyperboost(), "{case}");
            stop(&rig).await.unwrap();
        }
    }
}

#[tokio::test]
async fn stop_exits_owned_hyperboost_beside_every_store() {
    for (name, refused, damage) in STORES {
        for restart in [true, false] {
            let case = format!("{name}, restart {restart}");
            let rig = owning(damage, restart).await;
            assert_eq!(store(&rig.files).refused(), refused, "{case}");
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            let before = kept(&rig.files);
            stop(&rig).await.unwrap();
            assert_exited(&rig, &case, (rows, from), &before);
        }
    }
}

/// A process that never took the write lease can exit nothing. Its Stop names
/// the HyperBoost the journal gives it, captured or not, beside a valid store
/// as beside a refused one, and with the journal unread it says that instead.
#[tokio::test]
async fn a_stop_without_the_lease_names_the_hyperboost_it_left_on() {
    let refusals: [(&str, Arrange); 4] = [
        ("a controller", |rig| {
            rig.custody.controller.store(true, Ordering::Release);
        }),
        ("a refused activation", |rig| {
            rig.custody.activation_refusal.store(1, Ordering::Release);
        }),
        ("a recovery-only lease", |rig| {
            rig.custody.activation_refusal.store(3, Ordering::Release);
        }),
        ("an unread journal", |rig| {
            let unread = || io::Error::from(io::ErrorKind::PermissionDenied);
            let failures = (0..99).map(|_| unread()).collect();
            *rig.custody.journal_failures.lock().unwrap() = failures;
        }),
    ];
    for (name, refuse) in refusals {
        for damage in [STORES[0].2, unknown_member()] {
            let entered = owned().await;
            let files = entered.files.clone();
            entered.stop_in_hyperboost().await;
            damage(&files);
            let unread = name == "an unread journal";
            let failure = || io::Error::from(io::ErrorKind::PermissionDenied);
            let rig = if unread {
                // Composition reads the journal first.
                Rig::restarted_failing(files, (0..9).map(|_| failure()).collect())
            } else {
                Rig::restarted(files)
            };
            rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
            rig.port.state.lock().unwrap().fans = [0; 2];
            refuse(&rig);
            cleanup(&rig);
            if !unread {
                rig.get().await;
                wired(&rig).await;
                tick(&rig).await;
            }
            let rows = journal(&rig).len();
            assert_eq!(rig.custody.activations.load(Ordering::Acquire), 0);
            let mailbox = MailboxSource::Reader(rig.reader.clone());
            rig.runtime.refuse_stop_hyperboost(&mailbox).unwrap_err();
            let error = stop(&rig).await.unwrap_err().to_string();
            assert_eq!(error == UNREAD, unread, "{name}: {error}");
            assert!(unread || error.contains(NOT_EXITED), "{name}: {error}");
            assert_eq!((journal(&rig).len(), writes(&rig)), (rows, 0), "{name}");
            assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{name}");
        }
    }

    // A reading that showed firmware out of HyperBoost leaves none on, and a
    // journal that names none has nothing to say.
    for owned_before in [true, false] {
        let files = if owned_before {
            let entered = owned().await;
            let files = entered.files.clone();
            entered.stop_in_hyperboost().await;
            files
        } else {
            files_with_game(json!({"pluggedIn":{"performance":2}}))
        };
        // Nobody is signed in, so nothing captures the store.
        let rig = Rig::restarted(files);
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        rig.port.state.lock().unwrap().fans = [0; 2];
        rig.port.state.lock().unwrap().selectors = [if owned_before {
            SELECTOR_BALANCED
        } else {
            SELECTOR_HYPERBOOST
        }; 2];
        cleanup(&rig);
        rig.get().await;
        observed(&rig, 1).await;
        let mailbox = MailboxSource::Reader(rig.reader.clone());
        rig.runtime.refuse_stop_hyperboost(&mailbox).unwrap();
        stop(&rig).await.unwrap();
        assert_eq!(writes(&rig), 0);
    }
}

#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[tokio::test]
async fn a_suspend_exits_owned_hyperboost_beside_every_store() {
    use super::beside_the_keyboard::{keyboard_tick, prepared};
    use crate::installed::readiness::thermal_mutation::HyperBoostCleanupExit as Exit;
    for (name, _, damage) in STORES {
        for restart in [true, false] {
            let case = format!("{name}, restart {restart}");
            let rig = owning(damage, restart).await;
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            let before = kept(&rig.files);
            suspend(&rig);
            keyboard_tick(&rig).await;
            assert_eq!(prepared(&rig).1, Some(Exit::Exited), "{case}");
            assert_exited(&rig, &case, (rows, from), &before);
            // The resume applies nothing from a refused store.
            let after = writes(&rig);
            resume(&rig);
            tick(&rig).await;
            if store(&rig.files).refused() {
                assert_eq!(writes(&rig), after, "{case}");
            }
            rig.origin.stop();
            rig.stop().await;
        }
    }
}

/// The next process beside a refused store owes both handbacks, and makes
/// both. Refused at the Stop, it names both.
#[cfg(feature = "service-keyboard-driver-mode-v1")]
#[tokio::test]
async fn a_stop_hands_back_the_keyboard_and_hyperboost_or_names_both() {
    use super::beside_the_keyboard::owned_with_keyboard;
    for admitted in [true, false] {
        let entered = owned_with_keyboard().await;
        // The files as that process leaves them when it ends here.
        let files = MemoryFiles::default();
        *files.bytes.lock().unwrap() = entered.files.bytes.lock().unwrap().clone();
        entered.origin.stop();
        entered.stop().await;
        unknown_member()(&files);
        let rig = restarted_at(files, SELECTOR_HYPERBOOST).await;
        rig.port.state.lock().unwrap().device_mode = 3;
        tick(&rig).await;
        assert_eq!(rig.custody.activations.load(Ordering::Acquire), 1);
        rig.custody.controller.store(!admitted, Ordering::Release);
        let before = writes(&rig);
        let stopped = stop(&rig).await.map_err(|error| error.to_string());
        let mode = rig.port.state.lock().unwrap().device_mode;
        if admitted {
            assert_eq!((stopped, mode), (Ok(()), 0));
            assert_eq!(selectors(&rig), [SELECTOR_BALANCED; 2]);
            assert!(!store(&rig.files).owns_hyperboost());
        } else {
            let error = stopped.unwrap_err();
            assert!(error.contains("Driver mode was not released"), "{error}");
            assert!(error.contains(NOT_EXITED), "{error}");
            assert_eq!((writes(&rig), mode), (before, 3));
            assert!(store(&rig.files).owns_hyperboost());
        }
    }
}

/// At the battery boundary a refused store exits to the same Balanced, once,
/// and applies nothing after it; a valid one restores its battery preset. The
/// status keeps naming the refusal.
#[tokio::test]
async fn an_unplug_exits_owned_hyperboost_beside_every_store() {
    for (name, refused, damage) in STORES {
        for restart in [true, false] {
            let case = format!("{name}, restart {restart}");
            let rig = owning(damage, restart).await;
            let (rows, from) = (journal(&rig).len(), sent(&rig));
            let before = kept(&rig.files);
            unplug(&rig);
            tick(&rig).await;
            let published = {
                let source = rig.source.lock().await;
                let publication = source.publications().unwrap().borrow().clone();
                serde_json::to_value(&publication.active).unwrap()
            };
            let status = rig.get().await;
            assert!(hyperboost_off(&status), "{case}: {status}");
            if refused {
                // The status the exit itself publishes names the refusal.
                let message = published["message"].as_str().unwrap();
                assert!(message.contains(DEFAULTS_SHOWN), "{case}: {message}");
                assert_exited(&rig, &case, (rows, from), &before);
                assert_eq!(performance(&status), 1, "{case}: {status}");
                let message = status["status"]["message"].as_str().unwrap();
                assert!(message.starts_with(REFUSED), "{case}: {message}");
            } else {
                assert_eq!(performance(&status), &saved_battery_performance(&rig));
                assert!(!store(&rig.files).owns_hyperboost(), "{case}");
            }
            let after = writes(&rig);
            unlock(&rig);
            tick(&rig).await;
            assert_eq!(writes(&rig), after, "{case}");
            stop(&rig).await.unwrap();
            assert_eq!(writes(&rig), after, "{case}");
        }
    }
}

/// On AC the refused store's tick leaves the owned session alone, and a
/// HyperBoost native did not enter stays at every boundary.
#[tokio::test]
async fn a_refused_store_exits_only_the_owned_session_at_its_boundary() {
    let rig = owning(unknown_member(), true).await;
    let before = writes(&rig);
    unlock(&rig);
    tick(&rig).await;
    assert_eq!(writes(&rig), before);
    stop(&rig).await.unwrap();

    let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
    unknown_member()(&files);
    let rig = restarted_at(files, SELECTOR_HYPERBOOST).await;
    tick(&rig).await;
    unplug(&rig);
    tick(&rig).await;
    stop(&rig).await.unwrap();
    assert_eq!(writes(&rig), 0);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
}

/// Firmware already out of HyperBoost at the next process's first reading:
/// its first tick takes the lease and settles the entry, nothing is sent, and
/// no boundary finds anything left to do.
#[tokio::test]
async fn a_refused_store_settles_an_entry_firmware_already_left() {
    for at_stop in [true, false] {
        let entered = owned().await;
        let files = entered.files.clone();
        entered.stop_in_hyperboost().await;
        unknown_member()(&files);
        let rows = journal(&entered).len();
        let rig = restarted_at(files, SELECTOR_BALANCED).await;
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)]);
        if !at_stop {
            unplug(&rig);
            tick(&rig).await;
        }
        stop(&rig).await.unwrap();
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{at_stop}");
        assert_eq!(writes(&rig), 0, "{at_stop}");
        assert!(!store(&rig.files).owns_hyperboost(), "{at_stop}");
    }
}

/// A refused store journals the exit's rows and no other, though the files
/// it opened over are gone.
#[tokio::test]
async fn a_refused_store_journals_only_the_exit() {
    use openblade_domain::thermal_mutation::{Destination, Preset, Progress};
    let entered = owned().await;
    let files = entered.files.clone();
    entered.stop_in_hyperboost().await;
    unknown_member()(&files);
    let refused = store(&files);
    let owner = refused.hyperboost_owner().unwrap();
    files.profiles(2);
    let rows = files.read(JOURNAL).unwrap();
    let requesting = |storage: &Storage, destination, requested, progress| {
        let request = "aaaaaaaa-bbbb-cccc-dddd-000000000099";
        let intent = "0".repeat(64);
        let (pid, session) = (owner.caller_pid, owner.session);
        let owner = &owner.owner;
        storage.record(
            request,
            owner,
            destination,
            &intent,
            &requested,
            pid,
            session,
            progress,
            tokio::time::Instant::now(),
        )
    };
    let record =
        |storage: &Storage, destination, progress| requesting(storage, destination, None, progress);
    for preset in [Preset::Performance, Preset::Silent, Preset::BatterySaver] {
        let destination = Destination::Preset(preset);
        assert!(record(&refused, destination, Progress::Prepared).is_err());
    }
    // Nor an entry, nor a request for the exit's own Balanced, which the
    // repaired store takes.
    assert!(record(&refused, Destination::HyperBoost, Progress::Prepared).is_err());
    let balanced = Destination::Preset(Preset::Balanced);
    let chosen = Some(crate::installed::readiness::thermal_storage::Override {
        value: 1,
        lifetime: 1,
        custom_performance: None,
        gpu_clock_tuning: None,
    });
    assert!(requesting(&refused, balanced, chosen.clone(), Progress::Prepared).is_err());
    let repaired = MemoryFiles::default();
    *repaired.bytes.lock().unwrap() = files.bytes.lock().unwrap().clone();
    requesting(&store(&repaired), balanced, chosen, Progress::Prepared).unwrap();
    assert!(refused.save(None, 0).is_err());
    assert!(refused.save_fan(None, None, 0).is_err());
    assert_eq!(files.read(JOURNAL).unwrap(), rows);

    // The settlement passes, and once nothing is owned not even Balanced does.
    let settlement = "aaaaaaaa-bbbb-cccc-dddd-000000000098";
    let entry = refused.hyperboost_entry().unwrap();
    assert!(refused.settle_hyperboost(&entry, settlement).unwrap());
    assert!(!refused.owns_hyperboost());
    assert!(record(&refused, balanced, Progress::Prepared).is_err());
    // The same row in the repaired store a restart reads.
    record(&store(&files), balanced, Progress::Prepared).unwrap();
}

/// A journal no one can read is a doubt: the Stop fails and says HyperBoost
/// was not exited, and nothing is sent. A reading that showed firmware out of
/// HyperBoost leaves no doubt.
#[tokio::test]
async fn an_unread_journal_beside_a_refused_store_fails_the_stop() {
    let journals: [(&str, Damage); 2] = [
        ("an unpublished stage", |files| files.put(STAGE, json!({}))),
        ("no journal", |files| {
            let mut files = files.bytes.lock().unwrap();
            files.insert(JOURNAL.into(), b"not a journal\n".to_vec());
        }),
    ];
    for (name, damage) in journals {
        for selector in [SELECTOR_HYPERBOOST, SELECTOR_BALANCED] {
            for origin_lost in [false, true] {
                let case = format!("{name}, {selector}, {origin_lost}");
                let rig = next_process(unknown_member(), selector).await;
                damage(&rig.files);
                rig.custody.other_storage.store(true, Ordering::Release);
                unlock(&rig);
                tick(&rig).await;
                let status = rig.get().await;
                let message = status["status"]["message"].as_str().unwrap();
                assert!(message.starts_with(REFUSED), "{case}: {message}");
                let before = writes(&rig);
                #[cfg(feature = "service-keyboard-driver-mode-v1")]
                if selector == SELECTOR_HYPERBOOST {
                    use super::beside_the_keyboard::{keyboard_tick, prepared};
                    use crate::installed::readiness::thermal_mutation::HyperBoostCleanupExit as Exit;
                    suspend(&rig);
                    keyboard_tick(&rig).await;
                    assert_eq!(prepared(&rig).1, Some(Exit::Unknown), "{case}");
                    resume(&rig);
                }
                let mailbox = MailboxSource::Reader(rig.reader.clone());
                let stopped = if origin_lost {
                    rig.runtime.refuse_stop_hyperboost(&mailbox)
                } else {
                    stop(&rig).await
                };
                match stopped {
                    Ok(()) => assert_eq!(selector, SELECTOR_BALANCED, "{case}"),
                    Err(error) => {
                        assert_eq!(selector, SELECTOR_HYPERBOOST, "{case}: {error}");
                        assert_eq!(error.to_string() == UNREAD, !origin_lost, "{case}: {error}");
                    }
                }
                assert_eq!(writes(&rig), before, "{case}");
                if origin_lost {
                    let _ = stop(&rig).await;
                }
            }
        }
    }
}

/// The manual fans an earlier process left and whose owner is gone are the
/// same to a Stop beside a refused store as beside a valid one: ownership of
/// them is the process's own, as managed's is.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn manual_fans_of_an_earlier_process_stop_alike_beside_a_refused_store() {
    let mut left = Vec::new();
    for damage in [STORES[0].2, unknown_member()] {
        let entered = fan_rig_files(
            0,
            0,
            files_with_game(json!({"pluggedIn":{"performance":2}})),
        );
        fresh_observe(&entered).await;
        let fans = entered.request(fan_request(1, Some(1), 3700)).await;
        assert_eq!(fans["result"]["status"], 1, "{fans}");
        // The journal as that process leaves it when it ends here.
        let files = MemoryFiles::default();
        *files.bytes.lock().unwrap() = entered.files.bytes.lock().unwrap().clone();
        entered.stop().await;
        damage(&files);
        let rig = restarted_at(files, SELECTOR_BALANCED).await;
        rig.port.state.lock().unwrap().fans = [1; 2];
        assert!(store(&rig.files).outstanding_fan());
        let rows = journal(&rig).len();
        let stopped = stop(&rig).await.map_err(|error| error.to_string());
        left.push((stopped, writes(&rig), rows_after(&rig, rows).len()));
    }
    assert_eq!(left[0], left[1]);
}
