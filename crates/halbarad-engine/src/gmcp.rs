//! Typed GMCP gameplay payloads.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use halbarad_connection::telnet::gmcp;
use serde_json::Value;

pub const CHAR_NAME: &str = "Char.Name";
pub const CHAR_VITALS: &str = "Char.Vitals";
pub const CHAR_STATUS_VARS: &str = "Char.StatusVars";
pub const ROOM_INFO: &str = "Room.Info";
pub const ROOM_CHARS_SET: &str = "Room.Chars.Set";
pub const ROOM_CHARS_ADD: &str = "Room.Chars.Add";
pub const ROOM_CHARS_UPDATE: &str = "Room.Chars.Update";
pub const ROOM_CHARS_REMOVE: &str = "Room.Chars.Remove";
pub const GROUP_SET: &str = "Group.Set";
pub const GROUP_ADD: &str = "Group.Add";
pub const GROUP_UPDATE: &str = "Group.Update";
pub const GROUP_REMOVE: &str = "Group.Remove";
pub const COMM_CHANNEL_LIST: &str = "Comm.Channel.List";
pub const COMM_CHANNEL_TEXT: &str = "Comm.Channel.Text";

/// Parser family that owns one advertised GMCP package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GmcpParser {
    Core,
    Char,
    Room,
    RoomChars,
    Group,
    CommChannel,
}

/// One GMCP package plus the engine parser that owns its messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GmcpModule {
    pub package: gmcp::Package,
    pub parser: GmcpParser,
}

/// Engine modules. Package names and versions come from the connection registry.
pub const GMCP_MODULES: &[GmcpModule] = &[
    GmcpModule {
        package: gmcp::CORE,
        parser: GmcpParser::Core,
    },
    GmcpModule {
        package: gmcp::CHAR,
        parser: GmcpParser::Char,
    },
    GmcpModule {
        package: gmcp::ROOM,
        parser: GmcpParser::Room,
    },
    GmcpModule {
        package: gmcp::ROOM_CHARS,
        parser: GmcpParser::RoomChars,
    },
    GmcpModule {
        package: gmcp::GROUP,
        parser: GmcpParser::Group,
    },
    GmcpModule {
        package: gmcp::COMM_CHANNEL,
        parser: GmcpParser::CommChannel,
    },
];

/// Resolve a message such as `Room.Chars.Set` to its owning module.
pub fn module_for(message: &str) -> Option<&'static GmcpModule> {
    GMCP_MODULES
        .iter()
        .filter(|module| {
            let name = module.package.name;
            message
                .get(..name.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
                && (message.len() == name.len()
                    || message.as_bytes().get(name.len()) == Some(&b'.'))
        })
        .max_by_key(|module| module.package.name.len())
}

/// One scalar or string-array value from `Room.Chars`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomValue {
    Number(u64),
    Text(String),
    Bool(bool),
    Null,
    Array(Vec<String>),
    Object(BTreeMap<String, RoomValue>),
}

/// One character in the room, keyed by MUME's character id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomChar {
    fields: BTreeMap<String, RoomValue>,
}

impl RoomChar {
    pub fn get(&self, key: &str) -> Option<&RoomValue> {
        self.fields.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RoomValue)> {
        self.fields.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn merge(&mut self, update: RoomChar) {
        self.fields.extend(update.fields);
    }
}

/// Current room metadata from `Room.Info`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomInfo {
    fields: BTreeMap<String, RoomValue>,
}

impl RoomInfo {
    pub fn get(&self, key: &str) -> Option<&RoomValue> {
        self.fields.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RoomValue)> {
        self.fields.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn name(&self) -> Option<&str> {
        self.text("name")
    }

    pub fn area(&self) -> Option<&str> {
        self.text("area").or_else(|| self.text("zone"))
    }

    pub fn terrain(&self) -> Option<&str> {
        self.text("terrain").or_else(|| self.text("environment"))
    }

    pub fn exits(&self) -> Option<&BTreeMap<String, RoomValue>> {
        match self.get("exits") {
            Some(RoomValue::Object(exits)) => Some(exits),
            _ => None,
        }
    }

    pub fn exits_label(&self) -> String {
        self.exits()
            .map(|exits| exits.keys().cloned().collect::<Vec<_>>().join(","))
            .unwrap_or_default()
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(RoomValue::Text(value)) => Some(value),
            _ => None,
        }
    }
}

