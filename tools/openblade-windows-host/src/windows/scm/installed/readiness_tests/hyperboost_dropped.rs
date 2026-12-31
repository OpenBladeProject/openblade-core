//! An owned HyperBoost entry whose caller is gone before its reply: last heard
//! of at the first setter and dropped once the job was done, dropped as the job
//! journaled the entry as Confirmed, ended at the request's deadline there, or
//! aborted with its connection at Stop. OpenBlade's own HyperBoost is on, and no
//! reading from before it may end its ownership (`Tracker::confirm_entry`):
//! every boundary exits it with its setters. A reading after it that shows
//! HyperBoost off still ends it. A caller dropped between the setters stops the
//! job there, so its row stays unsettled and nothing follows it.
use super::*;
use crate::installed::readiness::SOURCE_DRAIN_TIMEOUT;

/// A step of the entry's job that waits until the test releases it.
struct Held {
    reached: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
}
impl Held {
    /// The hook itself, on the job's thread.
    fn hook(&self) -> impl Fn() + Send + Sync + 'static {
        let (reached, release) = (self.reached.clone(), self.release.clone());
        move || {
            reached.store(true, Ordering::Release);
            let waiting = std::time::Instant::now();
            while !release.load(Ordering::Acquire) {
                assert!(waiting.elapsed() < HANG_GUARD, "never released");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    /// The job of the next entry, held as its first setter is sent.
    fn at_first_setter(rig: &Rig) -> Self {
        let held = Self::new();
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((state.writes + 1, held.release.clone()));
        let (holding, reached) = (state.holding.clone(), held.reached.clone());
        tokio::task::spawn(async move {
            holding.notified().await;
            reached.store(true, Ordering::Release);
        });
        held
    }
    /// The same, held once the journal holds its Confirmed row.
    fn once_confirmed(rig: &Rig) -> Self {
        let held = Self::new();
        *rig.files.after_row.lock().unwrap() = Some((5, Box::new(held.hook())));
        held
    }
    fn new() -> Self {
        Self {
            reached: Arc::default(),
            release: Arc::default(),
        }
    }
    async fn reached(&self) {
        let waiting = std::time::Instant::now();
        while !self.reached.load(Ordering::Acquire) {
            assert!(waiting.elapsed() < HANG_GUARD, "the job never got there");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    fn release(&self) {
        self.release.store(true, Ordering::Release);
    }
}
type Hold = fn(&Rig) -> Held;
const HOLDS: [(&str, Hold); 2] = [
    ("the first setter", Held::at_first_setter),
    ("the confirmation", Held::once_confirmed),
];
/// The entry the reply never answered is in the journal and on.
async fn entered(rig: &Rig, rows: usize) {
    let waiting = std::time::Instant::now();
    while rows_after(rig, rows).last() != Some(&(100, 5)) {
        assert!(waiting.elapsed() < HANG_GUARD, "the entry never confirmed");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(owns(rig) && !pending(rig));
    assert_eq!(selectors(rig), [SELECTOR_HYPERBOOST; 2]);
}
/// A rig whose first readings showed no HyperBoost, and whose entry's caller
/// was dropped at `hold`.
async fn dropped(hold: Hold) -> Rig {
    let rig = applied_game().await;
    cleanup(&rig);
    #[cfg(feature = "service-lighting-policy-v1")]
    super::display_off::watched(&rig).await;
    observed(&rig, 41).await;
    // The holds below are on the job's thread, so the waits for them are real.
    keep_real_clock();
    let (rows, held) = (journal(&rig).len(), hold(&rig));
    {
        let request = hyperboost(&rig, 1, true);
        tokio::pin!(request);
        tokio::select! {
            reply = &mut request => panic!("replied under the hold: {reply}"),
            () = held.reached() => {}
        }
        // The job stops at its next checkpoint once its caller is gone, so the
        // caller goes only when the job is done.
        if rig.port.state.lock().unwrap().held_write.is_some() {
            held.release();
            entered(&rig, rows).await;
        }
    }
    held.release();
    entered(&rig, rows).await;
    rig.port.state.lock().unwrap().held_write = None;
    rig
}
/// What the exit at a boundary leaves: its own setters and Confirmed row, and
/// no settlement.
fn assert_exited(rig: &Rig, (rows, from): (usize, usize), case: &str) {
    let rows = rows_after(rig, rows);
    assert!(!rows.contains(&(100, 6)), "{case}: {rows:?}");
    assert!(rows.contains(&(BALANCED, 5)) || rows.last().unwrap().1 == 5);
    let setters = mode_setters(rig, from);
    assert!(setters.len() >= 2, "{case}: {setters:?}");
    assert_ne!(selectors(rig), [SELECTOR_HYPERBOOST; 2], "{case}");
    assert!(!owns(rig) && !pending(rig), "{case}");
}
fn mark(rig: &Rig) -> (usize, usize) {
    (journal(rig).len(), sent(rig))
}

#[tokio::test]
async fn every_boundary_exits_an_entry_whose_caller_was_dropped() {
    let boundaries: [(&str, Change); 4] = [
        ("Stop", |_| {}),
        ("unplug", |rig| unplug(rig)),
        ("suspend", |rig| suspend(rig)),
        ("display-off", |rig| display(rig, 0)),
    ];
    for (hold, held) in HOLDS {
        for (boundary, cross) in boundaries {
            // The keyboard owner prepares a suspend, and the lighting policy
            // acts on a display-off.
            let crossed = match boundary {
                "suspend" => cfg!(feature = "service-keyboard-driver-mode-v1"),
                "display-off" => cfg!(feature = "service-lighting-policy-v1"),
                _ => true,
            };
            if !crossed {
                continue;
            }
            let case = format!("{hold}, {boundary}");
            let rig = dropped(held).await;
            let before = mark(&rig);
            if boundary != "Stop" {
                cross(&rig);
                super::settlement::ticks(&rig).await;
                super::settlement::ticks(&rig).await;
                assert_exited(&rig, before, &case);
            }
            stop(&rig).await.unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_exited(&rig, before, &case);
        }
    }
}

/// A reading after the entry that shows HyperBoost off ends it although its
/// caller never heard of it: what somebody turns on then is left alone.
#[tokio::test]
async fn a_reading_after_a_dropped_entry_still_ends_it() {
    for (hold, held) in HOLDS {
        let rig = dropped(held).await;
        for (n, selector) in [(42, SELECTOR_BALANCED), (43, SELECTOR_HYPERBOOST)] {
            rig.port.state.lock().unwrap().selectors = [selector; 2];
            observed(&rig, n).await;
        }
        let (rows, from) = mark(&rig);
        stop(&rig).await.unwrap();
        assert_eq!(mode_setters(&rig, from), Vec::<Vec<u8>>::new(), "{hold}");
        assert_eq!(rows_after(&rig, rows), [(100, 0), (100, 6)], "{hold}");
        assert_eq!(selectors(&rig), [SELECTOR_HYPERBOOST; 2], "{hold}");
    }
}

/// A job whose caller goes while its first setter is on the way stops there. Its
/// row stays unsettled, as nobody read what the setter did, so no boundary
/// writes anything after it, neither an exit nor the end of an ownership.
#[tokio::test]
async fn no_boundary_writes_after_an_entry_that_stopped_between_its_setters() {
    for boundary in [None, Some(unplug as Change), Some(suspend)] {
        let rig = applied_game().await;
        cleanup(&rig);
        observed(&rig, 41).await;
        keep_real_clock();
        let held = Held::at_first_setter(&rig);
        {
            let request = hyperboost(&rig, 1, true);
            tokio::pin!(request);
            tokio::select! {
                reply = &mut request => panic!("replied under the hold: {reply}"),
                () = held.reached() => {}
            }
        }
        held.release();
        let _ = rig.reader.drain_active().await;
        rig.port.state.lock().unwrap().held_write = None;
        let ((rows, _), writes_before) = (mark(&rig), writes(&rig));
        assert!(pending(&rig) && !owns(&rig));
        if let Some(cross) = boundary {
            cross(&rig);
            super::settlement::ticks(&rig).await;
        }
        let _ = stop(&rig).await;
        assert_eq!(journal(&rig).len(), rows);
        assert_eq!(writes(&rig), writes_before);
        assert!(pending(&rig));
    }
}

/// The request's own deadline passes between the Confirmed row and the reply,
/// and SCM STOP aborts the connection there (`serve_connections`): the two
/// ways a caller of the running Service is dropped.
#[tokio::test]
async fn stop_exits_an_entry_that_lost_its_caller_to_the_deadline_or_to_stop() {
    for aborted in [false, true] {
        let rig = applied_game().await;
        cleanup(&rig);
        observed(&rig, 41).await;
        keep_real_clock();
        let (rows, held) = (journal(&rig).len(), Held::once_confirmed(&rig));
        let publications = rig.source.lock().await.publications();
        let source = rig.source.clone();
        tokio::task::LocalSet::new()
            .run_until(async {
                let (mut client, server) = duplex(65536);
                let mut connections = tokio::task::JoinSet::new();
                connections.spawn_local(serve_connection(
                    Box::new(SidStream {
                        inner: test_stream(server, USER, Fault::None),
                        sid: SID.to_owned(),
                    }),
                    source,
                    publications,
                    Rc::new(Subscriptions::new(2)),
                ));
                let request = json!({"operation":"setHyperBoost","version":95,"requestId":"aaaaaaaa-bbbb-cccc-eeee-000000000001","enabled":true});
                crate::service_frame::write_payload(&mut client, &serde_json::to_vec(&request).unwrap())
                    .await
                    .unwrap();
                held.reached().await;
                assert!(connections.try_join_next().is_none());
                if aborted {
                    rig.origin.stop();
                    connections.shutdown().await;
                } else {
                    let served = connections.join_next().await.unwrap().unwrap();
                    assert!(matches!(served, Err(ExchangeError::Client(_))), "{served:?}");
                }
                held.release();
            })
            .await;
        entered(&rig, rows).await;
        let before = mark(&rig);
        if !aborted {
            rig.origin.stop();
        }
        let deadline = Instant::now() + SOURCE_DRAIN_TIMEOUT;
        rig.source.lock().await.drain_by(deadline).await.unwrap();
        rig.source.lock().await.confirm_drained().unwrap();
        assert_exited(&rig, before, &format!("aborted: {aborted}"));
    }
}
