#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOwner {
    App,
    Engine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Connect,
    Disconnect,
    Globals,
    Packages,
    Password,
    PromptEcho,
    Quit,
    RenderTranscript,
    Reset,
    Scripts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub command: Command,
    pub owner: CommandOwner,
    pub name: &'static str,
    pub args: &'static str,
    pub description: &'static str,
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        command: Command::Password,
        owner: CommandOwner::Engine,
        name: "/password",
        args: "",
        description: "masked secret input",
    },
    CommandSpec {
        command: Command::PromptEcho,
        owner: CommandOwner::App,
        name: "/prompt-echo",
        args: "inline|separate|off",
        description: "prompt echo policy",
    },
    CommandSpec {
        command: Command::Quit,
        owner: CommandOwner::App,
        name: "/quit",
        args: "",
        description: "quit",
    },
    CommandSpec {
        command: Command::Connect,
        owner: CommandOwner::App,
        name: "/connect",
        args: "[endpoint|preset]",
        description: "connect to a target or reconnect",
    },
    CommandSpec {
        command: Command::Disconnect,
        owner: CommandOwner::App,
        name: "/disconnect",
        args: "",
        description: "close the current connection",
    },
    CommandSpec {
        command: Command::Globals,
        owner: CommandOwner::App,
        name: "/globals",
        args: "list|show <name>|export <name> <path>|clear <name>",
        description: "inspect, export, or clear Lua globals",
    },
    CommandSpec {
        command: Command::Scripts,
        owner: CommandOwner::App,
        name: "/scripts",
        args: "[load <path>|reload <path>]",
        description: "list or manage loaded scripts",
    },
    CommandSpec {
        command: Command::Packages,
        owner: CommandOwner::App,
        name: "/packages",
        args: "[info <alias>|add <https-git-url> [as <alias>]|add-local <path> [as <alias>]|remove <alias>|check [alias]|update [alias|--all]|load <alias>|reload <alias>]",
        description: "list or manage installed packages",
    },
    CommandSpec {
        command: Command::RenderTranscript,
        owner: CommandOwner::App,
        name: "/render-transcript",
        args: "[html|txt]",
        description: "render transcript to a temp file",
    },
    CommandSpec {
        command: Command::Reset,
        owner: CommandOwner::App,
        name: "/reset",
        args: "",
        description: "clear the script VM without disconnecting",
    },
];

impl Command {
    pub fn parse_for(owner: CommandOwner, line: &str) -> Option<(Self, &str)> {
        let (name, args) = line.split_once(' ').unwrap_or((line, ""));
        let spec = COMMANDS
            .iter()
            .find(|spec| spec.owner == owner && spec.name == name)?;
        Some((spec.command, args.trim()))
    }

    pub fn spec(self) -> &'static CommandSpec {
        COMMANDS
            .iter()
            .find(|spec| spec.command == self)
            .expect("COMMANDS covers every Command")
    }

    pub fn usage(self) -> String {
        self.spec().usage()
    }
}

impl CommandSpec {
    pub fn usage(&self) -> String {
        if self.args.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn parses_commands_for_their_owner_and_preserves_arguments() {
        assert_eq!(
            Command::parse_for(CommandOwner::Engine, "/password"),
            Some((Command::Password, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/disconnect"),
            Some((Command::Disconnect, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/prompt-echo separate"),
            Some((Command::PromptEcho, "separate"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/quit"),
            Some((Command::Quit, ""))
        );
        assert_eq!(Command::parse_for(CommandOwner::Engine, "/quit"), None);
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/scripts load scripts/foo bar.luau"),
            Some((Command::Scripts, "load scripts/foo bar.luau"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/packages add https://example.test/a/b"),
            Some((Command::Packages, "add https://example.test/a/b"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/render-transcript"),
            Some((Command::RenderTranscript, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/render-transcript txt"),
            Some((Command::RenderTranscript, "txt"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/reset"),
            Some((Command::Reset, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/globals show mume_state"),
            Some((Command::Globals, "show mume_state"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/globals export state out/state.json"),
            Some((Command::Globals, "export state out/state.json"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/globals clear state"),
            Some((Command::Globals, "clear state"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/configuration shell.toml"),
            None
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config shell.toml"),
            None
        );
        assert_eq!(Command::parse_for(CommandOwner::Engine, "/scripts"), None);
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/connect host:1"),
            Some((Command::Connect, "host:1"))
        );
    }

    #[test]
    fn table_has_unique_names_and_complete_specs() {
        let names: HashSet<_> = COMMANDS.iter().map(|spec| spec.name).collect();
        assert_eq!(names.len(), COMMANDS.len());
        for spec in COMMANDS {
            assert!(!spec.name.is_empty());
            assert!(!spec.description.is_empty());
            assert_eq!(spec.command.spec(), spec);
        }
    }

    #[test]
    fn usages_come_from_the_table() {
        assert_eq!(
            Command::PromptEcho.usage(),
            "/prompt-echo inline|separate|off"
        );
        assert_eq!(Command::Connect.usage(), "/connect [endpoint|preset]");
        assert_eq!(Command::Disconnect.usage(), "/disconnect");
        assert_eq!(
            Command::Globals.usage(),
            "/globals list|show <name>|export <name> <path>|clear <name>"
        );
        assert_eq!(
            Command::Scripts.usage(),
            "/scripts [load <path>|reload <path>]"
        );
        assert_eq!(
            Command::Packages.usage(),
            "/packages [info <alias>|add <https-git-url> [as <alias>]|add-local <path> [as <alias>]|remove <alias>|check [alias]|update [alias|--all]|load <alias>|reload <alias>]"
        );
        assert_eq!(
            Command::RenderTranscript.usage(),
            "/render-transcript [html|txt]"
        );
        assert_eq!(Command::Reset.usage(), "/reset");
    }
}
