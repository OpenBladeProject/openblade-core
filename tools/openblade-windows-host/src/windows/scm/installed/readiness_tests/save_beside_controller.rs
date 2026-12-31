//! Saves beside a competing controller. Managed stores a profile, the
//! thermal policy and the Fan Stop settings whatever runs beside it and
//! applies nothing (`UpdateProfilesAsync`, `WritesBlocked`), so each is
//! stored with its ordinary reply, writes nothing to the device and owes
//! nothing for after the controller leaves. Every other refusal stands.
use super::*;

/// The performance the game's rule selects while plugged in.
fn game_performance(profiles: &Value) -> &Value {
    &profiles["applicationProfiles"][0]["overrides"]["pluggedIn"]["performance"]
}

fn blocked(reply: &Value) -> bool {
    reply["result"]["status"] == 2
}

/// The active application's intent changes, which a save without a
/// controller applies.
#[tokio::test]
async fn a_changed_profile_is_stored_and_never_applied() {
    let rig = rig_at(files_with_game(json!({"pluggedIn":{"performance":2}})), 0);
    report_game(&rig).await;
    let (written, sent) = (writes(&rig), rig.port.state.lock().unwrap().sent.len());
    let profiles = with_game_performance(&rig.files, 0);
    rig.custody.controller.store(true, Ordering::Release);

    let saved = rig.request(update(1, &profiles)).await;

    assert_eq!(saved["result"], json!({"status":0,"message":STORED}));
    let stored = rig.files.document("profiles.json");
    assert_eq!(game_performance(&stored["profiles"]), 0);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), None);
    let status = rig.get().await["status"].clone();
    assert_eq!(game_performance(&status["profiles"]), 0, "{status}");
    assert_eq!(status["writesBlocked"], true);
    // An explicit request beside the controller is refused and not saved.
    let overrides = rig.files.read("manual-overrides.json").unwrap();
    assert!(blocked(&rig.set(2, value(1, 1)).await));
    assert_eq!(rig.files.read("manual-overrides.json").unwrap(), overrides);
    // Nothing is applied once it leaves: the same application renews.
    rig.custody.controller.store(false, Ordering::Release);
    let renewed = report(&rig, 2, Some(r"C:\Games\Game.exe")).await;
    assert_eq!(renewed["result"]["status"], 0, "{renewed}");
    {
        let port = rig.port.state.lock().unwrap();
        assert_eq!((port.writes, port.sent.len()), (written, sent));
    }
    rig.stop().await;
}

/// In low power the storage capture refuses for the controller too. The save
/// is stored with the plain reply, not the low-power deferral, which owes a
/// reconciliation.
#[tokio::test]
async fn a_save_in_low_power_beside_a_controller_defers_nothing() {
    let rig = rig_at(files_with_game(json!({"pluggedIn":{"performance":2}})), 0);
    report_game(&rig).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_low_power(move || custody.lifecycle.low_power());
    let profiles = with_game_performance(&rig.files, 0);
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    rig.custody.lifecycle.ingress(13, 4);
    rig.custody.controller.store(true, Ordering::Release);

    let saved = rig.request(update(1, &profiles)).await;

    assert_eq!(saved["result"], json!({"status":0,"message":STORED}));
    let stored = rig.files.document("profiles.json");
    assert_eq!(game_performance(&stored["profiles"]), 0);
    assert_eq!(rig.runtime.owed_attempts(SID, 7), None);
    rig.stop().await;
}

/// The controller is the only refusal set aside: a locked session, another
/// session or an unknown Windows power status still refuses the save, and
/// nothing is stored.
#[tokio::test]
async fn every_other_refusal_stands_beside_a_controller() {
    let refusals: [fn(&Rig); 3] = [
        |rig| rig.custody.console_locked.store(true, Ordering::Release),
        |rig| rig.custody.current_session.store(8, Ordering::Release),
        |rig| rig.port.state.lock().unwrap().windows_on_battery = Some(None),
    ];
    for (n, refuse) in refusals.into_iter().enumerate() {
        let rig = rig_at(files_with_game(json!({"pluggedIn":{"performance":2}})), 0);
        report_game(&rig).await;
        let profiles = with_game_performance(&rig.files, 0);
        let prior = rig.files.bytes.lock().unwrap().clone();
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        rig.custody.controller.store(true, Ordering::Release);
        refuse(&rig);
        let reply = rig.request(update(1, &profiles)).await;
        assert!(blocked(&reply), "{n}: {reply}");
        assert_eq!(*rig.files.bytes.lock().unwrap(), prior, "{n}");
        rig.stop().await;
    }
}

/// A save over a configuration that can't be used is refused whoever has the
/// laptop, so its reply names the configuration and not the controller, in
/// low power too. It stores nothing and owes nothing, and the status names it.
#[tokio::test]
async fn a_refused_configuration_is_named_beside_a_controller() {
    const REFUSED: &str = crate::service_status::CONFIGURATION_REFUSED;
    for low_power in [false, true] {
        let files = files_with_game(json!({"pluggedIn":{"performance":2}}));
        let profiles = with_game_performance(&files, 0);
        let mut document = files.document("profiles.json");
        document["profiles"]["pluggedIn"]["unknown"] = json!(1);
        files.put("profiles.json", document);
        files.commit_configuration();
        let prior = files.bytes.lock().unwrap().clone();
        let rig = rig_at(files, 0);
        let custody = rig.custody.clone();
        rig.runtime
            .read_low_power(move || custody.lifecycle.low_power());
        rig.custody.scoped_fresh.store(true, Ordering::Release);
        if low_power {
            rig.custody.lifecycle.ingress(13, 4);
        }
        rig.custody.controller.store(true, Ordering::Release);
        let policy = json!({"operation":"setThermalControlPolicy","version":95,
            "requestId":"aaaaaaaa-bbbb-cccc-dddd-000000000002","policy":1});
        for request in [update(1, &profiles), policy] {
            let reply = rig.request(request).await;
            assert_eq!(reply["result"], json!({"status":2,"message":REFUSED}));
        }
        let status = rig.get().await["status"].clone();
        let message = status["message"].as_str().unwrap();
        assert!(message.starts_with(REFUSED), "{message}");
        assert_eq!(*rig.files.bytes.lock().unwrap(), prior);
        // In low power the capture names no controller, so the startup
        // attempt stays owed, and it applies nothing over this configuration.
        let owed = low_power.then_some(0);
        assert_eq!(rig.runtime.owed_attempts(SID, 7), owed);
        assert_eq!(writes(&rig), 0);
        rig.stop().await;
    }
}

/// A fatal admission error in the save's own capture ends the exchange as
/// every other capture's does.
#[tokio::test]
async fn a_fatal_error_beside_a_controller_ends_the_exchange() {
    let rig = rig_at(files_with_game(json!({"pluggedIn":{"performance":2}})), 0);
    report_game(&rig).await;
    let request = update(1, &with_game_performance(&rig.files, 0));
    rig.custody.controller.store(true, Ordering::Release);
    rig.custody.storage_fatal.store(true, Ordering::Release);
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let exchange = async {
        crate::service_frame::write_payload(&mut client, &serde_json::to_vec(&request).unwrap())
            .await
            .unwrap();
        crate::service_frame::read_payload(&mut client).await
    };
    let (served, reply) = tokio::join!(served, exchange);
    assert!(
        matches!(served, Err(ExchangeError::Runtime(_))),
        "{served:?}"
    );
    assert!(reply.is_err());
}
