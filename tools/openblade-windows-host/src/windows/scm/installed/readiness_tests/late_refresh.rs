//! A late observation through the real framed dispatcher: clients keep the
//! last completed one, as managed's do, while the status the Service decides
//! from is the current refresh's (`service_status::client_view`). No hardware
//! or operating-system supplier is reached.
use super::*;

/// The members whose value `late` changed.
fn changed(shown: &Value, late: &Value) -> Vec<String> {
    let (shown, late) = (shown.as_object().unwrap(), late.as_object().unwrap());
    assert!(shown.keys().eq(late.keys()));
    shown
        .iter()
        .filter(|(name, value)| **name != "revision" && late[*name] != **value)
        .map(|(name, _)| name.clone())
        .collect()
}

/// The status a client reads from a `getStatus`.
async fn shown(rig: &Rig) -> Value {
    let reply = rig.get().await;
    assert_eq!(reply["success"], true, "{reply}");
    reply["status"].clone()
}

/// The published status the Service decides from.
fn decided(rig: &Rig) -> Value {
    let source = rig.source.try_lock().unwrap();
    let publication = source.publications().unwrap().borrow().clone();
    serde_json::to_value(&publication.active).unwrap()
}

/// From now on no observation completes within its budget.
fn stall(rig: &Rig) {
    rig.metadata.fetch_or(OBSERVER_EXPIRES, Ordering::AcqRel);
}

fn windows(rig: &Rig, battery: Option<bool>) {
    rig.port.state.lock().unwrap().windows_on_battery = Some(battery);
}

fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}

/// A verified device whose completed observation found battery power or AC,
/// after a request that bound its user's projection to every status.
async fn observed(battery: bool) -> Rig {
    let rig = Rig::new(files());
    rig.metadata.store(u8::from(battery), Ordering::Release);
    windows(&rig, Some(battery));
    fresh_observe(&rig).await;
    rig.set(250, Value::Null).await;
    fresh_observe(&rig).await;
    rig
}

/// Profiles whose battery settings differ from the plugged-in ones and from
/// the public defaults, so that a view shows whose intent it carries.
fn files() -> MemoryFiles {
    let files = MemoryFiles::default();
    files.profiles(1);
    let mut document = files.document("profiles.json");
    document["profiles"]["battery"]["performance"] = json!(4);
    document["profiles"]["battery"]["batteryProtectionEnabled"] = json!(false);
    files.put("profiles.json", document);
    files.commit_configuration();
    files
}

/// Windows AC presence stays shown until the Service's own capture fails or
/// finds battery power, each of which managed clears it for at once.
#[tokio::test]
async fn a_late_observation_keeps_the_external_power_its_capture_does_not_deny() {
    let rig = observed(false).await;
    let completed = shown(&rig).await;
    let written = writes(&rig);
    assert_eq!(completed["externalPowerPresent"], true, "{completed}");
    stall(&rig);
    let late = shown(&rig).await;
    assert_eq!(late["externalPowerPresent"], true);
    assert_eq!(late["activePowerSource"], completed["activePowerSource"]);
    assert_eq!(late["writesBlocked"], true);
    let decided = decided(&rig);
    assert_eq!(decided["externalPowerPresent"], false);
    for battery in [None, Some(true)] {
        windows(&rig, battery);
        let late = shown(&rig).await;
        assert_eq!(late["externalPowerPresent"], false, "{battery:?}");
        assert_eq!(late["writesBlocked"], true, "{battery:?}");
        assert_eq!(late["activePowerSource"], 3, "{battery:?}");
        windows(&rig, Some(false));
        assert_eq!(shown(&rig).await["externalPowerPresent"], true);
    }
    // A capture that admits nothing still read the power.
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    assert_eq!(shown(&rig).await["externalPowerPresent"], true);
    windows(&rig, None);
    assert_eq!(shown(&rig).await["externalPowerPresent"], false);
    windows(&rig, Some(false));
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    // A refused one may be a failed power read, except beside a controller.
    rig.custody.write_denied.store(true, Ordering::Release);
    assert_eq!(shown(&rig).await["externalPowerPresent"], false);
    rig.custody.write_denied.store(false, Ordering::Release);
    #[cfg(any(
        feature = "service-profile-triggers-v1",
        feature = "service-lighting-v1"
    ))]
    {
        rig.custody.controller.store(true, Ordering::Release);
        assert_eq!(shown(&rig).await["externalPowerPresent"], true);
        rig.custody.controller.store(false, Ordering::Release);
    }
    assert_eq!(writes(&rig), written);
    rig.stop().await;
}

