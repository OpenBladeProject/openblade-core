use super::super::{ReadConfirmation, Snapshot, capability_record};
use super::*;
use openblade_domain::model::{
    self, ControlCollection,
    observation::StoredLevels,
    thermal::{Mode, Preset, Reading},
};
use std::time::Duration;
use tokio::time::Instant;

fn reviewed() -> impl Iterator<Item = &'static ModelContract> {
    model::ALL
        .iter()
        .filter(|row| row.control == ControlCollection::FunctionalProbe)
}

fn preset(contract: &'static ModelContract, preset: Preset) -> ModelObservation {
    ModelObservation {
        contract,
        reading: Reading {
            mode: Mode::Preset(preset),
            manual_fans: false,
        },
        custom: None,
    }
}

fn read(observation: &ModelObservation) -> Snapshot {
    let now = Instant::now();
    Snapshot::observed_read_only(0, 0, false, false, vec![], None, "Awaiting.".into())
        .with_reviewed_read(
            observation,
            ReadConfirmation::new(now, now + Duration::from_secs(5), || true),
        )
        .with_reviewed_model(None)
}

fn value(snapshot: &Snapshot) -> Value {
    serde_json::to_value(snapshot).unwrap()
}

#[test]
fn every_source_reviewed_model_has_its_own_managed_record() {
    let models = reviewed().collect::<Vec<_>>();
    assert_eq!(models.len(), 38);
    let exact = capability_record::compiled(true);
    for contract in models {
        let own = row(contract).expect("a managed row");
        assert!(own.evidence_source.starts_with("https://"));
        let published = Value::from(record(contract));
        for (member, value) in &own.capabilities {
            assert_eq!(&published[member], value, "{} {member}", contract.model);
        }
        assert_ne!(published, Value::from(exact.clone()), "{}", contract.model);
        // Nothing that native has no writer for looks writable.
        for member in ["performancePresets", "customPerformanceLevels"] {
            let listed = published.get(member).and_then(Value::as_array);
            assert!(
                listed.is_none_or(Vec::is_empty),
                "{} {member}",
                contract.model
            );
        }
    }
    // The validated models are not published through this table.
    for contract in model::ALL
        .iter()
        .filter(|row| row.control != ControlCollection::FunctionalProbe)
    {
        assert!(row(contract).is_none(), "{}", contract.model);
    }
}

/// Managed `ConfirmedDeviceState` holds what the read established, and null
/// where it established nothing.
#[test]
fn a_read_publishes_its_own_values_and_nothing_else() {
    let contract = reviewed().find(|row| row.model == "RZ09-0483").unwrap();
    let levels = |cpu, gpu, offered, maximum_fans| {
        Some(StoredLevels {
            cpu,
            gpu,
            offered,
            maximum_fans,
        })
    };
    let cases = [
        (
            Mode::Preset(Preset::Silent),
            true,
            None,
            json!(Preset::Silent as i32),
            Value::Null,
            false,
        ),
        (
            Mode::HyperBoost,
            false,
            None,
            Value::Null,
            Value::Null,
            true,
        ),
        (
            Mode::Unreported,
            false,
            None,
            Value::Null,
            Value::Null,
            false,
        ),
        (
            Mode::Preset(Preset::Custom),
            false,
            levels(3, 1, true, true),
            json!(Preset::Custom as i32),
            json!({ "cpu": 3, "gpu": 1, "maximumFans": true }),
            false,
        ),
        // Levels the model does not offer stay unreported.
        (
            Mode::Preset(Preset::Custom),
            true,
            levels(4, 1, false, false),
            json!(Preset::Custom as i32),
            Value::Null,
            false,
        ),
    ];
    for (mode, manual_fans, custom, performance, levels, hyper_boost) in cases {
        let status = value(&read(&ModelObservation {
            contract,
            reading: Reading { mode, manual_fans },
            custom,
        }));
        let expected = json!({
            "performance": performance,
            "fans": i32::from(manual_fans),
            "battery": null,
            "lighting": null,
            "hyperBoostActive": hyper_boost,
            "customPerformance": levels,
            "gpuClockOffsets": null,
        });
        assert_eq!(status["confirmedState"], expected, "{mode:?}");
        assert_eq!(status["deviceVerified"], true);
        assert_eq!(status["writesBlocked"], true);
        assert_eq!(status["isExperimentalDevice"], true);
        assert_eq!(status["allowExperimentalFeatures"], true);
        assert_eq!(status["experimentalWritesPaused"], false);
        assert_eq!(
            status["experimentalSupportSource"],
            row(contract).unwrap().evidence_source.as_str()
        );
        assert_eq!(status["capabilities"], Value::from(record(contract)));
    }
}

