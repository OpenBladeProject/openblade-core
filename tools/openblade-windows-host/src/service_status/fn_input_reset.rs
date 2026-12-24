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

/// One recorded step of `fn-input-reset-vectors.json`.
#[cfg(test)]
pub(crate) enum Step {
    /// A status the watcher delivered.
    Status(Box<Snapshot>),
    /// The watcher reconnects.
    Reconnect,
    /// The status stream fails: a failed read, origin check or freshness
    /// check, which ends the native watcher.
    Fail,
}

/// One recorded row: each step with whether the managed loop reset its Fn
/// input there.
#[cfg(test)]
pub(crate) struct FnInputResetRow {
    pub(crate) name: String,
    pub(crate) steps: Vec<(Step, bool)>,
}

/// What the managed loop gave the driver's function row on a RZ09-0484 after
/// one recorded step.
#[cfg(all(
    test,
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DriverRowStep {
    /// The loop reset its Fn input.
    pub(crate) reset: bool,
    /// `IsBlade18DriverFunctionRowAdmitted`.
    pub(crate) admitted: bool,
    /// `ReadFunctionKeyPrimaryMode`.
    pub(crate) primary: Option<openblade_domain::function_row::PrimaryMode>,
}

/// The driver rows of the same file, by name.
#[cfg(all(
    test,
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
pub(crate) fn driver_row_vectors() -> Vec<(String, Vec<(Step, DriverRowStep)>)> {
    use openblade_domain::function_row::PrimaryMode;
    recorded("driverRows", Some("driverBase"), |expect| DriverRowStep {
        reset: expect["reset"].as_bool().unwrap(),
        admitted: expect["admitted"].as_bool().unwrap(),
        primary: expect["primary"].as_i64().map(|mode| match mode {
            0 => PrimaryMode::FunctionKeys,
            1 => PrimaryMode::MultimediaKeys,
            _ => panic!("primary mode {mode}"),
        }),
    })
}

/// The rows the managed loop recorded
/// (`ServiceReactiveLightingLoopTests.NativeFnInputResetVectors`).
#[cfg(test)]
pub(crate) fn fn_input_reset_vectors() -> Vec<FnInputResetRow> {
    recorded("rows", None, |reset| reset.as_bool().unwrap())
        .into_iter()
        .map(|(name, steps)| FnInputResetRow { name, steps })
        .collect()
}

#[cfg(test)]
fn recording() -> Value {
    serde_json::from_str(include_str!("../../tests/data/fn-input-reset-vectors.json")).unwrap()
}

/// The status every recorded patch starts from.
#[cfg(test)]
pub(crate) fn recorded_base() -> Value {
    let base: Value = serde_json::from_str(recording()["base"].as_str().unwrap()).unwrap();
    base["status"].clone()
}

/// `status` with a recorded patch, JSON written with single quotes.
#[cfg(test)]
pub(crate) fn patched(mut status: Value, patch: &str) -> Value {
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
    merge(
        &mut status,
        &serde_json::from_str(&patch.replace('\'', "\"")).unwrap(),
    );
    status
}

/// One section's rows, each frame the base with the section's own patch,
/// if any, and then the step's.
#[cfg(test)]
fn recorded<E>(
    section: &str,
    patch: Option<&str>,
    expect: impl Fn(&Value) -> E,
) -> Vec<(String, Vec<(Step, E)>)> {
    let recorded = recording();
    let mut base = recorded_base();
    if let Some(patch) = patch {
        base = patched(base, recorded[patch].as_str().unwrap());
    }
    recorded[section]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let expected = row["expect"].as_array().unwrap();
            let steps = row["steps"].as_array().unwrap();
            assert_eq!(steps.len(), expected.len());
            let steps = steps
                .iter()
                .zip(expected)
                .map(|(step, expected)| {
                    let step = match step.as_str().unwrap() {
                        "reconnect" => Step::Reconnect,
                        "fail" => Step::Fail,
                        patch => Step::Status(Box::new(
                            serde_json::from_value(patched(base.clone(), patch)).unwrap(),
                        )),
                    };
                    (step, expect(expected))
                })
                .collect();
            (row["name"].as_str().unwrap().to_owned(), steps)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use openblade_domain::fn_input_reset::Resets;

    use super::{Step, fn_input_reset_vectors};

    /// The recorded managed loop's resets, from the status members alone.
    #[test]
    fn the_managed_loop_s_recorded_resets_match() {
        let rows = fn_input_reset_vectors();
        assert_eq!(rows.len(), 14);
        for row in rows {
            let mut resets = Resets::default();
            let observed: Vec<bool> = row
                .steps
                .iter()
                .map(|(step, _)| match step {
                    Step::Status(snapshot) => resets.status(&snapshot.fn_input_reset()),
                    Step::Reconnect | Step::Fail => {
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
