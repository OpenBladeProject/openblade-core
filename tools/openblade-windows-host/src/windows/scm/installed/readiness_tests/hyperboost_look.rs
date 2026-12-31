//! HyperBoost whose open row a look closed (`fan::settlement`): an entry it
//! proved leaves at every boundary as a confirmed one does, unless a reading
//! since the entry showed the laptop out of HyperBoost, which leaves it to the
//! user, and an exit that stopped at the Balanced it writes before a battery mode closes there.
use super::*;

/// An entry whose setters were all acknowledged and whose final read got no
/// reply. Every reading before it showed another mode.
async fn unread_entry() -> Rig {
    let rig = applied_game().await;
    cleanup(&rig);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.writes = 0;
        state.final_read_timeout = true;
    }
    let out = hyperboost(&rig, 1, true).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    rig.port.state.lock().unwrap().final_read_timeout = false;
    left_open(&rig, 4);
    assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
    rig
}
fn left_open(rig: &Rig, progress: u64) {
    assert_eq!(journal(rig).last().unwrap()["progress"], progress);
    assert!(pending(rig));
}
async fn look(rig: &Rig) {
    let settle = rig.source.lock().await.settle_open_row().unwrap();
    rig.held(HeldClock::Keep, settle).await.unwrap();
}
async fn look_again(rig: &Rig) {
    rig.runtime
        .age_row_look(crate::installed::readiness::thermal_mutation::ROW_LOOK_PACE);
    look(rig).await;
}
/// Looks until one closes the row: one that a slow host leaves too little time
/// concludes nothing.
async fn look_until_closed(rig: &Rig) {
    for _ in 0..5 {
        look_again(rig).await;
        if !pending(rig) {
            return;
        }
    }
}
/// Owned HyperBoost, by a look or by the entry's own final read.
pub(super) async fn entered(looked: bool) -> Rig {
    if !looked {
        return owned_with_cleanup().await;
    }
    let rig = unread_entry().await;
    look(&rig).await;
    let last = journal(&rig).pop().unwrap();
    assert_eq!(last["progress"], 90, "{last}");
    assert_eq!(last["reconciled"]["of"], 4, "{last}");
    assert!(!pending(&rig) && owns(&rig));
    rig
}
/// What a boundary left: the modes, the setters and rows since `(sent, rows)`,
/// and whether HyperBoost is owned, a row open or a reconciliation owed.
#[derive(Debug, PartialEq)]
pub(super) struct Left {
    selectors: [u8; 2],
    setters: Vec<Vec<u8>>,
    rows: Vec<(i64, u64)>,
    owns: bool,
    pending: bool,
    owed: bool,
}
pub(super) fn left(rig: &Rig, (from, rows): (usize, usize)) -> Left {
    Left {
        selectors: selectors(rig),
        setters: mode_setters(rig, from),
        rows: rows_after(rig, rows),
        owns: owns(rig),
        pending: pending(rig),
        owed: owed(rig).is_some(),
    }
}

/// The readings before an entry say nothing about it, so the HyperBoost a look
/// proved is left at the Stop, a suspend and an unplug with the setters and
/// rows of a confirmed entry (`display_off` has the fourth).
#[tokio::test]
async fn an_entry_a_look_proved_is_left_as_a_confirmed_one() {
    for boundary in ["stop", "suspend", "unplug"] {
        let mut both = Vec::new();
        for looked in [false, true] {
            let rig = entered(looked).await;
            let at = (sent(&rig), journal(&rig).len());
            match boundary {
                "stop" => stop(&rig).await.unwrap(),
                "suspend" => {
                    suspend(&rig);
                    exit_for_suspend(&rig).await;
                }
                _ => {
                    unplug(&rig);
                    tick(&rig).await;
                }
            }
            let left = left(&rig, at);
            assert_ne!(left.selectors, [SELECTOR_HYPERBOOST; 2], "{boundary}");
            assert!(!left.owns && !left.pending, "{boundary} {looked}");
            assert!(left.setters.len() >= 2, "{boundary} {looked}");
            both.push(left);
        }
        assert_eq!(both[0], both[1], "{boundary}");
    }
}

