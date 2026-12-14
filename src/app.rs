//! Application supervisor: owns the transport, engine, and shell lifecycle.

use std::convert::Infallible;
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use halbarad::config::ConfigDocument;
use halbarad::demo::InMemoryConnection;
use halbarad::{
    Command, CommandOwner, ConnectionEvent, EngineEvent, MudConnection, MudEngine,
    PromptEchoPolicy, ProtocolEmitter, ScriptedEngine, SessionEngine, ShellAction, ShellConfig,
    ShellInput, StatusEvent, TelnetConnection, TerminalShell,
};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use crate::help;
use crate::latency::LatencyProbe;

enum AppConnection {
    InMemory(InMemoryConnection),
    Telnet(Box<TelnetConnection>),
    Disconnected,
}

struct SupervisorConfig {
    shell: ShellConfig,
    scripts: Vec<PathBuf>,
    script_root: Option<PathBuf>,
    gmcp_packages: Option<Vec<String>>,
    config_path: Option<PathBuf>,
}

enum ShellOutcome {
    Quit,
    ReloadConfig(Option<PathBuf>),
    Connect(String),
    Disconnect,
}

enum SessionWake {
    Tick,
    Connection(Option<ConnectionEvent>),
    Input(Option<io::Result<Event>>),
}

impl AppConnection {
    fn is_connected(&self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

fn infallible_to_io(error: Infallible) -> io::Error {
    match error {}
}

impl MudConnection for AppConnection {
    type Event = ConnectionEvent;
    type Error = io::Error;

    async fn connect(&mut self, endpoint: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.connect(endpoint).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.connect(endpoint).await,
            Self::Disconnected => Err(io::Error::other("not connected")),
        }
    }

    async fn send_line(&mut self, line: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_line(line).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_line(line).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_bytes(bytes).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_bytes(bytes).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_gmcp(&mut self, message: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => connection
                .send_gmcp(message)
                .await
                .map_err(infallible_to_io),
            Self::Telnet(connection) => connection.send_gmcp(message).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn send_secret(&mut self, line: &str) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => {
                connection.send_secret(line).await.map_err(infallible_to_io)
            }
            Self::Telnet(connection) => connection.send_secret(line).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn next_event(&mut self) -> Option<ConnectionEvent> {
        match self {
            Self::InMemory(connection) => connection.next_event().await,
            Self::Telnet(connection) => connection.next_event().await,
            Self::Disconnected => std::future::pending().await,
        }
    }

    async fn resize(&mut self, size: halbarad::TerminalSize) -> io::Result<()> {
        match self {
            Self::InMemory(connection) => connection.resize(size).await.map_err(infallible_to_io),
            Self::Telnet(connection) => connection.resize(size).await,
            Self::Disconnected => Ok(()),
        }
    }

    async fn close(&mut self) -> io::Result<()> {
        // The supervisor owns the transition to `Disconnected`.
        match self {
            Self::InMemory(connection) => connection.close().await.map_err(infallible_to_io),
            Self::Telnet(connection) => connection.close().await,
            Self::Disconnected => Ok(()),
        }
    }

    fn set_protocol_emitter(&mut self, emitter: Option<Arc<dyn ProtocolEmitter>>) {
        if let Self::Telnet(connection) = self {
            connection.set_protocol_emitter(emitter);
        }
    }
}

type AppEngine = ScriptedEngine<SessionEngine>;

fn normalize_endpoint(endpoint: &str) -> String {
    endpoint
        .strip_prefix("telnet://")
        .unwrap_or(endpoint)
        .trim()
        .to_owned()
}

fn connect_transport(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> Result<AppConnection, Box<dyn Error>> {
    let mut connection = TelnetConnection::new();
    if let Some(packages) = gmcp_packages {
        connection = connection.with_gmcp_packages(packages.to_vec());
    }
    if let Some(emitter) = emitter {
        connection.set_protocol_emitter(Some(Arc::clone(emitter)));
    }
    runtime.block_on(connection.connect(endpoint))?;
    Ok(AppConnection::Telnet(Box::new(connection)))
}

fn switch_transport(
    runtime: &tokio::runtime::Runtime,
    connection: &mut AppConnection,
    new_endpoint: &str,
    emitter: Option<&Arc<dyn ProtocolEmitter>>,
    gmcp_packages: Option<&[String]>,
) -> Result<Option<String>, String> {
    let dial_endpoint = normalize_endpoint(new_endpoint);
    match connect_transport(runtime, &dial_endpoint, emitter, gmcp_packages) {
        Ok(new_connection) => {
            let close_error = runtime.block_on(connection.close()).err();
            *connection = new_connection;
            Ok(close_error.map(|error| format!("disconnect failed: {error}")))
        }
        Err(error) => Err(format!("connect failed: {error}")),
    }
}

fn load_config_scripts(
    runtime: &tokio::runtime::Runtime,
    engine: &mut AppEngine,
    connection: &mut AppConnection,
    scripts: &[PathBuf],
    reload_existing: bool,
    notices: &mut Vec<String>,
) {
    for script in scripts {
        let result = if reload_existing && engine.is_script_loaded(script) {
            engine.reload_script(script)
        } else {
            engine.load_script(script)
        };
        match result {
            Ok(actions) => {
                for action in actions {
                    match action {
                        ShellAction::SendGmcp(message) => {
                            if let Err(error) = runtime.block_on(connection.send_gmcp(&message)) {
                                notices.push(format!("script gmcp failed: {error}"));
                            }
                        }
                        ShellAction::Print(text) | ShellAction::Status(StatusEvent::Text(text)) => {
                            notices.push(text);
                        }
                        ShellAction::SubmitInput(text) => {
                            tracing::warn!(%text, "config script send ignored during load");
                            notices.push(format!("script send ignored during config load: {text}"));
                        }
                        // Startup notifications are intentionally dropped; `notify` is runtime-only.
                        ShellAction::Notify { .. } => {}
                        _ => {}
                    }
                }
            }
            Err(error) => notices.push(format!("script failed: {error}")),
        }
    }
}

fn scripted<E>(engine: E) -> Result<ScriptedEngine<E>, Box<dyn Error>> {
    ScriptedEngine::new(engine)
        .map_err(|error| Box::new(std::io::Error::other(error.to_string())) as Box<dyn Error>)
}

fn handle_submit(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &AppConnection,
    endpoint: &str,
    commands: Vec<String>,
) -> Result<Option<ShellOutcome>, Box<dyn Error>> {
    for line in commands {
        if let Some((command, args)) = Command::parse_for(CommandOwner::App, &line) {
            match command {
                Command::Config => {
                    return Ok(Some(ShellOutcome::ReloadConfig(if args.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(args))
                    })));
                }
                Command::Connect => {
                    if args.is_empty() {
                        let message = if connection.is_connected() {
                            format!("already connected to {endpoint}")
                        } else {
                            format!("usage: {}", Command::Connect.usage())
                        };
                        if !ui.apply_action(ShellAction::Print(message))? {
                            return Ok(Some(ShellOutcome::Quit));
                        }
                        continue;
                    }
                    if connection.is_connected() && args == endpoint {
                        if !ui.apply_action(ShellAction::Print(format!(
                            "already connected to {args}"
                        )))? {
                            return Ok(Some(ShellOutcome::Quit));
                        }
                        continue;
                    }
                    return Ok(Some(ShellOutcome::Connect(args.to_owned())));
                }
                Command::Disconnect => {
                    if args.is_empty() {
                        return Ok(Some(ShellOutcome::Disconnect));
                    }
                    let usage = format!("usage: {}", Command::Disconnect.usage());
                    if !ui.apply_action(ShellAction::Status(StatusEvent::Text(usage)))? {
                        return Ok(Some(ShellOutcome::Quit));
                    }
                    continue;
                }
                Command::PromptEcho => {
                    match PromptEchoPolicy::parse(args) {
                        Some(policy) => ui.set_prompt_echo(policy),
                        None => {
                            let usage = format!("usage: {}", Command::PromptEcho.usage());
                            if !ui.apply_action(ShellAction::Status(StatusEvent::Text(usage)))? {
                                return Ok(Some(ShellOutcome::Quit));
                            }
                        }
                    }
                    continue;
                }
                Command::Gmcp
                | Command::Password
                | Command::Quit
                | Command::Load
                | Command::Reload
                | Command::Unload
                | Command::Scripts => unreachable!("parse_for filters app commands"),
            }
        }
        for action in engine.apply(EngineEvent::Input(line)) {
            if !ui.apply_action(action)? {
                return Ok(Some(ShellOutcome::Quit));
            }
        }
    }
    Ok(None)
}

async fn run_session(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &mut AppConnection,
    endpoint: &str,
    started: Instant,
) -> Result<ShellOutcome, Box<dyn Error>> {
    let mut probe = LatencyProbe::default();
    let mut dirty = true;
    let mut running = true;
    let mut outcome = ShellOutcome::Quit;
    let mut reported_size = None;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while running {
        if dirty {
            probe.begin_frame();
            let (rows, content_size) = ui.render()?;
            if reported_size != Some(content_size) {
                connection.resize(content_size).await?;
                reported_size = Some(content_size);
            }
            probe.finish_frame(rows);
            dirty = false;
        }

        let wake = tokio::select! {
            event = ui.next_input() => SessionWake::Input(event),
            _ = ticker.tick() => SessionWake::Tick,
            event = connection.next_event() => SessionWake::Connection(event),
        };

        match wake {
            SessionWake::Connection(Some(event)) => {
                probe.begin_server_event(&event);
                for action in engine.apply(EngineEvent::Connection(event)) {
                    if !ui.apply_action(action)? {
                        running = false;
                        break;
                    }
                    dirty = true;
                }
                if !dirty {
                    probe.cancel_server_event();
                }
                if running {
                    flush_input(ui, connection).await?;
                }
                flush_gmcp(ui, connection).await?;
            }
            SessionWake::Connection(None) => running = false,
            SessionWake::Tick => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                for action in engine.apply(EngineEvent::Tick(elapsed_ms)) {
                    if !ui.apply_action(action)? {
                        running = false;
                        break;
                    }
                    dirty = true;
                }
                if running {
                    flush_input(ui, connection).await?;
                }
                flush_gmcp(ui, connection).await?;
                if !running {
                    break;
                }
                if !ui.shell_var_names().is_empty() {
                    let values = engine.shell_vars(ui.shell_var_names());
                    if ui.set_shell_vars(values) {
                        dirty = true;
                    }
                }
                if ui.tick_busy() {
                    dirty = true;
                }
            }
            SessionWake::Input(Some(Ok(event))) => {
                let input = ui.handle_input(event)?;
                dirty = true;
                let mut secret_input = false;
                match input {
                    ShellInput::None => {}
                    ShellInput::Quit => {
                        probe.cancel_submit();
                        running = false;
                    }
                    ShellInput::SendBytes(bytes) => {
                        connection.send_bytes(&bytes).await?;
                    }
                    ShellInput::SecretInput(password) => {
                        let password = Zeroizing::new(password);
                        probe.begin_submit();
                        let mut send_secret = false;
                        for action in engine.apply(EngineEvent::SecretInput) {
                            match action {
                                ShellAction::SubmitSecret => send_secret = true,
                                ShellAction::SubmitInput(_) => {}
                                other => {
                                    if !ui.apply_action(other)? {
                                        running = false;
                                        break;
                                    }
                                }
                            }
                        }
                        if running
                            && send_secret
                            && !ui.apply_action(ShellAction::Status(StatusEvent::Text(
                                "password sent".to_owned(),
                            )))?
                        {
                            running = false;
                        }
                        if running && send_secret {
                            connection.send_secret(password.as_str()).await?;
                            secret_input = true;
                        }
                    }
                    ShellInput::Submit(commands) => {
                        probe.begin_submit();
                        match handle_submit(ui, engine, connection, endpoint, commands)? {
                            Some(next_outcome) => {
                                probe.cancel_submit();
                                outcome = next_outcome;
                                running = false;
                            }
                            None => ui.finish_submit(),
                        }
                    }
                }

                if !running {
                    probe.cancel_submit();
                    break;
                }
                let line_count = flush_input(ui, connection).await?;
                if secret_input || line_count > 0 {
                    probe.finish_submit(line_count, secret_input);
                } else {
                    probe.cancel_submit();
                }
                flush_gmcp(ui, connection).await?;
            }
            SessionWake::Input(Some(Err(error))) => return Err(error.into()),
            SessionWake::Input(None) => running = false,
        }
    }

    Ok(outcome)
}

async fn flush_input(
    ui: &mut TerminalShell,
    connection: &mut AppConnection,
) -> Result<usize, Box<dyn Error>> {
    let lines = ui.take_input();
    let count = lines.len();
    for mut line in lines {
        let result = connection.send_line(&line).await;
        line.zeroize();
        result?;
    }
    Ok(count)
}

async fn flush_gmcp(
    ui: &mut TerminalShell,
    connection: &mut AppConnection,
) -> Result<(), Box<dyn Error>> {
    for message in ui.take_gmcp() {
        connection.send_gmcp(&message).await?;
    }
    Ok(())
}

fn run_supervisor(
    runtime: &tokio::runtime::Runtime,
    mut endpoint: String,
    mut engine: AppEngine,
    mut connection: AppConnection,
    mut config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
) -> Result<(), Box<dyn Error>> {
    connection.set_protocol_emitter(emitter.clone());
    runtime.block_on(connection.connect(&endpoint))?;
    help::apply(&mut config.shell);
    engine.set_script_root(config.script_root.clone());

    let mut pending_notices = Vec::new();
    if let Some(path) = &config.config_path {
        pending_notices.push(format!("Loaded: {}", path.display()));
    }
    load_config_scripts(
        runtime,
        &mut engine,
        &mut connection,
        &config.scripts,
        false,
        &mut pending_notices,
    );
    let mut shell_endpoint = endpoint.clone();
    let mut epoch = Instant::now();
    let mut first_shell = true;
    let run_result: Result<(), Box<dyn Error>> = loop {
        let preserve_screen = !first_shell;
        first_shell = false;
        let notices = std::mem::take(&mut pending_notices);
        let outcome = {
            let mut ui = TerminalShell::open(
                &shell_endpoint,
                config.shell.clone(),
                preserve_screen,
                notices,
            )?;
            let result = runtime.block_on(run_session(
                &mut ui,
                &mut engine,
                &mut connection,
                &shell_endpoint,
                epoch,
            ));
            let finish = ui.finish();
            let outcome = result?;
            finish?;
            outcome
        };
        match outcome {
            ShellOutcome::Quit => break Ok(()),
            ShellOutcome::ReloadConfig(requested) => {
                let path = requested.or_else(|| config.config_path.clone());
                let Some(path) = path else {
                    pending_notices.push(format!(
                        "no config loaded; usage: {}",
                        Command::Config.usage()
                    ));
                    continue;
                };
                match ConfigDocument::from_file(&path) {
                    Ok(document) => {
                        config.shell = document.shell;
                        help::apply(&mut config.shell);
                        config.scripts = document.scripts;
                        config.script_root = path.parent().map(|parent| parent.to_path_buf());
                        config.gmcp_packages = document.gmcp_packages;
                        engine.set_script_root(config.script_root.clone());
                        pending_notices.push(format!("Reloaded: {}", path.display()));
                        config.config_path = Some(path);

                        // A connected session keeps its transport. A disconnected
                        // session may reconnect from the config document.
                        if !connection.is_connected()
                            && let Some(new_endpoint) = document.endpoint
                        {
                            if new_endpoint == endpoint {
                                match switch_transport(
                                    runtime,
                                    &mut connection,
                                    &new_endpoint,
                                    emitter.as_ref(),
                                    config.gmcp_packages.as_deref(),
                                ) {
                                    Ok(notice) => {
                                        if let Some(notice) = notice {
                                            pending_notices.push(notice);
                                        }
                                        engine.reset_connection();
                                        shell_endpoint = new_endpoint;
                                    }
                                    Err(notice) => pending_notices.push(notice),
                                }
                            } else {
                                match scripted(SessionEngine::new()) {
                                    Ok(mut new_engine) => {
                                        new_engine.set_script_root(config.script_root.clone());
                                        match switch_transport(
                                            runtime,
                                            &mut connection,
                                            &new_endpoint,
                                            emitter.as_ref(),
                                            config.gmcp_packages.as_deref(),
                                        ) {
                                            Ok(notice) => {
                                                if let Some(notice) = notice {
                                                    pending_notices.push(notice);
                                                }
                                                engine = new_engine;
                                                endpoint = new_endpoint.clone();
                                                shell_endpoint = new_endpoint;
                                                epoch = Instant::now();
                                            }
                                            Err(notice) => pending_notices.push(notice),
                                        }
                                    }
                                    Err(error) => {
                                        pending_notices.push(format!("engine failed: {error}"));
                                    }
                                }
                            }
                        }

                        load_config_scripts(
                            runtime,
                            &mut engine,
                            &mut connection,
                            &config.scripts,
                            true,
                            &mut pending_notices,
                        );
                    }
                    Err(error) => pending_notices.push(format!("config failed: {error}")),
                }
            }
            ShellOutcome::Connect(new_endpoint) => {
                if connection.is_connected() && new_endpoint == endpoint {
                    pending_notices.push(format!("already connected to {endpoint}"));
                } else if new_endpoint == endpoint {
                    match switch_transport(
                        runtime,
                        &mut connection,
                        &new_endpoint,
                        emitter.as_ref(),
                        config.gmcp_packages.as_deref(),
                    ) {
                        Ok(notice) => {
                            if let Some(notice) = notice {
                                pending_notices.push(notice);
                            }
                            engine.reset_connection();
                            shell_endpoint = new_endpoint;
                        }
                        Err(notice) => pending_notices.push(notice),
                    }
                } else {
                    match scripted(SessionEngine::new()) {
                        Ok(mut new_engine) => {
                            new_engine.set_script_root(config.script_root.clone());
                            match switch_transport(
                                runtime,
                                &mut connection,
                                &new_endpoint,
                                emitter.as_ref(),
                                config.gmcp_packages.as_deref(),
                            ) {
                                Ok(notice) => {
                                    if let Some(notice) = notice {
                                        pending_notices.push(notice);
                                    }
                                    engine = new_engine;
                                    endpoint = new_endpoint.clone();
                                    shell_endpoint = new_endpoint;
                                    epoch = Instant::now();
                                }
                                Err(notice) => pending_notices.push(notice),
                            }
                        }
                        Err(error) => {
                            pending_notices.push(format!("engine failed: {error}"));
                        }
                    }
                }
            }
            ShellOutcome::Disconnect => {
                if let Err(error) = runtime.block_on(connection.close()) {
                    pending_notices.push(format!("disconnect failed: {error}"));
                }
                connection = AppConnection::Disconnected;
                engine.reset_connection();
                shell_endpoint = "disconnected".to_owned();
            }
        }
    };

    let close_result = runtime.block_on(connection.close());
    run_result?;
    close_result?;
    Ok(())
}

pub(crate) fn run(
    runtime: &tokio::runtime::Runtime,
    endpoint: Option<String>,
    shell_config: ShellConfig,
    scripts: Vec<PathBuf>,
    script_root: Option<PathBuf>,
    gmcp_packages: Option<Vec<String>>,
    config_path: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    match endpoint {
        // The in-memory transport is startup-only; no runtime endpoint selects it.
        None => run_supervisor(
            runtime,
            "in-memory".to_owned(),
            scripted(SessionEngine::new())?,
            AppConnection::InMemory(InMemoryConnection::new()),
            SupervisorConfig {
                shell: shell_config,
                scripts,
                script_root,
                gmcp_packages,
                config_path: config_path.clone(),
            },
            None,
        ),
        Some(endpoint) => {
            let endpoint = normalize_endpoint(&endpoint);
            let diagnostics = match Diagnostics::start(DiagnosticsConfig::from_env()) {
                Ok(diagnostics) => Some(diagnostics),
                Err(error) => {
                    tracing::error!(error = %error, "diagnostics disabled");
                    None
                }
            };
            let emitter = diagnostics
                .as_ref()
                .filter(|diagnostics| diagnostics.is_enabled())
                .map(|diagnostics| {
                    Arc::new(diagnostics.logical_journal()) as Arc<dyn ProtocolEmitter>
                });

            let mut connection = TelnetConnection::new();
            if let Some(packages) = &gmcp_packages {
                connection = connection.with_gmcp_packages(packages.clone());
            }
            let result = run_supervisor(
                runtime,
                endpoint,
                scripted(SessionEngine::new())?,
                AppConnection::Telnet(Box::new(connection)),
                SupervisorConfig {
                    shell: shell_config,
                    scripts,
                    script_root,
                    gmcp_packages,
                    config_path: config_path.clone(),
                },
                emitter,
            );
            if let Some(diagnostics) = diagnostics {
                runtime.block_on(diagnostics.shutdown());
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_connection_reports_not_connected() {
        assert!(AppConnection::InMemory(InMemoryConnection::new()).is_connected());
        assert!(!AppConnection::Disconnected.is_connected());
    }

    #[test]
    fn normalizes_telnet_endpoint() {
        assert_eq!(normalize_endpoint("telnet://host:1"), "host:1");
        assert_eq!(normalize_endpoint(" host:1 "), "host:1");
    }

    #[test]
    fn app_commands_parse_from_the_shared_registry() {
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config shell.toml"),
            Some((Command::Config, "shell.toml"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config a/b c.toml"),
            Some((Command::Config, "a/b c.toml"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/config"),
            Some((Command::Config, ""))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/configuration shell.toml"),
            None
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/connect host:1"),
            Some((Command::Connect, "host:1"))
        );
        assert_eq!(
            Command::parse_for(CommandOwner::App, "/disconnect"),
            Some((Command::Disconnect, ""))
        );
    }

    #[test]
    fn config_script_send_is_notice_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("send.luau");
        std::fs::write(&path, r#"send("look")"#).unwrap();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut engine = scripted(SessionEngine::new()).unwrap();
        let mut connection = AppConnection::InMemory(InMemoryConnection::new());
        let mut notices = Vec::new();

        load_config_scripts(
            &runtime,
            &mut engine,
            &mut connection,
            &[path],
            false,
            &mut notices,
        );

        assert!(notices.contains(&"script send ignored during config load: look".to_owned()));
    }

    #[test]
    fn shell_config_does_not_advertise_demo_commands() {
        let mut config = ShellConfig::default();
        help::apply(&mut config);
        assert!(!config.banner.contains("stream"));
        assert!(!config.help.iter().any(|line| line.contains("stream")));
        assert!(
            !config
                .completions
                .iter()
                .any(|command| command == "stream" || command == "/stream")
        );
    }
}
