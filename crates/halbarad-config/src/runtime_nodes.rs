//! Top-level runtime configuration TOML nodes.

use std::path::Path;

use crate::config_node::{ConfigNode, string_field};
use crate::keymap::Keymap;
use crate::runtime::{DEFAULT_BANNER, DockConfig, ShellBindings};

pub(crate) struct BannerNode;

impl ConfigNode for BannerNode {
    type Value = String;

    fn key() -> &'static str {
        "banner"
    }

    fn default() -> Self::Value {
        DEFAULT_BANNER.to_owned()
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        Ok(string_field(value, "banner")?.to_owned())
    }
}

pub(crate) struct CompoundDelimiterNode;

impl ConfigNode for CompoundDelimiterNode {
    type Value = char;

    fn key() -> &'static str {
        "compound_delimiter"
    }

    fn default() -> Self::Value {
        ';'
    }

    fn parse(value: &toml::Value, _source_path: Option<&Path>) -> Result<Self::Value, String> {
        let delimiter = string_field(value, "compound_delimiter")?;
        let mut chars = delimiter.chars();
        match (chars.next(), chars.next()) {
            (Some(delimiter), None) => Ok(delimiter),
            _ => Err("compound_delimiter must be one character".to_owned()),
        }
    }
}

pub(crate) struct ShellBindingsNode;

impl ConfigNode for ShellBindingsNode {
    type Value = ShellBindings;

    fn key() -> &'static str {
        "shell_bindings"
    }

    fn default() -> Self::Value {
        ShellBindings::default()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let mut bindings = Self::default();
        Self::merge(value, &mut bindings, source_path)?;
        Ok(bindings)
    }

    fn merge(
        value: &toml::Value,
        target: &mut Self::Value,
        _source_path: Option<&Path>,
    ) -> Result<(), String> {
        let mut merged = target.clone();
        merged.merge_value(value)?;
        *target = merged;
        Ok(())
    }
}

pub(crate) struct DockNode;

impl ConfigNode for DockNode {
    type Value = DockConfig;

    fn key() -> &'static str {
        "dock"
    }

    fn default() -> Self::Value {
        DockConfig::default()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let mut dock = Self::default();
        Self::merge(value, &mut dock, source_path)?;
        Ok(dock)
    }

    fn merge(
        value: &toml::Value,
        target: &mut Self::Value,
        _source_path: Option<&Path>,
    ) -> Result<(), String> {
        let mut merged = target.clone();
        merged.merge_value(value)?;
        *target = merged;
        Ok(())
    }
}

pub(crate) struct KeymapNode;

impl ConfigNode for KeymapNode {
    type Value = Keymap;

    fn key() -> &'static str {
        "keymap"
    }

    fn default() -> Self::Value {
        Keymap::default()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let mut keymap = Self::default();
        Self::merge(value, &mut keymap, source_path)?;
        Ok(keymap)
    }

    fn merge(
        value: &toml::Value,
        target: &mut Self::Value,
        _source_path: Option<&Path>,
    ) -> Result<(), String> {
        let mut merged = target.clone();
        merged.merge_value(value)?;
        *target = merged;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> toml::Value {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn shell_bindings_merge_failure_leaves_target_unchanged() {
        let mut bindings = ShellBindings {
            title: "user".to_owned(),
        };
        let original = bindings.clone();
        let result = ShellBindingsNode::merge(&value("title = 1"), &mut bindings, None);
        assert_eq!(
            result,
            Err("shell_bindings.title must be a string".to_owned())
        );
        assert_eq!(bindings, original);
    }

    #[test]
    fn dock_merge_failure_leaves_target_unchanged() {
        let mut dock = DockConfig::default();
        dock.layout.rows[2].left = "user-left".to_owned();
        let original = dock.clone();
        let result = DockNode::merge(
            &value(
                r#"
                    [content1]
                    left = "package-left"

                    [content2]
                    fill = "界"
                "#,
            ),
            &mut dock,
            None,
        );
        assert_eq!(
            result,
            Err("dock.content2.fill must be empty or one single-cell character".to_owned())
        );
        assert_eq!(dock, original);
    }

    #[test]
    fn keymap_merge_failure_leaves_target_unchanged() {
        let mut keymap = Keymap::default();
        let original = keymap.clone();
        let result = KeymapNode::merge(
            &value(
                r#"
                    "ctrl-l" = "quit"
                    "ctrl-k" = "bogus"
                "#,
            ),
            &mut keymap,
            None,
        );
        assert_eq!(result, Err("unknown key action: bogus".to_owned()));
        assert_eq!(keymap, original);
    }
}
