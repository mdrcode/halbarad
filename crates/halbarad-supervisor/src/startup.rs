use std::path::{Path, PathBuf};

use halbarad_engine::EngineAction;
use halbarad_script::{ScriptedEngine, lifecycle_notice};

pub(super) fn load_startup_scripts<E>(
    engine: &mut ScriptedEngine<E>,
    scripts: &[PathBuf],
    script_root: Option<&Path>,
) -> Vec<EngineAction> {
    let mut actions = Vec::new();
    for script in scripts {
        let identity = display_script_path(script, script_root);
        match engine.load_script(script) {
            Ok(outcome) if outcome.loaded => {
                actions.extend(outcome.actions);
                actions.push(lifecycle_notice(
                    "Loaded",
                    &identity,
                    outcome.banner.as_deref(),
                ));
            }
            Ok(_) => {}
            Err(error) => actions.push(EngineAction::Error(format!("script failed: {error}"))),
        }
    }
    actions
}

fn display_script_path(path: &Path, script_root: Option<&Path>) -> String {
    if let Some(root) = script_root
        && let Ok(relative) = path.strip_prefix(root)
    {
        return relative.display().to_string();
    }
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(&cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
}

#[cfg(test)]
mod tests {
    use halbarad_engine::TelnetEngine;

    use super::*;

    fn write_script(dir: &tempfile::TempDir, name: &str, source: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, source).unwrap();
        path
    }

    #[test]
    fn loads_scripts_in_order_with_actions_before_notices() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_script(
            &dir,
            "first.luau",
            r#"script_banner("first"); print("one")"#,
        );
        let second = write_script(&dir, "second.luau", r#"print("two")"#);
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let actions = load_startup_scripts(&mut engine, &[first, second], Some(dir.path()));

        assert_eq!(
            actions,
            [
                EngineAction::ScriptOutput("one".to_owned()),
                EngineAction::Notice("Loaded: first.luau [first]".to_owned()),
                EngineAction::ScriptOutput("two".to_owned()),
                EngineAction::Notice("Loaded: second.luau".to_owned()),
            ]
        );
        assert_eq!(engine.scripts().len(), 2);
    }

    #[test]
    fn duplicate_script_path_loads_once_without_second_notice() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_script(&dir, "once.luau", "marker = true");
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let actions =
            load_startup_scripts(&mut engine, &[script.clone(), script], Some(dir.path()));

        assert_eq!(
            actions,
            [EngineAction::Notice("Loaded: once.luau".to_owned())]
        );
        assert_eq!(engine.scripts().len(), 1);
    }

    #[test]
    fn missing_script_is_reported_and_later_scripts_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.luau");
        let script = write_script(&dir, "ok.luau", "marker = true");
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let actions =
            load_startup_scripts(&mut engine, &[missing.clone(), script], Some(dir.path()));

        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            EngineAction::Error(text)
                if text.starts_with("script failed:")
                    && text.contains(&missing.display().to_string())
        ));
        assert_eq!(
            actions[1],
            EngineAction::Notice("Loaded: ok.luau".to_owned())
        );
        assert_eq!(engine.scripts().len(), 1);
    }
}
