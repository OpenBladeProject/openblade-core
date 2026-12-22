//! The native capability contract: every status carries this composition's
//! record (`capability_record`), managed's unavailable record until an exact
//! state is confirmed and its identified record beside one, and every
//! projection of one confirmed state, read, retained, unavailable, battery or
//! rebased after a mutation, carries the same record.
use super::capability_record::compiled;
use super::*;
use serde_json::json;

fn identified() -> FeatureRecord {
    compiled(true)
}

fn unidentified() -> FeatureRecord {
    compiled(false)
}

/// The identified record is the exact model's and differs from the
/// unidentified one in every composition: HyperBoost is at least read only.
#[test]
fn identity_selects_the_record() {
    let identified = Value::from(identified());
    let unidentified = Value::from(unidentified());
    assert_ne!(identified, unidentified);
    assert_eq!(unidentified["hyperBoostAccess"], Value::Null);
    assert_eq!(unidentified["supportsTemporaryFullCharge"], false);
    assert!(identified["hyperBoostAccess"].as_i64().unwrap() >= 1);
    // Nothing native does not serve is claimed, whatever the composition.
    assert_eq!(identified["hostManagedLaptopControls"], json!([]));
    assert_eq!(
        identified["supportsPlaybackMuteIndicator"],
        StatusRequest::serves("setPlaybackMuteIndicator")
    );
    assert_eq!(identified["supportsFanStop"], false);
    assert_eq!(identified["cpuPowerLimit"], Value::Null);
    assert_eq!(identified["cpuVoltageOptimizer"], Value::Null);
}

/// The special-key binding capability is managed's `CreateCapabilities` pair
/// (`ReadWrite` and `SpecialKeySlotSet.All`, M1 to M5 = 31), which managed
/// publishes only from an open lighting port: Driver mode read back. The
/// compiled baseline record always keeps the unconfirmed pair, and
/// `set_special_keys` publishes the managed pair only where asked.
#[test]
fn special_keys_are_unconfirmed_in_the_baseline_and_published_only_on_request() {
    for identified in [false, true] {
        let record = Value::from(compiled(identified));
        assert_eq!(record["specialKeyBindingsAccess"], Value::Null);
        assert_eq!(record["writableSpecialKeySlots"], json!(0));
    }
    #[cfg(feature = "service-special-key-bindings-v1")]
    {
        use super::capability_record::set_special_keys;
        let mut record = compiled(true);
        set_special_keys(&mut record, true);
        let record = Value::from(record);
        assert_eq!(record["specialKeyBindingsAccess"], json!(2));
        assert_eq!(record["writableSpecialKeySlots"], json!(31));
        let mut record = compiled(true);
        set_special_keys(&mut record, false);
        let record = Value::from(record);
        assert_eq!(record["specialKeyBindingsAccess"], Value::Null);
        assert_eq!(record["writableSpecialKeySlots"], json!(0));
    }
}

/// What a bound special key needs from the Service is implied by the
/// feature that publishes the capability: the Driver-mode owner whose
/// confirmation gates it, the two operations the Agent's bound keys send, and
/// the verified model number its decode reads. A composition that publishes the
/// capability without serving them would swallow a key.
#[test]
fn the_special_key_capability_implies_what_a_bound_key_needs() {
    if cfg!(feature = "service-special-key-bindings-v1") {
        assert!(StatusRequest::serves("cyclePerformanceShortcut"));
        assert!(StatusRequest::serves("applyOneShotLaptopControl"));
    }
}

// The implied features, checked at compile time.
#[cfg(feature = "service-special-key-bindings-v1")]
const _: () = {
    assert!(cfg!(feature = "service-keyboard-driver-mode-v1"));
    assert!(cfg!(feature = "service-live-readings-v1"));
    assert!(cfg!(feature = "service-lighting-v1"));
};

