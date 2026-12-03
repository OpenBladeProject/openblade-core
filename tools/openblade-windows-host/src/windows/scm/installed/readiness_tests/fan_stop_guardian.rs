//! An owned Fan Stop through the real framed dispatcher and the real mailbox
//! reader, over the scripted guardian client (`fan_stop_client::fake`): the
//! hardware delegation, the fence on ambiguity, the status, and every path
//! that returns the fans to Auto. The device is the in-memory fixture port;
//! no guardian process, pipe, store, HID device or SCM is reached.
use super::*;
use crate::installed::readiness::fan_stop_startup::GUARDIAN_BLOCKED;
use crate::installed::readiness::thermal_mutation::FanStopContinuity;
use crate::service_status::fan_stop::RECOVERY;
use openblade_domain::fan_stop::{EndReason, eligibility::power, reservation::StartupDisposition};
use openblade_windows_host::fan_stop_client::{
    Continuation, GuardianClient, OperationId, Submission,
    fake::{Call, Client},
};

const STOPPED: &str = "Guardian Stop independently confirmed.";
const RETURNED: &str = "Firmware Auto, durable cleanup and native release confirmed.";
const EXPIRED: &str = "The independent fan-stop Auto cleanup budget expired; retained ownership or recovery state requires attention.";

/// A framed rig with the guardian controller composed over the scripted
/// client, on a Balanced device whose adapter the last step read as USB-C.
struct Guarded {
    rig: Rig,
    client: Arc<Client>,
    continuity: Arc<FanStopContinuity>,
    ended: Arc<AtomicBool>,
    mailbox: MailboxSource,
}

fn guarded() -> Guarded {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.actual = 10;
        state.selectors = [0; 2];
        state.fans = [0; 2];
    }
    let client = Arc::new(Client::default());
    let ended = Arc::new(AtomicBool::new(false));
    let flag = ended.clone();
    let continuity = Arc::new(FanStopContinuity::new(move || flag.load(Ordering::Acquire)));
    let mailbox = MailboxSource::Reader(rig.reader.clone());
    let next = Rc::new(std::cell::Cell::new(0u8));
    assert!(rig.runtime.compose_fan_stop(
        client.clone(),
        &mailbox,
        continuity.clone(),
        move || {
            next.set(next.get() + 1);
            OperationId::parse(&format!(
                "0f8fad5b-d9cb-469f-a165-7086772895{:02x}",
                next.get()
            ))
            .unwrap()
        }
    ));
    let guarded = Guarded {
        rig,
        client,
        continuity,
        ended,
        mailbox,
    };
    guarded.classify(power::USB_C);
    guarded
}

