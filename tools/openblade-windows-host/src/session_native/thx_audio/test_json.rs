//! JSON comparison for the managed-recorded vectors.
use serde_json::{Value, json};

/// System.Text.Json writes a whole double without a fraction and
/// `serde_json` with one. Only the wire's two double members, `gainDb` and
/// `gainsDb`, are compared by value; every other number keeps its exact
/// JSON form.
pub(super) fn normalized(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(normalized).collect()),
        Value::Object(members) => Value::Object(
            members
                .into_iter()
                .map(|(name, value)| {
                    let value = match name.as_str() {
                        "gainDb" | "gainsDb" => doubles(value),
                        _ => normalized(value),
                    };
                    (name, value)
                })
                .collect(),
        ),
        other => other,
    }
}

fn doubles(value: Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64().unwrap()),
        Value::Array(items) => Value::Array(items.into_iter().map(doubles).collect()),
        other => other,
    }
}
