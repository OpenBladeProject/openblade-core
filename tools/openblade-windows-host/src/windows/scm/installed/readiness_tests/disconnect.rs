//! A mutation request whose client disconnects runs to its own completion or
//! deadline, as managed's does, and only its reply is lost
//! (`readiness::serve_mutation`). Stop still ends it with the Service.
//! Each writer's own completion work is covered beside its tests: lighting
//! (`lighting_override`), the report triggers (`request_triggers`), the
//! explicit reapply (`thermal_reapply`) and the one-shot controls
//! (`one_shot`).
use super::*;

/// A bound that only catches a hang: every case here ends well inside it.
const LIVENESS: Duration = Duration::from_secs(30);

/// Serves `payload` as USER and closes the client once `held` resolves, with
/// the request's job inside a held point; then runs `release` and returns
/// what the server returned. The client reads no reply.
pub(super) async fn serve_disconnected(
    rig: &Rig,
    payload: Vec<u8>,
    held: impl std::future::Future<Output = ()>,
    release: impl FnOnce(),
) -> Result<(), ExchangeError> {
    let (mut client, server) = duplex(65536);
    let publications = rig.source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        rig.source.clone(),
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let client = async move {
        crate::service_frame::write_payload(&mut client, &payload)
            .await
            .unwrap();
        held.await;
        drop(client);
        // The connection is gone before the job may go on.
        tokio::task::yield_now().await;
        release();
    };
    let (served, ()) = tokio::time::timeout(LIVENESS, async { tokio::join!(served, client) })
        .await
        .expect("the request ends after its release");
    served
}

/// A performance request that holds its first setter until released.
pub(super) fn held_performance(rig: &Rig) -> (Vec<u8>, Arc<tokio::sync::Notify>, Arc<AtomicBool>) {
    let release = Arc::new(AtomicBool::new(false));
    let holding = {
        let mut state = rig.port.state.lock().unwrap();
        state.held_write = Some((state.writes + 1, release.clone()));
        state.holding.clone()
    };
    let payload = serde_json::to_vec(&json!({
        "operation":"setPerformanceOverride","version":95,
        "requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000001","value":value(1,1)
    }))
    .unwrap();
    (payload, holding, release)
}

fn pending(rig: &Rig) -> bool {
    Storage::open(Box::new(rig.files.clone()), SID)
        .unwrap()
        .pending()
}

/// A client that disconnects while its performance setter is in flight does
/// not cancel the job: the recipe reads its setters back and settles its
/// journal row, so the store is not fenced and the next request writes.
/// Dropped there, the job would leave the row unsettled and the next request
/// blocked until a read-only reconciliation.
#[tokio::test]
async fn a_disconnected_performance_request_settles_its_journal() {
    let rig = Rig::new(MemoryFiles::default());
    let (payload, holding, release) = held_performance(&rig);
    let served = serve_disconnected(
        &rig,
        payload,
        async move { holding.notified().await },
        move || release.store(true, Ordering::Release),
    )
    .await;
    assert!(
        !matches!(served, Err(ExchangeError::Runtime(_))),
        "{served:?}"
    );
    rig.port.state.lock().unwrap().held_write = None;
    assert!(!pending(&rig), "the job settled its row");
    assert_eq!(
        rig.files.document("manual-overrides.json")["overrides"]["performance"],
        1
    );
    let status = rig.get().await;
    assert_eq!(status["status"]["confirmedState"]["performance"], 1);
    let writes = rig.port.state.lock().unwrap().writes;
    let next = rig.set(2, value(2, 1)).await;
    assert_eq!(next["result"]["status"], 1, "{next}");
    assert!(rig.port.state.lock().unwrap().writes > writes, "not fenced");
    rig.stop().await;
}

/// Stop, in `serve_connections`' order, while a disconnected request still
/// waits on its setter: the origin is revoked, every connection task is
/// aborted (`JoinSet::shutdown`), and the source drains by its own deadline.
/// The request ends with its task: it sends nothing after the setter it had
/// submitted, its row stays for the next start's reconciliation, and the
/// Stop takes none of the request's own budget.
#[tokio::test]
async fn stop_ends_a_disconnected_request_within_its_budget() {
    use crate::installed::readiness::SOURCE_DRAIN_TIMEOUT;
    let rig = Rig::new(MemoryFiles::default());
    let (payload, holding, release) = held_performance(&rig);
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
            crate::service_frame::write_payload(&mut client, &payload)
                .await
                .unwrap();
            tokio::time::timeout(LIVENESS, holding.notified())
                .await
                .expect("the setter is held");
            drop(client);
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
            // `len` also counts a finished task not yet joined.
            assert!(
                connections.try_join_next().is_none(),
                "the request outlives its client"
            );
            let began = std::time::Instant::now();
            rig.origin.stop();
            connections.shutdown().await;
            // The aborted job's transfer retires, as its own timeout ends it.
            release.store(true, Ordering::Release);
            let deadline = Instant::now() + SOURCE_DRAIN_TIMEOUT;
            let drained = tokio::time::timeout_at(deadline + Duration::from_secs(2), async {
                rig.source.lock().await.drain_by(deadline).await
            })
            .await
            .expect("the drain returns by its own deadline");
            drained.unwrap();
            let took = began.elapsed();
            assert!(took < SOURCE_DRAIN_TIMEOUT, "{took:?}");
        })
        .await;
    rig.source.lock().await.confirm_drained().unwrap();
    assert_eq!(rig.port.state.lock().unwrap().writes, 1, "nothing after it");
    assert!(pending(&rig), "the next start reconciles the row");
}