fn mode(n: u8, mode: i32) -> Value {
    json!({"operation": "setFanStopMode", "version": 91, "requestId": format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"), "mode": mode})
}

impl Guarded {
    /// The class the pair's last write step read from the adapter, at the
    /// current Windows power generation.
    fn classify(&self, class: i32) {
        let generation = Fresh::power_generation(self.rig.custody.as_ref()).unwrap();
        self.rig.storage.observe_power(class, generation).unwrap();
    }

    fn hold(&self) -> crate::installed::readiness::fan_stop_startup::Startup {
        self.rig.reader.fan_stop_startup().clone()
    }

    fn count(&self, matches: impl Fn(&Call) -> bool) -> usize {
        self.client.count(matches)
    }

    fn autos(&self) -> usize {
        self.count(|call| matches!(call, Call::RequestAuto(_)))
    }

    fn starts(&self) -> usize {
        self.count(|call| matches!(call, Call::Start(..)))
    }

    /// A Stop request whose owner confirms stopped fans once it is started.
    async fn stop(&self, n: u8) -> Value {
        let starts = self.starts();
        let request = self.rig.request(mode(n, 1));
        tokio::pin!(request);
        let mut confirmed = false;
        loop {
            tokio::select! {
                biased;
                reply = &mut request => return reply["result"].clone(),
                () = tokio::task::yield_now(), if !confirmed => {
                    if self.starts() > starts {
                        self.client.stopped(power::USB_C);
                        confirmed = true;
                    }
                }
            }
        }
    }

    async fn fan_stop(&self) -> Value {
        self.rig.get().await["status"]["fanStopStatus"].clone()
    }

    async fn maintain(&self) {
        let pass = self.rig.source.lock().await.maintain_fan_stop();
        pass.expect("a maintenance pass").await.unwrap();
    }

    /// One observation through the source's own entry point: whether it
    /// read the device.
    async fn observes(&self) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let observation = self
            .rig
            .source
            .lock()
            .await
            .observe_performance(USER, deadline);
        observation.await.unwrap().is_some()
    }

    fn mailbox_exchanges(&self) -> usize {
        self.rig.port.state.lock().unwrap().sent.len()
    }
}

/// Before any Stop the controller publishes what the next request could do:
/// Inactive, with `canStop` for the pair whose status it is, and the
/// capability. Nothing is delegated and nothing pauses.
#[tokio::test]
async fn an_available_guardian_publishes_inactive_and_the_next_stop() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // A request binds this pair's projection; with nothing owned an Auto
    // is a stored no-op.
    assert_eq!(
        guarded.rig.request(mode(9, 0)).await["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
    let observed = fresh_observe(&guarded.rig).await;
    let status = &observed["status"];
    let fan_stop = &status["fanStopStatus"];
    assert_eq!(fan_stop["state"], 1, "{fan_stop}");
    assert_eq!(fan_stop["unavailableReason"], 0);
    assert_eq!(fan_stop["canStop"], true, "{status}");
    assert_eq!(fan_stop["canReturnToAutomatic"], false);
    assert_eq!(fan_stop["message"], Value::Null);
    assert_eq!(status["capabilities"]["supportsFanStop"], true);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);

    // On a full adapter, or one never classified, the next Stop is refused
    // and the status says so.
    guarded.classify(power::PLUGGED_IN);
    let fan_stop = guarded.fan_stop().await;
    assert_eq!(fan_stop["canStop"], false, "{fan_stop}");
    let refused = guarded.rig.request(mode(1, 1)).await["result"].clone();
    assert_eq!(
        refused,
        json!({"status": 2, "message": "Fresh device, controller, power, session and thermal admission is required."})
    );
    assert!(guarded.client.calls().is_empty());
    assert!(!guarded.hold().blocks());
    guarded.rig.stop().await;
}

/// A manual Stop delegates the control hardware before it dispatches; while
/// it is held nothing observes and every writer is refused without a
/// command; Auto returns the hardware on the owner's receipt.
#[tokio::test]
async fn a_stop_delegates_the_hardware_until_the_owner_s_release() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // The delegation is in place when the client is asked to start.
    let hold = guarded.hold();
    // So is what the owner's pump reads: its first beat may come at once.
    let delegated_at_start = Arc::new(AtomicBool::new(false));
    let seen = delegated_at_start.clone();
    let continuity = guarded.continuity.clone();
    guarded.client.observe(move |call| {
        if matches!(call, Call::Start(..)) {
            let continues = continuity.admission().is_some_and(|a| a.can_stop());
            seen.store(hold.delegated() && continues, Ordering::Release);
        }
    });

    let reply = guarded.stop(1).await;
    assert_eq!(reply, json!({"status": 1, "message": STOPPED}));
    assert!(delegated_at_start.load(Ordering::Acquire));
    assert_eq!(guarded.starts(), 1);
    let hold = guarded.hold();
    assert!(hold.delegated() && hold.blocks() && !hold.fenced());

    let fan_stop = guarded.fan_stop().await;
    assert_eq!(fan_stop["state"], 2, "{fan_stop}");
    assert_eq!(fan_stop["requestedMode"], 1);
    assert_eq!(fan_stop["canStop"], false);
    assert_eq!(fan_stop["canReturnToAutomatic"], true);
    assert_eq!(fan_stop["message"], STOPPED);

    // No observation reaches the mailbox, and status keeps serving.
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let exchanges = guarded.mailbox_exchanges();
    assert!(!guarded.observes().await);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    let status = guarded.rig.get().await["status"].clone();
    assert_eq!(status["fanStopStatus"]["state"], 2);
    // Delegation alone is not managed's `WritesBlocked` reason; the native
    // status sets it because no fresh read is confirmed.
    assert_eq!(status["writesBlocked"], true);
    // Every writer's predicate pauses with managed's delegation message.
    assert_eq!(
        guarded.rig.reader.laptop_control_pause().as_deref(),
        Some(GUARDIAN_BLOCKED)
    );
    #[cfg(feature = "service-battery-policy-v1")]
    {
        let battery = guarded
            .rig
            .request(battery_request(
                2,
                "setBatteryPolicy",
                json!({"chargeLimitPercent":70}),
            ))
            .await;
        assert_eq!(
            battery["result"],
            json!({"status": 2, "message": GUARDIAN_BLOCKED}),
            "{battery}"
        );
    }
    // A second Stop dispatches nothing more.
    assert_eq!(
        guarded.rig.request(mode(3, 1)).await["result"],
        json!({"status": 1, "message": STOPPED})
    );
    assert_eq!(guarded.starts(), 1);
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    assert_eq!(guarded.mailbox_exchanges(), exchanges);

    // The pump's admission is published for the owner.
    assert!(guarded.continuity.admission().is_some_and(|a| a.can_stop()));

    guarded.client.complete_on_auto(true);
    let auto = guarded.rig.request(mode(4, 0)).await["result"].clone();
    assert_eq!(auto, json!({"status": 1, "message": RETURNED}));
    assert_eq!(guarded.autos(), 1);
    let hold = guarded.hold();
    assert!(!hold.delegated() && !hold.blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);
    assert_eq!(guarded.continuity.admission(), None);

    // The reader restarts with the next observation.
    let observed = fresh_observe(&guarded.rig).await;
    assert!(guarded.mailbox_exchanges() > exchanges);
    assert_eq!(observed["status"]["fanStopStatus"]["state"], 3);
    assert_eq!(observed["status"]["fanStopStatus"]["message"], RETURNED);
    // A repeated Auto has nothing to hand back and sends nothing.
    assert_eq!(
        guarded.rig.request(mode(5, 0)).await["result"],
        json!({"status": 0, "message": "No guardian ownership needs Auto handback."})
    );
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// A start the client did not submit releases the delegation, and nothing
/// stays paused.
#[tokio::test]
async fn a_start_that_was_not_submitted_releases_the_delegation() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.client.script_start(Submission::NotSubmitted);
    let reply = guarded.rig.request(mode(1, 1)).await["result"].clone();
    assert_eq!(
        reply,
        json!({"status": 2, "message": "Guardian refused before acquiring hardware."})
    );
    assert_eq!(guarded.starts(), 1);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.fan_stop().await["state"], 1);
    let exchanges = guarded.mailbox_exchanges();
    fresh_observe(&guarded.rig).await;
    assert!(
        guarded.mailbox_exchanges() > exchanges,
        "observation resumed"
    );
    guarded.rig.stop().await;
}