/// An entry a look proved, which the laptop then left outside OpenBlade, is
/// settled as a confirmed one is: the store stays usable.
#[tokio::test]
async fn an_entry_a_look_proved_is_settled_once_the_laptop_left_it() {
    for looked in [false, true] {
        let rig = entered(looked).await;
        let rows = journal(&rig).len();
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        suspend(&rig);
        exit_for_suspend(&rig).await;
        assert_eq!(rows_after(&rig, rows), UNOWNED[1..], "{looked}");
        assert!(!owns(&rig) && !pending(&rig), "{looked}");
        assert!(!rig.storage.pending(), "{looked}");
        stop(&rig).await.unwrap();
    }
}

/// The journal of a process whose look proved the entry names the owner to
/// the next one, whose own Stop leaves HyperBoost.
#[tokio::test]
async fn the_next_start_owns_an_entry_a_look_proved() {
    let rig = entered(true).await;
    let restarted = restarted_at(rig.files.clone(), SELECTOR_HYPERBOOST).await;
    assert!(owns(&restarted));
    let from = sent(&restarted);
    stop(&restarted).await.unwrap();
    assert_eq!(
        mode_setters(&restarted, from),
        BALANCED_PAIR.map(|pair| pair.to_vec())
    );
    assert!(!owns(&restarted));
}

/// How firmware showed itself out of HyperBoost after an entry's setters,
/// before a look found HyperBoost on.
#[derive(Clone, Copy, Debug)]
enum Seen {
    /// The entry's own final read.
    FinalRead,
    /// A published reading.
    Status,
    /// A look that found another mode.
    Look,
    /// The first of a look's two readings.
    FirstOfALook,
}

/// The boundaries that leave owned HyperBoost, but for the Stop that ends
/// each case, and none of them.
const CROSSED: &[Option<(&str, Change)>] = &[
    None,
    Some(("unplug", |rig| unplug(rig))),
    Some(("suspend", |rig| suspend(rig))),
    #[cfg(feature = "service-lighting-policy-v1")]
    Some(("display-off", |rig| display(rig, 0))),
];

/// HyperBoost that appears after a reading showed the laptop out of it may be
/// somebody else's, so a look makes no owner of it: the row closes with the end
/// of the ownership it would name, no boundary, no Stop and no later process
/// leaves that HyperBoost, and the user can (`Tracker::left_since_submission`).
#[tokio::test]
async fn an_entry_read_as_off_in_between_makes_no_owner() {
    for seen in [
        Seen::FinalRead,
        Seen::Status,
        Seen::Look,
        Seen::FirstOfALook,
    ] {
        for &crossed in CROSSED {
            let rig = if let Seen::FinalRead = seen {
                let rig = applied_game().await;
                cleanup(&rig);
                {
                    let mut state = rig.port.state.lock().unwrap();
                    state.reads_after = Some((state.writes + 2, SELECTOR_BALANCED, 0));
                }
                let out = hyperboost(&rig, 1, true).await;
                assert_eq!(out["result"]["status"], 2, "{out}");
                rig.port.state.lock().unwrap().reads_after = None;
                left_open(&rig, 4);
                rig
            } else {
                unread_entry().await
            };
            let show = |selector| rig.port.state.lock().unwrap().selectors = [selector; 2];
            match seen {
                Seen::FinalRead => {}
                Seen::Status => {
                    show(SELECTOR_BALANCED);
                    observed(&rig, 1).await;
                }
                Seen::Look => {
                    // The entry started from Performance.
                    show(SELECTOR_BALANCED);
                    look(&rig).await;
                }
                Seen::FirstOfALook => {
                    rig.port.state.lock().unwrap().zone_replies =
                        [[SELECTOR_BALANCED, 0]; 2].into();
                    look(&rig).await;
                }
            }
            left_open(&rig, 4);
            show(SELECTOR_HYPERBOOST);
            let rows = journal(&rig).len();
            look_until_closed(&rig).await;
            assert_eq!(rows_after(&rig, rows), UNOWNED, "{seen:?}");
            assert!(!pending(&rig) && !owns(&rig), "{seen:?}");
            assert!(!rig.storage.pending() && !rig.storage.owns_hyperboost());
            leaves_it_to_the_user(&rig, crossed, &format!("{seen:?}")).await;
        }
    }
}
/// HyperBoost that a look found and nobody owns: no boundary, no Stop and no
/// later process leaves it, and the user can.
async fn leaves_it_to_the_user(rig: &Rig, crossed: Option<(&str, Change)>, case: &str) {
    let (from, rows) = (sent(rig), journal(rig).len());
    let Some((boundary, cross)) = crossed else {
        // The user's own exit, as from any HyperBoost.
        let out = hyperboost(rig, 9, false).await;
        assert_eq!(out["result"]["status"], 1, "{case}: {out}");
        assert_eq!(selectors(rig), [SELECTOR_PERFORMANCE; 2], "{case}");
        assert!(!pending(rig) && !owns(rig), "{case}");
        return;
    };
    let case = format!("{case}, {boundary}");
    #[cfg(feature = "service-lighting-policy-v1")]
    super::display_off::watched(rig).await;
    cross(rig);
    super::settlement::ticks(rig).await;
    assert_eq!(journal(rig).len(), rows, "{case}");
    stop(rig).await.unwrap();
    assert_eq!(selectors(rig), [SELECTOR_HYPERBOOST; 2], "{case}");
    assert_eq!(journal(rig).len(), rows, "{case}");
    assert!(!owns(rig), "{case}");
    // The next process finds it on and leaves it, too.
    let next = restarted_at(rig.files.clone(), SELECTOR_HYPERBOOST).await;
    super::settlement::ticks(&next).await;
    assert!(!owns(&next) && !pending(&next), "{case}");
    let at = sent(&next);
    stop(&next).await.unwrap();
    assert_eq!(mode_setters(&next, at), Vec::<Vec<u8>>::new(), "{case}");
    assert_eq!(selectors(&next), [SELECTOR_HYPERBOOST; 2], "{case}");
    assert_eq!(mode_setters(rig, from), Vec::<Vec<u8>>::new(), "{case}");
}

