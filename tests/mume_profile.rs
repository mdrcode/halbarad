//! Integration coverage for the shipped MUME profile and sample scripts.
//!
//! Crate unit tests use generic fixtures; these tests intentionally assert
//! behavior of `mume/halbarad-package.toml` and `mume/scripts/*.luau` as
//! product content.

use std::path::{Path, PathBuf};

use halbarad_engine::{Engine, EngineAction, EngineEvent, TelnetEngine};
use halbarad_package::read_manifest;
use halbarad_protocol::{ProtocolEvent, ServerLine, ServerPrompt};
use halbarad_script::ScriptedEngine;
use halbarad_transcript::{Annotation, AnnotationNumber, AnnotationRender, AnnotationValue};

fn gmcp_ready() -> EngineEvent {
    EngineEvent::Connection(ProtocolEvent::GmcpReady {
        advertised_specs: halbarad_telnet::gmcp::DEFAULT_MODULES
            .iter()
            .map(|module| format!("{} {}", module.name, module.version))
            .collect(),
    })
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn script_path(name: &str) -> PathBuf {
    repo_root().join("mume/scripts").join(name)
}

fn completion_hint_texts(actions: &[EngineAction]) -> Vec<&str> {
    actions
        .iter()
        .find_map(|action| match action {
            EngineAction::ReplaceHints(hints) => {
                Some(hints.iter().map(|hint| hint.text.as_str()).collect())
            }
            _ => None,
        })
        .expect("expected ReplaceHints action")
}

fn load_completion_hints(engine: &mut ScriptedEngine<TelnetEngine>) {
    engine.load_script(script_path("exits.luau")).unwrap();
    engine
        .load_script(script_path("completion_hints.luau"))
        .unwrap();
}

fn load_room_chars(engine: &mut ScriptedEngine<TelnetEngine>) {
    engine.load_script(script_path("room_chars.luau")).unwrap();
}

fn load_shell_vars(engine: &mut ScriptedEngine<TelnetEngine>) {
    load_room_chars(engine);
    engine.load_script(script_path("shell_vars.luau")).unwrap();
}

fn print_lines(actions: &[EngineAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|action| match action {
            EngineAction::ScriptOutput(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn room_id_annotation(id: i64) -> Annotation {
    Annotation {
        kind: "mume.room_id".to_owned(),
        text: None,
        value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(id))),
        render: None,
    }
}

fn trophy_xp_annotation(victim: &str, callout: &str, value: Option<i64>) -> Annotation {
    Annotation {
        kind: "mume.trophy".to_owned(),
        text: Some(victim.to_owned()),
        value: value.map(|value| AnnotationValue::Number(AnnotationNumber::from_i64(value))),
        render: Some(AnnotationRender {
            format: "callout".to_owned(),
            text: Some(callout.to_owned()),
            value: None,
        }),
    }
}

#[test]
fn mume_package_manifest_parses_with_settings_and_relative_scripts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let (manifest, scripts) = read_manifest(&root.join("mume")).unwrap();
    assert_eq!(
        scripts
            .iter()
            .map(|script| script.path.clone())
            .collect::<Vec<_>>(),
        [
            root.join("mume/scripts/context.luau"),
            root.join("mume/scripts/combat.luau"),
            root.join("mume/scripts/room_chars.luau"),
            root.join("mume/scripts/shell_vars.luau"),
            root.join("mume/scripts/exits.luau"),
            root.join("mume/scripts/completion_hints.luau"),
            root.join("mume/scripts/herbs.luau"),
            root.join("mume/scripts/trophy.luau"),
            root.join("mume/scripts/room_id.luau"),
            root.join("mume/scripts/comms.luau"),
        ]
    );
    let mut runtime = halbarad_config::RuntimeConfig::default();
    manifest.apply_to_runtime(&mut runtime);
    let shell = &runtime;
    assert_eq!(
        shell.dock.layout.rows[0].left,
        "\u{1b}[0m${prompt}\u{1b}[0m"
    );
    assert_eq!(
        shell.dock.layout.rows[0].right,
        "${mume_char_critical} ${completion}"
    );
    assert_eq!(shell.dock.layout.rows[2].left, "${mume_target_status}");
    assert_eq!(shell.dock.layout.rows[2].right, "${mume_char_status}");
    assert_eq!(shell.dock.layout.rows[2].base_style, "\u{1b}[2m");
    assert!(shell.dock.layout.rows[3].left.is_empty());
    assert_eq!(shell.dock.layout.rows[3].right, "${mume_room_chars}");
}

#[test]
fn mume_profile_scripts_register_gmcp_modules_at_load_time() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let (_, scripts) = read_manifest(&root.join("mume")).unwrap();
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    for script in &scripts {
        engine.load_script(&script.path).unwrap();
    }

    let modules = engine.gmcp_modules();
    for expected in [
        "Core 1",
        "Char 1",
        "Room 1",
        "Char.Name 1",
        "Char.Vitals 1",
        "Comm.Channel 1",
        "Group 1",
        "Room.Chars 1",
        "Room.Info 1",
        "Room.UpdateExits 1",
    ] {
        assert!(
            modules.iter().any(|spec| spec == expected),
            "missing {expected} in effective modules: {modules:?}"
        );
    }
}

#[test]
fn mume_context_script_sets_reloads_and_clears_character_identity() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("context.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let actions = engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    assert!(actions.contains(&EngineAction::SetCharacter("Helfric".to_owned())));

    let outcome = engine.reload_script(script_path("context.luau")).unwrap();
    assert!(
        outcome
            .actions
            .contains(&EngineAction::SetCharacter("Helfric".to_owned()))
    );

    let actions = engine.apply(gmcp("Char.Name {\"name\":\"\"}"));
    assert!(actions.contains(&EngineAction::ClearCharacter));

    let outcome = engine.reload_script(script_path("context.luau")).unwrap();
    assert!(outcome.actions.contains(&EngineAction::ClearCharacter));

    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    let actions = engine.apply(gmcp("Core.Goodbye"));
    assert!(actions.contains(&EngineAction::ClearCharacter));

    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    let actions = engine.apply(gmcp("Char.Name {not json"));
    assert!(!actions.contains(&EngineAction::ClearCharacter));
}

#[test]
fn mume_shell_vars_provider_sets_bindings_from_gmcp() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        "Char.Name {\"name\":\"Helfric\",\"fullname\":\"Helfric the Man\"}",
    ));
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\",\"poison\":true},{\"id\":2,\"name\":\"Guard\",\"label\":\"g\",\"type\":\"ally\"}]",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":2,\"name\":\"Guard\",\"flags\":[\"hidden\"],\"labels\":[\"g\"]},{\"id\":3,\"name\":\"snake\",\"flags\":[\"opponent\"],\"fighting\":\"you\"},{\"id\":4,\"name\":\"orc\",\"fighting\":2},{\"id\":5,\"name\":\"dwarf\",\"fighting\":\"Gimli\"},{\"id\":6,\"name\":\"guard\",\"fighting\":\"Gimli\"},{\"id\":7,\"name\":\"guard\",\"fighting\":\"Gimli\"}]",
    ));
    engine.apply(gmcp(
        "Char.Vitals {\"hp\":71,\"hp-string\":\"Fine\",\"maxhp\":100,\"mana\":90,\"mana-string\":\"Warm\",\"maxmana\":100,\"mp\":121,\"mp-string\":\"Tired\",\"maxmp\":121,\"mood\":\"wimpy\",\"position\":\"standing\"}",
    ));

    let names = [
        "mume_char_status",
        "mume_char_critical",
        "mume_room_chars",
        "mume_app_title",
    ]
    .map(str::to_owned);
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_char_status"], "wimpy standing poison");
    assert_eq!(vars["mume_char_critical"], "poison");
    assert_eq!(
        vars["mume_room_chars"],
        "\u{f04fe}snake \u{f0787}YOU, orc \u{f0787}Guard, dwarf \u{f0787}Gimli, 2x guard \u{f0787}Gimli"
    );
    assert_eq!(
        vars["mume_app_title"],
        "[snake \u{2694}YOU] Halbarad - MUME - Helfric [Fine Warm Tired]"
    );

    engine.apply(gmcp("Group.Remove 2"));
    let vars = engine.shell_vars(&names);
    assert_eq!(
        vars["mume_room_chars"],
        "\u{f04fe}snake \u{f0787}YOU, orc \u{f0787}Guard, dwarf \u{f0787}Gimli, 2x guard \u{f0787}Gimli, Guard H"
    );

    engine.apply(gmcp("Char.Vitals {\"hp\":72}"));
    let vars = engine.shell_vars(&names);
    assert_eq!(
        vars["mume_app_title"],
        "[snake \u{2694}YOU] Halbarad - MUME - Helfric [HP 72/100 Warm Tired]"
    );

    engine.apply(gmcp("Room.Chars.Set []"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "");
    assert_eq!(
        vars["mume_app_title"],
        "Halbarad - MUME - Helfric [HP 72/100 Warm Tired]"
    );
}

