use std::error::Error;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use halbarad::{
    ConnectionEvent, EngineEvent, MudConnection, MudEngine, ShellAction, ShellInput, StatusEvent,
    TerminalShell,
};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use super::AppEngine;
use super::ShellOutcome;
use super::commands::handle_submit;
use super::connection::AppConnection;
use crate::latency::LatencyProbe;

enum SessionWake {
    Tick,
    Connection(Option<ConnectionEvent>),
    Input(Option<io::Result<Event>>),
}

pub(super) async fn run_session(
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
