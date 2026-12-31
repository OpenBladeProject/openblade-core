//! Typed refusal for a well-formed v95 request that names a managed
//! ServiceMessages operation this composition does not serve.
//!
//! Managed `ControlRequestHandler.HandleUserRequestAsync` replies to an
//! operation it does not dispatch with `Failure(requestId, UNSUPPORTED)`: a
//! correlated response with `success: false` and no body. The refusal reads
//! no state, takes no device or storage authority and records nothing, so it
//! is safe for every admitted caller. Unknown operation names, malformed or
//! duplicate-member payloads and other protocol versions are not decoded here
//! and keep closing the connection without a reply.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::OnceLock,
};

use openblade_windows_host::json_object;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Frame, PROTOCOL_VERSION, StatusRequest, StatusResponse};
use crate::service_frame::{invalid, is_guid};

/// The managed operation inventory. `WindowsReplay_FrozenWireInventoryMatchesManagedRegistry`
/// pins `operationFamilies` to the `ServiceRequest` discriminators, so this
/// list follows the contract instead of a hand-copied copy.
const CONTRACT: &str =
    include_str!("../../../../tests/OpenBlade.Contracts.Tests/WindowsReplay/v1/service.json");

/// The literal text of managed's unsupported-operation fallback.
pub(crate) const UNSUPPORTED: &str = "IPC request operation is unsupported.";

/// A correlated request for a known managed operation that this build does
/// not dispatch. Only the header is decoded; the body is never interpreted.
#[derive(Debug)]
pub(crate) struct UnservedRequest {
    request_id: String,
}

impl UnservedRequest {
    pub(crate) fn decode(payload: &[u8]) -> io::Result<Self> {
        let refused = || invalid("invalid Service request");
        openblade_domain::thermal_history::validate_json_members(payload)
            .map_err(|_| invalid("duplicate Service request member"))?;
        let mut members: Map<String, Value> =
            json_object::from_slice(payload).map_err(|_| refused())?;
        match members.remove("operation") {
            Some(Value::String(name))
                if managed_operations().contains(&name) && !StatusRequest::serves(&name) => {}
            _ => return Err(refused()),
        }
        // An exact Int32 `PROTOCOL_VERSION`, as the served decoder reads it:
        // its float form, a string or an out-of-range integer is not this
        // protocol.
        let version = match members.remove("version") {
            Some(Value::Number(number)) => number.as_i64(),
            _ => None,
        };
        let request_id = match members.remove("requestId") {
            Some(Value::String(id)) if is_guid(&id) => id,
            _ => return Err(refused()),
        };
        if version != Some(i64::from(PROTOCOL_VERSION)) {
            return Err(invalid("invalid Service status version or request ID"));
        }
        Ok(Self { request_id })
    }
}

impl StatusResponse {
    pub(crate) fn unsupported(request: &UnservedRequest) -> Self {
        Self {
            frame: Frame::Response,
            version: PROTOCOL_VERSION,
            request_id: request.request_id.to_ascii_lowercase(),
            success: false,
            error: Some(UNSUPPORTED.to_owned()),
            status: None,
            result: None,
            archive: None,
            error_code: None,
        }
    }
}

/// Every managed operation discriminator. A contract that cannot be read, has
/// another protocol version or repeats a name yields no operations, so every
/// request then keeps the fail-closed decode.
pub(crate) fn managed_operations() -> &'static BTreeSet<String> {
    static OPERATIONS: OnceLock<BTreeSet<String>> = OnceLock::new();
    OPERATIONS.get_or_init(|| parse(CONTRACT).unwrap_or_default())
}