/// An entry that stopped at `of`: after a setter without its acknowledgement (1
/// and 3), or between its two setters (2). HyperBoost is on both fans, and no
/// reading since the first setter showed another mode.
async fn unacknowledged(of: u64) -> Rig {
    let rig = applied_game().await;
    cleanup(&rig);
    let actual = {
        let mut state = rig.port.state.lock().unwrap();
        state.writes = 0;
        if of == 2 {
            state.change_power = Some((state.power_reads + 3, 0));
        } else {
            state.corrupt_ack = Some(of.div_ceil(2) as usize);
        }
        state.actual
    };
    let out = hyperboost(&rig, 1, true).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    {
        let mut state = rig.port.state.lock().unwrap();
        assert_eq!(state.writes as u64, of.div_ceil(2), "{of}");
        (state.change_power, state.corrupt_ack) = (None, None);
        state.actual = actual;
        state.selectors = [SELECTOR_HYPERBOOST; 2];
    }
    left_open(&rig, of);
    rig
}

/// HyperBoost that a look finds after a setter without its acknowledgement
/// closes the entry with one row that names no owner, whichever step it stopped
/// at: OpenBlade never leaves that HyperBoost, and the user can.
#[tokio::test]
async fn an_unacknowledged_entry_closes_without_an_owner() {
    for of in 1..=3 {
        for &crossed in CROSSED {
            let rig = unacknowledged(of).await;
            let rows = journal(&rig).len();
            look_until_closed(&rig).await;
            assert_eq!(rows_after(&rig, rows), UNOWNED[..1], "{of}");
            let observed = [[SELECTOR_HYPERBOOST, 0]; 2];
            let read = json!({"of": of, "observed": observed});
            assert_eq!(journal(&rig).last().unwrap()["reconciled"], read);
            assert!(!pending(&rig) && !owns(&rig), "{of}");
            assert!(!rig.storage.pending() && !rig.storage.owns_hyperboost());
            // The entry reserved more than this row needs.
            let bytes = rig.files.read("thermal-mutation.journal").unwrap().unwrap();
            let reserved = rig.files.last_reservation.load(Ordering::Acquire);
            assert!(reserved >= bytes.len(), "{reserved}");
            leaves_it_to_the_user(&rig, crossed, &format!("{of}")).await;
        }
    }
}