/// The verified laptop's record and basis outlive its confirmed state, and no
/// status of another laptop, or of an unverified one, names them.
#[test]
fn the_basis_follows_the_verified_laptop_alone() {
    let contract = reviewed().next().unwrap();
    let status = || Snapshot::observed_read_only(0, 0, false, false, vec![], None, "".into());
    let unverified = value(&status().with_reviewed_model(Some(contract)));
    let own = |status: &Value| BASIS.iter().all(|member| status.get(member).is_some());
    let none = |status: &Value| BASIS.iter().all(|member| status.get(member).is_none());
    assert!(none(&unverified));
    assert_eq!(
        unverified["capabilities"],
        Value::from(capability_record::compiled(false))
    );

    let mut verified = status();
    verified.device_verified = true;
    verified.writes_blocked = false;
    let verified = verified.with_reviewed_model(Some(contract));
    let published = value(&verified);
    assert!(own(&published));
    assert_eq!(published["capabilities"], Value::from(record(contract)));
    assert_eq!(published["writesBlocked"], true);
    assert!(verified.reviewed_model().is_none());
    // The exact RZ09-0581's read replaces every one of them.
    let now = Instant::now();
    let exact = verified
        .with_mailbox_read(
            openblade_domain::thermal_observation::ObservedPerformance::BalancedAutomatic,
            ReadConfirmation::new(now, now + Duration::from_secs(5), || true),
        )
        .with_reviewed_model(None);
    let exact = value(&exact);
    assert!(none(&exact));
    assert_eq!(
        exact["capabilities"],
        Value::from(capability_record::compiled(true))
    );
}

/// The record comes with the state, before the publication's last step. The
/// next state, or none, leaves nothing of the laptop behind.
#[test]
fn another_state_replaces_the_laptop_with_the_reading() {
    let contract = reviewed().next().unwrap();
    let confirmation = || {
        let now = Instant::now();
        ReadConfirmation::new(now, now + Duration::from_secs(5), || true)
    };
    let status = Snapshot::observed_read_only(0, 0, false, false, vec![], None, "".into())
        .with_reviewed_read(&preset(contract, Preset::Balanced), confirmation());
    let capabilities = |status: &Snapshot| value(status)["capabilities"].clone();
    assert_eq!(capabilities(&status), Value::from(record(contract)));

    let expired = status.unavailable_mailbox(1, "", false);
    let exact = status.with_mailbox_read(
        openblade_domain::thermal_observation::ObservedPerformance::BalancedAutomatic,
        confirmation(),
    );
    for (next, identified) in [(expired, false), (exact, true)] {
        assert!(next.reviewed_model().is_none());
        let next = next.with_reviewed_model(None);
        let known = Value::from(capability_record::compiled(identified));
        assert_eq!(capabilities(&next), known);
        assert!(value(&next).get(BASIS[1]).is_none());
    }
}

/// Every automatic writer of the exact RZ09-0581 decides on the confirmed
/// state. A reviewed laptop's gives none of them anything to act on.
#[test]
fn a_reviewed_state_is_no_evidence_for_a_native_writer() {
    for contract in reviewed() {
        let mut observation = preset(contract, Preset::Balanced);
        observation.reading.manual_fans = true;
        let status = read(&observation);
        assert!(std::ptr::eq(status.reviewed_model().unwrap(), contract));
        #[cfg(feature = "service-profile-triggers-v1")]
        {
            assert_eq!(status.confirmed_thermal(), Default::default());
            assert!(!status.confirmed_manual_fans());
        }
        #[cfg(feature = "service-fan-stop-guardian-client-v1")]
        assert_eq!(status.confirmed_preset(), None);
    }
}

