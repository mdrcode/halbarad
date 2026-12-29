//! Parsed application config document.

use std::path::{Path, PathBuf};

use anyhow::Context;
use halbarad_shell::ShellConfig;
use halbarad_supervisor::SupervisorConfig;

/// Parsed user-wide config document. Unknown sections and keys are collected so
/// startup can report them as warnings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigDocument {
    pub source_path: Option<PathBuf>,
    pub shell: ShellConfig,
    pub scripts: Vec<PathBuf>,
    pub unknown_keys: Vec<String>,
}

impl ConfigDocument {
    pub fn from_file(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("load config {}", path.display()))?;
        let mut document = Self::from_toml(&text)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("load config {}", path.display()))?;
        document.source_path = Some(path.to_path_buf());
        if let Some(parent) = path.parent() {
            document.scripts = document
                .scripts
                .into_iter()
                .map(|script| {
                    if script.is_relative() {
                        parent.join(script)
                    } else {
                        script
                    }
                })
                .collect();
        }
        Ok(document)
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        let value: toml::Value = toml::from_str(text).map_err(|error| error.to_string())?;
        let scripts = match value.get("scripts") {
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

        Ok(Self {
            source_path: None,
            shell,
            scripts,
            unknown_keys,
        })
    }
}

pub fn make_supervisor_config(document: &ConfigDocument) -> SupervisorConfig {
    let script_root = document
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    SupervisorConfig {
        shell: document.shell.clone(),
        scripts: document.scripts.clone(),
        script_root,
        endpoint: None,
        package_home: halbarad_environment::HalbaradEnvironment::from_env()
            .directories
            .home_dir()
            .map(Path::to_path_buf),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scripts_shell_and_unknown_keys() {
        let document = ConfigDocument::from_toml(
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
        )
        .unwrap();
        assert_eq!(document.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
        assert_eq!(document.shell.banner, "B ${endpoint}");
        assert_eq!(document.shell.bindings.title, "${title}");
        assert_eq!(document.shell.dock.rows[2].left, "${mume_char_status}");
        assert_eq!(
            document.unknown_keys,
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
    fn parses_shell_appearance_keys() {
        let document = ConfigDocument::from_toml(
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
        )
        .unwrap();
        assert_eq!(document.shell.input.leader, "> ");
        assert_eq!(document.shell.banner, "B ${endpoint}");
        assert!(document.shell.help.is_empty());
        assert!(document.shell.completions.is_empty());
        assert_eq!(document.shell.dock.rows[0].fill, "-");
        assert_eq!(document.shell.dock.rows[0].left, "${prompt}");
        assert_eq!(document.shell.dock_order.slots().len(), 5);
        assert_eq!(document.shell.bindings.title, "${title}");
        assert!(document.unknown_keys.is_empty());
    }

    #[test]
    fn make_supervisor_config_keeps_source_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, "scripts = [\"script.luau\"]\n").unwrap();

        let document = ConfigDocument::from_file(&config_path).unwrap();
        assert_eq!(document.source_path.as_deref(), Some(config_path.as_path()));
        let supervisor_config = make_supervisor_config(&document);
        assert_eq!(supervisor_config.endpoint, None);
        assert_eq!(supervisor_config.script_root.as_deref(), Some(dir.path()));
        assert_eq!(
            supervisor_config.scripts,
            vec![dir.path().join("script.luau")]
        );
    }

    #[test]
    fn missing_file_error_includes_path() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        let error = ConfigDocument::from_file(&missing).unwrap_err();
        assert!(format!("{error:#}").contains(&missing.display().to_string()));
    }

    #[test]
    fn empty_config_uses_defaults() {
        let document = ConfigDocument::from_toml("").unwrap();
        assert_eq!(document.shell, ShellConfig::default());
        assert!(document.scripts.is_empty());
        assert!(document.unknown_keys.is_empty());
    }
}