/// A HyperBoost that OpenBlade owned, which the user left and turned on again
/// with a change that stopped, is no longer owned: the laptop had left the first
/// one when the second began, whether by itself or by OpenBlade's exit.
#[tokio::test]
async fn an_unacknowledged_entry_ends_an_earlier_owner() {
    for exits in [false, true] {
        let rig = owned_with_cleanup().await;
        if exits {
            let out = hyperboost(&rig, 3, false).await;
            assert_eq!(out["result"]["status"], 1, "{out}");
        } else {
            rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
            observed(&rig, 1).await;
        }
        {
            let mut state = rig.port.state.lock().unwrap();
            state.writes = 0;
            state.corrupt_ack = Some(2);
        }
        let out = hyperboost(&rig, 2, true).await;
        assert_eq!(out["result"]["status"], 2, "{out}");
        rig.port.state.lock().unwrap().corrupt_ack = None;
        left_open(&rig, 3);
        let rows = journal(&rig).len();
        look_until_closed(&rig).await;
        assert_eq!(rows_after(&rig, rows), UNOWNED[..1], "{exits}");
        assert!(!pending(&rig) && !owns(&rig), "{exits}");
        leaves_it_to_the_user(&rig, CROSSED[1], "an earlier owner").await;
    }
}
/// The rows that close such an entry: its Reconciled one, and an end of the
/// ownership it names.
const UNOWNED: [(i64, u64); 3] = [(100, 90), (100, 0), (100, 6)];
/// An acknowledged entry, a reading out of HyperBoost, then HyperBoost.
async fn contradicted() -> Rig {
    let rig = unread_entry().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    observed(&rig, 1).await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
    rig
}

/// The journal takes a request once another change came after it, so an entry
/// may have the request of one that ended. It is another entry: only a reading
/// since its own first setter is held against it, whether its own last read or a
/// look proves it.
#[tokio::test]
async fn an_entry_with_the_request_of_an_ended_one_is_its_own() {
    let unplugged = async |rig: &Rig| {
        let from = sent(rig);
        unplug(rig);
        tick(rig).await;
        (mode_setters(rig, from), selectors(rig))
    };
    let confirmed = unplugged(&entered(false).await).await;
    assert!(confirmed.0.len() >= 2);
    for (looked, contradicted) in [(false, false), (true, false), (true, true)] {
        let rig = owned_with_cleanup().await;
        rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
        observed(&rig, 1).await;
        let out = hyperboost(&rig, 2, false).await;
        assert_eq!(out["result"]["status"], 1, "{out}");
        assert!(!owns(&rig));
        {
            let mut state = rig.port.state.lock().unwrap();
            state.writes = 0;
            state.final_read_timeout = looked && !contradicted;
            state.reads_after = contradicted.then_some((2, SELECTOR_BALANCED, 0));
        }
        let out = hyperboost(&rig, 1, true).await;
        let expected = if looked { 2 } else { 1 };
        assert_eq!(out["result"]["status"], expected, "{out}");
        {
            let mut state = rig.port.state.lock().unwrap();
            (state.final_read_timeout, state.reads_after) = (false, None);
        }
        if looked {
            left_open(&rig, 4);
            look_until_closed(&rig).await;
        }
        assert!(!pending(&rig), "{looked} {contradicted}");
        assert_eq!(owns(&rig), !contradicted, "{looked}");
        let left = unplugged(&rig).await;
        if contradicted {
            assert_eq!(left, (Vec::new(), [SELECTOR_HYPERBOOST; 2]));
        } else {
            assert_eq!(left, confirmed, "{looked}");
        }
        assert!(!owns(&rig) && !pending(&rig), "{looked} {contradicted}");
    }
}

/// Two fans that differ are no state of the laptop's: an entry in the middle of
/// its work reads like that, and nobody left it. The final read, a status
/// reading and either reading of a look do not count then.
#[tokio::test]
async fn fans_that_differ_are_no_reading_out_of_hyperboost() {
    const HYPERBOOST: [u8; 2] = [SELECTOR_HYPERBOOST, 0];
    const OTHER: [u8; 2] = [SELECTOR_BALANCED, 0];
    // The channels an entry reads before its final read.
    let before = {
        let rig = applied_game().await;
        let from = sent(&rig);
        assert_eq!(hyperboost(&rig, 1, true).await["result"]["status"], 1);
        let state = rig.port.state.lock().unwrap();
        let read = state.sent[from..]
            .iter()
            .filter(|s| (s.0, s.1) == (13, 0x82));
        read.count() - 2
    };
    let readings = [
        Seen::FinalRead,
        Seen::Status,
        Seen::Look,
        Seen::FirstOfALook,
    ];
    let mixed = [[HYPERBOOST, OTHER], [OTHER, HYPERBOOST]];
    for (seen, mixed) in readings
        .into_iter()
        .flat_map(|seen| mixed.map(|m| (seen, m)))
    {
        let rig = if let Seen::FinalRead = seen {
            let rig = applied_game().await;
            cleanup(&rig);
            {
                let mut state = rig.port.state.lock().unwrap();
                let selector = state.selectors[0];
                state.zone_replies = vec![[selector, 0]; before].into();
                state.zone_replies.extend(mixed);
            }
            let out = hyperboost(&rig, 1, true).await;
            assert_eq!(out["result"]["status"], 2, "{out}");
            left_open(&rig, 4);
            rig
        } else {
            unread_entry().await
        };
        match seen {
            Seen::FinalRead => {}
            Seen::Status => {
                rig.port.state.lock().unwrap().zone_replies = mixed.into();
                rig.request(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-dddd-000000000001","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0}))
                    .await;
            }
            Seen::Look => {
                rig.port.state.lock().unwrap().zone_replies = [mixed, mixed].concat().into();
                look(&rig).await;
            }
            Seen::FirstOfALook => {
                rig.port.state.lock().unwrap().zone_replies = mixed.into();
                look(&rig).await;
            }
        }
        assert!(rig.port.state.lock().unwrap().zone_replies.is_empty());
        left_open(&rig, 4);
        look_until_closed(&rig).await;
        assert_eq!(journal(&rig).last().unwrap()["progress"], 90, "{seen:?}");
        assert!(owns(&rig) && !pending(&rig), "{seen:?}");
        stop(&rig).await.unwrap();
        assert_ne!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{seen:?}");
    }
}