/// The record of a reviewed laptop with its basis fits where a profile save
/// left room for the exact RZ09-0581's (`profile_frame`), within the reserve.
#[test]
#[cfg(feature = "service-profiles-v1")]
fn a_reviewed_status_fits_the_measured_profile_frame() {
    let length = |status: &Snapshot| serde_json::to_vec(status).unwrap().len();
    let mut unread = Snapshot::observed_read_only(0, 0, false, false, vec![], None, "".into());
    unread.capabilities = Some(capability_record::compiled(true));
    let mut largest = 0;
    let mut sources = std::collections::BTreeSet::new();
    for contract in reviewed() {
        let mut status = read(&preset(contract, Preset::Balanced));
        status.confirmed_state = None;
        status.diagnostics = Default::default();
        status.render_message();
        largest = largest.max(length(&status));
        sources.insert(row(contract).unwrap().evidence_source.clone());
    }
    assert!(sources.len() > 1);
    let room = length(&unread) + super::super::profile_frame::RESERVE_BYTES / 4;
    assert!(largest <= room, "{largest} > {room}");
}

/// `tests/data/reviewed-status.json` holds what the packaged Service publishes
/// on a reviewed laptop, for the app's tests of how it is shown: after a read of
/// Silent with automatic fans, of Performance with manual fans, of HyperBoost,
/// and once a reading expired. It runs in that composition alone, since other
/// features add their own members. A mismatch prints the statuses to record.
#[test]
#[cfg(all(
    feature = "service-temporary-charge-v1",
    not(any(
        feature = "service-profiles-v1",
        feature = "service-hyperboost-v1",
        feature = "service-lighting-v1",
        feature = "service-live-readings-v1",
        feature = "service-keyboard-driver-mode-read-v1",
        feature = "service-diagnostics-export-v1"
    ))
))]
fn the_recorded_reviewed_statuses_are_the_published_ones() {
    let contract = reviewed().find(|row| row.model == "RZ09-0483").unwrap();
    let of = |mode, manual_fans| ModelObservation {
        reading: Reading { mode, manual_fans },
        ..preset(contract, Preset::Balanced)
    };
    let manual = of(Mode::Preset(Preset::Performance), true);
    let mut expired = read(&preset(contract, Preset::Silent));
    expired.confirmed_state = None;
    let published = [
        ("silentAutomatic", read(&preset(contract, Preset::Silent))),
        ("performanceManual", read(&manual)),
        ("hyperBoost", read(&of(Mode::HyperBoost, false))),
        ("expired", expired),
    ]
    .map(|(name, status)| {
        // As `ReadSource::derive_writes_blocked` gives it for this laptop.
        let reason = super::super::observation::ControlsOff::ChangesNotSupported;
        let mut status = value(&status.with_controls_off(Some(reason)));
        // Not of this build, so a release changes nothing here.
        status["serviceVersion"] = "0.0.0".into();
        (name, status)
    });
    let recorded = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/reviewed-status.json"
    ));
    // One status per line keeps the shared file reviewable in a diff.
    let lines = published.map(|(name, status)| format!("\"{name}\":{status}"));
    let published = format!("{{\n{}\n}}\n", lines.join(",\n"));
    assert!(recorded == published, "{published}");
}

/// Another status that takes over a reviewed read's confirmed state takes its
/// laptop with it, and the GPU clock lane's offsets never join that state.
#[test]
#[cfg(feature = "service-thermal-mutation-v1")]
fn a_copied_reviewed_state_keeps_its_laptop() {
    let contract = reviewed().next().unwrap();
    let mut status = read(&preset(contract, Preset::Balanced));
    status
        .confirmed_state
        .as_mut()
        .unwrap()
        .insert("gpuClockOffsets".into(), json!({ "core": 1, "memory": 2 }));
    let latest = Snapshot::observed_read_only(0, 0, false, false, vec![], None, "".into());
    let copied = status.rebase_thermal_mutation(&latest);
    assert!(std::ptr::eq(copied.reviewed_model().unwrap(), contract));
    let copied = value(&copied.with_reviewed_model(None));
    assert_eq!(copied["capabilities"], Value::from(record(contract)));
    assert!(copied["confirmedState"]["gpuClockOffsets"].is_null());
    assert_eq!(copied["writesBlocked"], true);
}