/// Current room characters from `Room.Chars.Set/Add/Update/Remove`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomChars {
    chars: BTreeMap<u64, RoomChar>,
}

impl RoomChars {
    pub fn get(&self, id: u64) -> Option<&RoomChar> {
        self.chars.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, &RoomChar)> {
        self.chars.iter().map(|(id, char)| (*id, char))
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn replace(&mut self, chars: RoomChars) {
        self.chars = chars.chars;
    }

    pub fn insert(&mut self, id: u64, char: RoomChar) {
        self.chars.insert(id, char);
    }

    pub fn update(&mut self, id: u64, update: RoomChar) {
        self.chars.entry(id).or_default().merge(update);
    }

    pub fn remove(&mut self, id: u64) {
        self.chars.remove(&id);
    }
}

/// One member of the player's group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroupChar {
    fields: BTreeMap<String, RoomValue>,
}

impl GroupChar {
    pub fn get(&self, key: &str) -> Option<&RoomValue> {
        self.fields.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &RoomValue)> {
        self.fields.iter().map(|(key, value)| (key.as_str(), value))
    }

    pub fn merge(&mut self, update: GroupChar) {
        self.fields.extend(update.fields);
    }

    pub fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(RoomValue::Bool(true)))
    }

    pub fn is_snared(&self) -> bool {
        self.flag("snared")
    }
}

/// Current group members from `Group.Set/Add/Update/Remove`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    chars: BTreeMap<u64, GroupChar>,
}

impl Group {
    pub fn get(&self, id: u64) -> Option<&GroupChar> {
        self.chars.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, &GroupChar)> {
        self.chars.iter().map(|(id, character)| (*id, character))
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn replace(&mut self, group: Group) {
        self.chars = group.chars;
    }

    pub fn insert(&mut self, id: u64, character: GroupChar) {
        self.chars.insert(id, character);
    }

    pub fn update(&mut self, id: u64, update: GroupChar) {
        self.chars.entry(id).or_default().merge(update);
    }

    pub fn remove(&mut self, id: u64) {
        self.chars.remove(&id);
    }

    pub fn self_char(&self) -> Option<&GroupChar> {
        self.chars.values().find(|character| {
            matches!(
                character.get("type"),
                Some(RoomValue::Text(kind)) if kind == "you"
            )
        })
    }
}

/// Active self conditions from the Group module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    pub snared: bool,
    pub poison: bool,
    pub bashed: bool,
    pub blind: bool,
    pub slept: bool,
    pub wound: bool,
    pub hungry: bool,
    pub thirsty: bool,
}

impl Conditions {
    pub fn from_group(group: &Group) -> Self {
        group
            .self_char()
            .map(|character| Self {
                snared: character.flag("snared"),
                poison: character.flag("poison"),
                bashed: character.flag("bashed"),
                blind: character.flag("blind"),
                slept: character.flag("slept"),
                wound: character.flag("wound"),
                hungry: character.flag("hungry"),
                thirsty: character.flag("thirsty"),
            })
            .unwrap_or_default()
    }

    pub fn labels(&self) -> Vec<&'static str> {
        let mut labels = Vec::new();
        if self.snared {
            labels.push("snared");
        }
        if self.poison {
            labels.push("poison");
        }
        if self.bashed {
            labels.push("bashed");
        }
        if self.blind {
            labels.push("blind");
        }
        if self.slept {
            labels.push("slept");
        }
        if self.wound {
            labels.push("wound");
        }
        if self.hungry {
            labels.push("hungry");
        }
        if self.thirsty {
            labels.push("thirsty");
        }
        labels
    }

    pub fn is_empty(&self) -> bool {
        !self.snared
            && !self.poison
            && !self.bashed
            && !self.blind
            && !self.slept
            && !self.wound
            && !self.hungry
            && !self.thirsty
    }
}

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
    /// after the initial full snapshot; explicit nulls clear values. A numeric
    /// update without its description clears a stale description.
    pub fn merge(&mut self, update: CharVitals) {
        for (value, description) in [
            ("hp", "hp-string"),
            ("mana", "mana-string"),
            ("mp", "mp-string"),
        ] {
            if update.fields.contains_key(value) && !update.fields.contains_key(description) {
                self.fields.remove(description);
            }
        }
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

/// One channel advertised by `Comm.Channel.List`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommChannel {
    pub name: String,
    pub caption: String,
    pub command: String,
}

