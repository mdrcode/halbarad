//! Parsed application config document.

use std::path::{Path, PathBuf};

use halbarad_shell::ShellBindings;

/// Parsed config document. Unknown sections and keys are ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigDocument {
    pub endpoint: Option<String>,
    pub bindings: ShellBindings,
    pub scripts: Vec<PathBuf>,
}

impl ConfigDocument {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        let mut document = Self::from_toml(&text)?;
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
        Ok(Self {
            endpoint,
            bindings: ShellBindings::from_value(&value)?,
            scripts,
        })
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
                status_left = "${char_status}"
            "#,
        )
        .unwrap();
        assert_eq!(document.endpoint.as_deref(), Some("localhost:4242"));
        assert_eq!(document.scripts, [PathBuf::from("scripts/shell_vars.luau")]);
        assert_eq!(document.bindings.title, "${title}");
        assert_eq!(document.bindings.status_left, "${char_status}");
    }

    #[test]
    fn missing_endpoint_and_bindings_are_empty() {
        let document = ConfigDocument::from_toml("[future]\nenabled = true").unwrap();
        assert_eq!(document.endpoint, None);
        assert_eq!(document.bindings, ShellBindings::default());
        assert!(document.scripts.is_empty());
    }
}