/// The delegation refuses every new operation at once and waits for the one
/// in flight: a read job still on the port finishes before the lease is
/// granted. While the lease lives nothing observes and every writer is
/// refused without a command; dropping it restarts the reader.
#[tokio::test]
async fn the_delegation_drains_the_read_in_flight_and_refuses_new_operations() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&guarded.rig, &held).await;

    let reader = guarded.rig.reader.clone();
    let delegation = reader.delegate_fan_stop();
    tokio::pin!(delegation);
    tokio::select! {
        biased;
        granted = &mut delegation => panic!("granted over a read in flight: {}", granted.is_ok()),
        () = tokio::time::sleep(Duration::from_millis(150)) => {}
    }
    // The flag is set before the drain, so nothing new starts meanwhile.
    let hold = guarded.hold();
    assert!(hold.delegated() && hold.blocks());
    assert_eq!(
        guarded.rig.reader.laptop_control_pause().as_deref(),
        Some(GUARDIAN_BLOCKED)
    );

    read_worker_restart::release_held_read(&guarded.rig, &held);
    let lease = delegation.await.expect("a drained delegation");
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let exchanges = guarded.mailbox_exchanges();
    assert_eq!(
        guarded.rig.set(1, value(2, 1)).await["result"],
        json!({"status": 2, "message": GUARDIAN_BLOCKED})
    );
    assert!(!guarded.observes().await);
    #[cfg(feature = "service-battery-policy-v1")]
    assert_eq!(
        guarded
            .rig
            .request(battery_request(
                2,
                "setBatteryPolicy",
                json!({"chargeLimitPercent":70}),
            ))
            .await["result"],
        json!({"status": 2, "message": GUARDIAN_BLOCKED})
    );
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    // A second delegation cannot be taken over the first.
    assert!(guarded.rig.reader.delegate_fan_stop().await.is_err());
    assert!(guarded.hold().delegated());

    drop(lease);
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.rig.reader.laptop_control_pause(), None);
    assert!(guarded.observes().await);
    assert!(guarded.mailbox_exchanges() > exchanges);
    guarded.rig.stop().await;
}