/// A look's row that was not stored for certain leaves the ownership unknown
/// where it proves OpenBlade's own entry, as the entry's own last row would, and
/// not where it names no owner. Nothing is sent after it, and the Stop fails.
#[tokio::test]
async fn a_look_whose_row_was_not_stored_leaves_an_entry_in_doubt() {
    // A proved entry, a contradicted one and an unacknowledged one.
    for (owned, last, acknowledged) in [(true, 90, true), (false, 6, true), (false, 90, false)] {
        for published in [false, true] {
            let case = format!("owned {owned}, last {last}, published {published}");
            let rig = if !acknowledged {
                unacknowledged(3).await
            } else if owned {
                unread_entry().await
            } else {
                contradicted().await
            };
            let before = rig.files.read("thermal-mutation.journal").unwrap();
            let from = sent(&rig);
            let row = if published { ROW_PUBLISHED } else { 0 } + last;
            rig.files.fail_row.store(row, Ordering::Release);
            for _ in 0..5 {
                look_again(&rig).await;
                if rig.storage.journal_held() {
                    break;
                }
            }
            rig.files.fail_row.store(0, Ordering::Release);
            let after = rig.files.read("thermal-mutation.journal").unwrap();
            assert_eq!(after != before, published, "{case}");
            assert_eq!(rig.storage.ownership_unknown(), owned, "{case}");
            let names = crate::thermal_history::hyperboost_owned(&after.unwrap()).unwrap();
            assert_eq!(names, owned && published, "{case}");
            unplug(&rig);
            tick(&rig).await;
            let stopped = stop(&rig).await;
            assert!(stopped.is_err(), "{case}");
            assert!(mode_setters(&rig, from).is_empty(), "{case}");
            assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{case}");
        }
    }
}

/// The three rows are one append, so a process that ends at any byte of it
/// leaves the open row or no owner, never a row that names one: a cut stage is
/// beside the journal it did not replace, and no reader takes a cut row. A
/// failed append leaves the same open row.
#[tokio::test]
async fn an_unowned_entry_closes_in_one_append() {
    use crate::installed::readiness::ownership::durable::fixture::OwnerRoot;
    const JOURNAL: &str = "thermal-mutation.journal";
    let read = |rig: &Rig| rig.files.read(JOURNAL).unwrap().unwrap();
    let rig = contradicted().await;
    let open = read(&rig);
    // Any last row but the settlement's would be another append.
    rig.files.fail_row.store(6, Ordering::Release);
    look_again(&rig).await;
    assert_eq!(read(&rig), open);
    assert!(rig.storage.pending() && pending(&rig) && !owns(&rig));
    let rig = contradicted().await;
    let open = read(&rig);
    look_until_closed(&rig).await;
    let closed = read(&rig);
    let reserved = rig.files.last_reservation.load(Ordering::Acquire);
    assert!(reserved >= closed.len(), "{reserved}");
    assert!(closed.starts_with(&open));
    let mut ends = Vec::new();
    for cut in open.len()..=closed.len() {
        let bytes = &closed[..cut];
        match crate::thermal_history::hyperboost_owned(bytes) {
            Ok(_) => ends.push(cut),
            Err(_) => assert_ne!(bytes.last(), Some(&b'\n'), "{cut}"),
        }
        let files = MemoryFiles::default();
        let mut stored = files.bytes.lock().unwrap();
        stored.insert(JOURNAL.into(), open.clone());
        stored.insert(format!("{JOURNAL}.pending"), bytes.to_vec());
        drop(stored);
        assert!(Storage::open(Box::new(files), SID).is_err(), "{cut}");
    }
    assert_eq!(ends.len(), 4);
    // The owner store on files takes them as one append.
    let root = OwnerRoot::new("hyperboost-unowned");
    let mut store = root.store().unwrap();
    let run = crate::installed::readiness::tests::mutation::run_of(&[7; 32]);
    store.activate_injected(run).unwrap();
    store.journal_replace(None, &open).unwrap();
    store.journal_replace(Some(&open), &closed).unwrap();
    assert_eq!(store.journal_read(false).unwrap().unwrap(), closed);
    store.retire_unhurried().unwrap();
}