/// Relation of a channel speaker to the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommTalkerType {
    Npc,
    Ally,
    Neutral,
    Enemy,
    Unknown(String),
}

impl CommTalkerType {
    fn parse(value: &str) -> Self {
        match value {
            "npc" => Self::Npc,
            "ally" => Self::Ally,
            "neutral" => Self::Neutral,
            "enemy" => Self::Enemy,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

/// One message from `Comm.Channel.Text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommText {
    pub channel: String,
    pub destination: Option<String>,
    pub talker: String,
    pub talker_type: Option<CommTalkerType>,
    pub text: String,
}

/// Engine-owned GMCP state. Reset as a unit when GMCP is disabled.
#[derive(Clone, Debug, Default)]
pub(crate) struct GmcpState {
    pub(crate) char_name: Option<CharName>,
    pub(crate) vitals: Option<CharVitals>,
    pub(crate) status_vars: Option<CharStatusVars>,
    pub(crate) room_info: Option<RoomInfo>,
    pub(crate) room_chars: RoomChars,
    pub(crate) group: Group,
    pub(crate) conditions: Conditions,
    pub(crate) comm_channels: Vec<CommChannel>,
    pub(crate) comm_enabled: BTreeSet<String>,
}

impl GmcpState {
    pub(crate) fn view(&self) -> GmcpView {
        GmcpView {
            char_name: self.char_name.clone(),
            vitals: self.vitals.clone(),
            conditions: self.conditions.clone(),
            room_info: self.room_info.clone(),
            room_chars: self.room_chars.clone(),
        }
    }
}

/// Display-relevant GMCP snapshot sent to the shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GmcpView {
    pub char_name: Option<CharName>,
    pub vitals: Option<CharVitals>,
    pub conditions: Conditions,
    pub room_info: Option<RoomInfo>,
    pub room_chars: RoomChars,
}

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

pub fn parse_comm_channel_list(json: &str) -> Option<Vec<CommChannel>> {
    let value: Value = serde_json::from_str(json).ok()?;
    let channels = value.as_array()?;
    Some(
        channels
            .iter()
            .filter_map(|value| {
                let object = value.as_object()?;
                Some(CommChannel {
                    name: text(object.get("name"))?,
                    caption: text(object.get("caption")).unwrap_or_default(),
                    command: text(object.get("command")).unwrap_or_default(),
                })
            })
            .collect(),
    )
}

pub fn parse_comm_text(json: &str) -> Option<CommText> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(CommText {
        channel: text(object.get("channel"))?,
        destination: text(object.get("destination")),
        talker: text(object.get("talker"))?,
        talker_type: text(object.get("talker-type")).map(|value| CommTalkerType::parse(&value)),
        text: text(object.get("text"))?,
    })
}

pub fn comm_channel_enable(name: &str) -> String {
    let name = serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_owned());
    format!("Comm.Channel.Enable {name}")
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

pub fn parse_room_info(json: &str) -> Option<RoomInfo> {
    let value: Value = serde_json::from_str(json).ok()?;
    let object = value.as_object()?;
    Some(RoomInfo {
        fields: object
            .iter()
            .filter_map(|(key, value)| room_value(value).map(|value| (key.clone(), value)))
            .collect(),
    })
}

pub fn parse_room_chars_set(json: &str) -> Option<RoomChars> {
    let value: Value = serde_json::from_str(json).ok()?;
    let chars = value.as_array()?;
    Some(RoomChars {
        chars: chars.iter().filter_map(parse_room_char).collect(),
    })
}

