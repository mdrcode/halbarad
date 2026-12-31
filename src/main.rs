use std::path::{Path, PathBuf};

use anyhow::Context;
use halbarad_config::{HalbaradDirectories, RuntimeConfig, UserConfig};
use halbarad_diagnostics::{Diagnostics, DiagnosticsOptions};
use halbarad_play_logs::PlayLogsOptions;
use halbarad_shell::{Notice, TerminalShell};
use halbarad_supervisor::{StartupTarget, Supervisor, SupervisorOptions};
use halbarad_user_state::UserStateOptions;

mod diagnostics;
mod render_log;
mod telemetry;

#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    Diagnostics(Vec<String>),
    RenderLog(Vec<String>),
    Run(Option<String>),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let invocation = parse_args(std::env::args().skip(1))?;
    let directories = HalbaradDirectories::from_env();
    if let Invocation::RenderLog(args) = &invocation {
        return render_log::run(args, || resolve_play_logs_dir(&directories));
    }
    telemetry::install_panic_hook();
    let home_directory = directories.home_dir().map(Path::to_path_buf);
    let config_path = directories.config_path();
    let mut startup_notices = Vec::new();
    let (user_config, runtime_config) = load_config(config_path.as_deref(), &mut startup_notices)?;
    let diagnostics_options =
        DiagnosticsOptions::from_config(&user_config.diagnostics, &directories);
    let (_telemetry, telemetry_warning) =
        match telemetry::init(diagnostics_options.log_path.as_deref()) {
            Ok(guard) => (guard, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };

    match invocation {
        Invocation::Diagnostics(args) => {
            if let Some(warning) = telemetry_warning {
                eprintln!("halbarad: telemetry disabled: {warning}");
            }
            let default_database_url = diagnostics_options.storage.read_write_url();
            diagnostics::run::run(&args, default_database_url.as_deref()).await?
        }
        Invocation::RenderLog(_) => unreachable!("render-log handled before startup"),
        Invocation::Run(endpoint) => {
            let play_logs = user_config.play_logs_dir(&directories).map(|directory| {
                PlayLogsOptions::new(
                    directory,
                    std::time::Duration::from_secs(user_config.play_logs.flush_interval_seconds),
                )
            });
            run(
                endpoint,
                user_config,
                runtime_config,
                startup_notices,
                diagnostics_options,
                telemetry_warning,
                home_directory,
                play_logs,
            )
            .await?
        }
    }
    Ok(())
}

fn resolve_play_logs_dir(directories: &HalbaradDirectories) -> anyhow::Result<PathBuf> {
    let config_path = directories.config_path();
    let mut startup_notices = Vec::new();
    let (user_config, _) = load_config(config_path.as_deref(), &mut startup_notices)?;
    user_config.play_logs_dir(directories).context(
        "play logs are disabled or no play logs directory is available; specify a log path",
    )
}

fn parse_args(args: impl IntoIterator<Item = String>) -> anyhow::Result<Invocation> {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == "diagnostics") {
        args.next();
        return Ok(Invocation::Diagnostics(args.collect()));
    }
    if args.peek().is_some_and(|arg| arg == "render-log") {
        args.next();
        return Ok(Invocation::RenderLog(args.collect()));
    }

    let mut endpoint = None;
    for arg in args {
        if endpoint.is_none() {
            endpoint = Some(arg);
        } else {
            anyhow::bail!("unexpected argument: {arg}");
        }
    }
    Ok(Invocation::Run(endpoint))
}

async fn run(
    endpoint: Option<String>,
    user_config: UserConfig,
    mut runtime_config: RuntimeConfig,
    mut startup_notices: Vec<Notice>,
    diagnostics_options: DiagnosticsOptions,
    telemetry_warning: Option<String>,
    home_directory: Option<PathBuf>,
    play_logs: Option<PlayLogsOptions>,
) -> anyhow::Result<()> {
    if let Some(warning) = telemetry_warning {
        startup_notices.push(Notice::warning(format!("telemetry disabled: {warning}")));
    }

    let package_home = home_directory.clone();
    let user_state = home_directory.map(|directory| UserStateOptions::from_directory(directory));
    let target = endpoint.map(|input| StartupTarget::resolve(input, &user_config));

    let diagnostics = match Diagnostics::start(diagnostics_options) {
        Ok(diagnostics) => Some(diagnostics),
        Err(error) => {
            tracing::error!(error = %error, "diagnostics failed to start");
            None
        }
    };
    let journal = diagnostics.as_ref().and_then(Diagnostics::protocol_journal);

    let result = async {
        let supervisor = Supervisor::builder(
            &user_config,
            &mut runtime_config,
            SupervisorOptions {
                target,
                package_home,
                user_state,
            },
        )
        .with_journal(journal)
        .with_startup_notices(startup_notices)
        .with_play_logs(play_logs)
        .build()
        .await?;
        supervisor.run::<TerminalShell>().await
    }
    .await;

    if let Err(error) = &result {
        tracing::error!(error = %format!("{error:#}"), "application run failed");
    }
    if let Some(diagnostics) = diagnostics {
        diagnostics.shutdown().await;
    }
    result
}

