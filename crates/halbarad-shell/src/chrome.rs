//! Pure formatting for the live dock chrome.

use std::collections::HashMap;

use halbarad_engine::{CharVitals, Conditions, RoomChars, RoomInfo, RoomValue, VITALS_FIELDS};
use halbarad_input::{Completion, display_width};

use super::config::expand_template;

const HIDDEN_MARKER: char = 'H';
const TARGET_MARKER: char = '\u{f04fe}';
const FIGHTING_MARKER: char = '\u{f0787}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RoomCharOrder {
    Target,
    FightingYou,
    Fighting,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fighting {
    None,
    You,
    Other,
}

pub(super) fn room_chars_label_with_room(
    template: &str,
    chars: &RoomChars,
    room: Option<&RoomInfo>,
) -> String {
    let mut groups: HashMap<String, (usize, u64, RoomCharOrder)> = HashMap::new();
    for (id, character) in chars.iter() {
        let Some(RoomValue::Text(name)) = character.get("name") else {
            continue;
        };
        let target = has_flag(character, "opponent");
        let fighting = match character.get("fighting") {
            Some(RoomValue::Text(target)) if target == "you" => Fighting::You,
            Some(RoomValue::Text(target)) if !target.is_empty() => Fighting::Other,
            Some(RoomValue::Number(_)) => Fighting::Other,
            _ => Fighting::None,
        };
        let mut label = String::new();
        if target {
            label.push(TARGET_MARKER);
        }
        label.push_str(name);
        let mut marks = String::new();
        if has_flag(character, "hidden") {
            marks.push(HIDDEN_MARKER);
        }
        if fighting != Fighting::None {
            marks.push(FIGHTING_MARKER);
            if fighting == Fighting::You {
                marks.push_str("YOU");
            }
        }
        if !marks.is_empty() {
            label.push(' ');
            label.push_str(&marks);
        }
        let order = match (target, fighting) {
            (true, _) => RoomCharOrder::Target,
            (false, Fighting::You) => RoomCharOrder::FightingYou,
            (false, Fighting::Other) => RoomCharOrder::Fighting,
            (false, Fighting::None) => RoomCharOrder::Default,
        };
        groups
            .entry(label)
            .and_modify(|(count, _, _)| *count += 1)
            .or_insert((1, id, order));
    }
    let uses_room = ["{room}", "{area}", "{terrain}", "{exits}"]
        .iter()
        .any(|placeholder| template.contains(placeholder));
    if groups.is_empty() && !uses_room {
        return String::new();
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(_, (_, id, order))| (*order, *id));
    let names = groups
        .into_iter()
        .map(|(label, (count, _, _))| {
            if count > 1 {
                format!("{count}x {label}")
            } else {
                label
            }
        })
        .collect::<Vec<_>>();
    let room_name = room.and_then(RoomInfo::name).unwrap_or("");
    let room_area = room.and_then(RoomInfo::area).unwrap_or("");
    let room_terrain = room.and_then(RoomInfo::terrain).unwrap_or("");
    let room_exits = room.map(RoomInfo::exits_label).unwrap_or_default();
    expand_template(
        template,
        &[
            ("chars", &names.join(", ")),
            ("room", room_name),
            ("area", room_area),
            ("terrain", room_terrain),
            ("exits", &room_exits),
        ],
    )
}

fn mud_label(name: &str) -> &str {
    name.split_once(" - ")
        .map_or(name, |(short, _)| short)
        .trim()
}

