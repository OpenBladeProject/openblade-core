//! Whether a JSON value binds to a type of the recorded schema as
//! `System.Text.Json` binds it with `UiPreferenceStore.SerializerOptions`.
//!
//! - An object member matches a property ignoring ordinal case, and every
//!   occurrence of a repeated member must bind. Unknown members are skipped
//!   unread, but a name with a lone surrogate escape fails wherever it is.
//! - `null` binds to a reference or `Nullable<T>` type only.
//! - A string must decode: no lone surrogate escape, and, unless the read is
//!   `lossy`, valid UTF-8. A lossy read is the future-dashboard rewrite,
//!   where `Utf8JsonWriter` has already replaced invalid UTF-8.
//! - The three custom converters are ported by hand below.
use super::{
    dates,
    json::{Decoded, Json, Text},
    scalars,
    schema::{Converter, Kind, Schema, Type},
};

pub(super) struct Validator<'s> {
    pub(super) schema: &'s Schema,
    pub(super) lossy: bool,
}

impl Validator<'_> {
    /// The members of `value`, a JSON object, against the schema's object
    /// `object`.
    pub(super) fn object(&self, object: usize, value: &Json<'_>) -> bool {
        let Json::Object(members) = value else {
            return false;
        };
        self.members(object, members.iter())
    }

    /// Object members against the schema's object `object`.
    pub(super) fn members<'j, 'a: 'j>(
        &self,
        object: usize,
        mut members: impl Iterator<Item = &'j (Text<'a>, Json<'a>)>,
    ) -> bool {
        let properties = &self.schema.objects[object].members;
        members.all(|(name, value)| match name.decode() {
            Decoded::LoneSurrogate => false,
            // An undecodable name binds to nothing.
            Decoded::InvalidUtf8 => true,
            Decoded::Text(name) => properties
                .iter()
                .find(|property| {
                    openblade_domain::ordinal_case::same_ordinal_ignoring_case(
                        &property.name,
                        &name,
                    )
                })
                .is_none_or(|property| self.value(&property.kind, value)),
        })
    }

    fn value(&self, kind: &Type, value: &Json<'_>) -> bool {
        if kind.nullable && matches!(value, Json::Null) {
            return true;
        }
        match (&kind.kind, value) {
            (Kind::Boolean, Json::Bool(_)) => true,
            (Kind::Int32 { .. }, Json::Number(number)) => scalars::int32_number(number).is_some(),
            // The record's one int32 is the dashboard `schemaVersion`, whose
            // text `LoadAsync`'s pre-scan already refuses; this binds it as STJ
            // would for any other int32 (a unit test pins it).
            (Kind::Int32 { from_string: true }, Json::String(text)) => self
                .text(text)
                .is_some_and(|text| scalars::integer(&text).is_some()),
            (Kind::String, Json::String(text)) => self.text(text).is_some(),
            (Kind::DateTimeOffset, Json::String(text)) => self
                .text(text)
                .is_some_and(|text| dates::is_date_time_offset(&text)),
            (Kind::Enum(target), value) => self.enum_value(*target, value).is_some(),
            (Kind::List(element), Json::Array(elements)) => {
                elements.iter().all(|value| self.value(element, value))
            }
            (Kind::Object(object), value @ Json::Object(_)) => self.object(*object, value),
            (Kind::Converter { converter, target }, value) => {
                self.converter(*converter, *target, value)
            }
            _ => false,
        }
    }

    /// A string's text, or `None` where reading it throws.
    fn text(&self, text: &Text<'_>) -> Option<String> {
        match text.decode() {
            Decoded::Text(text) => Some(text),
            Decoded::InvalidUtf8 if self.lossy => Some(text.decode_lossy()),
            _ => None,
        }
    }

    /// `JsonStringEnumConverter` with integers allowed, for a non-flags enum.
    pub(super) fn enum_value(&self, target: usize, value: &Json<'_>) -> Option<i32> {
        match value {
            Json::Number(number) => scalars::int32_number(number),
            Json::String(text) => {
                let members = &self.schema.enums[target].members;
                scalars::enum_text(
                    &self.text(text)?,
                    members.iter().map(|(name, value)| (name.as_str(), *value)),
                    |character| self.schema.is_white_space(character),
                )
            }
            _ => None,
        }
    }

    fn converter(&self, converter: Converter, target: usize, value: &Json<'_>) -> bool {
        match converter {
            // `KeyboardInputBackendJsonConverter`: any string, number or `null`;
            // what does not parse is Unknown.
            Converter::KeyboardInputBackend => match value {
                Json::String(text) => self.text(text).is_some(),
                Json::Number(_) | Json::Null => true,
                _ => false,
            },
            // `TelemetryChartMetricPreferenceJsonConverter`: any string, or a
            // 32-bit integer.
            Converter::TelemetryChartMetric => match value {
                Json::String(text) => self.text(text).is_some(),
                Json::Number(number) => scalars::int32_number(number).is_some(),
                _ => false,
            },
            // `PrimaryNavigationItemJsonConverter`: a trimmed identifier is
            // either a defined name or an undefined one it keeps for
            // normalization to drop; anything else is the enum converter's.
            Converter::PrimaryNavigationItem => match value {
                Json::String(text) => {
                    let Some(text) = self.text(text) else {
                        return false;
                    };
                    self.is_identifier(text.trim_matches(|c| self.schema.is_white_space(c)))
                        || self.enum_value(target, value).is_some()
                }
                _ => self.enum_value(target, value).is_some(),
            },
        }
    }

    /// A letter or `_`, then letters, decimal digits or `_` (managed
    /// `char.IsLetter` and `char.IsLetterOrDigit`, one UTF-16 unit at a time).
    fn is_identifier(&self, name: &str) -> bool {
        let mut characters = name.chars();
        characters
            .next()
            .is_some_and(|first| first == '_' || self.schema.is_letter(first))
            && characters.all(|character| {
                character == '_'
                    || self.schema.is_letter(character)
                    || self.schema.is_decimal_digit(character)
            })
    }
}
