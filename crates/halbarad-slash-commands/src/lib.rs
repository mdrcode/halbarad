//! Slash-command vocabulary and parsing.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOwner {
    App,
    Engine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Config,
    Connect,
    Disconnect,
    Globals,
    Packages,
    Password,
    PromptEcho,
    Quit,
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
        command: Command::Config,
        owner: CommandOwner::App,
        name: "/config",
        args: "[path]",
        description: "show loaded config or load a config file",
    },
    CommandSpec {
        command: Command::Connect,
        owner: CommandOwner::App,
        name: "/connect",
        args: "<endpoint>",
        description: "connect to an endpoint",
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageCommand {
    List,
    Info(String),
    Add {
        source: String,
        alias: Option<String>,
    },
    AddLocal {
        path: PathBuf,
        alias: Option<String>,
    },
    Remove(String),
    Check(Option<String>),
    Update(UpdateTarget),
    Load(String),
    Reload(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateTarget {
    Alias(String),
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageCommandParseError;

impl PackageCommand {
    pub fn parse(args: &str) -> Result<Self, PackageCommandParseError> {
        let args = args.trim();
        if args.is_empty() {
            return Ok(Self::List);
        }
        let (subcommand, rest) = match args.split_once(char::is_whitespace) {
            Some((subcommand, rest)) => (subcommand, rest.trim()),
            None => (args, ""),
        };
        match subcommand {
            "info" => single_alias(rest).map(Self::Info),
            "add" => {
                let mut parts = rest.split_whitespace();
                let source = parts.next().ok_or(PackageCommandParseError)?.to_owned();
                let alias = match (parts.next(), parts.next(), parts.next()) {
                    (None, _, _) => None,
                    (Some("as"), Some(alias), None) => Some(alias.to_owned()),
                    _ => return Err(PackageCommandParseError),
                };
                Ok(Self::Add { source, alias })
            }
            "add-local" => {
                parse_add_local(rest).map(|(path, alias)| Self::AddLocal { path, alias })
            }
            "remove" => single_alias(rest).map(Self::Remove),
            "load" => single_alias(rest).map(Self::Load),
            "reload" => single_alias(rest).map(Self::Reload),
            "check" => {
                if rest.is_empty() {
                    Ok(Self::Check(None))
                } else {
                    single_alias(rest).map(|alias| Self::Check(Some(alias)))
                }
            }
            "update" => match rest {
                "" | "--all" => Ok(Self::Update(UpdateTarget::All)),
                _ => single_alias(rest).map(|alias| Self::Update(UpdateTarget::Alias(alias))),
            },
            _ => Err(PackageCommandParseError),
        }
    }
}

fn parse_add_local(rest: &str) -> Result<(PathBuf, Option<String>), PackageCommandParseError> {
    if let Some(quote) = rest
        .chars()
        .next()
        .filter(|quote| matches!(quote, '"' | '\''))
    {
        let inner = &rest[1..];
        let end = inner.find(quote).ok_or(PackageCommandParseError)?;
        let path = &inner[..end];
        if path.is_empty() {
            return Err(PackageCommandParseError);
        }
        let trailing = inner[end + 1..].trim_start();
        if trailing.is_empty() {
            return Ok((PathBuf::from(path), None));
        }
        let alias = trailing
            .strip_prefix("as ")
            .ok_or(PackageCommandParseError)?
            .trim();
        if alias.is_empty() || alias.chars().any(char::is_whitespace) {
            return Err(PackageCommandParseError);
        }
        return Ok((PathBuf::from(path), Some(alias.to_owned())));
    }
    let (path, alias) = match rest.rsplit_once(" as ") {
        Some((path, alias)) => {
            let alias = alias.trim();
            if path.trim().is_empty() || alias.is_empty() || alias.chars().any(char::is_whitespace)
            {
                return Err(PackageCommandParseError);
            }
            (path.trim(), Some(alias.to_owned()))
        }
        None => {
            if rest.is_empty() || rest.ends_with(" as") {
                return Err(PackageCommandParseError);
            }
            (rest, None)
        }
    };
    Ok((PathBuf::from(path), alias))
}

fn single_alias(rest: &str) -> Result<String, PackageCommandParseError> {
    if rest.is_empty() || rest.chars().any(char::is_whitespace) {
        return Err(PackageCommandParseError);
    }
    Ok(rest.to_owned())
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
            Command::parse_for(CommandOwner::App, "/config a/b c.toml"),
            Some((Command::Config, "a/b c.toml"))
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
    fn parses_package_command_forms() {
        assert_eq!(PackageCommand::parse(""), Ok(PackageCommand::List));
        assert_eq!(
            PackageCommand::parse("info acme/mume"),
            Ok(PackageCommand::Info("acme/mume".to_owned()))
        );
        assert_eq!(
            PackageCommand::parse("add https://example.test/a/b as tools"),
            Ok(PackageCommand::Add {
                source: "https://example.test/a/b".to_owned(),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            PackageCommand::parse("add-local /a b/c as tools"),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a b/c"),
                alias: Some("tools".to_owned())
            })
        );
        assert_eq!(
            PackageCommand::parse(r#"add-local "/a as b""#),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a as b"),
                alias: None
            })
        );
        assert_eq!(
            PackageCommand::parse(r#"add-local "/a as b" as tools"#),
            Ok(PackageCommand::AddLocal {
                path: PathBuf::from("/a as b"),
                alias: Some("tools".to_owned())
            })
        );
        assert!(PackageCommand::parse(r#"add-local "/a/b" extra"#).is_err());
        assert!(PackageCommand::parse("add-local /a/b as").is_err());
        assert_eq!(
            PackageCommand::parse("update --all"),
            Ok(PackageCommand::Update(UpdateTarget::All))
        );
        assert_eq!(
            PackageCommand::parse("update tools"),
            Ok(PackageCommand::Update(UpdateTarget::Alias(
                "tools".to_owned()
            )))
        );
        assert_eq!(
            PackageCommand::parse("check"),
            Ok(PackageCommand::Check(None))
        );
        assert!(PackageCommand::parse("bogus").is_err());
        assert!(PackageCommand::parse("add").is_err());
        assert!(PackageCommand::parse("remove a b").is_err());
    }

    #[test]
    fn usages_come_from_the_table() {
        assert_eq!(
            Command::PromptEcho.usage(),
            "/prompt-echo inline|separate|off"
        );
        assert_eq!(Command::Config.usage(), "/config [path]");
        assert_eq!(Command::Connect.usage(), "/connect <endpoint>");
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
        assert_eq!(Command::Reset.usage(), "/reset");
    }
}
