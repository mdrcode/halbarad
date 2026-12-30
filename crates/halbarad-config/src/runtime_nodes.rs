//! Top-level runtime configuration TOML nodes and typed runtime overrides.

use std::path::Path;

use halbarad_text::display_width;
use halbarad_tui::{ContentRow, DockOrder, DockSlot};

use crate::config_node::{ConfigNode, ConfigNodeOverrides, bool_field, string_array, string_field};
use crate::keymap::{Keymap, KeymapOverrides};
use crate::runtime::{DEFAULT_BANNER, DockConfig, InputRow, ShellBindings};

/// Typed partial runtime configuration: only fields explicitly present in a
/// TOML document are populated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeOverrides {
    pub(crate) shell_bindings: Option<ShellBindingsOverrides>,
    pub(crate) dock: Option<DockOverrides>,
    pub(crate) compound_delimiter: Option<char>,
    pub(crate) banner: Option<String>,
    pub(crate) keymap: Option<KeymapOverrides>,
}

impl RuntimeOverrides {
    /// Parse recognized runtime nodes from a TOML document.
    pub fn from_toml(table: &toml::Table, source_path: Option<&Path>) -> Result<Self, String> {
        Ok(Self {
            shell_bindings: ShellBindingsNode::read_overrides(table, source_path)?,
            dock: DockNode::read_overrides(table, source_path)?,
            compound_delimiter: CompoundDelimiterNode::read_overrides(table, source_path)?,
            banner: BannerNode::read_overrides(table, source_path)?,
            keymap: KeymapNode::read_overrides(table, source_path)?,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShellBindingsOverrides {
    pub(crate) title: Option<String>,
}

impl ShellBindingsOverrides {
    fn parse(value: &toml::Value) -> Result<Self, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "shell_bindings must be a table".to_owned())?;
        let title = table
            .get("title")
            .map(|value| string_field(value, "shell_bindings.title").map(str::to_owned))
            .transpose()?;
        Ok(Self { title })
    }

    fn apply(&self, target: &mut ShellBindings) {
        if let Some(title) = &self.title {
            target.title = title.clone();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputRowOverrides {
    pub(crate) leader: Option<String>,
    pub(crate) secret_leader: Option<String>,
    pub(crate) busy_leader: Option<Vec<String>>,
}

impl InputRowOverrides {
    fn parse(value: &toml::Value) -> Result<Self, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "dock.input must be a table".to_owned())?;
        let leader = table
            .get("leader")
            .map(|value| string_field(value, "dock.input.leader").map(str::to_owned))
            .transpose()?;
        let secret_leader = table
            .get("secret_leader")
            .map(|value| string_field(value, "dock.input.secret_leader").map(str::to_owned))
            .transpose()?;
        let busy_leader = table
            .get("busy_leader")
            .map(|value| string_array(value, "dock.input.busy_leader"))
            .transpose()?;
        Ok(Self {
            leader,
            secret_leader,
            busy_leader,
        })
    }

    fn apply(&self, target: &mut InputRow) {
        if let Some(leader) = &self.leader {
            target.leader = leader.clone();
        }
        if let Some(secret_leader) = &self.secret_leader {
            target.secret_leader = secret_leader.clone();
        }
        if let Some(busy_leader) = &self.busy_leader {
            target.busy_leader = busy_leader.clone();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContentRowOverrides {
    pub(crate) fill: Option<String>,
    pub(crate) base_style: Option<String>,
    pub(crate) left: Option<String>,
    pub(crate) center: Option<String>,
    pub(crate) right: Option<String>,
    pub(crate) hide_if_empty: Option<bool>,
}

impl ContentRowOverrides {
    fn parse(value: &toml::Value, name: &str) -> Result<Self, String> {
        let table = value
            .as_table()
            .ok_or_else(|| format!("{name} must be a table"))?;
        let fill = table
            .get("fill")
            .map(|value| {
                let fill = string_field(value, &format!("{name}.fill"))?;
                if !fill.is_empty() {
                    let mut chars = fill.chars();
                    let character = chars.next().expect("non-empty fill");
                    if chars.next().is_some() || display_width(&character.to_string()) != 1 {
                        return Err(format!(
                            "{name}.fill must be empty or one single-cell character"
                        ));
                    }
                }
                Ok(fill.to_owned())
            })
            .transpose()?;
        let base_style = table
            .get("base_style")
            .map(|value| string_field(value, &format!("{name}.base_style")).map(str::to_owned))
            .transpose()?;
        let left = table
            .get("left")
            .map(|value| string_field(value, &format!("{name}.left")).map(str::to_owned))
            .transpose()?;
        let center = table
            .get("center")
            .map(|value| string_field(value, &format!("{name}.center")).map(str::to_owned))
            .transpose()?;
        let right = table
            .get("right")
            .map(|value| string_field(value, &format!("{name}.right")).map(str::to_owned))
            .transpose()?;
        let hide_if_empty = table
            .get("hide_if_empty")
            .map(|value| bool_field(value, &format!("{name}.hide_if_empty")))
            .transpose()?;
        Ok(Self {
            fill,
            base_style,
            left,
            center,
            right,
            hide_if_empty,
        })
    }

    fn apply(&self, target: &mut ContentRow) {
        if let Some(fill) = &self.fill {
            target.fill = fill.clone();
        }
        if let Some(base_style) = &self.base_style {
            target.base_style = base_style.clone();
        }
        if let Some(left) = &self.left {
            target.left = left.clone();
        }
        if let Some(center) = &self.center {
            target.center = center.clone();
        }
        if let Some(right) = &self.right {
            target.right = right.clone();
        }
        if let Some(hide_if_empty) = self.hide_if_empty {
            target.hide_if_empty = hide_if_empty;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DockOverrides {
    pub(crate) order: Option<DockOrder>,
    pub(crate) content1: Option<ContentRowOverrides>,
    pub(crate) content2: Option<ContentRowOverrides>,
    pub(crate) content3: Option<ContentRowOverrides>,
    pub(crate) content4: Option<ContentRowOverrides>,
    pub(crate) input: Option<InputRowOverrides>,
}

impl DockOverrides {
    fn parse(value: &toml::Value) -> Result<Self, String> {
        let table = value
            .as_table()
            .ok_or_else(|| "dock must be a table".to_owned())?;
        let order = table.get("order").map(dock_order).transpose()?;
        let content1 = table
            .get("content1")
            .map(|value| ContentRowOverrides::parse(value, "dock.content1"))
            .transpose()?;
        let content2 = table
            .get("content2")
            .map(|value| ContentRowOverrides::parse(value, "dock.content2"))
            .transpose()?;
        let content3 = table
            .get("content3")
            .map(|value| ContentRowOverrides::parse(value, "dock.content3"))
            .transpose()?;
        let content4 = table
            .get("content4")
            .map(|value| ContentRowOverrides::parse(value, "dock.content4"))
            .transpose()?;
        let input = table
            .get("input")
            .map(InputRowOverrides::parse)
            .transpose()?;
        Ok(Self {
            order,
            content1,
            content2,
            content3,
            content4,
            input,
        })
    }

    fn apply(&self, target: &mut DockConfig) {
        if let Some(order) = &self.order {
            target.order = order.clone();
        }
        if let Some(content) = &self.content1 {
            content.apply(&mut target.layout.rows[0]);
        }
        if let Some(content) = &self.content2 {
            content.apply(&mut target.layout.rows[1]);
        }
        if let Some(content) = &self.content3 {
            content.apply(&mut target.layout.rows[2]);
        }
        if let Some(content) = &self.content4 {
            content.apply(&mut target.layout.rows[3]);
        }
        if let Some(input) = &self.input {
            input.apply(&mut target.input);
        }
    }
}

fn dock_order(value: &toml::Value) -> Result<DockOrder, String> {
    let slots = string_array(value, "dock.order")?
        .into_iter()
        .map(|name| match name.to_ascii_lowercase().as_str() {
            "content1" => Ok(DockSlot::Content1),
            "input" => Ok(DockSlot::Input),
            "content2" => Ok(DockSlot::Content2),
            "content3" => Ok(DockSlot::Content3),
            "content4" => Ok(DockSlot::Content4),
            other => Err(format!("unknown dock slot: {other}")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    DockOrder::new(slots).map_err(|error| error.to_string())
}

pub(crate) struct BannerNode;

impl ConfigNode for BannerNode {
    type Value = String;

    fn key() -> &'static str {
        "banner"
    }

    fn default() -> Self::Value {
        DEFAULT_BANNER.to_owned()
    }

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        Self::parse_full(value, source_path)
    }
}

impl ConfigNodeOverrides for BannerNode {
    type Overrides = String;

    fn parse_overrides(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String> {
        Ok(string_field(value, "banner")?.to_owned())
    }

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides) {
        *target = overrides.clone();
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

    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        Self::parse_full(value, source_path)
    }
}

impl ConfigNodeOverrides for CompoundDelimiterNode {
    type Overrides = char;

    fn parse_overrides(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String> {
        let delimiter = string_field(value, "compound_delimiter")?;
        let mut chars = delimiter.chars();
        match (chars.next(), chars.next()) {
            (Some(delimiter), None) => Ok(delimiter),
            _ => Err("compound_delimiter must be one character".to_owned()),
        }
    }

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides) {
        *target = *overrides;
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
        Self::parse_full(value, source_path)
    }
}

impl ConfigNodeOverrides for ShellBindingsNode {
    type Overrides = ShellBindingsOverrides;

    fn parse_overrides(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String> {
        ShellBindingsOverrides::parse(value)
    }

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides) {
        overrides.apply(target);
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
        Self::parse_full(value, source_path)
    }
}

impl ConfigNodeOverrides for DockNode {
    type Overrides = DockOverrides;

    fn parse_overrides(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String> {
        DockOverrides::parse(value)
    }

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides) {
        overrides.apply(target);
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
        Self::parse_full(value, source_path)
    }
}

impl ConfigNodeOverrides for KeymapNode {
    type Overrides = KeymapOverrides;

    fn parse_overrides(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String> {
        KeymapOverrides::parse(value)
    }

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides) {
        overrides.apply(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn overrides_record_only_specified_fields() {
        let overrides = RuntimeOverrides::from_toml(
            &table(
                r#"
                    scripts = ["ignored.luau"]
                    lines_transcript_memory = 5
                    unknown = true
                    banner = "Banner"

                    [dock.content3]
                    left = "package-left"
                "#,
            ),
            None,
        )
        .unwrap();
        assert_eq!(overrides.banner.as_deref(), Some("Banner"));
        assert!(overrides.shell_bindings.is_none());
        assert!(overrides.compound_delimiter.is_none());
        assert!(overrides.keymap.is_none());
        let dock = overrides.dock.as_ref().unwrap();
        let content3 = dock.content3.as_ref().unwrap();
        assert_eq!(content3.left.as_deref(), Some("package-left"));
        assert!(content3.right.is_none());
        assert!(dock.content1.is_none());
        assert!(dock.order.is_none());
        assert!(dock.input.is_none());
    }

    #[test]
    fn invalid_late_node_rejects_whole_override_set() {
        let error = RuntimeOverrides::from_toml(
            &table(
                r#"
                    banner = "package"

                    [dock.content1]
                    left = "package-left"

                    [dock.content2]
                    fill = "界"
                "#,
            ),
            None,
        )
        .unwrap_err();
        assert_eq!(
            error,
            "dock.content2.fill must be empty or one single-cell character"
        );
    }
}
