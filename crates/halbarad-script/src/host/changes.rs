use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::bail;

use super::{ScriptHost, ScriptRecord};
use crate::ScriptAction;
use crate::outcome::{ScriptChange, ScriptOwner};

#[derive(Debug)]
pub(crate) struct HostAppliedScript {
    pub(crate) path: PathBuf,
    pub(crate) actions: Vec<ScriptAction>,
    pub(crate) banner: Option<String>,
}

#[derive(Debug)]
pub(crate) struct HostScriptChangeOutcome {
    pub(crate) scripts: Vec<HostAppliedScript>,
    pub(crate) trailing_actions: Vec<ScriptAction>,
}

impl ScriptHost {
    /// Apply script-set changes sequentially in order.
    ///
    /// Each change completes before the next begins. A later failure stops the
    /// remaining changes while earlier changes remain in place.
    pub(crate) fn apply_prepared_script_changes(
        &mut self,
        changes: &[ScriptChange],
        sources: &BTreeMap<PathBuf, String>,
    ) -> anyhow::Result<HostScriptChangeOutcome> {
        let mut applied = Vec::new();
        for change in changes {
            let banner = match (&change.old_path, &change.new_path) {
                (None, Some(new_path)) => {
                    self.apply_script_load(new_path, sources, change.owner.clone())?
                }
                (Some(old_path), Some(new_path)) if old_path == new_path => {
                    self.apply_script_reload(new_path, sources, change.owner.clone())?
                }
                (Some(old_path), Some(new_path)) => {
                    self.apply_script_replace(old_path, new_path, sources, change.owner.clone())?
                }
                (Some(old_path), None) => {
                    self.apply_script_remove(old_path)?;
                    continue;
                }
                (None, None) => bail!("script change must include an old or new path"),
            };
            let actions = self.take_actions();
            if let Some(new_path) = &change.new_path {
                applied.push(HostAppliedScript {
                    path: new_path.clone(),
                    actions,
                    banner,
                });
            }
        }
        self.flush_gmcp_supports();
        let trailing_actions = self.take_actions();
        Ok(HostScriptChangeOutcome {
            scripts: applied,
            trailing_actions,
        })
    }

    fn apply_script_load(
        &mut self,
        new_path: &Path,
        sources: &BTreeMap<PathBuf, String>,
        owner: Option<ScriptOwner>,
    ) -> anyhow::Result<Option<String>> {
        self.ensure_not_loaded(new_path)?;
        let source = prepared_source(new_path, sources)?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(new_path, source, script_generation)?;
        self.load_order.push(new_path.to_path_buf());
        self.loaded.insert(
            new_path.to_path_buf(),
            ScriptRecord {
                script_generation,
                banner: banner.clone(),
                owner,
            },
        );
        Ok(banner)
    }

    fn apply_script_reload(
        &mut self,
        path: &Path,
        sources: &BTreeMap<PathBuf, String>,
        owner: Option<ScriptOwner>,
    ) -> anyhow::Result<Option<String>> {
        let old = self
            .loaded
            .get(path)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("script not loaded: {}", path.display()))?;
        let owner = owner.or(old.owner);
        let source = prepared_source(path, sources)?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(path, source, script_generation)?;
        self.remove_script(old.script_generation);
        self.load_order.retain(|loaded| loaded != path);
        self.load_order.push(path.to_path_buf());
        self.loaded.insert(
            path.to_path_buf(),
            ScriptRecord {
                script_generation,
                banner: banner.clone(),
                owner,
            },
        );
        Ok(banner)
    }

    fn apply_script_replace(
        &mut self,
        old_path: &Path,
        new_path: &Path,
        sources: &BTreeMap<PathBuf, String>,
        owner: Option<ScriptOwner>,
    ) -> anyhow::Result<Option<String>> {
        let old = self
            .loaded
            .get(old_path)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("script not loaded: {}", old_path.display()))?;
        let owner = owner.or(old.owner);
        self.ensure_not_loaded(new_path)?;
        let source = prepared_source(new_path, sources)?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(new_path, source, script_generation)?;
        self.remove_script(old.script_generation);
        self.loaded.remove(old_path);
        self.load_order.retain(|loaded| loaded != old_path);
        self.load_order.push(new_path.to_path_buf());
        self.loaded.insert(
            new_path.to_path_buf(),
            ScriptRecord {
                script_generation,
                banner: banner.clone(),
                owner,
            },
        );
        Ok(banner)
    }

    fn apply_script_remove(&mut self, old_path: &Path) -> anyhow::Result<()> {
        let record = self
            .loaded
            .remove(old_path)
            .ok_or_else(|| anyhow::anyhow!("script not loaded: {}", old_path.display()))?;
        self.remove_script(record.script_generation);
        self.load_order.retain(|loaded| loaded != old_path);
        Ok(())
    }
}

fn prepared_source<'a>(
    path: &Path,
    sources: &'a BTreeMap<PathBuf, String>,
) -> anyhow::Result<&'a str> {
    sources
        .get(path)
        .map(String::as_str)
        .ok_or_else(|| anyhow::anyhow!("prepared script source missing: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on_line(host: &mut ScriptHost, text: &str) -> Vec<ScriptAction> {
        host.on_line(text, false).0
    }

    #[test]
    fn script_change_replacement_re_registers_at_end() {
        let a = PathBuf::from("a.luau");
        let b = PathBuf::from("b.luau");
        let mut host = ScriptHost::new(0).unwrap();
        host.load_prepared(
            a.clone(),
            r#"trigger_literal("go", function() print("old-a") end)"#.to_owned(),
        )
        .unwrap();
        host.load_prepared(
            b.clone(),
            r#"trigger_literal("go", function() print("b") end)"#.to_owned(),
        )
        .unwrap();
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("b".to_owned()),
            ]
        );

        let sources = BTreeMap::from([(
            a.clone(),
            r#"trigger_literal("go", function() print("new-a") end)"#.to_owned(),
        )]);
        host.apply_prepared_script_changes(
            &[ScriptChange {
                old_path: Some(a.clone()),
                new_path: Some(a.clone()),
                owner: None,
            }],
            &sources,
        )
        .unwrap();

        assert_eq!(host.loaded_paths_in_order(), [b, a]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("b".to_owned()),
                ScriptAction::Print("new-a".to_owned()),
            ]
        );
    }

    #[test]
    fn script_change_failure_stops_after_partial_apply() {
        let a = PathBuf::from("a.luau");
        let b = PathBuf::from("b.luau");
        let mut host = ScriptHost::new(0).unwrap();
        host.load_prepared(
            a.clone(),
            r#"trigger_literal("go", function() print("old-a") end)"#.to_owned(),
        )
        .unwrap();
        host.load_prepared(
            b.clone(),
            r#"trigger_literal("go", function() print("old-b") end)"#.to_owned(),
        )
        .unwrap();

        let sources = BTreeMap::from([
            (
                a.clone(),
                r#"trigger_literal("go", function() print("new-a") end)"#.to_owned(),
            ),
            (b.clone(), "function (".to_owned()),
        ]);
        assert!(
            host.apply_prepared_script_changes(
                &[
                    ScriptChange {
                        old_path: Some(a.clone()),
                        new_path: Some(a.clone()),
                        owner: None,
                    },
                    ScriptChange {
                        old_path: Some(b.clone()),
                        new_path: Some(b.clone()),
                        owner: None,
                    },
                ],
                &sources,
            )
            .is_err()
        );

        assert_eq!(host.loaded_paths_in_order(), [b, a]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-b".to_owned()),
                ScriptAction::Print("new-a".to_owned()),
            ]
        );
    }
}