pub fn parse_room_char_update(json: &str) -> Option<(u64, RoomChar)> {
    let value: Value = serde_json::from_str(json).ok()?;
    parse_room_char(&value)
}

pub fn parse_room_char_id(json: &str) -> Option<u64> {
    serde_json::from_str(json).ok()
}

fn parse_room_char(value: &Value) -> Option<(u64, RoomChar)> {
    let object = value.as_object()?;
    let id = object.get("id")?.as_u64()?;
    let fields = object
        .iter()
        .filter(|(key, _)| *key != "id")
        .filter_map(|(key, value)| room_value(value).map(|value| (key.clone(), value)))
        .collect();
    Some((id, RoomChar { fields }))
}

fn room_value(value: &Value) -> Option<RoomValue> {
    Some(match value {
        Value::String(value) => RoomValue::Text(value.clone()),
        Value::Number(value) => RoomValue::Number(value.as_u64()?),
        Value::Bool(value) => RoomValue::Bool(*value),
        Value::Null => RoomValue::Null,
        Value::Array(values) => RoomValue::Array(
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        ),
        Value::Object(values) => RoomValue::Object(
            values
                .iter()
                .filter_map(|(key, value)| room_value(value).map(|value| (key.clone(), value)))
                .collect(),
        ),
    })
}

pub fn parse_group_set(json: &str) -> Option<Group> {
    let value: Value = serde_json::from_str(json).ok()?;
    let chars = value.as_array()?;
    Some(Group {
        chars: chars.iter().filter_map(parse_group_char).collect(),
    })
}

pub fn parse_group_update(json: &str) -> Option<(u64, GroupChar)> {
    let value: Value = serde_json::from_str(json).ok()?;
    parse_group_char(&value)
}

pub fn parse_group_id(json: &str) -> Option<u64> {
    serde_json::from_str(json).ok()
}