/// Without room the row stays open and says why; a live charge's room is not
/// for these rows. The entry reserved more, so only a test meets this.
#[tokio::test]
async fn an_unowned_entry_without_room_stays_open() {
    let rig = contradicted().await;
    let rows = journal(&rig).len();
    rig.storage
        .reserve_for_tests(crate::thermal_history::SEGMENT);
    look_again(&rig).await;
    assert_eq!(journal(&rig).len(), rows);
    let reason = rig.storage.pending_reason().unwrap();
    assert!(
        reason.contains("HyperBoost is on, but OpenBlade cannot tell"),
        "{reason}"
    );
    rig.storage.reserve_for_tests(0);
    look_until_closed(&rig).await;
    assert_eq!(rows_after(&rig, rows), UNOWNED);
}

/// A Stop that comes as the look reads its last reply: the look writes nothing,
/// and the Stop's own look closes the row and sends no setter.
#[tokio::test]
async fn a_stop_during_the_look_leaves_unowned_hyperboost_on() {
    for during in [false, true] {
        let rig = contradicted().await;
        let (from, rows) = (sent(&rig), journal(&rig).len());
        if during {
            let origin = rig.origin.clone();
            rig.port.state.lock().unwrap().on_reply = Some(Arc::new(move |sent| {
                if sent == from + 4 {
                    origin.stop();
                }
            }));
            look_again(&rig).await;
            rig.port.state.lock().unwrap().on_reply = None;
            assert_eq!((sent(&rig), journal(&rig).len()), (from + 4, rows));
        }
        stop(&rig).await.unwrap();
        assert_eq!(rows_after(&rig, rows), UNOWNED, "{during}");
        assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new());
        assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2]);
        assert!(!pending(&rig) && !owns(&rig));
    }
}

/// An exit whose own last reading showed another mode than it wrote had left
/// HyperBoost. One that is on afterwards is not OpenBlade's: a look closes the
/// row as unchanged, and no boundary leaves it. Balanced is no value to close an
/// exit to another mode of the external profile on, since it never wrote it.
#[tokio::test]
async fn an_exit_read_as_out_ends_the_ownership() {
    for lifecycle in [false, true] {
        let rig = owned_with_cleanup().await;
        {
            let mut state = rig.port.state.lock().unwrap();
            state.reads_after = Some((state.writes + 2, SELECTOR_SILENT, 0));
        }
        if lifecycle {
            suspend(&rig);
            exit_for_suspend(&rig).await;
            resume(&rig);
        } else {
            let out = hyperboost(&rig, 9, false).await;
            assert_eq!(out["result"]["status"], 2, "{out}");
        }
        left_open(&rig, 4);
        rig.port.state.lock().unwrap().reads_after = None;
        if !lifecycle {
            assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2]);
            rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
            look(&rig).await;
            left_open(&rig, 4);
        }
        rig.port.state.lock().unwrap().selectors = [SELECTOR_HYPERBOOST; 2];
        look_again(&rig).await;
        assert_eq!(journal(&rig).last().unwrap()["progress"], 90);
        assert!(!pending(&rig), "{lifecycle}");
        let from = sent(&rig);
        stop(&rig).await.unwrap();
        assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new());
        assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{lifecycle}");
    }
}

