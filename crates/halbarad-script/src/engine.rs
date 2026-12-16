use std::path::{Path, PathBuf};

use crate::line::{LineOutcome, StyledLine};
use crate::{ScriptAction, ScriptEvent, ScriptHost};
use halbarad_command::{Command, CommandOwner};
use halbarad_connection::ConnectionEvent;
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};

/// Engine decorator that gives a `ScriptHost` every engine event.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
    display_root: Option<PathBuf>,
}

impl<E> ScriptedEngine<E> {
    /// Load a config-provided script if it is not already loaded.
    pub fn load_script(&mut self, path: impl AsRef<Path>) -> Result<Vec<EngineAction>, String> {
        let path = path.as_ref();
        match self.host.load_if_needed(path) {
            Ok(true) => {
                let mut actions = self.take_script_actions();
                let banner = self.host.banner_for(path);
                actions.push(lifecycle_notice(
                    "Loaded",
                    &self.display_path(path),
                    banner.as_deref(),
                ));
                Ok(actions)
            }
            Ok(false) => Ok(Vec::new()),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    /// Whether a script path is currently loaded.
    pub fn is_script_loaded(&self, path: impl AsRef<std::path::Path>) -> bool {
        self.host.is_loaded(path)
    }

    /// Reload a loaded config-provided script.
    pub fn reload_script(&mut self, path: impl AsRef<Path>) -> Result<Vec<EngineAction>, String> {
        let path = path.as_ref();
        match self.host.reload(path) {
            Ok(banner) => {
                let mut actions = self.take_script_actions();
                actions.push(lifecycle_notice(
                    "Reloaded",
                    &self.display_path(path),
                    banner.as_deref(),
                ));
                Ok(actions)
            }
            Err(error) => Err(format!("{error:#}")),
        }
    }

    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new()?,
            display_root: None,
        })
    }

    /// Set the root used to shorten config-loaded script paths in notices.
    pub fn set_script_root(&mut self, root: Option<PathBuf>) {
        self.display_root = root;
    }

    #[cfg(test)]
    pub(crate) fn host_mut(&mut self) -> &mut ScriptHost {
        &mut self.host
    }

    fn script_event(&self, event: &EngineEvent) -> Option<ScriptEvent> {
        match event {
            EngineEvent::Connection(event) => match event {
                ConnectionEvent::Line(text) => Some(ScriptEvent::Line(text.clone())),
                ConnectionEvent::ServerLine(line) => Some(ScriptEvent::Line(line.text.clone())),
                ConnectionEvent::ServerPrompt(prompt) => {
                    Some(ScriptEvent::Prompt(prompt.text.clone()))
                }
                ConnectionEvent::Subnegotiation { option, payload }
                    if *option == halbarad_connection::telnet::TelnetOption::Gmcp =>
                {
                    let text = String::from_utf8_lossy(payload);
                    let (module, payload) = text
                        .split_once(' ')
                        .map_or((text.as_ref(), ""), |(module, payload)| (module, payload));
                    Some(ScriptEvent::Gmcp {
                        module: module.to_owned(),
                        payload: payload.to_owned(),
                    })
                }
                ConnectionEvent::GmcpReady => Some(ScriptEvent::GmcpReady),
                ConnectionEvent::GmcpDisabled => Some(ScriptEvent::GmcpDisabled),
                _ => None,
            },
            // Aliases run before this conversion; input is never a trigger event.
            EngineEvent::Input(_) => None,
            EngineEvent::Tick(now) => Some(ScriptEvent::Tick(*now)),
            EngineEvent::SecretInput => None,
        }
    }
}