/// The premises of native's typed refusal of `observeCpuTuning`,
/// `setCpuTuning` and `restoreCpuTuning` (`unserved::tests::RETIRED_PARITY`)
/// and of its constant `clearLocalDimming` refusal (`local_dimming_mutation`)
/// on RZ09-0581: managed refuses each with no write because the exact model
/// has no CPU tuning capability and no Clear command. A record that claims
/// either must review those operations first. An absent member decodes as
/// null, so absence holds too.
#[test]
fn the_record_keeps_the_premises_of_the_retired_refusals() {
    for record in [identified(), unidentified()] {
        let record = Value::from(record);
        for member in ["cpuPowerLimit", "cpuVoltageOptimizer", "intelCpuPowerLimit"] {
            assert!(
                record.get(member).is_none_or(Value::is_null),
                "{member}: {}",
                record[member]
            );
        }
    }
    // The Tray offers its Clear row only where `supportsClear` is true, so
    // serving the operation (`service-local-dimming-clear-v1`) shows no control.
    let local_dimming = &Value::from(identified())["localDimming"];
    assert_eq!(local_dimming["supportsClear"], false);
    assert!(!openblade_protocol::local_dimming::admits_clear(
        OBSERVED_CAPABILITIES_MODEL.2
    ));
}

/// The controls each served request family admits, as the record states
/// them for this build.
#[test]
fn the_record_admits_what_this_composition_serves() {
    let record = Value::from(identified());
    let serves = StatusRequest::serves;
    let listed = |name: &str| !record[name].as_array().unwrap().is_empty();
    assert_eq!(
        listed("performancePresets"),
        serves("setPerformanceOverride")
    );
    assert_eq!(
        record["fanModes"].as_array().unwrap().len() > 1,
        serves("setFanOverride")
    );
    assert_eq!(listed("chargeLimits"), serves("setBatteryPolicy"));
    assert_eq!(listed("lightingEffects"), serves("setLightingOverride"));
    // Every one-shot control or none (`one_shot_mutation`).
    assert_eq!(
        listed("oneShotLaptopControls"),
        serves("applyOneShotLaptopControl")
    );
    assert_eq!(
        record["supportsKeyboardBrightness"],
        serves("stepKeyboardBrightness")
    );
    assert_eq!(
        listed("supportedLightingRefreshRates"),
        serves("setLightingRefreshRate")
    );
    // Two requests are dispatched without their backend, and refuse:
    // `setFullChargeOverride` without the temporary-charge lane
    // (`battery_mutation`), and `setHyperBoost` without the probes the
    // native composition sets only beside the lifecycle triggers
    // (`thermal_mutation` asserts that at compile time).
    assert_eq!(
        record["supportsTemporaryFullCharge"],
        cfg!(feature = "service-temporary-charge-v1")
    );
    // Managed's GPU overclock is published only where the GPU clock lane is
    // compiled; a status without a composed lane nulls it again
    // (`Snapshot::with_gpu_clock_lane`). Its ReadWrite access is backed by the
    // GPU-only `setGpuClockTuning`, which the same feature serves, so no
    // composition publishes the record without it.
    assert_eq!(
        serves("setGpuClockTuning"),
        cfg!(feature = "service-gpu-clock-tuning-v1")
    );
    assert_eq!(
        record["gpuOverclock"].is_null(),
        !cfg!(feature = "service-gpu-clock-tuning-v1")
    );
    assert_eq!(
        record["hyperBoostAccess"] == 2,
        cfg!(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))
    );
    assert_eq!(
        record["hasFanStopTrialEvidence"] == true,
        serves("setFanStopMode")
    );
    // Managed's host-rendered effects (Reactive, Ripple, AmbientAwareness,
    // AudioMeter and Sequence) are in the record only where the renderer
    // draws them (`service-lighting-effects-v2`).
    let effects = record["lightingEffects"].as_array().unwrap();
    for effect in [4, 9, 10, 11, 13] {
        assert_eq!(
            effects.contains(&json!(effect)),
            cfg!(all(
                feature = "service-lighting-v1",
                feature = "service-lighting-effects-v2"
            )),
            "{effect}"
        );
    }
    // Managed's ManualCurve is a fan mode exactly where the curve loop
    // serves it (`service-fan-curve-v1`).
    assert_eq!(
        record["fanModes"].as_array().unwrap().contains(&json!(2)),
        cfg!(feature = "service-fan-curve-v1")
    );
}

