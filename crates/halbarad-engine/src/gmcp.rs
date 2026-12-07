//! Typed GMCP gameplay payloads.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

pub const CHAR_NAME: &str = "Char.Name";
pub const CHAR_VITALS: &str = "Char.Vitals";
pub const CHAR_STATUS_VARS: &str = "Char.StatusVars";

/// Character identity from `Char.Name`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharName {
    pub name: Option<String>,
    pub fullname: Option<String>,
}

impl CharName {
    pub fn label(&self) -> Option<&str> {
        self.name
            .as_deref()
            .filter(|name| !name.is_empty())
            .or(self.fullname.as_deref())
    }
}

/// Fields documented by MUME for `Char.Vitals`.
pub const VITALS_FIELDS: &[&str] = &[
    "hp",
    "hp-string",
    "maxhp",
    "mana",
    "mana-string",
    "maxmana",
    "mp",
    "mp-string",
    "maxmp",
    "xp",
    "tp",
    "carrying",
    "ridden",
    "ride",
    "climb",
    "sneak",
    "hidden",
    "swim",
    "light",
    "fog",
    "weather",
    "alertness",
    "mood",
    "spell-effort",
    "position",
    "mount-moves",
    "opponent",
    "buffer",
    "opponent-hits",
    "buffer-hits",
];

/// One scalar value from `Char.Vitals`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VitalsValue {
    Number(u64),
    Text(String),
    Bool(bool),
    Null,
}

impl fmt::Display for VitalsValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(value) => value.fmt(formatter),
            Self::Text(value) => formatter.write_str(value),
            Self::Bool(value) => value.fmt(formatter),
            Self::Null => Ok(()),
        }
    }
}

/// Current character vitals, merged from partial `Char.Vitals` updates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharVitals {
    fields: BTreeMap<String, VitalsValue>,
}

impl CharVitals {
    /// Apply a partial `Char.Vitals` update. MUME sends only changed fields
    /// after the initial full snapshot; explicit nulls clear values.
    pub fn merge(&mut self, update: CharVitals) {
        self.fields.extend(update.fields);
    }

    pub fn get(&self, key: &str) -> Option<&VitalsValue> {
        self.fields.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &VitalsValue)> {
        self.fields.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// String-valued character metadata from `Char.StatusVars`.
pub type CharStatusVars = BTreeMap<String, String>;

pub fn parse_char_name(json: &str) -> Option<CharName> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(CharName {
        name: text(object.get("name")),
        fullname: text(object.get("fullname")),
    })
}

pub fn parse_char_vitals(json: &str) -> Option<CharVitals> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(CharVitals {
        fields: object
            .iter()
            .filter_map(|(key, value)| vitals_value(value).map(|value| (key.clone(), value)))
            .collect(),
    })
}

pub fn parse_char_status_vars(json: &str) -> Option<CharStatusVars> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(
        object
            .iter()
            .filter_map(|(key, value)| scalar(value).map(|value| (key.clone(), value)))
            .collect(),
    )
}

fn text(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_owned)
}

fn vitals_value(value: &Value) -> Option<VitalsValue> {
    Some(match value {
        Value::String(value) => VitalsValue::Text(value.clone()),
        Value::Number(value) => VitalsValue::Number(value.as_u64()?),
        Value::Bool(value) => VitalsValue::Bool(*value),
        Value::Null => VitalsValue::Null,
        _ => return None,
    })
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_character_name() {
        let name = parse_char_name(r#"{"name":"Helfric","fullname":"Helfric the Man"}"#).unwrap();
        assert_eq!(name.label(), Some("Helfric"));
    }

    #[test]
    fn parses_all_vitals_kinds() {
        let vitals = parse_char_vitals(
            r#"{"hp":71,"maxhp":100,"mana-string":"fine","mp":121,"swim":true,"weather":null}"#,
        )
        .unwrap();
        assert_eq!(vitals.get("hp"), Some(&VitalsValue::Number(71)));
        assert_eq!(vitals.get("maxhp"), Some(&VitalsValue::Number(100)));
        assert_eq!(vitals.get("mana"), None);
        assert_eq!(
            vitals.get("mana-string"),
            Some(&VitalsValue::Text("fine".to_owned()))
        );
        assert_eq!(vitals.get("swim"), Some(&VitalsValue::Bool(true)));
        assert_eq!(vitals.get("weather"), Some(&VitalsValue::Null));
    }

    #[test]
    fn stringifies_scalar_status_vars() {
        let vars = parse_char_status_vars(r#"{"race":"Troll","level":42,"flying":false}"#).unwrap();
        assert_eq!(vars.get("race").map(String::as_str), Some("Troll"));
        assert_eq!(vars.get("level").map(String::as_str), Some("42"));
        assert_eq!(vars.get("flying").map(String::as_str), Some("false"));
    }

    #[test]
    fn merges_partial_vitals_and_clears_nulls() {
        let mut vitals =
            parse_char_vitals(r#"{"hp":71,"maxhp":100,"mana":90,"mp":121,"weather":"~"}"#).unwrap();
        vitals
            .merge(parse_char_vitals(r#"{"mp":120,"mana-string":"fine","weather":null}"#).unwrap());
        assert_eq!(vitals.get("hp"), Some(&VitalsValue::Number(71)));
        assert_eq!(vitals.get("maxhp"), Some(&VitalsValue::Number(100)));
        assert_eq!(vitals.get("mana"), Some(&VitalsValue::Number(90)));
        assert_eq!(
            vitals.get("mana-string"),
            Some(&VitalsValue::Text("fine".to_owned()))
        );
        assert_eq!(vitals.get("mp"), Some(&VitalsValue::Number(120)));
        assert_eq!(vitals.get("weather"), Some(&VitalsValue::Null));
    }
}