/// The battery boundary's exit writes Balanced before the battery mode. One
/// that stopped once both of those setters may have been sent closes on that
/// Balanced, as OpenBlade's own: HyperBoost is left, nothing counts as changed
/// outside OpenBlade, and the next power changes apply their modes again. After
/// the first setter alone Balanced on both fans is not OpenBlade's.
#[tokio::test]
async fn an_exit_cut_on_its_way_to_a_battery_mode_closes_at_its_balanced() {
    for (cut, progress, closes) in [(1, 80, false), (2, 82, true), (3, 1, true), (4, 3, true)] {
        let rig = owned_with_cleanup().await;
        {
            let mut state = rig.port.state.lock().unwrap();
            state.fail_write = Some(state.writes + cut);
        }
        let external = rig.port.state.lock().unwrap().actual;
        unplug(&rig);
        tick(&rig).await;
        left_open(&rig, progress);
        {
            // The setter without an acknowledgement did not land.
            let mut state = rig.port.state.lock().unwrap();
            (state.fail_write, state.selectors) = (None, [SELECTOR_BALANCED; 2]);
        }
        let from = sent(&rig);
        look(&rig).await;
        assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new(), "{cut}");
        assert_eq!(pending(&rig), !closes, "{cut}");
        assert_eq!(owns(&rig), !closes, "{cut}");
        if closes {
            let last = journal(&rig).pop().unwrap();
            assert_eq!(
                last["reconciled"],
                json!({"of": progress, "observed": [[SELECTOR_BALANCED, 0], [SELECTOR_BALANCED, 0]]})
            );
            let status = observed(&rig, 1).await;
            assert_eq!(status["status"]["externalChanges"], json!([]), "{status}");
            // Every later process admits the row.
            assert!(
                !Storage::open(Box::new(rig.files.clone()), SID)
                    .unwrap()
                    .pending()
            );
            tick(&rig).await;
            assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new(), "{cut}");
            replug(&rig, external);
            tick(&rig).await;
            assert_eq!(selectors(&rig), [SELECTOR_PERFORMANCE; 2], "{cut}");
            unplug(&rig);
            tick(&rig).await;
            assert_eq!(
                performance(&rig.get().await),
                &saved_battery_performance(&rig),
                "{cut}"
            );
            assert!(!pending(&rig), "{cut}");
        } else {
            let reason = rig.storage.pending_reason().unwrap();
            assert!(
                reason.contains("neither the new mode nor the earlier one"),
                "{reason}"
            );
        }
    }
}

/// Balanced is that intermediate state only on the way out of HyperBoost: a
/// change from another mode to a battery mode never wrote it.
#[tokio::test]
async fn balanced_closes_no_change_to_a_battery_mode_from_another_mode() {
    let rig = applied_game().await;
    {
        let mut state = rig.port.state.lock().unwrap();
        state.fail_write = Some(state.writes + 2);
    }
    unplug(&rig);
    tick(&rig).await;
    left_open(&rig, 3);
    {
        let mut state = rig.port.state.lock().unwrap();
        (state.fail_write, state.selectors) = (None, [SELECTOR_BALANCED; 2]);
    }
    look(&rig).await;
    left_open(&rig, 3);
    rig.port.state.lock().unwrap().selectors = [SELECTOR_PERFORMANCE; 2];
    look_again(&rig).await;
    assert!(!pending(&rig));
    rig.stop().await;
}

/// A look at another request's row owes nothing for an earlier exit of the
/// Service's own, here one that found HyperBoost already off and settled that.
#[tokio::test]
async fn a_look_owes_nothing_for_an_earlier_finished_exit() {
    let rig = owned_with_cleanup().await;
    rig.port.state.lock().unwrap().selectors = [SELECTOR_BALANCED; 2];
    suspend(&rig);
    exit_for_suspend(&rig).await;
    assert!(!owns(&rig) && !pending(&rig));
    resume(&rig);
    assert_eq!(owed(&rig), None);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.corrupt_ack = Some(state.writes + 1);
    }
    let out = rig.request(fan_request(9, Some(1), 3700)).await;
    assert_eq!(out["result"]["status"], 2, "{out}");
    assert!(pending(&rig));
    {
        let mut state = rig.port.state.lock().unwrap();
        (state.corrupt_ack, state.fans) = (None, [0; 2]);
    }
    look(&rig).await;
    assert_eq!(journal(&rig).last().unwrap()["progress"], 90);
    assert!(!pending(&rig));
    assert_eq!(owed(&rig), None);
}
