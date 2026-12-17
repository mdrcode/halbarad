//! Parsed application config document.

use std::path::{Path, PathBuf};

use anyhow::Context;
use halbarad_shell::ShellConfig;
use halbarad_supervisor::SupervisorConfig;

/// Parsed config document. Unknown sections and keys are ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigDocument {
    pub source_path: Option<PathBuf>,
    pub endpoint: Option<String>,
    pub shell: ShellConfig,
    pub scripts: Vec<PathBuf>,
    pub gmcp_packages: Option<Vec<String>>,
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
        let endpoint = match value.get("endpoint") {
            Some(value) => Some(
                value
                    .as_str()
                    .ok_or_else(|| "endpoint must be a string".to_owned())?
                    .to_owned(),
            ),
            None => None,
        };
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
        let gmcp_packages = match value.get("gmcp").and_then(|gmcp| gmcp.get("packages")) {
            Some(value) => Some(
                value
                    .as_array()
                    .ok_or_else(|| "gmcp.packages must be an array".to_owned())?
                    .iter()
                    .map(|package| {
                        package
                            .as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| "GMCP packages must be strings".to_owned())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            None => None,
        };
        Ok(Self {
            source_path: None,
            endpoint,
            shell: ShellConfig::from_value(&value)?,
            scripts,
            gmcp_packages,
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
        gmcp_packages: document.gmcp_packages.clone(),
        config_path: document.source_path.clone(),
        endpoint: document.endpoint.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_endpoint_and_bindings() {
        let document = ConfigDocument::from_toml(
            r#"
                endpoint = "localhost:4242"
                scripts = ["scripts/shell_vars.luau"]

                [future]
                ignored = true

                [shell.bindings]
                title = "${title}"

                [shell.dock.content3]
                left = "${mume_char_status}"
            "#,
        )
        .unwrap();
        assert_eq!(document.endpoint.as_deref(), Some("localhost:4242"));
        assert_eq!(document.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
        assert_eq!(document.shell.bindings.title, "${title}");
        assert_eq!(document.shell.dock.rows[2].left, "${mume_char_status}");
    }

    #[test]
    fn parses_shell_appearance_keys_and_gmcp_packages() {
        let document = ConfigDocument::from_toml(
            r#"
                [gmcp]
                packages = ["Core 1", "Char 1", "Room.Chars 1"]

                [shell]
                banner = "B ${endpoint}"

                [shell.dock]
                blank_before = false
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
        assert!(!document.shell.dock.blank_before);
        assert_eq!(document.shell.dock.rows[0].fill, "-");
        assert_eq!(document.shell.dock.rows[0].left, "${prompt}");
        assert_eq!(document.shell.dock_order.slots().len(), 5);
        assert_eq!(document.shell.bindings.title, "${title}");
        assert_eq!(
            document.gmcp_packages,
            Some(vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room.Chars 1".to_owned()
            ])
        );
    }

    #[test]
    fn mume_profile_parses_with_packages_and_relative_scripts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .canonicalize()
            .unwrap();
        let document = ConfigDocument::from_file(root.join("mume/mume.toml")).unwrap();
        assert_eq!(document.gmcp_packages.as_ref().map(Vec::len), Some(6));
        assert_eq!(
            document.scripts,
            [
                root.join("mume/scripts/target.luau"),
                root.join("mume/scripts/room_chars.luau"),
                root.join("mume/scripts/shell_vars.luau"),
                root.join("mume/scripts/combat.luau"),
                root.join("mume/scripts/herbs.luau"),
                root.join("mume/scripts/xp_per_kill.luau"),
            ]
        );
        assert_eq!(
            document.shell.dock.rows[0].left,
            "\u{1b}[0m${prompt}\u{1b}[0m"
        );
        assert_eq!(
            document.shell.dock.rows[0].right,
            "${mume_char_critical} ${completion}"
        );
        assert_eq!(document.shell.dock.rows[2].left, "${mume_target_status}");
        assert_eq!(document.shell.dock.rows[2].right, "${mume_char_status}");
        assert_eq!(document.shell.dock.rows[2].base_style, "\u{1b}[2m");
        assert!(document.shell.dock.rows[3].left.is_empty());
        assert_eq!(document.shell.dock.rows[3].right, "${mume_room_chars}");
        assert_eq!(
            document.shell.notifications.when,
            halbarad_shell::NotificationWhen::Background
        );
    }

    #[test]
    fn make_supervisor_config_keeps_source_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("shell.toml");
        std::fs::write(
            &config_path,
            "endpoint = \"telnet://host:1\"\nscripts = [\"script.luau\"]\n",
        )
        .unwrap();

        let document = ConfigDocument::from_file(&config_path).unwrap();
        assert_eq!(document.endpoint.as_deref(), Some("telnet://host:1"));
        let supervisor_config = make_supervisor_config(&document);
        assert_eq!(
            supervisor_config.endpoint.as_deref(),
            Some("telnet://host:1")
        );
        assert_eq!(supervisor_config.script_root.as_deref(), Some(dir.path()));
        assert_eq!(
            supervisor_config.scripts,
            vec![dir.path().join("script.luau")]
        );
        assert_eq!(supervisor_config.config_path, Some(config_path));
    }

    #[test]
    fn missing_file_error_includes_path() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        let error = ConfigDocument::from_file(&missing).unwrap_err();
        assert!(format!("{error:#}").contains(&missing.display().to_string()));
    }

    #[test]
    fn missing_endpoint_and_bindings_are_empty() {
        let document = ConfigDocument::from_toml("[future]\nenabled = true").unwrap();
        assert_eq!(document.endpoint, None);
        assert_eq!(document.shell, ShellConfig::default());
        assert!(document.scripts.is_empty());
        assert_eq!(document.gmcp_packages, None);
    }
}
