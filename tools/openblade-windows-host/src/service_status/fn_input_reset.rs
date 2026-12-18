//! The status members that decide managed `ResetFunctionPInput`, which the
//! Agent's roles sharing the Fn observer read through
//! `openblade_domain::fn_input_reset`.
use openblade_domain::fn_input_reset::{Profile, Status};
use serde_json::Value;

use super::Snapshot;

impl Snapshot {
    pub(crate) fn fn_input_reset(&self) -> Status {
        Status {
            profile: self
                .device_verified
                .then(|| Profile::of(self.verified_model_number())),
            writes_blocked: self.writes_blocked,
            control_access: self.control_access,
            active_power_source: self.active_power_source,
            observation_reason: self
                .feature_fields
                .get("observationReason")
                .and_then(Value::as_i64),
            external_power_present: self.feature_fields.get("externalPowerPresent")
                == Some(&Value::Bool(true)),
            driver_mode_active: self.keyboard_driver_mode_active(),
        }
    }
}

/// One recorded row of `fn-input-reset-vectors.json`: each step is a status
/// or, as `None`, a reconnect, with whether the managed loop reset its Fn
/// input there.
#[cfg(test)]
pub(crate) struct FnInputResetRow {
    pub(crate) name: String,
    pub(crate) steps: Vec<(Option<Snapshot>, bool)>,
}

/// The rows the managed loop recorded
/// (`ServiceReactiveLightingLoopTests.NativeFnInputResetVectors`).
#[cfg(test)]
pub(crate) fn fn_input_reset_vectors() -> Vec<FnInputResetRow> {
    fn merge(target: &mut Value, patch: &Value) {
        for (name, value) in patch.as_object().unwrap() {
            match (target.get_mut(name), value) {
                (Some(existing @ Value::Object(_)), Value::Object(_)) => merge(existing, value),
                _ => {
                    target[name] = value.clone();
                }
            }
        }
    }

    let recorded: Value =
        serde_json::from_str(include_str!("../../tests/data/fn-input-reset-vectors.json")).unwrap();
    let base: Value = serde_json::from_str(recorded["base"].as_str().unwrap()).unwrap();
    recorded["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let expect = row["expect"].as_array().unwrap();
            let steps = row["steps"].as_array().unwrap();
            assert_eq!(steps.len(), expect.len());
            let steps = steps
                .iter()
                .zip(expect)
                .map(|(step, reset)| {
                    let step = step.as_str().unwrap();
                    let snapshot = (step != "reconnect").then(|| {
                        let mut status = base["status"].clone();
                        merge(
                            &mut status,
                            &serde_json::from_str(&step.replace('\'', "\"")).unwrap(),
                        );
                        serde_json::from_value(status).unwrap()
                    });
                    (snapshot, reset.as_bool().unwrap())
                })
                .collect();
            FnInputResetRow {
                name: row["name"].as_str().unwrap().to_owned(),
                steps,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use openblade_domain::fn_input_reset::Resets;

    use super::fn_input_reset_vectors;

    /// The recorded managed loop's resets, from the status members alone.
    #[test]
    fn the_managed_loop_s_recorded_resets_match() {
        let rows = fn_input_reset_vectors();
        assert_eq!(rows.len(), 10);
        for row in rows {
            let mut resets = Resets::default();
            let observed: Vec<bool> = row
                .steps
                .iter()
                .map(|(snapshot, _)| match snapshot {
                    Some(snapshot) => resets.status(&snapshot.fn_input_reset()),
                    None => {
                        resets.interrupt();
                        true
                    }
                })
                .collect();
            let expected: Vec<bool> = row.steps.iter().map(|(_, reset)| *reset).collect();
            assert_eq!(observed, expected, "{}", row.name);
        }
    }
}