#[test]
fn mume_scripts_seed_cached_gmcp_state_after_vm_reset() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let line = |text: &str| {
        EngineEvent::Connection(ProtocolEvent::ServerLine(ServerLine {
            text: text.to_owned(),
            generation: 1,
        }))
    };

    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    engine.apply(gmcp(
        "Char.Vitals {\"hp\":71,\"hp-string\":\"Fine\",\"maxhp\":100,\"mood\":\"wimpy\",\"position\":\"fighting\",\"opponent\":\"orc\",\"xp\":1000}",
    ));
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\",\"snared\":true}]",
    ));
    engine.apply(gmcp(
        "Room.Info {\"id\":123,\"name\":\"Root-covered Ledge\",\"exits\":{\"south\":{}}}",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":2,\"name\":\"snake\",\"flags\":[\"opponent\"],\"fighting\":\"you\"}]",
    ));

    assert!(engine.reset_vm().unwrap());
    engine.activate_connected_gmcp();
    engine.load_script(script_path("combat.luau")).unwrap();
    load_shell_vars(&mut engine);
    engine.load_script(script_path("trophy.luau")).unwrap();

    let names = [
        "mume_char_status",
        "mume_char_critical",
        "mume_room_chars",
        "mume_app_title",
    ]
    .map(str::to_owned);
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_char_critical"], "");
    assert_eq!(vars["mume_room_chars"], "");
    assert_eq!(vars["mume_app_title"], "Halbarad - MUME - Helfric [Fine]");

    engine.apply(gmcp("Group.Update {\"id\":1,\"snared\":true}"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_char_critical"], "snared");
    assert_eq!(vars["mume_char_status"], "wimpy fighting snared");

    engine.apply(EngineEvent::Input("t orc".to_owned()));
    let actions = engine.apply(EngineEvent::Input("bash".to_owned()));
    assert!(actions.contains(&EngineAction::SubmitInput("bash".to_owned())));
    assert!(!actions.contains(&EngineAction::SubmitInput("bash orc".to_owned())));

    engine.apply(gmcp("Char.Vitals {\"xp\":1123}"));
    engine.apply(line("You receive your share of experience."));
    let actions = engine.apply(line("A wolf is dead! R.I.P."));
    assert!(actions.contains(&EngineAction::ServerLine {
        line: ServerLine {
            text: "A wolf is dead! R.I.P.".to_owned(),
            generation: 1,
        },
        annotations: vec![Annotation {
            kind: "mume.trophy".to_owned(),
            text: Some("A wolf".to_owned()),
            value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(123))),
            render: Some(AnnotationRender {
                format: "callout".to_owned(),
                text: Some("123 XP".to_owned()),
                value: None,
            }),
        }],
    }));
}