/// Manual fans are ranged exactly for the presets native's fan recipes plan
/// from (`fan_recipe::Plan::select` over each preset's Automatic baseline),
/// and the range is the intent `FanIntent::checked` admits.
#[cfg(feature = "service-fan-mutation-v2")]
#[test]
fn the_fan_ranges_are_the_presets_native_plans_manual_fans_from() {
    use openblade_domain::fan_recipe::{FanIntent, Plan};
    use openblade_domain::thermal_observation::ObservedPerformance as O;
    let record = Value::from(identified());
    let ranges = record["fanSpeedRangesByPerformancePreset"]
        .as_object()
        .unwrap();
    let baselines = [
        ("Silent", O::SilentAutomatic),
        ("Balanced", O::BalancedAutomatic),
        ("Performance", O::PerformanceAutomatic),
        ("BatterySaver", O::BatterySaverAutomatic),
        ("BatteryBalanced", O::BatteryBalancedAutomatic),
        (
            "Custom",
            O::Custom {
                manual: false,
                levels: None,
            },
        ),
    ];
    let fixed = FanIntent::checked(1, 3000).unwrap();
    for (name, baseline) in baselines {
        assert_eq!(
            ranges.contains_key(name),
            Plan::select(baseline, fixed, 0).is_some(),
            "{name}"
        );
    }
    for range in ranges.values().chain([&record["fanSpeedRange"]]) {
        let (minimum, maximum, step) = (
            range["minimumRpm"].as_u64().unwrap() as u16,
            range["maximumRpm"].as_u64().unwrap() as u16,
            range["stepRpm"].as_u64().unwrap() as u16,
        );
        assert!(FanIntent::checked(1, minimum).is_some());
        assert!(FanIntent::checked(1, maximum).is_some());
        assert!(FanIntent::checked(1, minimum - step).is_none());
        assert!(FanIntent::checked(1, maximum + step).is_none());
        assert!(FanIntent::checked(1, minimum + step / 2).is_none());
    }
}

#[cfg(all(windows, feature = "service-mailbox-observation-v1"))]
mod projections {
    use super::*;
    use openblade_domain::thermal_observation::ObservedPerformance;
    use std::time::Duration;

    fn base() -> Snapshot {
        Snapshot::observed_read_only(0, 0, false, false, vec![], None, "Awaiting.".into())
    }

    fn read(performance: ObservedPerformance, fresh: bool) -> Snapshot {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        base().with_mailbox_read(performance, ReadConfirmation::new(deadline, move || fresh))
    }

    fn capabilities(status: &Snapshot) -> Option<&FeatureRecord> {
        status.capabilities.as_ref()
    }

