use std::error::Error;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use halbarad_connection::telnet::{TelnetOption, gmcp};
use halbarad_connection::{ConnectionEvent, MudConnection};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};
use halbarad_shell::{Notice, ShellAction, ShellInput, TerminalShell};
use halbarad_user_state::{ContextAware, ContextTracker};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::commands::{discard_unflushed_expansions, handle_submit};
use super::connection::AppConnection;
use super::engine::AppEngine;
use super::latency::LatencyProbe;
use super::outcome::ShellOutcome;

enum Wake {
    Tick,
    Connection(Option<ConnectionEvent>),
    Input(Option<io::Result<Event>>),
}

pub(super) async fn run(
    ui: &mut TerminalShell,
    engine: &mut AppEngine,
    connection: &mut AppConnection,
    context: &mut ContextTracker,
    endpoint: &str,
    started: Instant,
) -> Result<ShellOutcome, Box<dyn Error>> {
    let mut probe = LatencyProbe::default();
    let mut outbound = Outbound::default();
    let mut dirty = true;
    let mut running = true;
    let mut outcome = ShellOutcome::Quit;
    let mut reported_size = None;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while running {
        if ui.drain_persistence_warning()? {
            dirty = true;
        }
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
            event = ui.next_input() => Wake::Input(event),
            _ = ticker.tick() => Wake::Tick,
            event = connection.next_event() => Wake::Connection(event),
        };

        match wake {
            Wake::Connection(Some(event)) => {
                probe.begin_server_event(&event);
                let mut context_changed = false;
                if let ConnectionEvent::Subnegotiation { option, payload } = &event
                    && *option == TelnetOption::Gmcp
                    && let Some(character) = gmcp::char::name(payload)
                {
                    context_changed = context.observe_character(&character);
                }
                if context_changed {
                    ui.context_changed(context.current());
                }
                if matches!(
                    apply_actions(
                        ui,
                        engine.apply(EngineEvent::Connection(event)),
                        &mut outbound,
                        &mut dirty,
                    )?,
                    ActionOutcome::Quit
                ) {
                    running = false;
                }
                if !dirty {
                    probe.cancel_server_event();
                }
                if running {
                    flush_input(&mut outbound, connection).await?;
                }
                flush_gmcp(&mut outbound, connection).await?;
            }
            Wake::Connection(None) => running = false,
            Wake::Tick => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                if matches!(
                    apply_actions(
                        ui,
                        engine.apply(EngineEvent::Tick(elapsed_ms)),
                        &mut outbound,
                        &mut dirty,
                    )?,
                    ActionOutcome::Quit
                ) {
                    running = false;
                }
                if running {
                    flush_input(&mut outbound, connection).await?;
                }
                flush_gmcp(&mut outbound, connection).await?;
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
            Wake::Input(Some(Ok(event))) => {
                let input = ui.handle_input(event)?;
                dirty = true;
                let mut secret_input = false;
                let mut pending_submitted_line = None;
                match input {
                    ShellInput::Internal => {}
                    ShellInput::Interrupted => {
                        probe.cancel_submit();
                        running = false;
                    }
                    ShellInput::Bytes(bytes) => {
                        connection.send_bytes(&bytes).await?;
                    }
                    ShellInput::Empty => outbound.inputs.push(String::new()),
                    ShellInput::Secret(password) => {
                        let password = Zeroizing::new(password);
                        probe.begin_submit();
                        let mut send_secret = false;
                        for action in engine.apply(EngineEvent::SecretInput) {
                            match action {
                                EngineAction::SubmitSecret => send_secret = true,
                                EngineAction::SubmitInput(_) => {}
                                other => {
                                    if matches!(
                                        apply_engine_action(ui, other, &mut outbound)?,
                                        ActionOutcome::Quit
                                    ) {
                                        running = false;
                                        break;
                                    }
                                }
                            }
                        }
                        if running && send_secret {
                            ui.apply_action(ShellAction::Notice(Notice::info("password sent")))?;
                            connection.send_secret(password.as_str()).await?;
                            secret_input = true;
                        }
                    }
                    ShellInput::Line(input_line) => {
                        probe.begin_submit();
                        match handle_submit(
                            ui,
                            engine,
                            connection,
                            endpoint,
                            input_line,
                            &mut outbound,
                        )? {
                            (Some(next_outcome), mut submitted_line) => {
                                discard_unflushed_expansions(&mut submitted_line);
                                // Minor interface smell: app hands finalized record back to shell; kept for history read/write parity, revisit with ownership.
                                if let Err(error) = ui.record_submitted_line(submitted_line) {
                                    tracing::warn!(%error, "submitted line not queued");
                                }
                                probe.cancel_submit();
                                outcome = next_outcome;
                                running = false;
                            }
                            (None, submitted_line) => {
                                let input_submitted = !outbound.inputs.is_empty();
                                ui.finish_submit(input_submitted);
                                pending_submitted_line = Some(submitted_line);
                            }
                        }
                    }
                }

                if !running {
                    probe.cancel_submit();
                    break;
                }
                let line_count = flush_input(&mut outbound, connection).await?;
                if secret_input || line_count > 0 {
                    probe.finish_submit(line_count, secret_input);
                } else {
                    probe.cancel_submit();
                }
                flush_gmcp(&mut outbound, connection).await?;
                if let Some(submitted_line) = pending_submitted_line
                    && let Err(error) = ui.record_submitted_line(submitted_line)
                {
                    tracing::warn!(%error, "submitted line not queued");
                }
            }
            Wake::Input(Some(Err(error))) => return Err(error.into()),
            Wake::Input(None) => running = false,
        }
    }

    Ok(outcome)
}

fn apply_actions(
    ui: &mut TerminalShell,
    actions: impl IntoIterator<Item = EngineAction>,
    outbound: &mut Outbound,
    dirty: &mut bool,
) -> Result<ActionOutcome, Box<dyn Error>> {
    for action in actions {
        if matches!(
            apply_engine_action(ui, action, outbound)?,
            ActionOutcome::Quit
        ) {
            return Ok(ActionOutcome::Quit);
        }
        *dirty = true;
    }
    Ok(ActionOutcome::Continue)
}

async fn flush_input(
    outbound: &mut Outbound,
    connection: &mut AppConnection,
) -> Result<usize, Box<dyn Error>> {
    let lines = std::mem::take(&mut outbound.inputs);
    let count = lines.len();
    for mut line in lines {
        let result = connection.send_line(&line).await;
        line.zeroize();
        result?;
    }
    Ok(count)
}

async fn flush_gmcp(
    outbound: &mut Outbound,
    connection: &mut AppConnection,
) -> Result<(), Box<dyn Error>> {
    for message in std::mem::take(&mut outbound.gmcp) {
        connection.send_gmcp(&message).await?;
    }
    Ok(())
}
