//! The binding contract `UiPreferenceNativeSchemaTests` records from
//! `UiPreferenceStore.SerializerOptions` (`schema.json`), loaded once.
//!
//! The loader admits only the serializer settings and constructs the
//! interpreter models. Anything else, such as an unknown kind or converter or
//! a changed setting, loads no schema, and every read then falls back.
use std::sync::OnceLock;

use super::json::{self, Decoded, Json};

const RECORDED: &str = include_str!("schema.json");

/// The serializer settings the interpreter models, as the schema records them.
const OPTIONS: [(&str, Setting); 7] = [
    ("propertyNameCaseInsensitive", Setting::Bool(true)),
    ("numberHandling", Setting::Text("AllowReadingFromString")),
    ("maxDepth", Setting::Number(json::MAXIMUM_DEPTH as i32)),
    ("allowDuplicateProperties", Setting::Bool(true)),
    ("unmappedMemberHandling", Setting::Text("Skip")),
    ("respectNullableAnnotations", Setting::Bool(false)),
    ("respectRequiredConstructorParameters", Setting::Bool(false)),
];

enum Setting {
    Bool(bool),
    Text(&'static str),
    Number(i32),
}

#[derive(Debug)]
pub(super) struct Schema {
    /// `TrayDashboardPreferenceDefaults.CurrentSchemaVersion`.
    pub(super) dashboard_version: i32,
    pub(super) preferences: usize,
    pub(super) input: usize,
    pub(super) objects: Vec<Object>,
    pub(super) enums: Vec<Enum>,
    pub(super) white_space: Vec<(u32, u32)>,
    pub(super) letter: Vec<(u32, u32)>,
    pub(super) decimal_digit: Vec<(u32, u32)>,
}

#[derive(Debug)]
pub(super) struct Object {
    pub(super) members: Vec<Member>,
}

#[derive(Debug)]
pub(super) struct Member {
    pub(super) name: String,
    pub(super) kind: Type,
}

#[derive(Debug)]
pub(super) struct Enum {
    // Only the special keys look an enum up by name.
    #[cfg_attr(not(feature = "agent-special-keys-v1"), allow(dead_code))]
    pub(super) name: String,
    pub(super) members: Vec<(String, i32)>,
}

#[derive(Debug)]
pub(super) struct Type {
    pub(super) kind: Kind,
    /// Whether STJ binds `null` itself (a reference or `Nullable<T>` type).
    pub(super) nullable: bool,
}

#[derive(Debug)]
pub(super) enum Kind {
    Boolean,
    Int32 {
        from_string: bool,
    },
    String,
    DateTimeOffset,
    Enum(usize),
    List(Box<Type>),
    Object(usize),
    /// A custom converter for the enum `target`. Managed passes `null` to a
    /// value type's converter whatever its `HandleNull`, so the port decides.
    Converter {
        converter: Converter,
        target: usize,
    },
}

/// The custom converters, ported by hand in `validate`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Converter {
    KeyboardInputBackend,
    PrimaryNavigationItem,
    TelemetryChartMetric,
}

impl Schema {
    /// The recorded schema, or `None` when it does not load.
    pub(super) fn get() -> Option<&'static Schema> {
        static SCHEMA: OnceLock<Option<Schema>> = OnceLock::new();
        SCHEMA.get_or_init(|| load(RECORDED)).as_ref()
    }

    /// The index of the enum named `name`.
    #[cfg_attr(not(feature = "agent-special-keys-v1"), allow(dead_code))]
    pub(super) fn enumeration(&self, name: &str) -> Option<usize> {
        self.enums
            .iter()
            .position(|candidate| candidate.name == name)
    }

    pub(super) fn is_white_space(&self, character: char) -> bool {
        contains(&self.white_space, character)
    }

    pub(super) fn is_letter(&self, character: char) -> bool {
        contains(&self.letter, character)
    }

    pub(super) fn is_decimal_digit(&self, character: char) -> bool {
        contains(&self.decimal_digit, character)
    }
}

/// Whether the UTF-16 code unit ranges hold `character`; a character outside
/// the basic plane is two surrogate units, which no recorded class holds.
fn contains(ranges: &[(u32, u32)], character: char) -> bool {
    let unit = u32::from(character);
    let index = ranges.partition_point(|&(_, last)| last < unit);
    ranges.get(index).is_some_and(|&(first, _)| first <= unit)
}