pub(super) fn title_label_with_room(
    template: &str,
    chars: &RoomChars,
    room: Option<&RoomInfo>,
    mud: Option<&str>,
    name: Option<&str>,
    vitals: Option<&CharVitals>,
) -> String {
    let attackers = attacker_names(chars);
    let attacker_count = attackers.len().to_string();
    let attackers = attackers.join(", ");
    let combat = if attackers.is_empty() { "" } else { " ⚔YOU" };
    let threat = if attackers.is_empty() {
        String::new()
    } else {
        format!("[{attackers}{combat}] ")
    };
    let mud = mud.map(mud_label);
    let mud_suffix = mud.map(|mud| format!(" - {mud}")).unwrap_or_default();
    let mud = mud.unwrap_or("");
    let name_suffix = name.map(|name| format!(" - {name}")).unwrap_or_default();
    let name = name.unwrap_or("");
    let hp = vital_value(vitals, "hp");
    let hp_string = vital_value(vitals, "hp-string");
    let maxhp = vital_value(vitals, "maxhp");
    let mana = vital_value(vitals, "mana");
    let mana_string = vital_value(vitals, "mana-string");
    let maxmana = vital_value(vitals, "maxmana");
    let moves = vital_value(vitals, "mp");
    let moves_string = vital_value(vitals, "mp-string");
    let maxmoves = vital_value(vitals, "maxmp");
    let vitals = [
        vital_summary("HP", hp_string.as_deref(), hp.as_deref(), maxhp.as_deref()),
        vital_summary(
            "Mana",
            mana_string.as_deref(),
            mana.as_deref(),
            maxmana.as_deref(),
        ),
        vital_summary(
            "Moves",
            moves_string.as_deref(),
            moves.as_deref(),
            maxmoves.as_deref(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let vitals_suffix = if vitals.is_empty() {
        String::new()
    } else {
        format!(" [{vitals}]")
    };
    let room_name = room.and_then(RoomInfo::name).unwrap_or("");
    let room_area = room.and_then(RoomInfo::area).unwrap_or("");
    let room_terrain = room.and_then(RoomInfo::terrain).unwrap_or("");
    let room_exits = room.map(RoomInfo::exits_label).unwrap_or_default();
    let room_suffix = if room_name.is_empty() {
        String::new()
    } else {
        format!(" - {room_name}")
    };
    expand_template(
        template,
        &[
            ("threat", &threat),
            ("combat", combat),
            ("attackers", &attackers),
            ("attacker_count", &attacker_count),
            ("mud", mud),
            ("mud_suffix", &mud_suffix),
            ("name", name),
            ("name_suffix", &name_suffix),
            ("hp", hp.as_deref().unwrap_or("")),
            ("hp-string", hp_string.as_deref().unwrap_or("")),
            ("maxhp", maxhp.as_deref().unwrap_or("")),
            ("mana", mana.as_deref().unwrap_or("")),
            ("mana-string", mana_string.as_deref().unwrap_or("")),
            ("maxmana", maxmana.as_deref().unwrap_or("")),
            ("moves", moves.as_deref().unwrap_or("")),
            ("mp-string", moves_string.as_deref().unwrap_or("")),
            ("maxmoves", maxmoves.as_deref().unwrap_or("")),
            ("vitals", &vitals),
            ("vitals_suffix", &vitals_suffix),
            ("room", room_name),
            ("area", room_area),
            ("terrain", room_terrain),
            ("exits", &room_exits),
            ("room_suffix", &room_suffix),
        ],
    )
}

fn vital_value(vitals: Option<&CharVitals>, key: &str) -> Option<String> {
    vitals
        .and_then(|vitals| vitals.get(key))
        .map(ToString::to_string)
        .filter(|value| !value.is_empty())
}

fn vital_summary(
    label: &str,
    description: Option<&str>,
    current: Option<&str>,
    max: Option<&str>,
) -> Option<String> {
    if let Some(description) = description {
        return Some(description.to_owned());
    }
    let current = current?;
    Some(match max {
        Some(max) => format!("{label} {current}/{max}"),
        None => format!("{label} {current}"),
    })
}

fn attacker_names(chars: &RoomChars) -> Vec<&str> {
    chars
        .iter()
        .filter_map(|(_, character)| {
            let RoomValue::Text(name) = character.get("name")? else {
                return None;
            };
            matches!(
                character.get("fighting"),
                Some(RoomValue::Text(target)) if target == "you"
            )
            .then_some(name.as_str())
        })
        .collect()
}

fn has_flag(character: &halbarad_engine::RoomChar, flag: &str) -> bool {
    matches!(
        character.get("flags"),
        Some(RoomValue::Array(flags)) if flags.iter().any(|value| value == flag)
    )
}

pub(super) fn name_label(template: &str, name: &str) -> String {
    expand_template(template, &[("name", name)])
}

pub(super) fn conditions_label(template: &str, conditions: &Conditions) -> String {
    let labels = conditions.labels().join(" ");
    expand_template(template, &[("conditions", &labels)])
}

pub(super) fn vitals_label(template: &str, vitals: &CharVitals) -> String {
    if vitals.is_empty() {
        return String::new();
    }
    let mut values = VITALS_FIELDS
        .iter()
        .map(|key| ((*key).to_owned(), String::new()))
        .collect::<Vec<_>>();
    for (key, value) in vitals.iter() {
        if let Some((_, slot)) = values.iter_mut().find(|(name, _)| name == key) {
            *slot = value.to_string();
        } else {
            values.push((key.to_owned(), value.to_string()));
        }
    }
    let variables = values
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    expand_template(template, &variables)
}

pub(super) fn completion_line(completion: &Completion) -> String {
    let mut line = String::new();
    for (index, candidate) in completion.candidates().iter().enumerate() {
        if index > 0 {
            line.push_str("  ");
        }
        if index == completion.selected() {
            // Keep the muted carousel palette; underline only the selection.
            line.push_str("\x1b[4m");
            line.push_str(candidate);
            line.push_str("\x1b[24m");
        } else {
            line.push_str(candidate);
        }
    }
    line
}

pub(super) fn blank_leader(configured: bool, transcript_ends_blank: bool) -> bool {
    configured && !transcript_ends_blank
}

pub(super) fn is_blank_line(line: &str) -> bool {
    display_width(line) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room_chars_label(template: &str, chars: &RoomChars) -> String {
        room_chars_label_with_room(template, chars, None)
    }

    fn title_label(
        template: &str,
        chars: &RoomChars,
        mud: Option<&str>,
        name: Option<&str>,
        vitals: Option<&CharVitals>,
    ) -> String {
        title_label_with_room(template, chars, None, mud, name, vitals)
    }

    #[test]
    fn name_labels_use_the_configured_template() {
        assert_eq!(
            name_label("\x1b[2m{name}\x1b[0m", "Helfric"),
            "\x1b[2mHelfric\x1b[0m"
        );
    }

    #[test]
    fn title_labels_include_threat_mud_character_and_vitals() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":2,"name":"wolf","fighting":"you"},{"id":3,"name":"snake","fighting":"you"}]"#,
        )
        .unwrap();
        let vitals = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"maxhp":100,"mana":90,"maxmana":100,"mp":121,"maxmp":121}"#,
        )
        .unwrap();
        let template = "{threat}Halbarad{mud_suffix}{name_suffix}{vitals_suffix}";
        assert_eq!(
            title_label(
                template,
                &chars,
                Some("MUME"),
                Some("Aragorn"),
                Some(&vitals)
            ),
            "[wolf, snake ⚔YOU] Halbarad - MUME - Aragorn [HP 71/100 Mana 90/100 Moves 121/121]"
        );
        let descriptive = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"hp-string":"Fine","maxhp":100,"mana":90,"mana-string":"Warm","maxmana":100,"mp":121,"mp-string":"Tired","maxmp":121}"#,
        )
        .unwrap();
        assert_eq!(
            title_label(
                template,
                &chars,
                Some("MUME"),
                Some("Aragorn"),
                Some(&descriptive)
            ),
            "[wolf, snake ⚔YOU] Halbarad - MUME - Aragorn [Fine Warm Tired]"
        );
        assert_eq!(
            title_label(
                "{hp-string} {mana-string} {mp-string}",
                &RoomChars::default(),
                None,
                None,
                Some(&descriptive)
            ),
            "Fine Warm Tired"
        );
        assert_eq!(
            title_label(
                template,
                &RoomChars::default(),
                Some("MUME"),
                Some("Aragorn"),
                None
            ),
            "Halbarad - MUME - Aragorn"
        );
        assert_eq!(
            title_label(
                template,
                &RoomChars::default(),
                Some("MUME - Multi-Users in Middle-earth"),
                Some("Aragorn"),
                None
            ),
            "Halbarad - MUME - Aragorn"
        );
        assert_eq!(
            title_label(template, &RoomChars::default(), None, None, None),
            "Halbarad"
        );
        assert_eq!(
            title_label(
                "{attackers} ({attacker_count}) {mud}",
                &chars,
                Some("MUME"),
                None,
                None
            ),
            "wolf, snake (2) MUME"
        );
        assert_eq!(
            title_label(
                "{hp}/{maxhp} {mana}/{maxmana} {moves}/{maxmoves}",
                &RoomChars::default(),
                None,
                None,
                Some(&vitals)
            ),
            "71/100 90/100 121/121"
        );
    }

    #[test]
    fn collects_names_of_room_characters_fighting_you() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":1,"name":"a"},{"id":2,"name":"b","fighting":"you"},{"id":3,"name":"c","fighting":"you"},{"id":4,"name":"d","fighting":2}]"#,
        )
        .unwrap();
        assert_eq!(attacker_names(&chars), ["b", "c"]);
    }

    #[test]
    fn room_placeholders_use_room_info() {
        let room = halbarad_engine::gmcp::parse_room_info(
            r#"{"name":"On a hill","area":"Barren hills","terrain":"hills","exits":{"n":1,"s":2}}"#,
        )
        .unwrap();
        assert_eq!(
            title_label_with_room(
                "{room} | {area} | {terrain} | {exits}{room_suffix}",
                &RoomChars::default(),
                Some(&room),
                None,
                None,
                None
            ),
            "On a hill | Barren hills | hills | n,s - On a hill"
        );
        assert_eq!(
            room_chars_label_with_room("{room}: {chars}", &RoomChars::default(), Some(&room)),
            "On a hill: "
        );
        assert_eq!(
            room_chars_label_with_room("room: {chars}", &RoomChars::default(), Some(&room)),
            ""
        );
    }

    #[test]
    fn room_chars_label_folds_and_sorts_marked_chars() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":1,"name":"grey wolf"},{"id":2,"name":"rabbit"},{"id":3,"name":"grey wolf","fighting":"you"},{"id":4,"name":"grey wolf","fighting":"you"},{"id":5,"name":"boar","flags":["opponent"]},{"id":6,"name":"rat","fighting":7},{"id":7,"name":"guard","flags":["hidden"]},{"id":8,"name":"guard","flags":["hidden"]}]"#,
        )
        .unwrap();
        assert_eq!(
            room_chars_label("room: {chars}", &chars),
            "room: \u{f04fe}boar, 2x grey wolf \u{f0787}YOU, rat \u{f0787}, grey wolf, rabbit, 2x guard H"
        );
    }

    #[test]
    fn conditions_labels_use_template() {
        let conditions = Conditions {
            poison: true,
            snared: true,
            hungry: true,
            ..Conditions::default()
        };
        assert_eq!(
            conditions_label("\x1b[2m{conditions}\x1b[0m", &conditions),
            "\x1b[2msnared poison hungry\x1b[0m"
        );
    }

    #[test]
    fn empty_vitals_hide_the_status_text() {
        assert_eq!(
            vitals_label("{mood} {position}", &CharVitals::default()),
            ""
        );
    }

    #[test]
    fn vitals_labels_expose_every_field() {
        let vitals = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"maxhp":100,"mana-string":"fine","mp":121,"maxmp":121,"xp":937072,"position":"standing","weather":null}"#,
        )
        .unwrap();
        assert_eq!(
            vitals_label(
                "HP {hp}/{maxhp}  Mana {mana-string}  MV {mp}/{maxmp}  XP {xp}  {position}{weather}",
                &vitals
            ),
            "HP 71/100  Mana fine  MV 121/121  XP 937072  standing"
        );
    }

    #[test]
    fn completion_selection_is_underlined() {
        let completion = Completion::from_sources("lo", 2, ["look", "loot"], []).unwrap();
        assert_eq!(completion_line(&completion), "\x1b[4mlook\x1b[24m  loot");
    }

    #[test]
    fn blank_leader_is_skipped_after_blank_transcript() {
        assert!(blank_leader(true, false));
        assert!(!blank_leader(true, true));
        assert!(!blank_leader(false, false));
        assert!(is_blank_line(""));
        assert!(is_blank_line("\x1b[0m"));
        assert!(!is_blank_line("text"));
    }
}