impl<E> MudEngine for ScriptedEngine<E>
where
    E: MudEngine<Event = EngineEvent, Action = EngineAction>,
{
    type Event = EngineEvent;
    type Action = EngineAction;

    fn shell_vars(&self, names: &[String]) -> std::collections::BTreeMap<String, String> {
        self.host.shell_vars(names)
    }

    fn reset_connection(&mut self) {
        self.engine.reset_connection();
        self.host.reset_connection();
    }

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        if let EngineEvent::Input(line) = &event {
            if let Some(actions) = self.script_command(line) {
                return actions;
            }
            if let Some(actions) = self.host.on_input(line) {
                return actions.into_iter().map(map_action).collect();
            }
        }

        if let EngineEvent::Connection(ConnectionEvent::Line(text)) = &event {
            let styled = StyledLine::parse_ansi(text, false);
            let (script_actions, mutation) = self.host.on_line(&styled.plain_text(), false);
            let mutated = mutation.apply(styled);
            let mut actions = self.engine.apply(event);
            apply_print_mutation(&mut actions, mutated);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
        }

        if let EngineEvent::Connection(ConnectionEvent::ServerLine(line)) = &event {
            let styled = StyledLine::parse_ansi(&line.text, false);
            let (script_actions, mutation) = self.host.on_line(&styled.plain_text(), false);
            let mutated = mutation.apply(styled);
            let mut actions = self.engine.apply(event);
            apply_server_line_mutation(&mut actions, mutated);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
        }

        let script_event = self.script_event(&event);
        let script_actions = script_event
            .as_ref()
            .map(|event| self.host.on_event(event))
            .unwrap_or_default();

        let mut actions = self.engine.apply(event);
        actions.extend(script_actions.into_iter().map(map_action));
        actions
    }
}

fn apply_print_mutation(actions: &mut Vec<EngineAction>, mutated: LineOutcome) {
    if mutated == LineOutcome::Unchanged {
        return;
    }
    let Some(index) = actions
        .iter()
        .position(|action| matches!(action, EngineAction::Print(_)))
    else {
        return;
    };
    match mutated {
        LineOutcome::Replace(text) => actions[index] = EngineAction::Print(text),
        LineOutcome::Gag => {
            actions.remove(index);
        }
        LineOutcome::Unchanged => {}
    }
}

fn apply_server_line_mutation(actions: &mut Vec<EngineAction>, mutated: LineOutcome) {
    if mutated == LineOutcome::Unchanged {
        return;
    }
    let Some(index) = actions
        .iter()
        .position(|action| matches!(action, EngineAction::ServerLine(_)))
    else {
        return;
    };
    match mutated {
        LineOutcome::Replace(text) => {
            if let EngineAction::ServerLine(line) = &mut actions[index] {
                line.text = text;
            }
        }
        LineOutcome::Gag => {
            actions.remove(index);
        }
        LineOutcome::Unchanged => {}
    }
}

impl<E> ScriptedEngine<E> {
    fn script_command(&mut self, line: &str) -> Option<Vec<EngineAction>> {
        let (command, path) = Command::parse_for(CommandOwner::Script, line)?;
        Some(match command {
            Command::Load => self.load_command(path),
            Command::Reload => self.reload_command(path),
            Command::Unload => self.unload_command(path),
            Command::Scripts => {
                if path.is_empty() {
                    self.scripts_command()
                } else {
                    vec![EngineAction::Usage(Command::Scripts)]
                }
            }
            _ => return None,
        })
    }

    fn load_command(&mut self, path: &str) -> Vec<EngineAction> {
        if path.is_empty() {
            return vec![EngineAction::Usage(Command::Load)];
        }
        match self.host.load(path) {
            Ok(banner) => {
                let mut actions = self.take_script_actions();
                actions.push(lifecycle_notice("Loaded", path, banner.as_deref()));
                actions
            }
            Err(error) => {
                tracing::error!(path = %path, %error, "script load failed");
                vec![EngineAction::Error(format!("load failed: {error:#}"))]
            }
        }
    }

    fn reload_command(&mut self, path: &str) -> Vec<EngineAction> {
        if path.is_empty() {
            return vec![EngineAction::Usage(Command::Reload)];
        }
        match self.host.reload(path) {
            Ok(banner) => {
                let mut actions = self.take_script_actions();
                actions.push(lifecycle_notice("Reloaded", path, banner.as_deref()));
                actions
            }
            Err(error) => {
                tracing::error!(path = %path, %error, "script reload failed");
                vec![EngineAction::Error(format!("reload failed: {error:#}"))]
            }
        }
    }

