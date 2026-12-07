//! Typed GMCP gameplay payloads.

use std::collections::BTreeMap;

use serde_json::Value;

pub const CHAR_VITALS: &str = "Char.Vitals";
pub const CHAR_STATUS_VARS: &str = "Char.StatusVars";

/// Selected character vitals from `Char.Vitals`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharVitals {
    pub hp: Option<u32>,
    pub maxhp: Option<u32>,
    pub hp_text: Option<String>,
    pub mana: Option<u32>,
    pub maxmana: Option<u32>,
    pub mana_text: Option<String>,
    pub mp: Option<u32>,
    pub maxmp: Option<u32>,
    pub mp_text: Option<String>,
}

/// String-valued character metadata from `Char.StatusVars`.
pub type CharStatusVars = BTreeMap<String, String>;

pub fn parse_char_vitals(json: &str) -> Option<CharVitals> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(CharVitals {
        hp: number(object.get("hp")),
        maxhp: number(object.get("maxhp")),
        hp_text: text(object.get("hp-string")),
        mana: number(object.get("mana")),
        maxmana: number(object.get("maxmana")),
        mana_text: text(object.get("mana-string")),
        mp: number(object.get("mp")),
        maxmp: number(object.get("maxmp")),
        mp_text: text(object.get("mp-string")),
    })
}

pub fn parse_char_status_vars(json: &str) -> Option<CharStatusVars> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(
        object
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
            .collect(),
    )
}

fn number(value: Option<&Value>) -> Option<u32> {
    value?.as_u64()?.try_into().ok()
}

fn text(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vitals_with_inexact_fallbacks() {
        let vitals =
            parse_char_vitals(r#"{"hp":71,"maxhp":100,"mana-string":"fine","mp":121,"maxmp":121}"#)
                .unwrap();
        assert_eq!(vitals.hp, Some(71));
        assert_eq!(vitals.maxhp, Some(100));
        assert_eq!(vitals.mana, None);
        assert_eq!(vitals.mana_text.as_deref(), Some("fine"));
        assert_eq!(vitals.mp, Some(121));
    }

    #[test]
    fn ignores_non_string_status_vars() {
        let vars = parse_char_status_vars(r#"{"race":"Troll","level":42}"#).unwrap();
        assert_eq!(vars.get("race").map(String::as_str), Some("Troll"));
        assert!(!vars.contains_key("level"));
    }
}