#[test]
fn mume_room_chars_reset_does_not_replay_stale_delta_cache() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp("Room.Info {\"id\":123,\"name\":\"Room\"}"));
    engine.apply(gmcp("Group.Set [{\"id\":1,\"type\":\"you\"}]"));
    engine.apply(gmcp(
        "Group.Add {\"id\":2,\"name\":\"pack horse\",\"label\":\"p\",\"mapid\":123}",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"pack horse\",\"labels\":[\"p\"]},{\"id\":2,\"name\":\"old orc\"}]",
    ));
    engine.apply(gmcp("Room.Chars.Remove 2"));

    assert!(engine.reset_vm().unwrap());
    engine.activate_connected_gmcp();
    load_shell_vars(&mut engine);
    let names = ["mume_room_chars", "mume_char_critical"].map(str::to_owned);
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "");
    assert_eq!(vars["mume_char_critical"], "");

    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":3,\"name\":\"pack horse\",\"labels\":[\"p\"]},{\"id\":4,\"name\":\"new orc\"}]",
    ));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "new orc");

    engine.apply(gmcp("Group.Update {\"id\":1,\"snared\":true}"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_char_critical"], "snared");
}

#[test]
fn mume_room_chars_update_explicit_null_clears_fields() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let names = ["mume_room_chars", "mume_app_title"].map(str::to_owned);
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"snake\",\"flags\":[\"opponent\"],\"fighting\":\"you\",\"position\":\"fighting\"}]",
    ));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "\u{f04fe}snake \u{f0787}YOU");
    assert_eq!(
        vars["mume_app_title"],
        "[snake \u{2694}YOU] Halbarad - MUME"
    );

    engine.apply(gmcp(
        "Room.Chars.Update {\"id\":1,\"fighting\":null,\"flags\":[],\"position\":\"standing\"}",
    ));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "snake");
    assert_eq!(vars["mume_app_title"], "Halbarad - MUME");

    engine.apply(gmcp(
        "Room.Chars.Update {\"id\":1,\"fighting\":\"you\",\"flags\":[\"opponent\"]}",
    ));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "\u{f04fe}snake \u{f0787}YOU");
}

#[test]
fn mume_room_chars_normalizes_group_label_types() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_room_chars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let names = ["mume_room_chars".to_owned()];
    engine.apply(gmcp("Room.Info {\"id\":123,\"name\":\"Room\"}"));
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\"},{\"id\":2,\"name\":\"Guard\",\"label\":0,\"mapid\":123},{\"id\":3,\"name\":\"horse\",\"label\":7,\"mapid\":999}]",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"Guard\",\"labels\":[\"g\"]},{\"id\":2,\"name\":\"mule\",\"labels\":[\"7\"]},{\"id\":3,\"name\":\"orc\"}]",
    ));

    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "orc");
}

#[test]
fn mume_room_chars_prunes_only_on_room_changes_after_initial_info() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_room_chars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let names = ["mume_room_chars".to_owned()];
    engine.apply(gmcp("Room.Chars.Set [{\"id\":1,\"name\":\"orc\"}]"));
    engine.apply(gmcp("Room.Info {\"id\":123,\"name\":\"Room\"}"));
    assert_eq!(engine.shell_vars(&names)["mume_room_chars"], "orc");

    engine.apply(gmcp("Room.Info {\"id\":124,\"name\":\"Next room\"}"));
    assert_eq!(engine.shell_vars(&names)["mume_room_chars"], "");
}

#[test]
fn mume_room_chars_does_not_filter_colliding_group_ids() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_room_chars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\"},{\"id\":2,\"name\":\"pack horse\",\"label\":\"p\",\"type\":\"npc\"}]",
    ));
    engine.apply(gmcp(
        "Room.Chars.Add {\"id\":2,\"name\":\"Beorning man\",\"labels\":[],\"type\":\"npc\"}",
    ));
    engine.apply(gmcp(
        "Room.Chars.Add {\"id\":3,\"name\":\"man\",\"labels\":[],\"type\":\"npc\"}",
    ));

    let names = ["mume_room_chars".to_owned()];
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "Beorning man, man");
}

#[test]
fn mume_room_chars_filters_only_labelled_group_members() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_room_chars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp("Room.Info {\"id\":123,\"name\":\"Room\"}"));
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\"},{\"id\":2,\"name\":\"Gimli\",\"mapid\":123,\"type\":\"ally\"}]",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"Gimli\",\"type\":\"ally\"},{\"id\":2,\"name\":\"orc\",\"type\":\"npc\"}]",
    ));

    let names = ["mume_room_chars".to_owned()];
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "Gimli, orc");

    engine.apply(gmcp("Room.Chars.Update {\"id\":1,\"labels\":[\"g\"]}"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "orc");

    engine.apply(gmcp("Room.Info {\"id\":999}"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_room_chars"], "Gimli");
}

#[test]
fn mume_room_chars_uses_the_category_order() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_room_chars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"target\",\"flags\":[\"opponent\"],\"type\":\"enemy\"},{\"id\":2,\"name\":\"fighting-you\",\"fighting\":\"you\",\"type\":\"enemy\"},{\"id\":3,\"name\":\"enemy\",\"type\":\"enemy\"},{\"id\":4,\"name\":\"fighting-other\",\"fighting\":9,\"type\":\"neutral\"},{\"id\":5,\"name\":\"ally\",\"type\":\"ally\"},{\"id\":6,\"name\":\"npc\",\"type\":\"npc\"}]",
    ));

    let names = ["mume_room_chars".to_owned()];
    let vars = engine.shell_vars(&names);
    assert_eq!(
        vars["mume_room_chars"],
        "\u{f04fe}target, fighting-you \u{f0787}YOU, enemy, fighting-other, ally, npc"
    );
}

#[test]
fn mume_char_critical_lists_urgent_conditions_only() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let names = ["mume_char_critical".to_owned()];
    assert_eq!(engine.shell_vars(&names)["mume_char_critical"], "");

    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\",\"slept\":true,\"bashed\":true,\"snared\":true,\"blind\":true,\"poison\":true,\"wound\":true,\"hungry\":true,\"thirsty\":true}]",
    ));
    engine.apply(gmcp(
        "Char.Vitals {\"hp-string\":\"awful\",\"position\":\"stunned\"}",
    ));
    assert_eq!(
        engine.shell_vars(&names)["mume_char_critical"],
        "snared bashed blind slept wound poison hunger thirst"
    );

    engine.apply(gmcp(
        "Char.Vitals {\"hp-string\":\"dying\",\"position\":\"dying\"}",
    ));
    assert_eq!(
        engine.shell_vars(&names)["mume_char_critical"],
        "snared bashed blind slept wound poison hunger thirst"
    );
}