fn parse_config(
    text: &str,
    source_path: Option<&Path>,
) -> Result<(UserConfig, RuntimeConfig), String> {
    let table: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    let user_config = UserConfig::from_toml(&table, source_path)?;
    let runtime_config = RuntimeConfig::from_toml(&table, source_path)?;
    Ok((user_config, runtime_config))
}

fn load_config(
    path: Option<&Path>,
    notices: &mut Vec<Notice>,
) -> anyhow::Result<(UserConfig, RuntimeConfig)> {
    let Some(path) = path else {
        notices.push(Notice::info("No config found, using defaults..."));
        return Ok((UserConfig::default(), RuntimeConfig::default()));
    };
    let exists = match path.try_exists() {
        Ok(exists) => exists,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            false
        }
        Err(error) => {
            return Err(error).with_context(|| format!("inspect config {}", path.display()));
        }
    };
    if !exists {
        notices.push(Notice::info("No config found, using defaults..."));
        return Ok((UserConfig::default(), RuntimeConfig::default()));
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("load config {}", path.display()))?;
    let (user_config, runtime_config) = parse_config(&text, Some(path))
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("load config {}", path.display()))?;
    notices.push(Notice::info(format!("Loaded: {}", path.display())));
    Ok((user_config, runtime_config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&str]) -> anyhow::Result<Invocation> {
        parse_args(values.iter().map(|value| (*value).to_owned()))
    }

    #[test]
    fn parses_endpoint() {
        assert_eq!(
            parse(&["host:1"]).unwrap(),
            Invocation::Run(Some("host:1".to_owned()))
        );
        assert_eq!(parse(&[]).unwrap(), Invocation::Run(None));
        assert!(parse(&["a:1", "b:2"]).is_err());
        assert_eq!(
            parse(&["--config", "shell.toml"]).unwrap_err().to_string(),
            "unexpected argument: shell.toml"
        );
    }

    #[test]
    fn resolves_preset_names_and_raw_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            r#"
                [preset.mume]
                endpoint = "mume.org:4242"
                packages = ["mume", "extras"]
            "#,
        )
        .unwrap();
        let mut notices = Vec::new();
        let (user_config, _) = load_config(Some(&path), &mut notices).unwrap();

        assert_eq!(
            StartupTarget::resolve("mume".to_owned(), &user_config),
            StartupTarget::Preset(halbarad_config::MudPreset {
                name: "mume".to_owned(),
                endpoint: "mume.org:4242".to_owned(),
                packages: vec!["mume".to_owned(), "extras".to_owned()],
            })
        );
        assert_eq!(
            StartupTarget::resolve("host:1".to_owned(), &user_config),
            StartupTarget::Endpoint("host:1".to_owned())
        );
    }

    #[test]
    fn parses_diagnostics_arguments() {
        assert_eq!(
            parse(&["diagnostics", "list", "10"]).unwrap(),
            Invocation::Diagnostics(vec!["list".to_owned(), "10".to_owned()])
        );
    }

    #[test]
    fn parses_render_log_arguments() {
        assert_eq!(
            parse(&["render-log", "html", "play.mud.jsonl"]).unwrap(),
            Invocation::RenderLog(vec!["html".to_owned(), "play.mud.jsonl".to_owned()])
        );
    }

    #[test]
    fn missing_config_uses_defaults_with_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut notices = Vec::new();
        let (user_config, runtime_config) = load_config(Some(&path), &mut notices).unwrap();
        assert_eq!(user_config, UserConfig::default());
        assert_eq!(runtime_config, RuntimeConfig::default());
        assert_eq!(
            notices,
            [Notice::info("No config found, using defaults...")]
        );
    }

    #[test]
    fn valid_config_loads_with_notices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "bogus = 1\nbogus_key = true\n").unwrap();
        let mut notices = Vec::new();
        let (user_config, runtime_config) = load_config(Some(&path), &mut notices).unwrap();
        assert!(user_config.scripts.is_empty());
        assert_eq!(runtime_config, RuntimeConfig::default());
        assert_eq!(
            notices,
            [Notice::info(format!("Loaded: {}", path.display()))]
        );
    }

    #[test]
    fn invalid_config_is_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "scripts = 1\n").unwrap();
        let mut notices = Vec::new();
        let error = load_config(Some(&path), &mut notices).unwrap_err();
        assert!(format!("{error:#}").contains(&path.display().to_string()));
        assert!(notices.is_empty());
    }
}
