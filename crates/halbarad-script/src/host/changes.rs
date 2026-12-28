use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use super::{ScriptHost, ScriptRecord};
use crate::ScriptAction;
use crate::outcome::ScriptChange;

struct PreparedScript {
    path: PathBuf,
    script_generation: u64,
    banner: Option<String>,
    actions: Vec<ScriptAction>,
    callback_actions: Vec<ScriptAction>,
}

#[derive(Debug)]
pub(crate) struct HostAppliedScript {
    pub(crate) path: PathBuf,
    pub(crate) actions: Vec<ScriptAction>,
    pub(crate) callback_actions: Vec<ScriptAction>,
    pub(crate) banner: Option<String>,
}

#[derive(Debug)]
pub(crate) struct HostScriptChangeOutcome {
    pub(crate) scripts: Vec<HostAppliedScript>,
    pub(crate) trailing_actions: Vec<ScriptAction>,
}

impl ScriptHost {
    /// Apply a batch of script additions, replacements, reloads, and removals.
    ///
    /// New sources are loaded into fresh generations before any old generation
    /// is removed. On failure, all freshly loaded generations are discarded and
    /// the old loaded set remains intact. Registrations and load order are
    /// transactional; Lua globals remain shared-VM state and are not rolled
    /// back, matching single-script reload semantics.
    ///
    /// Replacements re-register at the end of temporal registration order:
    /// untouched scripts keep their relative order and newly loaded paths
    /// append in change order.
    pub(crate) fn apply_script_changes(
        &mut self,
        changes: &[ScriptChange],
    ) -> anyhow::Result<HostScriptChangeOutcome> {
        let resolved = self.resolve_script_changes(changes, |new| {
            fs::canonicalize(new).with_context(|| format!("resolve script path {}", new.display()))
        })?;
        self.apply_resolved_script_changes(resolved, |path| {
            fs::read_to_string(path)
                .with_context(|| format!("read script {}", path.display()))
                .map(Cow::Owned)
        })
    }

    pub(crate) fn apply_prepared_script_changes(
        &mut self,
        changes: &[ScriptChange],
        sources: &BTreeMap<PathBuf, String>,
    ) -> anyhow::Result<HostScriptChangeOutcome> {
        let resolved = self.resolve_script_changes(changes, |new| {
            if sources.contains_key(new) {
                Ok(new.to_path_buf())
            } else {
                bail!("prepared script source missing: {}", new.display())
            }
        })?;
        self.apply_resolved_script_changes(resolved, |path| {
            sources
                .get(path)
                .map(|source| Cow::Borrowed(source.as_str()))
                .ok_or_else(|| {
                    anyhow::anyhow!("prepared script source missing: {}", path.display())
                })
        })
    }

    fn resolve_script_changes(
        &self,
        changes: &[ScriptChange],
        mut resolve_new: impl FnMut(&Path) -> anyhow::Result<PathBuf>,
    ) -> anyhow::Result<Vec<(Option<PathBuf>, Option<PathBuf>)>> {
        let mut resolved_changes = Vec::with_capacity(changes.len());
        let mut seen_old = HashSet::new();
        let mut old_paths = HashSet::new();
        for change in changes {
            if change.old_path.is_none() && change.new_path.is_none() {
                bail!("script change must include an old or new path");
            }
            if let Some(old) = &change.old_path {
                if !seen_old.insert(old.clone()) {
                    bail!("script changed more than once: {}", old.display());
                }
                if !self.loaded.contains_key(old) {
                    bail!("script not loaded: {}", old.display());
                }
                old_paths.insert(old.clone());
            }
        }
        let mut seen_new = HashSet::new();
        for change in changes {
            let new = match &change.new_path {
                Some(new) => {
                    let canonical = resolve_new(new)?;
                    if !seen_new.insert(canonical.clone()) {
                        bail!("script listed more than once: {}", canonical.display());
                    }
                    if self.loaded.contains_key(&canonical) && !old_paths.contains(&canonical) {
                        bail!("script already loaded: {}", canonical.display());
                    }
                    Some(canonical)
                }
                None => None,
            };
            resolved_changes.push((change.old_path.clone(), new));
        }
        Ok(resolved_changes)
    }