/// A read job whose worker does not confirm its stop may still exchange
/// with the device: the delegation is refused in doubt, which the
/// controller fences on (`fan_stop_controller`), and its flag is cleared.
/// A wait that is dropped clears it too.
#[tokio::test]
async fn a_reader_that_does_not_confirm_its_stop_leaves_the_delegation_in_doubt() {
    use crate::installed::readiness::fan_stop_startup::Undelegated;
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    let held = Arc::new(AtomicBool::new(false));
    read_worker_restart::abandon_held_read(&guarded.rig, &held).await;
    {
        let delegation = guarded.rig.reader.delegate_fan_stop();
        tokio::pin!(delegation);
        tokio::select! {
            biased;
            _ = &mut delegation => panic!("granted over a read in flight"),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        assert!(guarded.hold().delegated());
    }
    assert!(
        !guarded.hold().delegated(),
        "a dropped wait delegates nothing"
    );

    guarded.rig.port.state.lock().unwrap().read_worker_error = Some(Arc::new(|| {
        io::Error::other("injected read retirement failure")
    }));
    let release = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        read_worker_restart::release_held_read(&guarded.rig, &held);
    };
    let (delegation, ()) = tokio::join!(guarded.rig.reader.delegate_fan_stop(), release);
    match delegation {
        Err(Undelegated::InDoubt(error)) => {
            assert_eq!(error.to_string(), "injected read retirement failure");
        }
        other => panic!("{:?}", other.map(|_| "granted")),
    }
    assert!(!guarded.hold().delegated());
    assert!(guarded.client.calls().is_empty());
}

/// The owner's evidence going backwards fences for the process: the
/// delegation is kept, and a later released status clears nothing.
#[tokio::test]
async fn evidence_that_regresses_keeps_the_hardware_fenced() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let accepted = guarded.client.snapshot();
    guarded
        .client
        .set(openblade_domain::fan_stop::guardian::Snapshot {
            revision: accepted.revision - 1,
            ..accepted.clone()
        });
    guarded.maintain().await;
    let hold = guarded.hold();
    assert!(hold.fenced() && hold.delegated());
    // Managed's status message once the fence has been read again, as a
    // pass reads it; the first reading's is in history.
    let message = "Guardian evidence previously became inconsistent.";
    assert_eq!(hold.pause().as_deref(), Some(message));
    guarded
        .client
        .set(openblade_windows_host::fan_stop_client::fake::completed(
            accepted.operation,
            90,
            true,
        ));
    guarded.maintain().await;
    let hold = guarded.hold();
    assert!(hold.fenced() && hold.delegated());
    assert_eq!(guarded.fan_stop().await["state"], 4);
    assert_eq!(
        guarded.rig.request(mode(2, 0)).await["result"],
        json!({"status": 2, "message": message})
    );
    assert_eq!(guarded.autos(), 0, "no Auto is sent into the doubt");
    guarded.rig.stop().await;
}

/// A startup that was not Clear stays fenced with a guardian composed: no
/// request dispatches, and nothing in the process clears it.
#[tokio::test]
async fn a_startup_that_is_not_clear_stays_fenced() {
    for startup in [StartupDisposition::Unresolved, StartupDisposition::Unknown] {
        let guarded = guarded();
        guarded.hold().set(startup);
        for (n, requested) in [(1, 1), (2, 0)] {
            assert_eq!(
                guarded.rig.request(mode(n, requested)).await["result"],
                json!({"status": 2, "message": RECOVERY})
            );
        }
        guarded.maintain().await;
        let status = guarded.rig.get().await["status"].clone();
        assert_eq!(status["fanStopStatus"]["state"], 4, "{status}");
        assert_eq!(status["fanStopStatus"]["message"], RECOVERY);
        assert_eq!(status["writesBlocked"], true);
        assert!(guarded.client.calls().is_empty());
        assert_eq!(
            guarded.rig.reader.laptop_control_pause().as_deref(),
            Some(RECOVERY)
        );
        guarded.rig.stop().await;
    }
}

