use std::path::PathBuf;

use halbarad_config::RuntimeConfig;
use halbarad_engine::EngineAction;
use halbarad_script::{PackageOperation, ScriptedEngine, lifecycle_notice};

pub(super) fn load_startup_scripts<E>(
    engine: &mut ScriptedEngine<E>,
    scripts: &[PathBuf],
) -> Vec<EngineAction> {
    let mut actions = Vec::new();
    for script in scripts {
        let identity = script.display().to_string();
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

pub(super) async fn load_startup_packages<E>(
    engine: &mut ScriptedEngine<E>,
    aliases: &[String],
    runtime_config: &mut RuntimeConfig,
) -> Vec<EngineAction> {
    let mut actions = Vec::new();
    for alias in aliases {
        let prepared = engine
            .package_preparation_input(PackageOperation::Load(alias.clone()))
            .prepare()
            .await;
        actions.extend(engine.apply_package_preparation(prepared, runtime_config));
    }
    actions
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

        let actions = load_startup_scripts(&mut engine, &[first.clone(), second.clone()]);

        assert_eq!(
            actions,
            [
                EngineAction::ScriptOutput("one".to_owned()),
                EngineAction::Notice(format!("Loaded: {} [first]", first.display())),
                EngineAction::ScriptOutput("two".to_owned()),
                EngineAction::Notice(format!("Loaded: {}", second.display())),
            ]
        );
        assert_eq!(engine.scripts().len(), 2);
    }

    #[test]
    fn duplicate_script_path_loads_once_without_second_notice() {
        let dir = tempfile::tempdir().unwrap();
        let script = write_script(&dir, "once.luau", "marker = true");
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let actions = load_startup_scripts(&mut engine, &[script.clone(), script.clone()]);

        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Loaded: {}",
                script.display()
            ))]
        );
        assert_eq!(engine.scripts().len(), 1);
    }

    #[test]
    fn missing_script_is_reported_and_later_scripts_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.luau");
        let script = write_script(&dir, "ok.luau", "marker = true");
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let actions = load_startup_scripts(&mut engine, &[missing.clone(), script.clone()]);

        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            EngineAction::Error(text)
                if text.starts_with("script failed:")
                    && text.contains(&missing.display().to_string())
        ));
        assert_eq!(
            actions[1],
            EngineAction::Notice(format!("Loaded: {}", script.display()))
        );
        assert_eq!(engine.scripts().len(), 1);
    }
}