    fn apply_resolved_script_changes<'s>(
        &mut self,
        resolved_changes: Vec<(Option<PathBuf>, Option<PathBuf>)>,
        mut source_for: impl FnMut(&Path) -> anyhow::Result<Cow<'s, str>>,
    ) -> anyhow::Result<HostScriptChangeOutcome> {
        let old_paths = resolved_changes
            .iter()
            .filter_map(|(old, _)| old.clone())
            .collect::<HashSet<_>>();
        let initial_gmcp_dirty = self.state.borrow().gmcp_supports_dirty;
        let mut prepared = Vec::new();
        let prepare_result: anyhow::Result<()> = (|| {
            for (_, new) in &resolved_changes {
                let Some(path) = new else {
                    continue;
                };
                let source = source_for(path)?;
                let script_generation = self.allocate_generation();
                let capture = self.capture_callback_actions();
                let loaded = self.load_source_inner(path, &source, script_generation);
                drop(capture);
                let banner = loaded?;
                let actions = self.take_actions();
                let callback_actions = self.take_callback_actions();
                prepared.push(PreparedScript {
                    path: path.clone(),
                    script_generation,
                    banner,
                    actions,
                    callback_actions,
                });
            }
            Ok(())
        })();

        if let Err(error) = prepare_result {
            for script in &prepared {
                self.remove_script(script.script_generation);
            }
            self.state.borrow_mut().gmcp_supports_dirty = initial_gmcp_dirty;
            return Err(error);
        }

        let mut new_order = self
            .load_order
            .iter()
            .filter(|path| !old_paths.contains(*path))
            .cloned()
            .collect::<Vec<_>>();
        for (_, new) in &resolved_changes {
            if let Some(new) = new {
                new_order.push(new.clone());
            }
        }

        for (old, _) in &resolved_changes {
            if let Some(old) = old
                && let Some(record) = self.loaded.remove(old)
            {
                self.remove_script(record.script_generation);
            }
        }

        let mut applied = Vec::with_capacity(prepared.len());
        for script in prepared {
            self.loaded.insert(
                script.path.clone(),
                ScriptRecord {
                    script_generation: script.script_generation,
                    banner: script.banner.clone(),
                },
            );
            applied.push(HostAppliedScript {
                path: script.path,
                actions: script.actions,
                callback_actions: script.callback_actions,
                banner: script.banner,
            });
        }
        self.load_order = new_order;
        self.flush_gmcp_supports();
        let trailing_actions = self.take_actions();
        Ok(HostScriptChangeOutcome {
            scripts: applied,
            trailing_actions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outcome::ScriptChange;

    fn on_line(host: &mut ScriptHost, text: &str) -> Vec<ScriptAction> {
        host.on_line(text, false).0
    }

    #[test]
    fn script_change_replacement_re_registers_at_end() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.luau");
        let b = dir.path().join("b.luau");
        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("old-a") end)"#,
        )
        .unwrap();
        std::fs::write(&b, r#"trigger_literal("go", function() print("b") end)"#).unwrap();
        let a = a.canonicalize().unwrap();
        let b = b.canonicalize().unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.apply_script_changes(&[
            ScriptChange {
                old_path: None,
                new_path: Some(a.clone()),
            },
            ScriptChange {
                old_path: None,
                new_path: Some(b.clone()),
            },
        ])
        .unwrap();
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("b".to_owned()),
            ]
        );

        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("new-a") end)"#,
        )
        .unwrap();
        host.apply_script_changes(&[ScriptChange {
            old_path: Some(a.clone()),
            new_path: Some(a.clone()),
        }])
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
    fn script_change_batch_rolls_back_on_failure_and_preserves_order() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.luau");
        let b = dir.path().join("b.luau");
        let c = dir.path().join("c.luau");
        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("old-a") end)"#,
        )
        .unwrap();
        std::fs::write(
            &b,
            r#"trigger_literal("go", function() print("old-b") end)"#,
        )
        .unwrap();
        let a = a.canonicalize().unwrap();
        let b = b.canonicalize().unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.apply_script_changes(&[
            ScriptChange {
                old_path: None,
                new_path: Some(a.clone()),
            },
            ScriptChange {
                old_path: None,
                new_path: Some(b.clone()),
            },
        ])
        .unwrap();
        assert_eq!(host.loaded_paths_in_order(), [a.clone(), b.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("old-b".to_owned()),
            ]
        );

        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("new-a") end)"#,
        )
        .unwrap();
        std::fs::write(&b, "function (").unwrap();
        let error = host
            .apply_script_changes(&[
                ScriptChange {
                    old_path: Some(a.clone()),
                    new_path: Some(a.clone()),
                },
                ScriptChange {
                    old_path: Some(b.clone()),
                    new_path: Some(b.clone()),
                },
            ])
            .unwrap_err()
            .to_string();
        assert!(error.contains("load script"));
        assert_eq!(host.loaded_paths_in_order(), [a.clone(), b.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("old-b".to_owned()),
            ]
        );

        std::fs::write(
            &b,
            r#"trigger_literal("go", function() print("new-b") end)"#,
        )
        .unwrap();
        std::fs::write(
            &c,
            r#"trigger_literal("go", function() print("new-c") end)"#,
        )
        .unwrap();
        let c = c.canonicalize().unwrap();
        host.apply_script_changes(&[
            ScriptChange {
                old_path: Some(b.clone()),
                new_path: Some(b.clone()),
            },
            ScriptChange {
                old_path: Some(a.clone()),
                new_path: None,
            },
            ScriptChange {
                old_path: None,
                new_path: Some(c.clone()),
            },
        ])
        .unwrap();
        assert_eq!(host.loaded_paths_in_order(), [b.clone(), c.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("new-b".to_owned()),
                ScriptAction::Print("new-c".to_owned()),
            ]
        );
    }
}