/// A Performance write returns an owned Stop to Auto first, with exactly
/// one request to the owner, and then writes.
#[tokio::test]
async fn a_performance_write_returns_an_owned_stop_to_auto_first() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded.client.complete_on_auto(true);
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let reply = guarded.rig.set(2, value(2, 1)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    assert!(guarded.rig.port.state.lock().unwrap().writes > writes);
    // The handback is retired once ordinary control resumes.
    assert_eq!(guarded.fan_stop().await["state"], 1);
    guarded.rig.stop().await;
}

/// A Performance write whose owner does not hand back in the request's
/// time is refused with the cleanup's message; Auto stays latched, once.
#[tokio::test]
async fn a_write_is_refused_while_the_owner_has_not_handed_back() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let writes = guarded.rig.port.state.lock().unwrap().writes;
    let reply = guarded.rig.set(2, value(2, 1)).await;
    assert_eq!(
        reply["result"],
        json!({"status": 2, "message": EXPIRED}),
        "{reply}"
    );
    assert_eq!(guarded.rig.port.state.lock().unwrap().writes, writes);
    assert_eq!(guarded.autos(), 1);
    assert!(guarded.hold().delegated());
    // The owner's late receipt releases through the maintenance pass.
    guarded.client.complete(EndReason::CallerRequest);
    guarded.maintain().await;
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// The maintenance pass keeps the pump's admission fresh while the Stop is
/// admitted, and requests Auto once when it no longer is.
#[tokio::test]
async fn the_maintenance_pass_ends_a_stop_that_lost_its_admission() {
    for lost in ["session", "stop"] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.stop(1).await;
        guarded.maintain().await;
        assert!(guarded.continuity.admission().is_some_and(|a| a.can_stop()));
        assert_eq!(guarded.autos(), 0);

        match lost {
            // The console session moved to another user.
            "session" => guarded
                .rig
                .custody
                .current_session
                .store(9, Ordering::Release),
            // The Service is stopping, or the low-power gate is set.
            _ => guarded.ended.store(true, Ordering::Release),
        }
        guarded.client.complete_on_auto(true);
        // The capture's verdict is reused briefly; a pass after it sees the
        // loss.
        tokio::time::sleep(Duration::from_millis(600)).await;
        guarded.maintain().await;
        assert_eq!(guarded.autos(), 1, "{lost}");
        assert!(!guarded.hold().blocks(), "{lost}");
        assert_eq!(guarded.continuity.admission(), None, "{lost}");
        guarded.maintain().await;
        assert_eq!(guarded.autos(), 1, "{lost}");
        guarded.ended.store(false, Ordering::Release);
        guarded
            .rig
            .custody
            .current_session
            .store(7, Ordering::Release);
        guarded.rig.stop().await;
    }
}

/// The lifecycle release (Service stop, low power) requests Auto once and
/// waits within its budget; an owner that does not answer keeps the
/// hardware, and its late receipt still releases.
#[tokio::test]
async fn a_lifecycle_release_requests_auto_once_within_its_budget() {
    let guarded = guarded();
    // Nothing owned: nothing to release, nothing asked.
    assert!(
        guarded
            .rig
            .runtime
            .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
            .await
            .is_none()
    );
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;

    let expired = guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await
        .unwrap();
    assert_eq!((expired.status, expired.message.as_str()), (2, EXPIRED));
    assert_eq!(guarded.autos(), 1);
    assert!(guarded.hold().delegated());

    // A second boundary asks nothing more.
    guarded.client.complete_on_auto(true);
    guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await;
    assert_eq!(guarded.autos(), 1);
    guarded.client.complete(EndReason::SessionChanged);
    let released = guarded
        .rig
        .runtime
        .release_fan_stop_for_lifecycle(&guarded.mailbox, Duration::from_millis(100))
        .await;
    assert!(released.is_none(), "nothing blocks the writers any more");
    assert!(!guarded.hold().blocks());
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// Service stop returns an owned Stop to Auto before its drain, closes the
/// client and waits for its run, so the handback is archived.
#[tokio::test]
async fn service_stop_returns_an_owned_stop_to_auto_and_closes_the_client() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded.client.complete_on_auto(true);
    guarded.ended.store(true, Ordering::Release);
    let release = guarded.rig.source.lock().await.release_fan_stop();
    release.expect("Stop's fan phase").await.unwrap();
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    let calls = guarded.client.calls();
    assert!(
        matches!(calls[calls.len() - 2..], [Call::Close, Call::WaitClosed(_)]),
        "{calls:?}"
    );
    // The drain then runs with the hardware returned.
    guarded.rig.stop().await;
    assert_eq!(guarded.autos(), 1);
}