fn parse(contract: &str) -> Option<BTreeSet<String>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Contract {
        protocol: Protocol,
        operation_families: BTreeMap<String, Vec<String>>,
    }
    #[derive(Deserialize)]
    struct Protocol {
        version: i32,
    }

    let contract: Contract = serde_json::from_str(contract).ok()?;
    if contract.protocol.version != PROTOCOL_VERSION {
        return None;
    }
    let mut operations = BTreeSet::new();
    for operation in contract.operation_families.into_values().flatten() {
        if operation.is_empty() || !operations.insert(operation) {
            return None;
        }
    }
    Some(operations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service_status::ProfilesBody;
    use serde_json::json;

    const ID: &str = "AAAAAAAA-bbbb-4ccc-8ddd-000000000001";

    fn frame(value: &Value) -> Vec<u8> {
        serde_json::to_vec(value).unwrap()
    }

    // One valid request per variant: each decodes wherever it is compiled.
    fn variants() -> [StatusRequest; 45] {
        let id = || ID.to_owned();
        let version = PROTOCOL_VERSION;
        [
            StatusRequest::SetBatteryPolicy {
                version,
                request_id: id(),
                value: openblade_domain::battery_history::Policy {
                    charge_limit_percent: 80,
                },
            },
            StatusRequest::SetBatteryProtection {
                version,
                request_id: id(),
                enabled: true,
            },
            StatusRequest::SetFullChargeOverride {
                version,
                request_id: id(),
                enabled: true,
            },
            StatusRequest::SetFanOverride {
                version,
                request_id: id(),
                value: None,
                settings: None,
            },
            StatusRequest::SetPerformanceOverride {
                version,
                request_id: id(),
                value: None,
            },
            StatusRequest::ReportApplicationContext {
                version,
                request_id: id(),
                instance_id: id(),
                sequence: 1,
                executable_path: None,
            },
            StatusRequest::GetStatus {
                version,
                request_id: id(),
            },
            StatusRequest::SubscribeStatus {
                version,
                request_id: id(),
            },
            StatusRequest::ObserveState {
                include_live_readings: false,
                requested_live_readings: 0,
                effective_live_readings: Some(0),
                version,
                request_id: id(),
            },
            StatusRequest::UpdateProfiles {
                version,
                request_id: id(),
                profiles: ProfilesBody::sample(),
            },
            StatusRequest::SetThermalControlPolicy {
                version,
                request_id: id(),
                policy: 1,
            },
            StatusRequest::ExportDiagnostics {
                version,
                request_id: id(),
                live_readings_enabled: true,
            },
            StatusRequest::AcknowledgeThermalPolicyUpgradeDisclosure {
                version,
                request_id: id(),
            },
            StatusRequest::ReapplyChangedSettings {
                version,
                request_id: id(),
            },
            StatusRequest::SetFanStopMode {
                version,
                request_id: id(),
                mode: 1,
            },
            StatusRequest::SetFanStopSettings {
                version,
                request_id: id(),
                settings: serde_json::json!({}),
            },
            StatusRequest::ResumeAutomaticFanStop {
                version,
                request_id: id(),
            },
            StatusRequest::SetBatterySaverFanStop {
                version,
                request_id: id(),
                enabled: false,
            },
            StatusRequest::CyclePerformanceShortcut {
                version,
                request_id: id(),
                source: 1,
            },
            StatusRequest::SetPerformanceShortcutPreview {
                version,
                request_id: id(),
                session_id: id(),
                generation: 1,
                preset: None,
            },
            StatusRequest::SetHyperBoost {
                version,
                request_id: id(),
                enabled: true,
            },
            StatusRequest::RecoverHyperBoostRestore {
                version,
                request_id: id(),
            },
            StatusRequest::SetLightingOverride {
                version,
                request_id: id(),
                value: crate::service_status::LightingBody::cleared(),
            },
            StatusRequest::SetDisplayBrightnessHidUsage {
                version,
                request_id: id(),
                usage: 0x6F,
            },
            StatusRequest::ShutdownOpenBlade {
                version,
                request_id: id(),
            },
            StatusRequest::ReportSessionPowerTransition {
                version,
                request_id: id(),
                instance_id: id(),
                instance_started_qpc: 1,
                sequence: 1,
                timestamp_qpc: 1,
                suspending: true,
            },
            StatusRequest::StepKeyboardBrightness {
                version,
                request_id: id(),
                direction: 1,
                lifetime: 0,
            },
            StatusRequest::SetLightingRefreshRate {
                version,
                request_id: id(),
                refresh_rate: 1,
            },
            StatusRequest::ApplyOneShotLaptopControl {
                version,
                request_id: id(),
                value: crate::service_status::OneShotLaptopControl {
                    control: 0,
                    enabled: Some(true),
                    function_key_mode: None,
                },
            },
            StatusRequest::SetFirmwareCompatibilityOverride {
                version,
                request_id: id(),
                enabled: true,
            },
            StatusRequest::SetExternalLightingOverridePolicy {
                version,
                request_id: id(),
                enabled: true,
            },
            StatusRequest::SetIndependentLightingOverride {
                version,
                request_id: id(),
                value: None,
            },
            StatusRequest::SetKeyboardLightingControlMode {
                version,
                request_id: id(),
                mode: 0,
            },
            StatusRequest::SetLightingSuppression {
                version,
                request_id: id(),
                reason: 0,
                suppressed: true,
            },
            StatusRequest::PulseReactiveKey {
                version,
                request_id: id(),
                pulse: crate::service_status::ReactiveKeyPulse {
                    matrix_slot: 1,
                    observed_timestamp: None,
                },
            },
            StatusRequest::PushAmbientLightingFrame {
                version,
                request_id: id(),
                rgb_bytes: crate::service_status::AmbientFrame::new(
                    [0; crate::service_status::lighting_ops::AMBIENT_BYTES],
                )
                .unwrap(),
            },
            StatusRequest::PushUniformLightingFrame {
                version,
                request_id: id(),
                frame: crate::service_status::UniformFrame {
                    color: crate::service_status::lighting_ops::Rgb::default(),
                },
            },
            StatusRequest::SetPlaybackMuteIndicator {
                version,
                request_id: id(),
                muted: true,
            },
            StatusRequest::ReportWindowsDynamicLightingAdvisory {
                version,
                request_id: id(),
                model_number: "RZ09-0528".into(),
                advisory: 2,
            },
            StatusRequest::SetGpuClockTuning {
                version,
                request_id: id(),
                value: serde_json::json!({"enabled":true,"offsets":{"coreMegahertz":125,"memoryMegahertz":500}}),
                lifetime: 1,
            },
            StatusRequest::SetCoolingPadSettings {
                version,
                request_id: id(),
                settings: serde_json::json!({}),
            },
            StatusRequest::SetCoolingPadDemandLease {
                version,
                request_id: id(),
                lease_id: id(),
                rpm: 1500,
                duration_seconds: 30,
            },
            StatusRequest::RemoveCoolingPadDemandLease {
                version,
                request_id: id(),
                lease_id: id(),
            },
            StatusRequest::ReadCoolingPadStatus {
                version,
                request_id: id(),
            },
            StatusRequest::ReleaseCoolingPadControl {
                version,
                request_id: id(),
            },
        ]
    }

    #[test]
    fn served_operation_list_is_each_variant_discriminator() {
        let tags: BTreeSet<_> = variants()
            .iter()
            .map(|variant| {
                let tag = serde_json::to_value(variant).unwrap()["operation"].clone();
                assert_eq!(tag, variant.operation());
                variant.operation()
            })
            .collect();
        assert_eq!(tags, StatusRequest::OPERATIONS.into_iter().collect());
    }

    // The compiled feature table in `serves` matches what the typed decoder
    // admits in this lane, for every variant.
    #[test]
    fn served_operations_are_exactly_those_the_typed_decoder_admits() {
        for variant in variants() {
            let operation = variant.operation();
            let payload = serde_json::to_vec(&variant).unwrap();
            let decoded = StatusRequest::decode(&payload).map(|_| ());
            assert_eq!(
                decoded.is_ok(),
                StatusRequest::serves(operation),
                "{operation}: {decoded:?}"
            );
            // A served variant is never also taken as unserved.
            assert_eq!(
                UnservedRequest::decode(&payload).is_ok(),
                !StatusRequest::serves(operation),
                "{operation}"
            );
        }
    }

    #[test]
    fn contract_lists_every_managed_operation_once() {
        let operations = managed_operations();
        assert_eq!(operations.len(), 54);
        assert!(operations.contains("reportSessionPowerTransition"));
        assert!(operations.contains("updateProfiles"));
        // Main's protocol 87 and 88 operations, which no native composition serves.
        assert!(operations.contains("reportWindowsDynamicLightingAdvisory"));
        assert!(operations.contains("clearLocalDimming"));
        // It answers a hold that only a managed Service has so far.
        assert!(operations.contains("applySettingsAfterSetAside"));
        assert!(!StatusRequest::serves("applySettingsAfterSetAside"));
        for served in StatusRequest::OPERATIONS {
            assert!(operations.contains(served), "{served}");
        }
        let previous = format!(
            r#"{{"protocol":{{"version":{}}},"operationFamilies":{{"a":["x"]}}}}"#,
            PROTOCOL_VERSION - 1
        );
        for broken in [
            previous.as_str(),
            r#"{"protocol":{"version":95},"operationFamilies":{"a":["x"],"b":["x"]}}"#,
            r#"{"protocol":{"version":95},"operationFamilies":{"a":[""]}}"#,
            r#"{"protocol":{"version":95}}"#,
            "[]",
        ] {
            assert_eq!(parse(broken), None, "{broken}");
        }
    }

    /// The eight operations whose managed reply on RZ09-0581 is a constant
    /// refusal with no write and no persisted change, so native's typed
    /// unsupported reply stands for them (docs/windows-rust-development-service.md,
    /// "Retired managed operations"). Serving one needs the classification
    /// reviewed again, not only this list edited.
    const RETIRED_PARITY: [&str; 8] = [
        "setExperimentalFeatures",
        "resumeExperimentalWrites",
        "observeCpuTuning",
        "setCpuTuning",
        "restoreCpuTuning",
        "validatePadlessHyperBoostLifecycle",
        "validateThermalExternalDrift",
        "clearLocalDimming",
    ];

    #[test]
    fn retired_managed_operations_stay_unserved_in_every_composition() {
        assert_eq!(RETIRED_PARITY.into_iter().collect::<BTreeSet<_>>().len(), 8);
        for operation in RETIRED_PARITY {
            assert!(managed_operations().contains(operation), "{operation}");
            assert!(!StatusRequest::serves(operation), "{operation}");
            assert!(
                !StatusRequest::OPERATIONS.contains(&operation),
                "{operation}"
            );
            // The typed refusal answers it, whatever the body.
            let request =
                json!({"operation": operation, "version": 95, "requestId": ID, "enabled": true});
            let decoded = UnservedRequest::decode(&frame(&request)).unwrap();
            let reply = serde_json::to_value(StatusResponse::unsupported(&decoded)).unwrap();
            assert_eq!(reply["success"], false, "{operation}");
            assert_eq!(reply["error"], UNSUPPORTED, "{operation}");
            // And no typed decoder takes it, so no handler can be reached.
            assert!(
                StatusRequest::decode(&frame(&request)).is_err(),
                "{operation}"
            );
        }
    }

    /// The native counterpart of managed's `OpenBladeThermalExternalDriftValidation`
    /// and `OpenBladePadlessHyperBoostLifecycleValidation` assembly markers:
    /// no Cargo feature of this crate names a validation build, so nothing
    /// could authorize the two developer validation operations.
    #[test]
    fn no_native_validation_marker_feature_exists() {
        let manifest = include_str!("../../Cargo.toml");
        let features: Vec<&str> = manifest
            .lines()
            .skip_while(|line| line.trim() != "[features]")
            .skip(1)
            .take_while(|line| !line.trim_start().starts_with('['))
            .filter_map(|line| {
                let (name, _) = line.split_once('=')?;
                let name = name.trim();
                (!name.starts_with('#') && !name.is_empty() && !name.contains(' ')).then_some(name)
            })
            .collect();
        assert!(features.len() > 30, "the feature table was not read");
        for feature in features {
            let lowered = feature.to_ascii_lowercase();
            assert!(
                !lowered.contains("validation") && !lowered.contains("validate"),
                "{feature}"
            );
        }
    }

    /// Test support stays out of every non-test build: no normal dependency
    /// selects it, and only a `-test-support` or `-fixture` feature of this
    /// crate may turn one on, or a platform crate's scripted or replay supplier.
    #[test]
    fn no_test_support_feature_reaches_a_normal_dependency() {
        let manifest = include_str!("../../Cargo.toml");
        let test_only = |name: &str| name.ends_with("-test-support") || name.ends_with("-fixture");
        let mut section = "";
        let mut feature = "";
        let mut normal_lines = 0;
        let mut suppliers = BTreeSet::new();
        for line in manifest.lines().filter(|line| !line.starts_with('#')) {
            if line.starts_with('[') {
                section = line;
                continue;
            }
            let normal =
                section.ends_with("dependencies]") && !section.ends_with("dev-dependencies]");
            let test_support = ["scripted", "replay", "test-support", "test-util"]
                .iter()
                .any(|marker| line.contains(marker));
            if normal {
                normal_lines += 1;
                assert!(!test_support && !line.contains("fixture"), "{line}");
            } else if section == "[features]" {
                if !line.starts_with([' ', ']']) {
                    feature = line.split_once('=').map_or("", |(name, _)| name.trim());
                }
                // A definition names its own feature, so judge only the values.
                let values = line.strip_prefix(feature).unwrap_or(line);
                let supplier = values.contains("/scripted") || values.contains("-replay");
                let selects_test_only =
                    values.contains("-test-support\"") || values.contains("-fixture\"");
                if supplier || selects_test_only {
                    assert!(test_only(feature), "{feature}: {line}");
                }
                if supplier {
                    suppliers.insert(feature);
                }
            }
        }
        assert!(normal_lines > 30, "the dependency tables were not read");
        assert!(
            suppliers.contains("session-test-support"),
            "the feature table was not read"
        );
    }

    #[test]
    fn every_unserved_operation_decodes_its_header_and_any_body() {
        let operations: Vec<_> = managed_operations()
            .iter()
            .filter(|operation| !StatusRequest::serves(operation))
            .collect();
        assert!(operations.len() >= 54 - StatusRequest::OPERATIONS.len());
        for operation in operations {
            for body in [
                json!({}),
                json!({"profiles": {"pluggedIn": null}, "enabled": true}),
            ] {
                let mut request = json!({"operation": operation, "version": 95, "requestId": ID});
                request
                    .as_object_mut()
                    .unwrap()
                    .extend(body.as_object().unwrap().clone());
                let decoded = UnservedRequest::decode(&frame(&request)).unwrap();
                let reply = serde_json::to_value(StatusResponse::unsupported(&decoded)).unwrap();
                assert_eq!(
                    reply,
                    json!({
                        "frame": "response", "version": 95,
                        "requestId": ID.to_ascii_lowercase(), "success": false,
                        "error": UNSUPPORTED, "status": null, "result": null,
                        "archive": null, "errorCode": null,
                    })
                );
            }
        }
    }

    #[test]
    fn unknown_served_malformed_and_other_version_requests_stay_closed() {
        let header = |operation: Value, version: Value, id: Value| {
            frame(&json!({"operation": operation, "version": version, "requestId": id}))
        };
        let mut rejected = vec![
            header(json!("notAManagedOperation"), json!(95), json!(ID)),
            header(json!("UpdateProfiles"), json!(95), json!(ID)),
            header(json!(""), json!(95), json!(ID)),
            header(json!(7), json!(95), json!(ID)),
            header(Value::Null, json!(95), json!(ID)),
            header(json!("updateProfiles"), json!(51), json!(ID)),
            // The neighbouring protocols, then the current one as a string, a
            // float and an Int64 that wraps to it as an Int32.
            header(json!("updateProfiles"), json!(PROTOCOL_VERSION - 1), json!(ID)),
            header(json!("updateProfiles"), json!(PROTOCOL_VERSION + 1), json!(ID)),
            header(json!("updateProfiles"), json!(PROTOCOL_VERSION.to_string()), json!(ID)),
            header(json!("updateProfiles"), json!(f64::from(PROTOCOL_VERSION)), json!(ID)),
            header(
                json!("updateProfiles"),
                json!((1_i64 << 32) + i64::from(PROTOCOL_VERSION)),
                json!(ID),
            ),
            header(json!("updateProfiles"), json!(95), json!("not-a-guid")),
            header(
                json!("updateProfiles"),
                json!(95),
                json!("00000000-0000-0000-0000-000000000000"),
            ),
            header(json!("updateProfiles"), json!(95), json!(1)),
            frame(&json!({"operation": "updateProfiles", "version": 95})),
            frame(&json!({"version": 95, "requestId": ID})),
            frame(&json!(["updateProfiles", 95, ID])),
            frame(&json!("updateProfiles")),
            format!(
                r#"{{"operation":"updateProfiles","operation":"setHyperBoost","version":95,"requestId":"{ID}"}}"#
            )
            .into_bytes(),
            format!(
                r#"{{"operation":"updateProfiles","version":95,"requestId":"{ID}","profiles":{{"a":1,"a":2}}}}"#
            )
            .into_bytes(),
            format!(
                r#"{{"operation":"updateProfiles","version":95,"requestId":"{ID}","$serde_json::private::Number":"1"}}"#
            )
            .into_bytes(),
            b"{\"operation\":\"updateProfiles\"".to_vec(),
        ];
        // A served operation keeps its own typed decoder even when malformed.
        for served in StatusRequest::OPERATIONS
            .into_iter()
            .filter(|served| StatusRequest::serves(served))
        {
            rejected.push(header(json!(served), json!(95), json!(ID)));
        }
        for payload in rejected {
            let error = UnservedRequest::decode(&payload).unwrap_err();
            assert_eq!(
                error.kind(),
                io::ErrorKind::InvalidData,
                "{}",
                String::from_utf8_lossy(&payload)
            );
        }
    }
}
