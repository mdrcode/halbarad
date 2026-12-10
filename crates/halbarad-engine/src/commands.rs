//! Local command vocabulary shared by dispatch, completion, and help.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalCommand {
    Gmcp,
    Password,
    PromptEcho,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalCommandSpec {
    pub command: LocalCommand,
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
}

pub const LOCAL_COMMANDS: &[LocalCommandSpec] = &[
    LocalCommandSpec {
        command: LocalCommand::Gmcp,
        name: "/gmcp",
        args: "<module> on|off",
        summary: "GMCP module lifecycle",
    },
    LocalCommandSpec {
        command: LocalCommand::Password,
        name: "/password",
        args: "",
        summary: "masked secret input",
    },
    LocalCommandSpec {
        command: LocalCommand::PromptEcho,
        name: "/prompt-echo",
        args: "inline|separate|off",
        summary: "prompt echo policy",
    },
    LocalCommandSpec {
        command: LocalCommand::Quit,
        name: "/quit",
        args: "",
        summary: "quit",
    },
];

impl LocalCommand {
    pub fn parse(line: &str) -> Option<(Self, &str)> {
        let (name, args) = line.split_once(' ').unwrap_or((line, ""));
        let spec = LOCAL_COMMANDS.iter().find(|spec| spec.name == name)?;
        let args = args.trim();
        match spec.command {
            Self::Gmcp | Self::PromptEcho => Some((spec.command, args)),
            Self::Password | Self::Quit if line == spec.name => Some((spec.command, "")),
            Self::Password | Self::Quit => None,
        }
    }

    pub fn spec(self) -> &'static LocalCommandSpec {
        LOCAL_COMMANDS
            .iter()
            .find(|spec| spec.command == self)
            .expect("LOCAL_COMMANDS covers every LocalCommand")
    }

    pub fn usage(self) -> String {
        self.spec().usage()
    }
}

impl LocalCommandSpec {
    pub fn usage(&self) -> String {
        if self.args.is_empty() {
            self.name.to_owned()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }

    pub fn help_line(&self) -> String {
        let detail = if self.args.is_empty() {
            self.summary
        } else {
            self.args
        };
        format!("{:<16}{detail}", self.name)
    }
}

pub fn local_command_help() -> Vec<String> {
    LOCAL_COMMANDS
        .iter()
        .map(LocalCommandSpec::help_line)
        .collect()
}

pub fn local_command_names() -> impl Iterator<Item = &'static str> {
    LOCAL_COMMANDS.iter().map(|spec| spec.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_from_the_table() {
        assert_eq!(
            LocalCommand::parse("/password"),
            Some((LocalCommand::Password, ""))
        );
        assert_eq!(
            LocalCommand::parse("/prompt-echo separate"),
            Some((LocalCommand::PromptEcho, "separate"))
        );
        assert_eq!(
            LocalCommand::parse("/gmcp Room.Chars off"),
            Some((LocalCommand::Gmcp, "Room.Chars off"))
        );
        assert_eq!(
            LocalCommand::parse("/prompt-echo"),
            Some((LocalCommand::PromptEcho, ""))
        );
        assert_eq!(LocalCommand::parse("/password extra"), None);
        assert_eq!(LocalCommand::parse("/unknown"), None);
    }

    #[test]
    fn every_command_has_a_spec() {
        for command in [
            LocalCommand::Gmcp,
            LocalCommand::Password,
            LocalCommand::PromptEcho,
            LocalCommand::Quit,
        ] {
            assert_eq!(command.spec().command, command);
        }
    }

    #[test]
    fn help_covers_every_command() {
        assert_eq!(local_command_help().len(), LOCAL_COMMANDS.len());
        assert!(
            local_command_help()
                .iter()
                .any(|line| line.contains("/quit"))
        );
    }
}
