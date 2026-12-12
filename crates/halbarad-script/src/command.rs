//! Host-level script commands shared by dispatch, completion, and help.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptCommand {
    Load,
    Reload,
    Unload,
    Scripts,
}

#[derive(Clone, Copy, Debug)]
struct ScriptCommandSpec {
    command: ScriptCommand,
    name: &'static str,
    args: &'static str,
    summary: &'static str,
}

const SCRIPT_COMMANDS: &[ScriptCommandSpec] = &[
    ScriptCommandSpec {
        command: ScriptCommand::Load,
        name: "/load",
        args: "<path>",
        summary: "load a Luau script",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Reload,
        name: "/reload",
        args: "<path>",
        summary: "reload a loaded Luau script",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Unload,
        name: "/unload",
        args: "<path>",
        summary: "unload a loaded Luau script",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Scripts,
        name: "/scripts",
        args: "",
        summary: "list loaded scripts",
    },
];

impl ScriptCommand {
    pub(crate) fn parse(line: &str) -> Option<(Self, &str)> {
        let (name, args) = line.split_once(' ').unwrap_or((line, ""));
        let spec = SCRIPT_COMMANDS.iter().find(|spec| spec.name == name)?;
        Some((spec.command, args.trim()))
    }

    pub(crate) fn usage(self) -> String {
        let spec = SCRIPT_COMMANDS
            .iter()
            .find(|spec| spec.command == self)
            .expect("SCRIPT_COMMANDS covers every ScriptCommand");
        if spec.args.is_empty() {
            spec.name.to_owned()
        } else {
            format!("{} {}", spec.name, spec.args)
        }
    }
}

pub(crate) fn script_command_help() -> Vec<String> {
    SCRIPT_COMMANDS
        .iter()
        .map(|spec| {
            let detail = if spec.args.is_empty() {
                spec.summary.to_owned()
            } else {
                format!("{}    {}", spec.args, spec.summary)
            };
            format!("{:<16}{detail}", spec.name)
        })
        .collect()
}

pub(crate) fn script_command_names() -> impl Iterator<Item = &'static str> {
    SCRIPT_COMMANDS.iter().map(|spec| spec.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_load_and_preserves_path_spaces() {
        assert_eq!(
            ScriptCommand::parse("/load scripts/foo bar.luau"),
            Some((ScriptCommand::Load, "scripts/foo bar.luau"))
        );
        assert_eq!(
            ScriptCommand::parse("/load"),
            Some((ScriptCommand::Load, ""))
        );
        assert_eq!(
            ScriptCommand::parse("/reload scripts/foo.luau"),
            Some((ScriptCommand::Reload, "scripts/foo.luau"))
        );
        assert_eq!(
            ScriptCommand::parse("/unload scripts/foo.luau"),
            Some((ScriptCommand::Unload, "scripts/foo.luau"))
        );
        assert_eq!(
            ScriptCommand::parse("/scripts"),
            Some((ScriptCommand::Scripts, ""))
        );
        assert_eq!(ScriptCommand::parse("/loader"), None);
    }

    #[test]
    fn help_and_names_come_from_one_registry() {
        let help = &script_command_help()[0];
        assert!(help.starts_with("/load"));
        assert!(help.contains("<path>"));
        assert_eq!(
            script_command_names().collect::<Vec<_>>(),
            ["/load", "/reload", "/unload", "/scripts"]
        );
        assert_eq!(ScriptCommand::Load.usage(), "/load <path>");
        assert_eq!(ScriptCommand::Reload.usage(), "/reload <path>");
        assert_eq!(ScriptCommand::Unload.usage(), "/unload <path>");
        assert_eq!(ScriptCommand::Scripts.usage(), "/scripts");
    }
}