/// A power boundary to battery, or to a supply only the owner may classify,
/// keeps the Stop and leaves the destination profile owed; a known stronger
/// supply returns to Auto first, once.
#[tokio::test]
async fn a_power_boundary_keeps_a_stop_unless_the_supply_grew() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let deadline = || tokio::time::Instant::now() + Duration::from_millis(200);
    for source in [power::BATTERY, power::EXTERNAL_UNKNOWN, power::USB_C] {
        assert!(
            guarded
                .rig
                .runtime
                .fan_stop_power_boundary(&guarded.rig.reader, source, deadline())
                .await,
            "{source}: the destination profile waits"
        );
        assert_eq!(guarded.autos(), 0, "{source}");
        assert!(guarded.hold().delegated(), "{source}");
        // The paused trigger keeps its debt: every writer still pauses.
        assert_eq!(
            guarded.rig.reader.laptop_control_pause().as_deref(),
            Some(GUARDIAN_BLOCKED)
        );
    }

    guarded.client.complete_on_auto(true);
    assert!(
        !guarded
            .rig
            .runtime
            .fan_stop_power_boundary(&guarded.rig.reader, power::PLUGGED_IN, deadline())
            .await,
        "the destination profile may run"
    );
    assert_eq!(guarded.autos(), 1);
    assert!(!guarded.hold().blocks());
    // With nothing owned a boundary is the ordinary one.
    assert!(
        !guarded
            .rig
            .runtime
            .fan_stop_power_boundary(&guarded.rig.reader, power::BATTERY, deadline())
            .await
    );
    assert_eq!(guarded.autos(), 1);
    guarded.rig.stop().await;
}

/// History carries managed's transition texts, the owner's failure
/// included.
#[cfg(feature = "service-diagnostics-export-v1")]
#[tokio::test]
async fn history_records_each_transition_with_managed_s_wording() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    guarded
        .client
        .fail("Guardian channel failed (IOException).");
    guarded.maintain().await;
    let recorded = guarded
        .rig
        .runtime
        .diagnostic_history()
        .summaries_for_tests();
    let expected = [
        ("Applied", format!("Fan Stop/Auto Stopped: {STOPPED}")),
        (
            "Blocked",
            "Fan Stop/Auto RecoveryRequired: Guardian channel failed (IOException).".to_owned(),
        ),
    ];
    for (status, summary) in expected {
        assert!(
            recorded.iter().any(
                |(recorded_status, recorded_summary)| *recorded_status == status
                    && *recorded_summary == summary
            ),
            "{summary}: {recorded:?}"
        );
    }
    guarded.rig.stop().await;
}

/// A permit that authorizes nothing and counts what the lane asks of it.
struct Probe {
    fan: bool,
    asked: AtomicUsize,
}

impl Probe {
    fn new(fan: bool) -> Arc<Self> {
        Arc::new(Self {
            fan,
            asked: AtomicUsize::new(0),
        })
    }
}

