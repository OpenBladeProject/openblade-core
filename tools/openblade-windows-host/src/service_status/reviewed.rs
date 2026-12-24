//! The status of a source-reviewed laptop, as managed publishes it: the
//! confirmed preset and fans of its own reviewed read, its own capability
//! record and the members that name its support basis.
//!
//! Native has no writer for these laptops (`model::served::NATIVE_SERVED`), so
//! the record is managed's without write admission
//! (`ExperimentalBladePort.CreateCapabilities(model, enabled: false)`) and
//! every status blocks writes. The managed generator
//! (`ServiceControlRuntimeTests.NativeReviewedCapabilityVectors`) writes
//! `reviewed_capabilities.json`: for each model the members that differ from
//! managed's unavailable record.
use super::{FeatureRecord, ReadConfirmation, Snapshot, capability_record};
use openblade_domain::model::{ModelContract, observation::ModelObservation};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::OnceLock};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    evidence_source: String,
    capabilities: Map<String, Value>,
}

/// The rows by model number and USB product: two laptops share a number.
fn row(contract: &ModelContract) -> Option<&'static Row> {
    static ROWS: OnceLock<HashMap<String, Row>> = OnceLock::new();
    ROWS.get_or_init(|| {
        #[derive(serde::Deserialize)]
        struct Table {
            models: HashMap<String, Row>,
        }
        serde_json::from_str::<Table>(include_str!("reviewed_capabilities.json"))
            .expect("the reviewed capability records")
            .models
    })
    .get(&format!("{}/{:04X}", contract.model, contract.product_id))
}

/// Managed's record for this laptop, or its unavailable record without a row.
pub(super) fn record(contract: &ModelContract) -> FeatureRecord {
    let mut record = capability_record::compiled(false);
    for (member, value) in row(contract).into_iter().flat_map(|row| &row.capabilities) {
        record.insert(member.clone(), value.clone());
    }
    record
}

/// The members of managed `ServiceStatusSnapshot` that name the support basis.
const BASIS: [&str; 4] = [
    "allowExperimentalFeatures",
    "isExperimentalDevice",
    "experimentalWritesPaused",
    "experimentalSupportSource",
];

impl Snapshot {
    /// Publishes a source-reviewed laptop's completed read. Members its read
    /// does not establish stay null, and no other model's record or value
    /// stands in for them.
    #[cfg(all(windows, feature = "service-mailbox-observation-v1"))]
    pub(crate) fn with_reviewed_read(
        mut self,
        observation: &ModelObservation,
        confirmation: ReadConfirmation,
    ) -> Self {
        let (performance, fans, hyper_boost) = observation.projection();
        let custom = observation.offered_levels().map_or(Value::Null, |levels| {
            json!({ "cpu": levels.cpu, "gpu": levels.gpu, "maximumFans": levels.maximum_fans })
        });
        self.reviewed = Some(observation.contract);
        self.confirm(Some(FeatureRecord::from_iter([
            ("performance".into(), json!(performance)),
            ("fans".into(), json!(fans)),
            ("battery".into(), Value::Null),
            ("lighting".into(), Value::Null),
            ("hyperBoostActive".into(), json!(hyper_boost)),
            ("customPerformance".into(), custom),
        ])));
        self.unoffered_custom = false;
        self.device_verified = true;
        #[cfg(feature = "service-keyboard-driver-mode-read-v1")]
        self.feature_fields
            .insert("keyboardDriverModeActive".into(), Value::Null);
        self.writes_blocked = true;
        self.set_public_message(
            "Performance and fan settings read. Controls for this laptop are not available yet.",
        );
        self.read_confirmation = Some(confirmation);
        self
    }

    /// The laptop whose reviewed read this status carries. That state is for
    /// display alone: it is no evidence for a native write, an automatic
    /// reconciliation or a fan step, which all are the exact RZ09-0581's.
    pub(crate) fn reviewed_model(&self) -> Option<&'static ModelContract> {
        self.reviewed
    }

    /// The last step of every publication (`ReadSource::project_device`), after
    /// every other member was decided. While the read source verifies `model`,
    /// or this status still carries its state, the capability record and the
    /// support basis are that laptop's and writes stay blocked. Any other
    /// status names no reviewed basis.
    #[cfg(feature = "service-mailbox-observation-v1")]
    pub(crate) fn with_reviewed_model(mut self, model: Option<&'static ModelContract>) -> Self {
        let Some(contract) = model.filter(|_| self.device_verified).or(self.reviewed) else {
            for member in BASIS {
                self.feature_fields.remove(member);
            }
            return self;
        };
        self.capabilities = Some(record(contract));
        self.writes_blocked = true;
        // The GPU clock lane's offsets belong to the capability it replaced.
        if let Some(state) = self.confirmed_state.as_mut() {
            state.insert("gpuClockOffsets".into(), Value::Null);
        }
        let source = row(contract).map_or(Value::Null, |row| json!(row.evidence_source));
        let values = [json!(true), json!(true), json!(false), source];
        for (member, value) in BASIS.into_iter().zip(values) {
            self.feature_fields.insert(member.into(), value);
        }
        self
    }
}

#[cfg(all(test, windows, feature = "service-mailbox-observation-v1"))]
#[path = "reviewed_tests.rs"]
mod tests;