/// Battery power stays shown with the user's intent on it, while the status
/// the Service decides from has no power class and resolves none.
#[tokio::test]
async fn a_late_observation_keeps_the_battery_source_and_its_intent_for_clients() {
    let rig = observed(true).await;
    let completed = shown(&rig).await;
    let written = writes(&rig);
    assert_eq!(completed["activePowerSource"], 1, "{completed}");
    stall(&rig);
    let late = shown(&rig).await;
    let mut changed = changed(&completed, &late);
    // Convergence says the power class is unsettled, as its steps find it.
    if cfg!(feature = "service-profile-triggers-v1") {
        const POWER_UNSETTLED: i32 = 10;
        assert_eq!(late["thermalConvergence"]["reason"], POWER_UNSETTLED);
        changed.retain(|name| name != "thermalConvergence");
    }
    assert_eq!(changed, [""; 0]);
    assert_eq!(late["writesBlocked"], true);
    let strict = decided(&rig);
    assert_eq!(strict["activePowerSource"], 3);
    assert_ne!(
        strict["desiredState"]["performance"],
        completed["desiredState"]["performance"]
    );

    // A failed capture keeps the class, as managed's does; AC ends it.
    windows(&rig, None);
    let late = shown(&rig).await;
    assert_eq!(late["activePowerSource"], 1);
    assert_eq!(late["externalPowerPresent"], false);
    windows(&rig, Some(false));
    let late = shown(&rig).await;
    assert_eq!(late["activePowerSource"], 3);
    assert_eq!(
        late["desiredState"]["performance"],
        decided(&rig)["desiredState"]["performance"]
    );
    assert_eq!(writes(&rig), written);
    rig.stop().await;
}

/// The members of a status that the power class decides.
#[cfg(feature = "service-profile-triggers-v1")]
fn by_class(status: &Value) -> Value {
    json!([
        status["activePowerSource"],
        status["desiredState"],
        status["performanceOverride"],
        status["fanOverride"],
        status["lightingOverride"],
        status["batteryPolicyOverride"],
        status["batteryProtectionOverride"],
        status["fullChargeOverride"],
        status["effectiveLaptopBehavior"],
    ])
}

/// Where the write capture admits nothing, the owner is shown the saved
/// settings at the same battery source, after a request and before any, and
/// the Service still decides from no power class.
#[cfg(feature = "service-profile-triggers-v1")]
#[tokio::test]
async fn a_late_view_of_the_saved_settings_shows_the_battery_ones() {
    let rig = observed(true).await;
    let completed = by_class(&shown(&rig).await);
    let written = writes(&rig);
    stall(&rig);
    for refusal in [
        &rig.custody.fresh_refuse,
        &rig.custody.write_denied,
        &rig.custody.controller,
    ] {
        refusal.store(true, Ordering::Release);
        let late = shown(&rig).await;
        assert_eq!(by_class(&late), completed, "{late}");
        assert_eq!(late["writesBlocked"], true);
        let strict = decided(&rig);
        assert_eq!(strict["activePowerSource"], 3);
        assert_ne!(strict["desiredState"], completed[1]);
        refusal.store(false, Ordering::Release);
    }
    assert_eq!(writes(&rig), written);
    rig.stop().await;

    let rig = Rig::new(files());
    rig.runtime.read_console(|| Some((SID.to_owned(), 7)));
    rig.metadata.store(1, Ordering::Release);
    windows(&rig, Some(true));
    fresh_observe(&rig).await;
    let completed = by_class(&shown(&rig).await);
    assert_eq!(completed[1]["performance"]["value"], 4, "{completed}");
    assert_eq!(completed[1]["battery"]["protectionEnabled"], false);
    stall(&rig);
    assert_eq!(by_class(&shown(&rig).await), completed);
    assert_eq!(writes(&rig), 0);
    rig.stop().await;
}