#[test]
fn mume_room_chars_state_survives_reload() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\",\"poison\":true}]",
    ));
    let names = ["mume_char_critical".to_owned()];
    assert_eq!(engine.shell_vars(&names)["mume_char_critical"], "poison");

    engine
        .reload_script(script_path("room_chars.luau"))
        .unwrap();
    engine
        .reload_script(script_path("shell_vars.luau"))
        .unwrap();
    assert_eq!(engine.shell_vars(&names)["mume_char_critical"], "poison");
}

#[test]
fn mume_shell_vars_state_survives_reload() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    engine.apply(gmcp(
        "Char.Vitals {\"hp-string\":\"Fine\",\"hp\":71,\"maxhp\":100,\"mood\":\"wimpy\",\"position\":\"standing\"}",
    ));
    engine.apply(gmcp("Char.Vitals {\"position\":\"stunned\"}"));
    let names = ["mume_char_status".to_owned(), "mume_app_title".to_owned()];
    assert_eq!(
        engine.shell_vars(&names)["mume_char_status"],
        "wimpy stunned"
    );
    assert_eq!(
        engine.shell_vars(&names)["mume_app_title"],
        "Halbarad - MUME - Helfric [Fine]"
    );

    engine
        .reload_script(script_path("room_chars.luau"))
        .unwrap();
    engine
        .reload_script(script_path("shell_vars.luau"))
        .unwrap();
    assert_eq!(
        engine.shell_vars(&names)["mume_char_status"],
        "wimpy stunned"
    );
    assert_eq!(
        engine.shell_vars(&names)["mume_app_title"],
        "Halbarad - MUME - Helfric [Fine]"
    );
}

#[test]
fn mume_shell_vars_provider_enables_channels_once() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.apply(gmcp_ready());
    let list = EngineEvent::Connection(
        ProtocolEvent::gmcp(br#"Comm.Channel.List [{"name":"tells"},{"name":"songs"}]"#).unwrap(),
    );
    let actions = engine.apply(list.clone());
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"tells\"".to_owned()
    )));
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"songs\"".to_owned()
    )));
    assert!(engine.apply(list).is_empty());
}

#[test]
fn mume_shell_vars_reenables_channels_after_reconnect() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.connection_connected();
    engine.apply(gmcp_ready());
    let list = EngineEvent::Connection(
        ProtocolEvent::gmcp(br#"Comm.Channel.List [{"name":"tells"},{"name":"songs"}]"#).unwrap(),
    );
    let actions = engine.apply(list.clone());
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"tells\"".to_owned()
    )));
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"songs\"".to_owned()
    )));
    assert!(engine.apply(list.clone()).is_empty());

    engine.connection_disconnected();
    engine.connection_connected();
    engine.apply(gmcp_ready());
    let actions = engine.apply(list);
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"tells\"".to_owned()
    )));
    assert!(actions.contains(&EngineAction::SendGmcp(
        "Comm.Channel.Enable \"songs\"".to_owned()
    )));
}

#[test]
fn mume_shell_vars_clears_character_state_on_core_goodbye() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_shell_vars(&mut engine);
    engine.connection_connected();
    engine.apply(gmcp_ready());
    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    engine.apply(gmcp(
        "Group.Set [{\"id\":1,\"type\":\"you\",\"poison\":true}]",
    ));
    engine.apply(gmcp(
        "Room.Chars.Set [{\"id\":1,\"name\":\"snake\",\"fighting\":\"you\"}]",
    ));
    engine.apply(gmcp(
        "Char.Vitals {\"hp\":71,\"hp-string\":\"Fine\",\"maxhp\":100,\"mood\":\"wimpy\",\"position\":\"standing\"}",
    ));

    let names = [
        "mume_app_title",
        "mume_char_status",
        "mume_char_critical",
        "mume_room_chars",
    ]
    .map(str::to_owned);
    let vars = engine.shell_vars(&names);
    assert_eq!(
        vars["mume_app_title"],
        "[snake \u{2694}YOU] Halbarad - MUME - Helfric [Fine]"
    );
    assert_eq!(vars["mume_char_status"], "wimpy standing poison");
    assert_eq!(vars["mume_char_critical"], "poison");
    assert_eq!(vars["mume_room_chars"], "snake \u{f0787}YOU");

    engine.apply(gmcp("Core.Goodbye"));
    let vars = engine.shell_vars(&names);
    assert_eq!(vars["mume_app_title"], "Halbarad - MUME");
    assert_eq!(vars["mume_char_status"], "");
    assert_eq!(vars["mume_char_critical"], "");
    assert_eq!(vars["mume_room_chars"], "");
}

