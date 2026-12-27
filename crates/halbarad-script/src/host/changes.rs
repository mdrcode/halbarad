use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, bail};

use super::{ScriptHost, ScriptRecord};
use crate::ScriptAction;
use crate::outcome::{
    AppliedScript, ScriptChange, ScriptChangeOutcome, ScriptLoadOutcome, map_action,
};

struct PreparedScript {
    path: PathBuf,
    script_generation: u64,
    banner: Option<String>,
    actions: Vec<ScriptAction>,
    callback_actions: Vec<ScriptAction>,
}

impl ScriptHost {
    /// Apply a batch of script additions, replacements, reloads, and removals.
    ///
    /// New sources are loaded into fresh generations before any old generation
    /// is removed. On failure, all freshly loaded generations are discarded and
    /// the old loaded set remains intact. Registrations and load order are
    /// transactional; Lua globals remain shared-VM state and are not rolled
    /// back, matching single-script reload semantics.
    pub(crate) fn apply_script_changes(
        &mut self,
        changes: &[ScriptChange],
    ) -> anyhow::Result<ScriptChangeOutcome> {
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
                    let canonical = fs::canonicalize(new)
                        .with_context(|| format!("resolve script path {}", new.display()))?;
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

        let initial_gmcp_dirty = self.state.borrow().gmcp_supports_dirty;
        let mut prepared = Vec::new();
        let prepare_result: anyhow::Result<()> = (|| {
            for (_, new) in &resolved_changes {
                let Some(path) = new else {
                    continue;
                };
                let source = fs::read_to_string(path)
                    .with_context(|| format!("read script {}", path.display()))?;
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

        let replacements = resolved_changes
            .iter()
            .filter_map(|(old, new)| old.as_ref().map(|old| (old.clone(), new.clone())))
            .collect::<HashMap<_, _>>();
        let mut mapped_old = HashSet::new();
        let mut new_order = Vec::with_capacity(self.load_order.len() + prepared.len());
        for path in &self.load_order {
            if let Some(new) = replacements.get(path) {
                mapped_old.insert(path.clone());
                if let Some(new) = new {
                    new_order.push(new.clone());
                }
            } else {
                new_order.push(path.clone());
            }
        }
        for (old, new) in &resolved_changes {
            if let (Some(old), Some(new)) = (old, new)
                && !mapped_old.contains(old)
            {
                new_order.push(new.clone());
            }
        }
        for (old, new) in &resolved_changes {
            if old.is_none()
                && let Some(new) = new
            {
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
            applied.push(AppliedScript {
                path: script.path,
                outcome: ScriptLoadOutcome {
                    loaded: true,
                    actions: script.actions.into_iter().map(map_action).collect(),
                    callback_actions: script
                        .callback_actions
                        .into_iter()
                        .map(map_action)
                        .collect(),
                    banner: script.banner,
                },
            });
        }
        self.load_order = new_order;
        self.flush_gmcp_supports();
        let trailing_actions = self.take_actions().into_iter().map(map_action).collect();
        Ok(ScriptChangeOutcome {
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