    /// The source files outside tests that call `projection`, relative to
    /// `src`.
    fn publishers(projection: &str) -> Vec<String> {
        let call = format!(".{projection}(");
        fn walk(
            dir: &std::path::Path,
            root: &std::path::Path,
            call: &str,
            found: &mut Vec<String>,
        ) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                let relative = relative.replace('\\', "/");
                if relative.contains("test") {
                    continue;
                }
                if path.is_dir() {
                    walk(&path, root, call, found);
                } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(call)) {
                    found.push(relative);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &call, &mut found);
        found.sort();
        found
    }

    /// Publishing confirmed GPU offsets in a build without the GPU clock lane
    /// fails in development, whatever projection added them.
    #[cfg(all(debug_assertions, not(feature = "service-gpu-clock-tuning-v1")))]
    #[test]
    #[should_panic(expected = "confirmedState.gpuClockOffsets is published")]
    fn publishing_gpu_offsets_needs_the_gpu_overclock_record() {
        let mut observed = read(ObservedPerformance::BalancedAutomatic, true);
        observed
            .confirmed_state
            .as_mut()
            .unwrap()
            .insert("gpuClockOffsets".into(), json!({}));
        let _ = crate::service_status::encode_status_event(&observed);
    }

    /// The GPU clock lane's projection: without a composed lane the record's
    /// GPU overclock is null and no offsets are published, whatever is
    /// offered; with one the record is managed's envelope, ReadWrite unless
    /// the installed GPU refused offsets, and the confirmed state carries the
    /// lane's confirmed offsets, or null. A status with no confirmed state
    /// gains none.
    #[cfg(feature = "service-gpu-clock-tuning-v1")]
    #[test]
    fn the_gpu_clock_lane_publishes_its_record_and_confirmed_offsets() {
        let offsets = json!({"deviceName":"NVIDIA GeForce RTX 5090 Laptop GPU"});
        let observed = || read(ObservedPerformance::BalancedAutomatic, true);
        let published = |status: Snapshot| {
            let encoded: Value = serde_json::from_slice(
                &crate::service_status::encode_status_event(&status).unwrap(),
            )
            .unwrap();
            let status = &encoded["status"];
            (
                status["capabilities"]["gpuOverclock"].clone(),
                status["confirmedState"]["gpuClockOffsets"].clone(),
            )
        };
        let (record, confirmed) =
            published(observed().with_gpu_clock_lane(false, true, Some(offsets.clone())));
        assert_eq!((record, confirmed), (Value::Null, Value::Null));
        let (record, confirmed) = published(observed().with_gpu_clock_lane(true, true, None));
        assert_eq!(record["access"], 2);
        assert_eq!(record["coreOffsetMegahertz"]["maximum"], 400);
        assert_eq!(record["memoryOffsetMegahertz"]["maximum"], 3000);
        assert_eq!(confirmed, Value::Null);
        let (record, confirmed) =
            published(observed().with_gpu_clock_lane(true, true, Some(offsets.clone())));
        assert_eq!(record["access"], 2);
        assert_eq!(confirmed, offsets);
        // A GPU whose driver refused clock offsets keeps the model's envelope
        // as ObservedOnly (managed `WithInstalledGpuClockOffsetSupport`).
        let (unwritable, confirmed) = published(observed().with_gpu_clock_lane(true, false, None));
        let mut expected = record.clone();
        expected["access"] = json!(0);
        assert_eq!((unwritable, confirmed), (expected, Value::Null));
        // Managed downgrades only a ReadWrite policy: a ReadOnly record stays
        // ReadOnly on a refusing GPU.
        let mut read_only = observed();
        if let Some(Value::Object(gpu)) = read_only
            .capabilities
            .as_mut()
            .unwrap()
            .get_mut("gpuOverclock")
        {
            gpu.insert("access".into(), json!(1));
        }
        let (record, _) = published(read_only.with_gpu_clock_lane(true, false, None));
        assert_eq!(record["access"], 1);
        let unread = base().with_gpu_clock_lane(true, true, Some(offsets));
        assert!(unread.confirmed_state.is_none());
        assert!(capabilities(&unread).unwrap()["gpuOverclock"].is_null());
    }

    /// `Snapshot::with_special_keys` publishes the pair from the Service's
    /// confirmed Driver mode and the status's device verification, which the
    /// read source decides first (`ReadSource::project_device`), and from no
    /// member of the status itself: production bases (`base()` of the
    /// metadata, a retained copy, a rebase) carry no mode of their own.
    /// Without the mode, or unverified, it withdraws the pair, whatever the
    /// status carried before. It does not follow the confirmed state.
    #[cfg(feature = "service-special-key-bindings-v1")]
    #[test]
    fn the_special_key_pair_follows_the_services_confirmed_mode_and_verification() {
        let pair = |status: &Snapshot| {
            let record = capabilities(status).unwrap();
            (
                record["specialKeyBindingsAccess"].clone(),
                record["writableSpecialKeySlots"].clone(),
            )
        };
        let published = (json!(2), json!(31));
        let withheld = (Value::Null, json!(0));
        let observed = || read(ObservedPerformance::BalancedAutomatic, true);
        assert_eq!(pair(&observed()), withheld);
        assert_eq!(pair(&observed().with_special_keys(true)), published);
        assert_eq!(pair(&observed().with_special_keys(false)), withheld);
        // Unverified: the model is not established.
        assert_eq!(pair(&base().with_special_keys(true)), withheld);
        // A withdrawal follows a publication.
        assert_eq!(
            pair(&observed().with_special_keys(true).with_special_keys(false)),
            withheld
        );
        // The production base: a metadata status that never read the device,
        // retained over the last thermal read and verified by the read
        // source, carries the pair with the Service's mode.
        let retained = base()
            .retained_mailbox(&observed(), 8)
            .with_device_verification(true);
        assert_eq!(pair(&retained), withheld);
        assert_eq!(pair(&retained.clone().with_special_keys(true)), published);
        // Past the confirmed state's retention, a verified status keeps the
        // identified record and the pair; an unverified one withdraws it even
        // while the mode is confirmed.
        let unavailable = base().unavailable_mailbox(9, "Lost.", true);
        assert!(unavailable.confirmed_state.is_none());
        assert_eq!(
            pair(
                &unavailable
                    .clone()
                    .with_device_verification(true)
                    .with_special_keys(true)
            ),
            published
        );
        assert_eq!(
            pair(
                &unavailable
                    .with_device_verification(false)
                    .with_special_keys(true)
            ),
            withheld
        );
        let encoded: Value = serde_json::from_slice(
            &crate::service_status::encode_status_event(&observed().with_special_keys(true))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            encoded["status"]["capabilities"]["writableSpecialKeySlots"],
            json!(31)
        );
    }

    /// The identified record is exact RZ09-0581 data and a confirmed state
    /// names no model, so the record is bound to its producers: the
    /// RZ09-0581 Reader and its battery evidence share its identity, and only
    /// the reviewed read, firmware and mutation paths over that Reader call
    /// a projection that confirms a state (`Snapshot::confirm`). A new
    /// caller fails here until it carries an identity of its own.
    #[test]
    fn the_record_is_bound_to_the_one_observation_producer() {
        assert_eq!(
            crate::discovery::performance::OBSERVED_IDENTITY,
            OBSERVED_CAPABILITIES_MODEL
        );
        let (model, _, product) = OBSERVED_CAPABILITIES_MODEL;
        let evidence: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_BatteryProduction.json"
        ))
        .unwrap();
        assert!(
            evidence
                .iter()
                .all(|entry| entry["device"]["model"] == model
                    && entry["device"]["productId"] == product)
        );
        let expected: [(&str, &[&str]); 3] = [
            (
                "with_mailbox_read",
                &[
                    "windows/scm/installed/fan_mutation.rs",
                    "windows/scm/installed/mailbox_read.rs",
                    "windows/scm/installed/thermal_mutation.rs",
                ],
            ),
            (
                "battery_projection",
                &[
                    "service_status.rs",
                    "windows/scm/installed/battery_mutation.rs",
                ],
            ),
            (
                "with_standard_performance",
                &["windows/scm/installed/firmware_source.rs"],
            ),
        ];
        for (projection, files) in expected {
            assert_eq!(publishers(projection), files, "{projection}");
        }
    }

    /// Before any read the status carries managed's unavailable record; a
    /// read, whatever it observed, and its retained projection carry the
    /// identified record; losing the read returns to the unavailable one.
    #[test]
    fn a_read_and_its_retained_and_unavailable_projections_agree() {
        assert_eq!(capabilities(&base()), Some(&unidentified()));
        for performance in [
            ObservedPerformance::HyperBoostObserved,
            ObservedPerformance::BalancedAutomatic,
        ] {
            let observed = read(performance, true);
            assert_eq!(
                capabilities(&observed),
                Some(&identified()),
                "{performance:?}"
            );
            assert_eq!(
                capabilities(&base().retained_mailbox(&observed, 2)),
                Some(&identified())
            );
            let gone = observed.unavailable_mailbox(3, " Gone.", false);
            assert_eq!(capabilities(&gone), Some(&unidentified()));
            // Retaining an unavailable read keeps no identity.
            assert_eq!(
                capabilities(&observed.retained_mailbox(&gone, 4)),
                Some(&unidentified())
            );
        }
    }

    /// A mutation's own fresh read publishes its confirmed state with the
    /// record it needs, whatever the previous publication carried; without
    /// a fresh read the previous publication's state keeps its own record.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_rebased_mutation_carries_the_record_of_the_state_it_publishes() {
        let previous = read(ObservedPerformance::HyperBoostObserved, true);
        let unavailable = previous.unavailable_mailbox(2, " Gone.", false);
        for latest in [&previous, &unavailable] {
            let rebased =
                read(ObservedPerformance::BalancedAutomatic, true).rebase_thermal_mutation(latest);
            assert_eq!(capabilities(&rebased), Some(&identified()));
            assert_eq!(
                rebased.confirmed_state.as_ref().unwrap()["hyperBoostActive"],
                false
            );
        }
        let stale = read(ObservedPerformance::BalancedAutomatic, false);
        let rebased = stale.rebase_thermal_mutation(&previous);
        assert_eq!(capabilities(&rebased), Some(&identified()));
        assert_eq!(
            rebased.confirmed_state.as_ref().unwrap()["hyperBoostActive"],
            true
        );
    }

    /// A battery reading confirms the exact device's state, so a status
    /// that had none takes the identified record with it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    #[test]
    fn a_battery_reading_publishes_the_identified_record() {
        let observed = base().battery_projection(None, Some((0xd0, Some(false))), "");
        assert_eq!(capabilities(&observed), Some(&identified()));
        assert_eq!(
            observed.confirmed_state.as_ref().unwrap()["battery"]["chargeLimitPercent"],
            0x50
        );
        // A reading native cannot publish confirms nothing.
        let none = base().battery_projection(None, Some((0x50, Some(true))), "");
        assert_eq!(capabilities(&none), Some(&unidentified()));
        assert!(none.confirmed_state.is_none());
    }
}