#[test]
fn mume_target_script_loads_and_sets_target() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    let names = ["mume_target_status".to_owned()];
    assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");
    let actions = engine.apply(EngineEvent::Input("t goblin".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target set: goblin\n".to_owned()
    )));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: goblin"
    );
    let actions = engine.apply(EngineEvent::Input("bs".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "> backstab goblin\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::SubmitInput("backstab goblin".to_owned())));
    let actions = engine.apply(EngineEvent::Input("bs orc extra".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "> backstab orc extra\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::SubmitInput("backstab orc extra".to_owned())));
    let actions = engine.apply(EngineEvent::Input("vv".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> track goblin\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("track goblin".to_owned())));
    let actions = engine.apply(EngineEvent::Input("zz".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> pursue goblin\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("pursue goblin".to_owned())));
    let actions = engine.apply(EngineEvent::Input("t0".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target cleared.\n".to_owned()
    )));
    assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");
    let actions = engine.apply(EngineEvent::Input("sh".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> shoot\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("shoot".to_owned())));
    let actions = engine.apply(EngineEvent::Input("vv".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> track\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("track".to_owned())));
    let actions = engine.apply(EngineEvent::Input("zz".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> pursue\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("pursue".to_owned())));
    let actions = engine.apply(EngineEvent::Input("tk orc".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target set: orc\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput("> kill orc\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("kill orc".to_owned())));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: orc"
    );
    let actions = engine.apply(EngineEvent::Input("tk".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> kill orc\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("kill orc".to_owned())));
    let actions = engine.apply(EngineEvent::Input("tbs wolf".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target set: wolf\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput("> backstab wolf\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("backstab wolf".to_owned())));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: wolf"
    );
    let actions = engine.apply(EngineEvent::Input("tbs".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> backstab wolf\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("backstab wolf".to_owned())));
}

#[test]
fn combat_script_target_shorthands_set_expected_targets() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    let names = ["mume_target_status".to_owned()];

    for (alias, expected) in [
        ("tor", "orc"),
        ("ttr", "troll"),
        ("tan", "animal"),
        ("tsw", "shadow"),
        ("tma", "man"),
        ("twg", "warg"),
        ("tpl", "plant"),
        ("tsn", "snake"),
        ("to", "*orc*"),
        ("tt", "*troll*"),
        ("tm", "*man*"),
    ] {
        let actions = engine.apply(EngineEvent::Input(alias.to_owned()));
        assert!(actions.contains(&EngineAction::ScriptOutput(format!(
            "🎯 Target set: {expected}\n"
        ))));
        assert_eq!(
            engine.shell_vars(&names)["mume_target_status"],
            format!("target: {expected}")
        );
    }

    engine.apply(EngineEvent::Input("tor".to_owned()));
    engine.apply(EngineEvent::Input("t2".to_owned()));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: 2.orc"
    );
    engine.apply(EngineEvent::Input("t1".to_owned()));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: orc"
    );
}

#[test]
fn combat_script_numbered_target_aliases_do_not_change_target() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    let names = ["mume_target_status".to_owned()];

    engine.apply(EngineEvent::Input("t orc".to_owned()));
    for (alias, expected) in [
        ("k2", "kill 2.orc"),
        ("k3", "kill 3.orc"),
        ("k4", "kill 4.orc"),
        ("bs2", "backstab 2.orc"),
        ("bs3", "backstab 3.orc"),
        ("bs4", "backstab 4.orc"),
        ("x2", "exa 2.orc"),
        ("x3", "exa 3.orc"),
        ("x4", "exa 4.orc"),
    ] {
        let actions = engine.apply(EngineEvent::Input(alias.to_owned()));
        assert!(actions.contains(&EngineAction::ScriptOutput(format!("> {expected}\n"))));
        assert!(actions.contains(&EngineAction::SubmitInput(expected.to_owned())));
        assert_eq!(
            engine.shell_vars(&names)["mume_target_status"],
            "target: orc"
        );
    }

    engine.apply(EngineEvent::Input("t2".to_owned()));
    let actions = engine.apply(EngineEvent::Input("k3".to_owned()));
    assert!(actions.contains(&EngineAction::SubmitInput("kill 3.orc".to_owned())));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: 2.orc"
    );

    engine.apply(EngineEvent::Input("t0".to_owned()));
    let actions = engine.apply(EngineEvent::Input("k2".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 No target set. Use `t <name>` first.\n".to_owned()
    )));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, EngineAction::SubmitInput(_)))
    );
}

#[test]
fn mume_target_script_changes_modifier_from_base() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    let names = ["mume_target_status".to_owned()];

    let actions = engine.apply(EngineEvent::Input("t2".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 No target set. Use `t <name>` first.\n".to_owned()
    )));
    assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");

    engine.apply(EngineEvent::Input("t orc".to_owned()));
    let actions = engine.apply(EngineEvent::Input("t2".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target set: 2.orc\n".to_owned()
    )));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: 2.orc"
    );
    let actions = engine.apply(EngineEvent::Input("k".to_owned()));
    assert!(actions.contains(&EngineAction::SubmitInput("kill 2.orc".to_owned())));

    let actions = engine.apply(EngineEvent::Input("t1".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 Target set: orc\n".to_owned()
    )));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: orc"
    );
    let actions = engine.apply(EngineEvent::Input("k".to_owned()));
    assert!(actions.contains(&EngineAction::SubmitInput("kill orc".to_owned())));

    engine.apply(EngineEvent::Input("t 2.orc".to_owned()));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: 2.orc"
    );
    engine.apply(EngineEvent::Input("t1".to_owned()));
    assert_eq!(
        engine.shell_vars(&names)["mume_target_status"],
        "target: orc"
    );

    engine.apply(EngineEvent::Input("t0".to_owned()));
    let actions = engine.apply(EngineEvent::Input("t3".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "🎯 No target set. Use `t <name>` first.\n".to_owned()
    )));
    assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");
}

#[test]
fn mume_herbs_script_appends_short_names() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("herbs.luau")).unwrap();

    let line = "A small plant grows here, with long, pointed leaves and flowers at its top.";
    let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
        ServerLine {
            text: line.to_owned(),
            generation: 1,
        },
    )));
    assert!(actions.contains(&EngineAction::ServerLine {
        line: ServerLine {
            text: format!("{line} [athelas]"),
            generation: 1,
        },
        annotations: Vec::new(),
    }));

    let line = "A sad-looking misty plant is lying on the ground, its stem broken off.";
    let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerLine(
        ServerLine {
            text: line.to_owned(),
            generation: 1,
        },
    )));
    assert!(actions.contains(&EngineAction::ServerLine {
        line: ServerLine {
            text: format!("{line} [hithlain]"),
            generation: 1,
        },
        annotations: Vec::new(),
    }));
}

