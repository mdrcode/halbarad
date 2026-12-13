//! Host-level script commands shared by dispatch and usage text.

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
}

const SCRIPT_COMMANDS: &[ScriptCommandSpec] = &[
    ScriptCommandSpec {
        command: ScriptCommand::Load,
        name: "/load",
        args: "<path>",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Reload,
        name: "/reload",
        args: "<path>",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Unload,
        name: "/unload",
        args: "<path>",
    },
    ScriptCommandSpec {
        command: ScriptCommand::Scripts,
        name: "/scripts",
        args: "",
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
    fn usages_come_from_the_registry() {
        assert_eq!(ScriptCommand::Load.usage(), "/load <path>");
        assert_eq!(ScriptCommand::Reload.usage(), "/reload <path>");
        assert_eq!(ScriptCommand::Unload.usage(), "/unload <path>");
        assert_eq!(ScriptCommand::Scripts.usage(), "/scripts");
    }
}