    fn unload_command(&mut self, path: &str) -> Vec<EngineAction> {
        if path.is_empty() {
            return vec![EngineAction::Usage(Command::Unload)];
        }
        match self.host.unload(path) {
            Ok(()) => vec![lifecycle_notice("Unloaded", path, None)],
            Err(error) => {
                tracing::error!(path = %path, %error, "script unload failed");
                vec![EngineAction::Error(format!("unload failed: {error:#}"))]
            }
        }
    }

    fn scripts_command(&self) -> Vec<EngineAction> {
        let scripts = self.host.scripts();
        if scripts.is_empty() {
            return vec![EngineAction::Notice("no scripts loaded".to_owned())];
        }
        scripts
            .into_iter()
            .map(|script| {
                EngineAction::Notice(format!(
                    "{}  triggers={} aliases={} timers={} gmcp={} gmcp_ready={}",
                    script.path.display(),
                    script.triggers,
                    script.aliases,
                    script.timers,
                    script.gmcp,
                    script.gmcp_ready,
                ))
            })
            .collect()
    }

    fn take_script_actions(&mut self) -> Vec<EngineAction> {
        self.host
            .take_actions()
            .into_iter()
            .map(map_action)
            .collect()
    }
    fn display_path(&self, path: &Path) -> String {
        if let Some(root) = &self.display_root
            && let Ok(relative) = path.strip_prefix(root)
        {
            return relative.display().to_string();
        }
        std::env::current_dir()
            .ok()
            .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
            .unwrap_or_else(|| path.to_path_buf())
            .display()
            .to_string()
    }
}

fn lifecycle_notice(verb: &str, path: &str, banner: Option<&str>) -> EngineAction {
    let mut text = format!("{verb}: {path}");
    if let Some(banner) = banner.filter(|banner| !banner.is_empty()) {
        text.push_str(" [");
        text.push_str(banner);
        text.push(']');
    }
    EngineAction::Notice(text)
}