impl crate::discovery::performance::mutation::Permit for Probe {
    fn authorize(&self) -> Option<ReadAdmission> {
        self.asked.fetch_add(1, Ordering::AcqRel);
        None
    }
    fn is_fan(&self) -> bool {
        self.fan
    }
    fn cleanup(&self) -> bool {
        self.asked.fetch_add(1, Ordering::AcqRel);
        true
    }
    fn resolve(
        &self,
        _: i32,
        _: crate::discovery::performance::ObservedPerformance,
        _: &AtomicBool,
    ) -> io::Result<Option<openblade_domain::thermal_mutation::Destination>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
    fn record(&self, _: openblade_domain::thermal_mutation::Progress) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// The mailbox reader's own refusal, behind every writer's pause: while the
/// hardware is delegated neither lane reads a permit's admission, an owned
/// fan handback's included, and nothing reaches the device. Without the
/// delegation both lanes get as far as that admission.
#[tokio::test]
async fn the_reader_refuses_every_job_and_cleanup_while_delegated() {
    use crate::installed::readiness::mailbox_read::CleanupScope;
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    // A write activates the cleanup lane, so a cleanup permit reaches its
    // admission unless something refuses it first.
    let written = guarded.rig.set(50, value(2, 1)).await;
    assert_eq!(written["result"]["status"], 1, "{written}");
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(2);
    let lease = guarded
        .rig
        .reader
        .delegate_fan_stop()
        .await
        .expect("a delegation");
    let exchanges = guarded.mailbox_exchanges();
    let job = Probe::new(false);
    assert!(
        guarded
            .rig
            .reader
            .mutate(job.clone(), deadline())
            .await
            .is_err()
    );
    assert_eq!(job.asked.load(Ordering::Acquire), 0, "a job's admission");
    for fan in [false, true] {
        let cleanup = Probe::new(fan);
        let refused = guarded
            .rig
            .reader
            .mutate_cleanup_in(cleanup.clone(), CleanupScope::OwnedStop, deadline())
            .await;
        assert!(refused.is_err(), "{fan}");
        assert_eq!(cleanup.asked.load(Ordering::Acquire), 0, "{fan}");
    }
    assert_eq!(guarded.mailbox_exchanges(), exchanges);
    assert!(guarded.hold().delegated());

    drop(lease);
    // The same permits now reach their admission, which refuses them.
    let job = Probe::new(false);
    assert!(
        guarded
            .rig
            .reader
            .mutate(job.clone(), deadline())
            .await
            .is_err()
    );
    assert!(job.asked.load(Ordering::Acquire) > 0);
    let cleanup = Probe::new(true);
    let refused = guarded
        .rig
        .reader
        .mutate_cleanup_in(cleanup.clone(), CleanupScope::OwnedStop, deadline())
        .await;
    assert!(refused.is_err());
    assert!(cleanup.asked.load(Ordering::Acquire) > 0);
    guarded.rig.stop().await;
}

#[cfg(feature = "service-lighting-v1")]
mod lighting {
    use super::*;

    const STATIC: &str = r#"{"effect":1,"color":{"red":200,"green":10,"blue":5},"brightness":10,"parameters":{"kind":"static","color":{"red":200,"green":10,"blue":5}},"logoMode":null}"#;
    const STATIC_GREEN: &str = r#"{"effect":1,"color":{"red":71,"green":225,"blue":12},"brightness":10,"parameters":{"kind":"static","color":{"red":71,"green":225,"blue":12}},"logoMode":null}"#;

    async fn set(rig: &Rig, n: u8, settings: &str) -> Value {
        let request = format!(
            r#"{{"operation":"setLightingOverride","version":91,"requestId":"aaaaaaaa-bbbb-cccc-dddd-{n:012}","value":{{"value":{settings},"lifetime":1}}}}"#
        )
        .into_bytes();
        rig.request_payload("setLightingOverride", request, USER, SID)
            .await["result"]
            .clone()
    }

    /// A rig whose lighting doubt is latched by a frame that may have been
    /// submitted.
    async fn doubted() -> Guarded {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.rig.port.state.lock().unwrap().lighting = [0x40, 1, 0];
        set(&guarded.rig, 101, STATIC).await;
        guarded.rig.port.state.lock().unwrap().matrix_fail = Some(2);
        set(&guarded.rig, 102, STATIC_GREEN).await;
        assert!(guarded.rig.runtime.lighting_latched_for_tests());
        fresh_observe(&guarded.rig).await;
        guarded.classify(power::USB_C);
        guarded
    }

    fn exchanges(guarded: &Guarded) -> (usize, usize) {
        let state = guarded.rig.port.state.lock().unwrap();
        (state.lighting_sent.len(), state.sent.len())
    }

    /// A latched lighting doubt resolves read-only without the record's
    /// pause, so the delegation refuses the lighting request itself: managed's
    /// guardian-blocked reply, and not one exchange.
    #[tokio::test]
    async fn a_latched_lighting_doubt_is_not_resolved_while_delegated() {
        let guarded = doubted().await;
        let lease = guarded
            .rig
            .reader
            .delegate_fan_stop()
            .await
            .expect("a delegation");
        let before = exchanges(&guarded);
        assert_eq!(
            set(&guarded.rig, 103, STATIC).await,
            json!({"status": 2, "message": GUARDIAN_BLOCKED})
        );
        assert_eq!(exchanges(&guarded), before);
        assert!(guarded.rig.runtime.lighting_latched_for_tests());
        drop(lease);
        // Once the owner has released, the doubt resolves as before.
        let resolved = set(&guarded.rig, 104, STATIC).await;
        assert_ne!(resolved["message"], GUARDIAN_BLOCKED, "{resolved}");
        assert!(exchanges(&guarded) != before);
        guarded.rig.stop().await;
    }