#[test]
fn mume_trophy_script_attributes_xp() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("trophy.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let line = |text: &str| {
        EngineEvent::Connection(ProtocolEvent::ServerLine(ServerLine {
            text: text.to_owned(),
            generation: 1,
        }))
    };
    let server_line = |engine: &mut ScriptedEngine<TelnetEngine>, text: &str| {
        let actions = engine.apply(line(text));
        actions.into_iter().find_map(|action| match action {
            EngineAction::ServerLine { line, annotations } => Some((line.text, annotations)),
            _ => None,
        })
    };
    let assert_line = |engine: &mut ScriptedEngine<TelnetEngine>,
                       text: &str,
                       expected_line: &str,
                       victim: &str,
                       callout: &str,
                       value: Option<i64>| {
        let (actual_line, annotations) = server_line(engine, text).expect("expected server line");
        assert_eq!(actual_line, expected_line);
        assert_eq!(
            annotations,
            vec![trophy_xp_annotation(victim, callout, value)]
        );
    };
    let assert_kill = |engine: &mut ScriptedEngine<TelnetEngine>,
                       victim: &str,
                       callout: &str,
                       value: Option<i64>| {
        let text = format!("{victim} is dead! R.I.P.");
        assert_line(engine, &text, &text, victim, callout, value);
    };
    let share = "You receive your share of experience.";

    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    engine.apply(gmcp("Char.Vitals {\"xp\":1000}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A husky smuggler", "? XP", None);

    engine.apply(gmcp("Char.Vitals {\"xp\":1123}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A husky smuggler", "123 XP", Some(123));

    engine.apply(gmcp("Char.Vitals {\"xp\":2357}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A wild bull (x)", "1.2k XP", Some(1_234));

    engine.apply(line(share));
    assert_kill(&mut engine, "A tree-snake", "? XP", None);

    engine.apply(gmcp("Char.Vitals {\"xp\":2857}"));
    engine.apply(line("You achieved something new!"));
    engine.apply(line("You aided the hunter in the Tower Hills."));
    engine.apply(gmcp("Char.Vitals {\"xp\":2957}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A spirit", "100 XP", Some(100));

    engine.apply(gmcp("Char.Vitals {\"xp\":5000}"));
    engine.apply(gmcp("Core.Goodbye"));
    engine.apply(gmcp_ready());
    engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
    engine.apply(gmcp("Char.Vitals {\"xp\":5100}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A spirit", "2.1k XP", Some(2_143));

    engine.apply(gmcp("Char.Vitals {\"xp\":6100}"));
    engine.apply(line("You feel more experienced."));
    let elf_line = "*an Elf* (k) has drawn his last breath! R.I.P.";
    assert_line(
        &mut engine,
        elf_line,
        elf_line,
        "*an Elf* (k)",
        "1.0k XP",
        Some(1_000),
    );

    engine.apply(gmcp("Char.Vitals {\"xp\":6200}"));
    engine.apply(line(share));
    let disappearance = "A spirit disappears into nothing.";
    assert_line(
        &mut engine,
        disappearance,
        disappearance,
        "A spirit",
        "100 XP",
        Some(100),
    );

    engine.apply(gmcp("Char.Vitals {\"xp\":6300}"));
    engine.apply(line(share));
    for _ in 0..6 {
        engine.apply(EngineEvent::Connection(ProtocolEvent::ServerPrompt(
            ServerPrompt {
                text: "prompt".to_owned(),
                generation: 1,
            },
        )));
    }
    assert_kill(&mut engine, "A spirit", "100 XP", Some(100));

    engine
        .reload_script(script_path("trophy.luau"))
        .unwrap();
    let actions = engine.apply(EngineEvent::Input("kills 3".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("Recent kills:\n".to_owned())));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        " 1. A spirit [100 xp]\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        " 2. A spirit [100 xp]\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        " 3. *an Elf* (k) [1.0k xp]\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput("\n".to_owned())));

    engine.apply(gmcp("Char.Vitals {\"xp\":6400}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A spirit", "100 XP", Some(100));

    engine.apply(gmcp("Char.Name {\"name\":\"Other\"}"));
    let actions = engine.apply(EngineEvent::Input("kills".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput(
        "No kills recorded.\n".to_owned()
    )));
    assert!(actions.contains(&EngineAction::ScriptOutput("\n".to_owned())));

    engine.apply(gmcp("Char.Vitals {\"xp\":1000}"));
    engine.apply(line(share));
    assert_kill(&mut engine, "A spirit", "? XP", None);
}

#[test]
fn mume_room_id_script_publishes_context_annotations() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("room_id.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let clear = EngineAction::ClearContextAnnotation("mume.room_id".to_owned());

    let actions = engine.apply(gmcp(
        r#"Room.Info {"area":"Fornost","id":13131583,"name":"The Crown of Arnor Inn","exits":{"e":{"id":15795058}}}"#,
    ));
    assert!(
        actions.contains(&EngineAction::SetContextAnnotation(room_id_annotation(
            13131583
        )))
    );

    let actions = engine.apply(gmcp(r#"Room.Info {"id":7690034,"name":"Market Square"}"#));
    assert!(
        actions.contains(&EngineAction::SetContextAnnotation(room_id_annotation(
            7690034
        )))
    );

    let actions = engine.apply(gmcp(r#"Room.Info {"name":"Dark room"}"#));
    assert!(actions.contains(&clear));

    engine.apply(gmcp(r#"Room.Info {"id":123}"#));
    let outcome = engine.reload_script(script_path("room_id.luau")).unwrap();
    assert!(
        outcome
            .actions
            .contains(&EngineAction::SetContextAnnotation(room_id_annotation(123)))
    );

    let actions = engine.apply(gmcp("Core.Goodbye"));
    assert!(actions.contains(&clear));

    engine.apply(gmcp_ready());
    engine.apply(gmcp(r#"Room.Info {"id":456}"#));
    engine.connection_connected();
    let actions = engine.connection_disconnected();
    assert!(actions.contains(&clear));
}

#[test]
fn mume_room_id_script_seeds_cached_room_info_after_vm_reset() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(r#"Room.Info {"id":9876}"#));

    assert!(engine.reset_vm().unwrap());
    engine.activate_connected_gmcp();
    let outcome = engine.load_script(script_path("room_id.luau")).unwrap();

    assert!(
        outcome
            .actions
            .contains(&EngineAction::SetContextAnnotation(room_id_annotation(
                9876
            )))
    );
}

#[test]
fn combat_script_bash_alias_uses_target_only_outside_combat() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    engine.apply(gmcp_ready());

    let actions = engine.apply(EngineEvent::Input("bash".to_owned()));
    assert!(!actions.contains(&EngineAction::ScriptOutput("> bash\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash".to_owned())));
    let actions = engine.apply(EngineEvent::Input("1".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> bash\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash".to_owned())));

    engine.apply(EngineEvent::Input("t 2.orc".to_owned()));
    let actions = engine.apply(EngineEvent::Input("bash".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> bash 2.orc\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash 2.orc".to_owned())));

    engine.apply(EngineEvent::Connection(
        ProtocolEvent::gmcp(br#"Char.Vitals {"position":"standing"}"#).unwrap(),
    ));
    engine.apply(EngineEvent::Connection(
        ProtocolEvent::gmcp(br#"Char.Vitals {"position":"fighting","opponent":"orc"}"#).unwrap(),
    ));
    let actions = engine.apply(EngineEvent::Input("bash".to_owned()));
    assert!(!actions.contains(&EngineAction::ScriptOutput("> bash\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash".to_owned())));
    let actions = engine.apply(EngineEvent::Input("1".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> bash\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash".to_owned())));

    let actions = engine.apply(EngineEvent::Input("bash exit w".to_owned()));
    assert!(!actions.contains(&EngineAction::ScriptOutput("> bash exit w\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash exit w".to_owned())));

    engine.apply(EngineEvent::Connection(
        ProtocolEvent::gmcp(br#"Char.Vitals {"position":"standing"}"#).unwrap(),
    ));
    let actions = engine.apply(EngineEvent::Input("bash".to_owned()));
    assert!(actions.contains(&EngineAction::ScriptOutput("> bash 2.orc\n".to_owned())));
    assert!(actions.contains(&EngineAction::SubmitInput("bash 2.orc".to_owned())));
}

#[test]
fn combat_script_detects_not_fighting_to_fighting_transition() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("combat.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());

    let actions = engine.apply(gmcp("Char.Vitals {\"position\":\"standing\"}"));
    assert!(actions.is_empty());

    let actions = engine.apply(gmcp(
        "Char.Vitals {\"position\":\"fighting\",\"opponent\":\"orc\"}",
    ));
    assert!(actions.contains(&EngineAction::Notify {
        title: Some("Combat".to_owned()),
        body: "Combat started: orc".to_owned(),
    }));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, EngineAction::ScriptOutput(_)))
    );

    let actions = engine.apply(gmcp("Char.Vitals {\"position\":\"fighting\"}"));
    assert!(actions.is_empty());

    let actions = engine.apply(gmcp("Char.Vitals {\"position\":\"standing\"}"));
    assert!(actions.is_empty());

    let actions = engine.apply(gmcp(
        "Char.Vitals {\"position\":\"fighting\",\"opponent\":\"warg\"}",
    ));
    assert!(actions.contains(&EngineAction::Notify {
        title: Some("Combat".to_owned()),
        body: "Combat started: warg".to_owned(),
    }));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, EngineAction::ScriptOutput(_)))
    );
}

#[test]
fn mume_completion_hints_tracks_room_door_names() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_completion_hints(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());

    let actions = engine.apply(gmcp(
        r#"Room.Info {"id":123,"exits":{"n":{"name":"gate"},"e":{},"d":{"name":"trapdoor","flags":["closed"]}}}"#,
    ));
    assert_eq!(completion_hint_texts(&actions), ["gate", "trapdoor"]);
    let commands = [
        "o", "op", "ope", "open", "c", "cl", "clo", "clos", "close", "p", "pi", "pic", "pick",
        "un", "unl", "unlo", "unloc", "unlock",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    let hints = actions
        .iter()
        .find_map(|action| match action {
            EngineAction::ReplaceHints(hints) => Some(hints),
            _ => None,
        })
        .unwrap();
    assert!(hints.iter().all(|hint| hint.commands == commands));

    let actions = engine.apply(gmcp(
        r#"Room.UpdateExits {"n":false,"s":{"name":"portcullis"}}"#,
    ));
    assert_eq!(completion_hint_texts(&actions), ["portcullis", "trapdoor"]);

    let actions = engine.apply(gmcp(r#"Room.UpdateExits {"e":false,"d":false}"#));
    assert_eq!(completion_hint_texts(&actions), ["portcullis"]);

    let actions = engine.apply(gmcp(r#"Room.UpdateExits {"n":{"name":"gate"}}"#));
    assert_eq!(completion_hint_texts(&actions), ["gate", "portcullis"]);

    let outcome = engine
        .reload_script(script_path("completion_hints.luau"))
        .unwrap();
    assert_eq!(
        completion_hint_texts(&outcome.actions),
        ["gate", "portcullis"]
    );

    engine.reload_script(script_path("exits.luau")).unwrap();
    let actions = engine.apply(gmcp(r#"Room.UpdateExits {"s":false}"#));
    assert_eq!(completion_hint_texts(&actions), ["gate"]);

    let actions = engine.apply(gmcp(r#"Room.Info {"id":124}"#));
    assert_eq!(completion_hint_texts(&actions), Vec::<&str>::new());
}

#[test]
fn mume_exits_parses_mmapper_hidden_door_suffixes() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    load_completion_hints(&mut engine);
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    let line = |text: &str| {
        EngineEvent::Connection(ProtocolEvent::ServerLine(ServerLine {
            text: text.to_owned(),
            generation: 1,
        }))
    };

    engine.apply(gmcp(r#"Room.Info {"id":1,"exits":{"n":{"name":"gate"}}}"#));
    let actions = engine.apply(line("Exits: north. - e:crystallineboulder."));
    assert_eq!(
        completion_hint_texts(&actions),
        ["crystallineboulder", "gate"]
    );

    let actions = engine.apply(line(
        "Exits: north, east. - n:looserock(oneway) s:(attention).",
    ));
    assert_eq!(completion_hint_texts(&actions), ["gate", "looserock"]);

    let actions = engine.apply(line("Exits: north. - n:gate e:crystallineboulder."));
    assert_eq!(
        completion_hint_texts(&actions),
        ["crystallineboulder", "gate"]
    );

    let actions = engine.apply(line(
        "!. cSW>  North   - You can't distinguish a lot of details. - e:crystallineboulder.",
    ));
    assert_eq!(
        completion_hint_texts(&actions),
        ["crystallineboulder", "gate"]
    );

    let actions = engine.apply(line("Exits(emulated): south, {down}. - d:boulder."));
    assert_eq!(completion_hint_texts(&actions), ["boulder", "gate"]);

    let actions = engine.apply(line("Exits: north."));
    assert_eq!(completion_hint_texts(&actions), ["gate"]);

    engine.apply(line("Exits: north. - e:crystallineboulder."));
    let actions = engine.apply(gmcp(r#"Room.UpdateExits {"n":false}"#));
    assert_eq!(completion_hint_texts(&actions), ["crystallineboulder"]);

    engine.reload_script(script_path("exits.luau")).unwrap();
    let actions = engine.apply(gmcp(r#"Room.UpdateExits {"u":{}}"#));
    assert_eq!(completion_hint_texts(&actions), ["crystallineboulder"]);

    let actions = engine.apply(gmcp(r#"Room.Info {"id":2}"#));
    assert_eq!(completion_hint_texts(&actions), Vec::<&str>::new());
}

#[test]
fn mume_completion_hints_seeds_from_cached_room_info_on_load() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        r#"Room.Info {"id":123,"exits":{"n":{"name":"gate"},"w":{}}}"#,
    ));

    engine.load_script(script_path("exits.luau")).unwrap();
    let outcome = engine
        .load_script(script_path("completion_hints.luau"))
        .unwrap();
    assert_eq!(completion_hint_texts(&outcome.actions), ["gate"]);
}

#[test]
fn mume_comms_script_records_and_queries_tells_group_and_narrates() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("comms.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    engine.apply(gmcp(
        r#"Comm.Channel.List [{"caption":"Tales","command":"narrate","name":"tales"},{"caption":"Tells","command":"tell","name":"tells"},{"caption":"Says","command":"say","name":"says"}]"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","talker":"Oryx","talker-type":"player","text":"Oryx tells you 'got it'"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","destination":"Oryx","talker":"you","text":"nod"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","talker":"Barliman","talker-type":"npc","text":"Barliman tells you 'Closed.'"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","talker":"Sam","talker-type":"player","text":"Sam tells you 'Hi'"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","destination":"group","talker":"you","text":"Move"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tells","talker":"Gandalf","talker-type":"player","text":"Gandalf tells the group 'Wait'"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tales","talker":"Elrond","talker-type":"player","text":"Elrond narrates 'Listen'"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"tales","talker":"you","text":"Well met"}"#,
    ));
    engine.apply(gmcp(
        r#"Comm.Channel.Text {"channel":"says","talker":"you","text":"hello"}"#,
    ));

    let actions = engine.apply(EngineEvent::Input("tells".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Tell conversations (2):\n",
            " 1. Sam (1 tell)\n",
            " 2. Oryx (2 tells)\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("tells ORYX".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Tells with Oryx (2):\n",
            "Oryx tells you 'got it'\n",
            "You tell Oryx: nod\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("tells oryx 1".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Tells with Oryx (showing last 1 of 2):\n",
            "You tell Oryx: nod\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("tells barliman".to_owned()));
    assert_eq!(
        print_lines(&actions),
        ["No tells with barliman recorded.\n", "\n"]
    );

    let actions = engine.apply(EngineEvent::Input("tells group".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Group tells (2):\n",
            "You tell the group: Move\n",
            "Gandalf tells the group 'Wait'\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("tells group 1".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Group tells (showing last 1 of 2):\n",
            "Gandalf tells the group 'Wait'\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("narrates".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Narrates (2):\n",
            "Elrond narrates 'Listen'\n",
            "You narrate: Well met\n",
            "\n",
        ]
    );

    let actions = engine.apply(EngineEvent::Input("narrates 1".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Narrates (showing last 1 of 2):\n",
            "You narrate: Well met\n",
            "\n",
        ]
    );

    engine.reload_script(script_path("comms.luau")).unwrap();
    let actions = engine.apply(EngineEvent::Input("tells".to_owned()));
    assert_eq!(
        print_lines(&actions),
        [
            "Tell conversations (2):\n",
            " 1. Sam (1 tell)\n",
            " 2. Oryx (2 tells)\n",
            "\n",
        ]
    );
}

#[test]
fn mume_comms_script_defaults_to_ten_rows_and_accepts_count() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("comms.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    for index in 1..=12 {
        let name = format!("Player{index:02}");
        engine.apply(gmcp(&format!(
            r#"Comm.Channel.Text {{"channel":"tells","talker":"{name}","talker-type":"player","text":"{name} tells you 'm{index}'"}}"#
        )));
    }

    let actions = engine.apply(EngineEvent::Input("tells".to_owned()));
    let lines = print_lines(&actions);
    assert_eq!(lines.len(), 12);
    assert_eq!(lines[0], "Tell conversations (showing 10 of 12):\n");
    assert_eq!(lines[1], " 1. Player12 (1 tell)\n");
    assert_eq!(lines[10], "10. Player03 (1 tell)\n");
    assert_eq!(lines[11], "\n");

    let actions = engine.apply(EngineEvent::Input("tells 12".to_owned()));
    let lines = print_lines(&actions);
    assert_eq!(lines.len(), 14);
    assert_eq!(lines[0], "Tell conversations (12):\n");
    assert_eq!(lines[1], " 1. Player12 (1 tell)\n");
    assert_eq!(lines[12], "12. Player01 (1 tell)\n");
    assert_eq!(lines[13], "\n");
}

#[test]
fn mume_comms_script_limits_player_history_to_ten_by_default() {
    let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
    engine.load_script(script_path("comms.luau")).unwrap();
    engine.apply(gmcp_ready());

    let gmcp =
        |payload: &str| EngineEvent::Connection(ProtocolEvent::gmcp(payload.as_bytes()).unwrap());
    for index in 1..=12 {
        engine.apply(gmcp(&format!(
            r#"Comm.Channel.Text {{"channel":"tells","talker":"Frodo","talker-type":"player","text":"Frodo tells you 'm{index}'"}}"#
        )));
    }

    let actions = engine.apply(EngineEvent::Input("tells frodo".to_owned()));
    let lines = print_lines(&actions);
    assert_eq!(lines.len(), 12);
    assert_eq!(lines[0], "Tells with Frodo (showing last 10 of 12):\n");
    assert_eq!(lines[1], "Frodo tells you 'm3'\n");
    assert_eq!(lines[10], "Frodo tells you 'm12'\n");
    assert_eq!(lines[11], "\n");

    let actions = engine.apply(EngineEvent::Input("tells frodo 12".to_owned()));
    let lines = print_lines(&actions);
    assert_eq!(lines.len(), 14);
    assert_eq!(lines[0], "Tells with Frodo (12):\n");
    assert_eq!(lines[1], "Frodo tells you 'm1'\n");
    assert_eq!(lines[12], "Frodo tells you 'm12'\n");
    assert_eq!(lines[13], "\n");
}