fn parse_group_char(value: &Value) -> Option<(u64, GroupChar)> {
    let object = value.as_object()?;
    let id = object.get("id")?.as_u64()?;
    let fields = object
        .iter()
        .filter(|(key, _)| *key != "id")
        .filter_map(|(key, value)| room_value(value).map(|value| (key.clone(), value)))
        .collect();
    Some((id, GroupChar { fields }))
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
    fn parses_comm_channels_and_text() {
        let channels = parse_comm_channel_list(
            r#"[{"caption":"Tells","command":"tell","name":"tells"},{"caption":"Songs","command":"sing","name":"songs"}]"#,
        )
        .unwrap();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name, "tells");
        assert_eq!(channels[0].caption, "Tells");
        let text = parse_comm_text(
            r#"{"channel":"tells","talker":"Gandalf","talker-type":"ally","text":"Gandalf tells you 'Fly, you fools!'"}"#,
        )
        .unwrap();
        assert_eq!(text.channel, "tells");
        assert_eq!(text.talker, "Gandalf");
        assert_eq!(text.talker_type, Some(CommTalkerType::Ally));
        assert_eq!(text.text, "Gandalf tells you 'Fly, you fools!'");
        assert_eq!(
            comm_channel_enable("tells"),
            "Comm.Channel.Enable \"tells\""
        );
    }

    #[test]
    fn stringifies_scalar_status_vars() {
        let vars = parse_char_status_vars(r#"{"race":"Troll","level":42,"flying":false}"#).unwrap();
        assert_eq!(vars.get("race").map(String::as_str), Some("Troll"));
        assert_eq!(vars.get("level").map(String::as_str), Some("42"));
        assert_eq!(vars.get("flying").map(String::as_str), Some("false"));
    }

    #[test]
    fn parses_room_info_and_aliases() {
        let room = parse_room_info(
            r#"{"num":123,"name":"On a hill","zone":"Barren hills","environment":"hills","exits":{"n":122,"s":124},"coord":{"x":4,"y":7}}"#,
        )
        .unwrap();
        assert_eq!(room.name(), Some("On a hill"));
        assert_eq!(room.area(), Some("Barren hills"));
        assert_eq!(room.terrain(), Some("hills"));
        assert_eq!(room.exits_label(), "n,s");
        assert_eq!(
            room.get("coord"),
            Some(&RoomValue::Object(BTreeMap::from([
                ("x".to_owned(), RoomValue::Number(4)),
                ("y".to_owned(), RoomValue::Number(7)),
            ])))
        );
    }

    #[test]
    fn parses_room_chars_and_merges_updates() {
        let mut chars = parse_room_chars_set(
            r#"[{"id":7,"name":"Helfric","flags":["snared"],"fighting":"a small tangle of roots"},{"id":9,"name":"a root"}]"#,
        )
        .unwrap();
        assert_eq!(chars.len(), 2);
        assert_eq!(
            chars.get(7).and_then(|c| c.get("flags")),
            Some(&RoomValue::Array(vec!["snared".to_owned()]))
        );
        chars.update(
            7,
            parse_room_char_update(r#"{"id":7,"flags":["unable to quit"],"position":"standing"}"#)
                .unwrap()
                .1,
        );
        assert_eq!(
            chars.get(7).and_then(|c| c.get("flags")),
            Some(&RoomValue::Array(vec!["unable to quit".to_owned()]))
        );
        assert_eq!(
            chars.get(7).and_then(|c| c.get("name")),
            Some(&RoomValue::Text("Helfric".to_owned()))
        );
        chars.remove(9);
        assert_eq!(chars.len(), 1);
    }

    #[test]
    fn parses_group_and_updates_snared() {
        let mut group = parse_group_set(
            r#"[{"id":1,"name":"Helfric","type":"you","snared":true,"hp":142,"maxhp":202},{"id":2,"name":"a drone bee","type":"ally","snared":false}]"#,
        )
        .unwrap();
        assert_eq!(group.len(), 2);
        assert!(group.self_char().is_some_and(GroupChar::is_snared));
        group.update(
            1,
            parse_group_update(r#"{"id":1,"snared":false,"position":"standing"}"#)
                .unwrap()
                .1,
        );
        assert!(!group.self_char().unwrap().is_snared());
        assert_eq!(
            group.get(1).and_then(|character| character.get("name")),
            Some(&RoomValue::Text("Helfric".to_owned()))
        );
        group.remove(2);
        assert_eq!(group.len(), 1);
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

    #[test]
    fn modules_cover_advertised_packages() {
        assert_eq!(GMCP_MODULES.len(), gmcp::DEFAULT_PACKAGES.len());
        for package in gmcp::DEFAULT_PACKAGES {
            assert!(GMCP_MODULES.iter().any(|module| module.package == *package));
        }
    }

    #[test]
    fn resolves_longest_module_prefix() {
        assert_eq!(
            module_for("Char.Vitals").map(|module| module.parser),
            Some(GmcpParser::Char)
        );
        assert_eq!(
            module_for("char.vitals").map(|module| module.parser),
            Some(GmcpParser::Char)
        );
        assert_eq!(
            module_for("Room.Chars.Set").map(|module| module.parser),
            Some(GmcpParser::RoomChars)
        );
        assert_eq!(
            module_for("Comm.Channel.Text").map(|module| module.parser),
            Some(GmcpParser::CommChannel)
        );
        assert!(module_for("Unknown.Value").is_none());
        assert!(module_for("Character.Vitals").is_none());
    }

    #[test]
    fn clears_descriptions_when_numeric_vitals_change() {
        let mut vitals =
            parse_char_vitals(r#"{"hp":71,"hp-string":"Fine","mana":90,"mp":121}"#).unwrap();
        vitals.merge(parse_char_vitals(r#"{"hp":72}"#).unwrap());
        assert_eq!(vitals.get("hp"), Some(&VitalsValue::Number(72)));
        assert_eq!(vitals.get("hp-string"), None);
        assert_eq!(
            vitals.get("mana"),
            Some(&VitalsValue::Number(90)),
            "unrelated values survive"
        );
    }
}