    /// An unconfirmed lighting write is a pending write confirmation: a Stop
    /// requested over it dispatches nothing and fences, as managed does.
    #[tokio::test]
    async fn a_stop_over_a_latched_lighting_doubt_fences() {
        let guarded = doubted().await;
        let reply = guarded.rig.request(mode(1, 1)).await["result"].clone();
        assert_eq!(
            reply,
            json!({"status": 2, "message": "Guardian startup or transaction ownership is unresolved."})
        );
        assert!(guarded.client.calls().is_empty());
        let hold = guarded.hold();
        assert!(hold.fenced() && !hold.delegated());
        guarded.rig.stop().await;
    }
}

/// The display-brightness release at a boundary is refused with managed's
/// guardian-blocked reply while the hardware is delegated, and runs again
/// once the owner has released.
#[cfg(feature = "service-brightness-hid-usage-v1")]
#[tokio::test]
async fn the_brightness_release_is_refused_while_delegated() {
    let guarded = guarded();
    fresh_observe(&guarded.rig).await;
    guarded.stop(1).await;
    let end = || tokio::time::Instant::now() + Duration::from_millis(300);
    let refused = guarded
        .rig
        .runtime
        .release_display_brightness(Duration::from_millis(300), end())
        .await
        .expect("a refusal");
    assert_eq!(
        (refused.status, refused.message.as_str()),
        (2, GUARDIAN_BLOCKED)
    );
    guarded.client.complete_on_auto(true);
    guarded.rig.request(mode(2, 0)).await;
    let released = guarded
        .rig
        .runtime
        .release_display_brightness(Duration::from_millis(300), end())
        .await;
    assert!(released.is_none_or(|outcome| outcome.message != GUARDIAN_BLOCKED));
    guarded.rig.stop().await;
}

/// A Stop kept across a boundary to a known lower supply is published as
/// managed's status message by the next maintenance pass; a supply only
/// the owner may classify publishes none.
#[tokio::test]
async fn a_deferred_power_boundary_is_published_as_the_status_message() {
    use crate::installed::readiness::thermal_mutation::FAN_STOP_DEFERRED;
    for (source, published) in [(power::BATTERY, true), (power::EXTERNAL_UNKNOWN, false)] {
        let guarded = guarded();
        fresh_observe(&guarded.rig).await;
        guarded.stop(1).await;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
        assert!(
            guarded
                .rig
                .runtime
                .fan_stop_power_boundary(&guarded.rig.reader, source, deadline)
                .await
        );
        // The message is this publication's, as managed's is: the next
        // projection composes its own.
        let publications = guarded.rig.source.lock().await.publications().unwrap();
        guarded.maintain().await;
        let status = serde_json::to_value(&publications.borrow().active).unwrap();
        assert_eq!(
            status["message"] == FAN_STOP_DEFERRED,
            published,
            "{source}: {}",
            status["message"]
        );
        assert_eq!(status["fanStopStatus"]["state"], 2);
        // It is owed once.
        guarded.maintain().await;
        guarded.maintain().await;
        guarded.client.complete_on_auto(true);
        guarded.rig.request(mode(2, 0)).await;
        guarded.rig.stop().await;
    }
}

/// Manual fans leave no confirmed preset on this model, so a Stop cannot
/// begin over fans the Service set: the ordinary fan ownership managed
/// retires at a confirmed Stop (`AdvanceFanAuthorityEpoch`) cannot exist
/// when one is confirmed here.
#[tokio::test]
async fn a_stop_cannot_begin_over_manual_fans() {
    let guarded = guarded();
    guarded.rig.port.state.lock().unwrap().fans = [1; 2];
    let observed = fresh_observe(&guarded.rig).await;
    assert!(
        observed["status"]["confirmedState"]["performance"].is_null(),
        "{observed}"
    );
    assert_eq!(
        guarded.rig.request(mode(1, 1)).await["result"],
        json!({"status": 2, "message": "Fresh device, controller, power, session and thermal admission is required."})
    );
    assert!(guarded.client.calls().is_empty());
    assert!(!guarded.hold().blocks());
    guarded.rig.stop().await;
}
