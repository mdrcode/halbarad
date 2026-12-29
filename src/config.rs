//! Parsed application config document.

use std::path::{Path, PathBuf};

use halbarad_config::{RuntimeConfig, UserConfig};
use halbarad_shell::ShellConfig;

/// Parse a TOML config document directly into user and runtime config levels.
///
/// Relative script paths are resolved against the config file's parent
/// directory when `source_path` is provided.
pub fn parse_config(
    text: &str,
    source_path: Option<&Path>,
) -> Result<(UserConfig, RuntimeConfig, Vec<String>), String> {
    let value: toml::Value = toml::from_str(text).map_err(|error| error.to_string())?;
    let mut scripts = match value.get("scripts") {
        Some(value) => value
            .as_array()
            .ok_or_else(|| "scripts must be an array".to_owned())?
            .iter()
            .map(|script| {
                script
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| "script paths must be strings".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let script_root = source_path.and_then(Path::parent).map(Path::to_path_buf);
    if let Some(root) = &script_root {
        for script in &mut scripts {
            if script.is_relative() {
                *script = root.join(&*script);
            }
        }
    }
    let shell = ShellConfig::from_value(&value)?;
    let mut unknown_keys = Vec::new();
    if let Some(table) = value.as_table() {
        for key in table.keys() {
            if !matches!(key.as_str(), "scripts" | "shell") {
                unknown_keys.push(key.clone());
            }
        }
    }
    unknown_keys.extend(ShellConfig::unknown_keys(&value));
    unknown_keys.sort();

    Ok((
        UserConfig {
            scripts,
            script_root,
        },
        RuntimeConfig::from_shell(shell),
        unknown_keys,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_scripts_shell_and_unknown_keys() {
        let (user, runtime, unknown_keys) = parse_config(
            r#"
                scripts = ["scripts/shell_vars.luau"]
                endpoint = "localhost:4242"

                [future]
                ignored = true

                [shell]
                banner = "B ${endpoint}"
                future_shell_key = true

                [shell.bindings]
                title = "${title}"
                future_binding = "x"

                [shell.dock.content3]
                left = "${mume_char_status}"
                future_row_key = 1
            "#,
            None,
        )
        .unwrap();
        assert_eq!(user.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
        assert!(user.script_root.is_none());
        assert_eq!(runtime.shell().banner, "B ${endpoint}");
        assert_eq!(runtime.shell().bindings.title, "${title}");
        assert_eq!(runtime.shell().dock.rows[2].left, "${mume_char_status}");
        assert!(runtime.gmcp_modules().is_none());
        assert_eq!(
            unknown_keys,
            [
                "endpoint",
                "future",
                "shell.bindings.future_binding",
                "shell.dock.content3.future_row_key",
                "shell.future_shell_key",
            ]
        );
    }

    #[test]
    fn resolves_relative_scripts_against_config_file_parent() {
        let path = Path::new("/app/config.toml");
        let (user, runtime, unknown_keys) =
            parse_config("scripts = [\"scripts/vars.luau\"]\n", Some(path)).unwrap();
        assert_eq!(user.scripts, [PathBuf::from("/app/scripts/vars.luau")]);
        assert_eq!(user.script_root.as_deref(), Some(Path::new("/app")));
        assert_eq!(runtime.shell(), &ShellConfig::default());
        assert!(unknown_keys.is_empty());
    }

    #[test]
    fn parses_shell_appearance_keys() {
        let (_, runtime, unknown_keys) = parse_config(
            r#"
                [shell]
                banner = "B ${endpoint}"

                [shell.dock]
                order = ["content1", "input", "content2", "content3", "content4"]

                [shell.dock.content1]
                fill = "-"
                left = "${prompt}"

                [shell.dock.input]
                leader = "> "

                [shell.keys]
                "ctrl-l" = "toggle_help"

                [shell.bindings]
                title = "${title}"
            "#,
            None,
        )
        .unwrap();
        let shell = runtime.shell();
        assert_eq!(shell.input.leader, "> ");
        assert_eq!(shell.banner, "B ${endpoint}");
        assert!(shell.help.is_empty());
        assert!(shell.completions.is_empty());
        assert_eq!(shell.dock.rows[0].fill, "-");
        assert_eq!(shell.dock.rows[0].left, "${prompt}");
        assert_eq!(shell.dock_order.slots().len(), 5);
        assert_eq!(shell.bindings.title, "${title}");
        assert!(unknown_keys.is_empty());
    }

    #[test]
    fn empty_config_uses_defaults() {
        let (user, runtime, unknown_keys) = parse_config("", None).unwrap();
        assert_eq!(runtime, RuntimeConfig::default());
        assert_eq!(runtime.shell(), &ShellConfig::default());
        assert!(user.scripts.is_empty());
        assert!(user.script_root.is_none());
        assert!(unknown_keys.is_empty());
    }
}