fn map_action(action: ScriptAction) -> EngineAction {
    match action {
        ScriptAction::Print(text) => EngineAction::Print(text),
        ScriptAction::SendInput(text) => EngineAction::SubmitInput(text),
        ScriptAction::SendGmcp(text) => EngineAction::SendGmcp(text),
        ScriptAction::Notify { title, body } => EngineAction::Notify { title, body },
        ScriptAction::Error(text) => EngineAction::Error(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::SessionEngine;

    fn script_path(name: &str) -> String {
        format!("{}/../../mume/scripts/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn load_room_chars(engine: &mut ScriptedEngine<SessionEngine>) {
        engine.load_script(script_path("room_chars.luau")).unwrap();
    }

    fn load_shell_vars(engine: &mut ScriptedEngine<SessionEngine>) {
        load_room_chars(engine);
        engine.load_script(script_path("shell_vars.luau")).unwrap();
    }

    #[test]
    fn mume_shell_vars_provider_sets_bindings_from_gmcp() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_shell_vars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
    fn mume_room_chars_does_not_filter_colliding_group_ids() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_room_chars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_room_chars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
        assert_eq!(vars["mume_room_chars"], "Gimli, orc");
    }

    #[test]
    fn mume_room_chars_uses_the_category_order() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_room_chars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
        engine.apply(gmcp(
            "Room.Chars.Set [{\"id\":1,\"name\":\"target\",\"flags\":[\"opponent\"],\"type\":\"enemy\"},{\"id\":2,\"name\":\"fighting-you\",\"fighting\":\"you\",\"type\":\"enemy\"},{\"id\":3,\"name\":\"enemy\",\"type\":\"enemy\"},{\"id\":4,\"name\":\"fighting-other\",\"fighting\":9,\"type\":\"neutral\"},{\"id\":5,\"name\":\"ally\",\"type\":\"ally\"},{\"id\":6,\"name\":\"npc\",\"type\":\"npc\"}]",
        ));

        let names = ["mume_room_chars".to_owned()];
        let vars = engine.shell_vars(&names);
        assert_eq!(
            vars["mume_room_chars"],
            "\u{f04fe}target, fighting-you \u{f0787}YOU, enemy, fighting-other \u{f0787}9, ally, npc"
        );
    }

    #[test]
    fn mume_char_critical_lists_urgent_conditions_only() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_shell_vars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_shell_vars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_shell_vars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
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
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        load_shell_vars(&mut engine);
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        let list = EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: halbarad_connection::telnet::TelnetOption::Gmcp,
            payload: br#"Comm.Channel.List [{"name":"tells"},{"name":"songs"}]"#.to_vec(),
        });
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
    fn mume_target_script_loads_and_sets_target() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../mume/scripts/target.luau"
        );
        engine.load_script(path).unwrap();
        let names = ["mume_target_status".to_owned()];
        assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");
        let actions = engine.apply(EngineEvent::Input("t goblin".to_owned()));
        assert!(actions.contains(&EngineAction::Print("🎯 Target set: goblin".to_owned())));
        assert_eq!(
            engine.shell_vars(&names)["mume_target_status"],
            "target: goblin"
        );
        let actions = engine.apply(EngineEvent::Input("bs".to_owned()));
        assert!(actions.contains(&EngineAction::Print("> backstab goblin".to_owned())));
        assert!(actions.contains(&EngineAction::SubmitInput("backstab goblin".to_owned())));
        let actions = engine.apply(EngineEvent::Input("bs orc extra".to_owned()));
        assert!(actions.contains(&EngineAction::Print("> backstab orc extra".to_owned())));
        assert!(actions.contains(&EngineAction::SubmitInput("backstab orc extra".to_owned())));
        let actions = engine.apply(EngineEvent::Input("t0".to_owned()));
        assert!(actions.contains(&EngineAction::Print("🎯 Target cleared.".to_owned())));
        assert_eq!(engine.shell_vars(&names)["mume_target_status"], "target:");
    }

    #[test]
    fn mume_herbs_script_appends_short_names() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.load_script(script_path("herbs.luau")).unwrap();

        let line = "A small plant grows here, with long, pointed leaves and flowers at its top.";
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::ServerLine(
            halbarad_connection::ServerLine {
                text: line.to_owned(),
                generation: 1,
            },
        )));
        assert!(
            actions.contains(&EngineAction::ServerLine(halbarad_connection::ServerLine {
                text: format!("{line} [athelas]"),
                generation: 1,
            }))
        );

        let line = "A sad-looking misty plant is lying on the ground, its stem broken off.";
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::ServerLine(
            halbarad_connection::ServerLine {
                text: line.to_owned(),
                generation: 1,
            },
        )));
        assert!(
            actions.contains(&EngineAction::ServerLine(halbarad_connection::ServerLine {
                text: format!("{line} [hithlain]"),
                generation: 1,
            }))
        );
    }

    #[test]
    fn mume_xp_per_kill_script_attributes_xp() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.load_script(script_path("xp_per_kill.luau")).unwrap();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };
        let line = |text: &str| {
            EngineEvent::Connection(ConnectionEvent::ServerLine(
                halbarad_connection::ServerLine {
                    text: text.to_owned(),
                    generation: 1,
                },
            ))
        };
        let server_text = |engine: &mut ScriptedEngine<SessionEngine>, text: &str| {
            let actions = engine.apply(line(text));
            actions
                .into_iter()
                .find_map(|action| match action {
                    EngineAction::ServerLine(line) => Some(line.text),
                    _ => None,
                })
                .unwrap_or_default()
        };
        let killed = |engine: &mut ScriptedEngine<SessionEngine>, victim: &str| {
            server_text(engine, &format!("{victim} is dead! R.I.P."))
        };
        let share = "You receive your share of experience.";

        engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
        engine.apply(gmcp("Char.Vitals {\"xp\":1000}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A husky smuggler"),
            "A husky smuggler is dead! R.I.P. [? xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":1123}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A husky smuggler"),
            "A husky smuggler is dead! R.I.P. [123 xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":2357}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A wild bull (x)"),
            "A wild bull (x) is dead! R.I.P. [1.2k xp]"
        );

        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A tree-snake"),
            "A tree-snake is dead! R.I.P. [? xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":2857}"));
        engine.apply(line("You achieved something new!"));
        engine.apply(line("You aided the hunter in the Tower Hills."));
        engine.apply(gmcp("Char.Vitals {\"xp\":2957}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A spirit"),
            "A spirit is dead! R.I.P. [100 xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":5000}"));
        engine.apply(gmcp("Core.Goodbye"));
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        engine.apply(gmcp("Char.Name {\"name\":\"Helfric\"}"));
        engine.apply(gmcp("Char.Vitals {\"xp\":5100}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A spirit"),
            "A spirit is dead! R.I.P. [2.1k xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":6100}"));
        engine.apply(line("You feel more experienced."));
        assert_eq!(
            server_text(
                &mut engine,
                "*an Elf* (k) has drawn his last breath! R.I.P."
            ),
            "*an Elf* (k) has drawn his last breath! R.I.P. [1.0k xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":6200}"));
        engine.apply(line(share));
        assert_eq!(
            server_text(&mut engine, "A spirit disappears into nothing."),
            "A spirit disappears into nothing. [100 xp]"
        );

        engine.apply(gmcp("Char.Vitals {\"xp\":6300}"));
        engine.apply(line(share));
        for _ in 0..6 {
            engine.apply(EngineEvent::Connection(ConnectionEvent::ServerPrompt(
                halbarad_connection::ServerPrompt {
                    text: "prompt".to_owned(),
                    generation: 1,
                },
            )));
        }
        assert_eq!(
            killed(&mut engine, "A spirit"),
            "A spirit is dead! R.I.P. [100 xp]"
        );

        engine
            .reload_script(script_path("xp_per_kill.luau"))
            .unwrap();
        let actions = engine.apply(EngineEvent::Input("kills 3".to_owned()));
        assert!(actions.contains(&EngineAction::Print("Recent kills:".to_owned())));
        assert!(actions.contains(&EngineAction::Print(" 1. A spirit [100 xp]".to_owned())));
        assert!(actions.contains(&EngineAction::Print(" 2. A spirit [100 xp]".to_owned())));
        assert!(actions.contains(&EngineAction::Print(
            " 3. *an Elf* (k) [1.0k xp]".to_owned()
        )));
        assert!(actions.contains(&EngineAction::Print(String::new())));

        engine.apply(gmcp("Char.Vitals {\"xp\":6400}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A spirit"),
            "A spirit is dead! R.I.P. [100 xp]"
        );

        engine.apply(gmcp("Char.Name {\"name\":\"Other\"}"));
        let actions = engine.apply(EngineEvent::Input("kills".to_owned()));
        assert!(actions.contains(&EngineAction::Print("No kills recorded.".to_owned())));
        assert!(actions.contains(&EngineAction::Print(String::new())));

        engine.apply(gmcp("Char.Vitals {\"xp\":1000}"));
        engine.apply(line(share));
        assert_eq!(
            killed(&mut engine, "A spirit"),
            "A spirit is dead! R.I.P. [? xp]"
        );
    }

    #[test]
    fn script_actions_are_appended_to_engine_actions() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("hello", function()
                        echo("script")
                        send("look")
                        notify("title", "body")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));

        assert!(actions.contains(&EngineAction::Print("script".to_owned())));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(actions.contains(&EngineAction::Notify {
            title: Some("title".to_owned()),
            body: "body".to_owned(),
        }));
    }

    #[test]
    fn load_command_loads_a_file_without_reaching_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            "trigger_literal('hello', function() echo('loaded') end)",
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Loaded: ")
        ));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("loaded".to_owned())));
    }

    #[test]
    fn reload_and_unload_commands_replace_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() echo("old") end)"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!("/load {}", path.display())));

        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() echo("new") end)"#,
        )
        .unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/reload {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Reloaded: ")
        ));
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("new".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("old".to_owned())));

        let actions = engine.apply(EngineEvent::Input(format!("/unload {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Unloaded: ")
        ));
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(!actions.contains(&EngineAction::Print("new".to_owned())));
    }

    #[test]
    fn load_and_reload_notices_include_script_banners() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"script_banner(" first "); script_banner("second")"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.load_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Loaded: {} [second]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("third")"#).unwrap();
        let actions = engine.reload_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {} [third]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("   ")"#).unwrap();
        let actions = engine.reload_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {}",
                path.display()
            ))]
        );
    }

    #[test]
    fn script_banner_rejects_multiline_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(&path, r#"script_banner("first\nsecond")"#).unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.starts_with("load failed:") && text.contains("single line")
        ));
    }

    #[test]
    fn scripts_command_lists_loaded_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() end)
                alias_literal("go", function() end)
            "#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input("/scripts".to_owned()));
        assert_eq!(
            actions,
            [EngineAction::Notice("no scripts loaded".to_owned())]
        );

        engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        let actions = engine.apply(EngineEvent::Input("/scripts".to_owned()));
        let listing = actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::Notice(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(listing.len(), 1);
        assert!(listing[0].contains(&path.display().to_string()));
        assert!(listing[0].contains("triggers=1"));
        assert!(listing[0].contains("aliases=1"));
    }

    #[test]
    fn lifecycle_commands_reject_unloaded_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.luau");
        std::fs::write(&path, "echo('x')").unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/reload {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("reload failed:")
        ));
        let actions = engine.apply(EngineEvent::Input(format!("/unload {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("unload failed:")
        ));
    }

    #[test]
    fn reconnect_keeps_host_state_and_new_engine_is_fresh() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"
                    counter = (counter or 0)
                    trigger_literal("go", function()
                        counter = counter + 1
                        echo(tostring(counter))
                    end)
                "#,
            )
            .unwrap();

        let line = || EngineEvent::Connection(ConnectionEvent::Line("go".to_owned()));
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::Print("1".to_owned()))
        );
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled));
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::Print("2".to_owned()))
        );

        let mut fresh = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = fresh.apply(line());
        assert!(!actions.contains(&EngineAction::Print("1".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("2".to_owned())));
    }

    #[test]
    fn shell_vars_forwards_to_script_globals() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("vars.luau", r#"char_status = "poisoned""#)
            .unwrap();

        let vars = engine.shell_vars(&["char_status".to_owned(), "missing".to_owned()]);
        assert_eq!(vars.get("char_status"), Some(&"poisoned".to_owned()));
        assert!(!vars.contains_key("missing"));
    }

    #[test]
    fn secret_input_does_not_reach_script_triggers() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "secret.luau",
                r#"trigger_literal("hunter2", function() echo("leak") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::SecretInput);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::Print(text) if text == "leak"))
        );
    }

    #[test]
    fn load_command_defers_gmcp_registration_until_ready() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(
            &path,
            r#"gmcp.on_ready(function() gmcp.register("Room") end)"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        assert!(!actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Add [\"Room 1\"]".to_owned()
        )));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Add [\"Room 1\"]".to_owned()
        )));
    }

    #[test]
    fn failed_load_preserves_existing_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.luau");
        let bad = dir.path().join("bad.luau");
        std::fs::write(
            &good,
            r#"trigger_literal("good", function() echo("ok") end)"#,
        )
        .unwrap();
        std::fs::write(&bad, r#"trigger_literal("bad", function() end"#).unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!("/load {}", good.display())));

        let actions = engine.apply(EngineEvent::Input(format!("/load {}", bad.display())));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("load failed:")
        ));

        assert!(
            engine
                .apply(EngineEvent::Connection(ConnectionEvent::Line(
                    "good".to_owned()
                )))
                .contains(&EngineAction::Print("ok".to_owned()))
        );
    }

    #[test]
    fn alias_consumes_input_before_the_engine() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"alias_literal("look", function() echo("alias") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("look".to_owned()));
        assert_eq!(actions, [EngineAction::Print("alias".to_owned())]);
    }

    #[test]
    fn send_bypasses_aliases() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("go", function() send("look") end)
                    alias_literal("look", function() echo("alias") end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("alias".to_owned())));
    }

    #[test]
    fn timer_actions_are_appended_to_tick_actions() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("test.luau", r#"after(10, function() echo("timer") end)"#)
            .unwrap();

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&EngineAction::Print("timer".to_owned())));
    }

    #[test]
    fn send_gmcp_actions_are_mapped() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"trigger_literal("gmcp", function() send_gmcp("Char.Vitals {}") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "gmcp".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::SendGmcp("Char.Vitals {}".to_owned())));
    }

    #[test]
    fn gmcp_ready_reaches_the_script_host() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "ready.luau",
                r#"gmcp.on_ready(function() echo("ready") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert!(actions.contains(&EngineAction::Print("ready".to_owned())));
    }

    #[test]
    fn gmcp_subnegotiation_reaches_script_object_access() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "vitals.luau",
                r#"gmcp.receive("Char.Vitals", function(data) echo(tostring(data.hp)) end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: halbarad_connection::telnet::TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"hp\":10}".to_vec(),
        }));
        assert!(actions.contains(&EngineAction::Print("10".to_owned())));
    }

    #[test]
    fn reset_connection_keeps_script_registrations() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"trigger_literal("go", function() echo("kept") end)"#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        engine.reset_connection();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("kept".to_owned())));
    }

    #[test]
    fn combat_script_detects_not_fighting_to_fighting_transition() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.load_script(script_path("combat.luau")).unwrap();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));

        let gmcp = |payload: &str| {
            EngineEvent::Connection(ConnectionEvent::Subnegotiation {
                option: halbarad_connection::telnet::TelnetOption::Gmcp,
                payload: payload.as_bytes().to_vec(),
            })
        };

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
                .any(|action| matches!(action, EngineAction::Print(_)))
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
                .any(|action| matches!(action, EngineAction::Print(_)))
        );
    }

    #[test]
    fn gmcp_payload_is_split_into_module_and_payload() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("Char.Vitals", function()
                        echo("gmcp")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: halbarad_connection::telnet::TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"hp\":10}".to_vec(),
        }));

        assert!(actions.contains(&EngineAction::Print("gmcp".to_owned())));
    }

    #[test]
    fn trigger_can_rewrite_a_server_line() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "rewrite.luau",
                r#"trigger_literal("hello", function(_, _, out) out:replace("goodbye") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("goodbye".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("hello".to_owned())));
    }

    #[test]
    fn trigger_can_gag_a_server_line() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "gag.luau",
                r#"trigger_literal("hidden", function(_, _, out) out:gag() end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hidden".to_owned(),
        )));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::Print(_)))
        );
    }

    #[test]
    fn trigger_can_append_and_style_a_server_line() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "decorate.luau",
                r##"
                    trigger_literal("hello", function(_, _, out)
                        out:style({ fg = "#ff0000" })
                        out:append("!")
                    end)
                "##,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print(
            "\x1b[38;2;255;0;0mhello!\x1b[0m".to_owned()
        )));
    }

    #[test]
    fn trigger_can_style_the_matched_span() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "highlight.luau",
                r#"trigger_literal("two", function(_, _, out) out:style_match({ bold = true }) end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "one two".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("one \x1b[1mtwo\x1b[0m".to_owned())));
    }

    #[test]
    fn prompt_mutations_are_rejected() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "prompt.luau",
                r#"
                    trigger_literal("prompt", function(_, _, out)
                        if out:is_prompt() and not out:gag() then
                            echo("prompt mutation rejected")
                        end
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::ServerPrompt(
            halbarad_connection::ServerPrompt {
                text: "prompt".to_owned(),
                generation: 1,
            },
        )));
        assert!(actions.contains(&EngineAction::Print("prompt mutation rejected".to_owned())));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::ServerPrompt(prompt) if prompt.text == "prompt"
        )));
    }
}