/// A feed subscriber is sent the client's form as well, and another session
/// none of the user's intent: a late refresh changes for each only what it
/// changes for the other.
#[tokio::test]
async fn the_published_events_carry_the_retained_battery_source() {
    let rig = observed(true).await;
    // What each session is sent now, and what the Service reads there.
    let events = || {
        let source = rig.source.try_lock().unwrap();
        let publication = source.publications().unwrap().borrow().clone();
        // `Publication::for_peer`, whose other session names no user.
        let statuses = [
            publication.active.clone(),
            publication.inactive.project_private(None),
        ];
        statuses.map(|status| {
            let event = crate::service_status::status_event(&status);
            let event = serde_json::to_value(event).unwrap();
            (
                event["status"].clone(),
                serde_json::to_value(&status).unwrap(),
            )
        })
    };
    shown(&rig).await;
    let completed = events().map(|(sent, _)| sent);
    stall(&rig);
    shown(&rig).await;
    let late = events();
    for (completed, (sent, strict)) in completed.iter().zip(&late) {
        assert_eq!(sent["activePowerSource"], 1);
        assert_eq!(strict["activePowerSource"], 3);
        let mut changed = changed(completed, sent);
        changed.retain(|name| name != "thermalConvergence");
        assert_eq!(changed, [""; 0]);
    }
    // The user's battery profile, which only their session is sent.
    let [(own, _), (other, _)] = &late;
    let performance = |sent: &Value| sent["desiredState"]["performance"].clone();
    assert_ne!(performance(own), performance(other));
    for intent in ["performanceOverride", "fanOverride", "lightingOverride"] {
        assert!(other[intent].is_null(), "{intent}: {other}");
    }
    rig.stop().await;
}

/// While battery power stays shown from the last observation, why the
/// controls are off is what holds now: a reason that came since is shown, one
/// that changed is replaced and one that ended is gone, each with its own
/// message and beside blocked writes.
#[tokio::test]
async fn a_late_observation_shows_why_the_controls_are_off_now() {
    let rig = observed(true).await;
    let held = |unclean: Option<Unclean>| *rig.custody.unclean.lock().unwrap() = unclean;
    held(Some(Unclean::ThermalHistory));
    let completed = shown(&rig).await;
    assert_eq!(completed["activePowerSource"], 1, "{completed}");
    assert_eq!(completed["controlsOffReason"], 2, "{completed}");
    stall(&rig);
    let mut revision = completed["revision"].as_u64().unwrap();
    for (unclean, reason) in [
        (Some(Unclean::FanOwned), 5),
        (None, 0),
        (Some(Unclean::OwnerBudget), 3),
    ] {
        held(unclean);
        let late = shown(&rig).await;
        assert_eq!(late["activePowerSource"], 1, "{late}");
        assert_eq!(late["controlsOffReason"], reason, "{late}");
        assert_eq!(late["writesBlocked"], true, "{late}");
        assert_eq!(decided(&rig)["controlsOffReason"], reason);
        let message = late["message"].as_str().unwrap();
        for other in [
            Unclean::ThermalHistory,
            Unclean::FanOwned,
            Unclean::OwnerBudget,
        ] {
            assert_eq!(
                message.contains(other.message()),
                Some(other) == unclean,
                "{message}"
            );
        }
        // Each is a new publication for a subscriber.
        let published = late["revision"].as_u64().unwrap();
        assert!(published > revision, "{reason}");
        revision = published;
    }
    rig.stop().await;
}

/// A laptop no longer read is named beside the battery power still shown.
#[tokio::test]
async fn a_late_observation_names_a_reader_lost_since() {
    let rig = observed(true).await;
    stall(&rig);
    assert_eq!(shown(&rig).await["controlsOffReason"], 0);
    rig.port.state.lock().unwrap().read_worker_error =
        Some(Arc::new(|| io::Error::other("injected reader failure")));
    let reply = fresh_observe(&rig).await;
    assert_eq!(reply["success"], false, "{reply}");
    let late = shown(&rig).await;
    assert_eq!(late["controlsOffReason"], 6, "{late}");
    assert_eq!(late["writesBlocked"], true, "{late}");
    assert_eq!(late["activePowerSource"], 1, "{late}");
    // No stop: this reader cannot confirm that its worker retired.
}