pub(super) fn load(recorded: &str) -> Option<Schema> {
    let root = json::parse(recorded.as_bytes()).ok()?;
    let options = root.member("options")?;
    for (name, setting) in OPTIONS {
        let recorded = options.member(name)?;
        let matches = match setting {
            Setting::Bool(value) => matches!(recorded, Json::Bool(actual) if *actual == value),
            Setting::Text(value) => text(recorded)? == value,
            Setting::Number(value) => number(recorded)? == value,
        };
        if !matches {
            return None;
        }
    }

    let enum_entries = entries(root.member("enums")?)?;
    let enum_names: Vec<String> = enum_entries.iter().map(|(name, _)| name.clone()).collect();
    let enums = enum_entries
        .iter()
        .map(|(name, members)| {
            let Json::Array(members) = members else {
                return None;
            };
            let members = members
                .iter()
                .map(|pair| match pair {
                    Json::Array(pair) if pair.len() == 2 => {
                        Some((text(&pair[0])?, number(&pair[1])?))
                    }
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Enum {
                name: name.clone(),
                members,
            })
        })
        .collect::<Option<Vec<_>>>()?;

    let object_entries = entries(root.member("objects")?)?;
    let object_names: Vec<String> = object_entries
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let names = Names {
        objects: &object_names,
        enums: &enum_names,
    };
    let objects = object_entries
        .into_iter()
        .map(|(_, members)| {
            let Json::Array(members) = members else {
                return None;
            };
            let members = members
                .iter()
                .map(|member| {
                    Some(Member {
                        name: text(member.member("name")?)?,
                        kind: names.kind(member.member("type")?)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Object { members })
        })
        .collect::<Option<Vec<_>>>()?;

    let roots = root.member("roots")?;
    let characters = root.member("characters")?;
    Some(Schema {
        dashboard_version: number(root.member("trayDashboardSchemaVersion")?)?,
        preferences: names.object(roots.member("preferences")?)?,
        input: names.object(roots.member("input")?)?,
        objects,
        enums,
        white_space: ranges(characters.member("whiteSpace")?)?,
        letter: ranges(characters.member("letter")?)?,
        decimal_digit: ranges(characters.member("decimalDigit")?)?,
    })
}

struct Names<'a> {
    objects: &'a [String],
    enums: &'a [String],
}

impl Names<'_> {
    fn object(&self, name: &Json<'_>) -> Option<usize> {
        let name = text(name)?;
        self.objects.iter().position(|candidate| *candidate == name)
    }

    fn enumeration(&self, name: &Json<'_>) -> Option<usize> {
        let name = text(name)?;
        self.enums.iter().position(|candidate| *candidate == name)
    }

    fn kind(&self, described: &Json<'_>) -> Option<Type> {
        let nullable = matches!(described.member("nullable")?, Json::Bool(true));
        let kind = match text(described.member("kind")?)?.as_str() {
            "boolean" => Kind::Boolean,
            "int32" => Kind::Int32 {
                from_string: matches!(described.member("fromString")?, Json::Bool(true)),
            },
            "string" => Kind::String,
            "dateTimeOffset" => Kind::DateTimeOffset,
            "enum" => Kind::Enum(self.enumeration(described.member("enum")?)?),
            "list" => Kind::List(Box::new(self.kind(described.member("element")?)?)),
            "object" => Kind::Object(self.object(described.member("object")?)?),
            "converter" => Kind::Converter {
                converter: match text(described.member("converter")?)?.as_str() {
                    "KeyboardInputBackendJsonConverter" => Converter::KeyboardInputBackend,
                    "PrimaryNavigationItemJsonConverter" => Converter::PrimaryNavigationItem,
                    "TelemetryChartMetricPreferenceJsonConverter" => {
                        Converter::TelemetryChartMetric
                    }
                    _ => return None,
                },
                target: self.enumeration(described.member("enum")?)?,
            },
            _ => return None,
        };
        Some(Type { kind, nullable })
    }
}

fn text(value: &Json<'_>) -> Option<String> {
    match value {
        Json::String(text) => match text.decode() {
            Decoded::Text(text) => Some(text),
            _ => None,
        },
        _ => None,
    }
}

fn number(value: &Json<'_>) -> Option<i32> {
    match value {
        Json::Number(text) => text.parse().ok(),
        _ => None,
    }
}

fn entries<'a>(value: &'a Json<'a>) -> Option<Vec<(String, &'a Json<'a>)>> {
    let Json::Object(members) = value else {
        return None;
    };
    members
        .iter()
        .map(|(name, value)| match name.decode() {
            Decoded::Text(name) => Some((name, value)),
            _ => None,
        })
        .collect()
}

/// `"0041-005A"` ranges, sorted and apart.
fn ranges(value: &Json<'_>) -> Option<Vec<(u32, u32)>> {
    let Json::Array(ranges) = value else {
        return None;
    };
    let ranges = ranges
        .iter()
        .map(|range| {
            let (first, last) = text(range)?.split_once('-').map(|(first, last)| {
                (
                    u32::from_str_radix(first, 16),
                    u32::from_str_radix(last, 16),
                )
            })?;
            Some((first.ok()?, last.ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    ranges
        .windows(2)
        .all(|pair| pair[0].1 < pair[1].0)
        .then_some(ranges)
}