/// Managed's Fan Stop evidence for an exact RZ09-0581 host, whose production
/// factory admits both flags, and for any other host, which has neither. A
/// composition that serves the Fan Stop requests publishes the first; every
/// other keeps the second.
#[test]
fn the_record_carries_the_fan_stop_evidence_of_this_composition() {
    let vectors: Value =
        serde_json::from_str(include_str!("../../tests/data/fan-stop-vectors.json")).unwrap();
    let rows = vectors["capabilities"].as_array().unwrap();
    let exact = &rows[0];
    assert_eq!(exact["productName"], "Blade 16 - RZ09-0581");
    assert_eq!(exact["evidence"], json!({"trial": true, "source": true}));
    assert_eq!(
        rows[1]["evidence"],
        json!({"trial": false, "source": false})
    );
    let row = if cfg!(feature = "service-fan-stop-v1") {
        exact
    } else {
        &rows[1]
    };
    let record = Value::from(identified());
    assert_eq!(record["hasFanStopTrialEvidence"], row["evidence"]["trial"]);
    assert_eq!(
        record["hasFanStopSourceEvidence"],
        row["evidence"]["source"]
    );
    let unidentified = Value::from(unidentified());
    assert_eq!(unidentified["hasFanStopTrialEvidence"], false);
    assert_eq!(unidentified["hasFanStopSourceEvidence"], false);
}
