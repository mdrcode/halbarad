use std::io;
use std::time::{Duration, Instant};

use halbarad_connection::ConnectionEvent;
use halbarad_engine::{Engine, EngineAction, EngineEvent, TelnetEngine};
use halbarad_script::ScriptedEngine;
use halbarad_shell::{Notice, Shell, ShellAction, ShellInput};
use halbarad_user_state::ContextTracker;
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::boxed_error;
use super::commands::{discard_unflushed_expansions, handle_submit};
use super::connection::ConnectionSlot;
use super::latency::LatencyProbe;
use super::outcome::ShellOutcome;

enum Wake<Input> {
    Tick,
    Connection(Option<ConnectionEvent>),
    Input(Option<io::Result<Input>>),
}

pub(super) async fn run<S: Shell>(
    ui: &mut S,
    engine: &mut ScriptedEngine<TelnetEngine>,
    connection: &mut ConnectionSlot,

    context: &mut ContextTracker,
    endpoint: &str,
    started: Instant,
    pending_actions: &mut Vec<EngineAction>,
) -> anyhow::Result<ShellOutcome> {
    let mut probe = LatencyProbe::default();
    let mut outbound = Outbound::default();
    let mut dirty = true;
    let mut running = true;
    let mut outcome = ShellOutcome::Quit;
    let mut reported_size = None;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while running {
        if !pending_actions.is_empty() {
            let actions = std::mem::take(pending_actions);
            if matches!(
                apply_runtime_actions(ui, context, actions, &mut outbound, &mut dirty)?,
                ActionOutcome::Quit
            ) {
                outcome = ShellOutcome::Quit;
                running = false;
            }
            if running {
                flush_input(&mut outbound, connection).await?;
                connection.set_gmcp_modules(engine.gmcp_modules());
                flush_gmcp(&mut outbound, connection).await?;
            }
        }
        if !running {
            break;
        }
        if ui.drain_persistence_warning().map_err(boxed_error)? {
            dirty = true;
        }
        if dirty {
            probe.begin_frame();
            let (rows, content_size) = ui.render().map_err(boxed_error)?;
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
                if matches!(
                    apply_runtime_actions(
                        ui,
                        context,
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
                connection.set_gmcp_modules(engine.gmcp_modules());
                flush_gmcp(&mut outbound, connection).await?;
            }
            Wake::Connection(None) => {
                outcome = ShellOutcome::ConnectionLost;
                running = false;
            }
            Wake::Tick => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                if matches!(
                    apply_runtime_actions(
                        ui,
                        context,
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
                connection.set_gmcp_modules(engine.gmcp_modules());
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
                let input = ui.handle_input(event).map_err(boxed_error)?;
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
                                        apply_engine_action(ui, context, other, &mut outbound)?,
                                        ActionOutcome::Quit
                                    ) {
                                        running = false;
                                        break;
                                    }
                                }
                            }
                        }
                        if running && send_secret {
                            ui.apply_action(ShellAction::Notice(Notice::info("password sent")))
                                .map_err(boxed_error)?;
                            connection.send_secret(password.as_str()).await?;
                            secret_input = true;
                        }
                    }
                    ShellInput::Line(input_line) => {
                        probe.begin_submit();
                        match handle_submit(
                            ui,
                            context,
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
                connection.set_gmcp_modules(engine.gmcp_modules());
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

fn apply_runtime_actions<S: Shell>(
    ui: &mut S,
    context: &mut ContextTracker,
    actions: impl IntoIterator<Item = EngineAction>,
    outbound: &mut Outbound,
    dirty: &mut bool,
) -> anyhow::Result<ActionOutcome> {
    for action in actions {
        if matches!(
            apply_engine_action(ui, context, action, outbound)?,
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
    connection: &mut ConnectionSlot,
) -> anyhow::Result<usize> {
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
    connection: &mut ConnectionSlot,
) -> anyhow::Result<()> {
    for message in std::mem::take(&mut outbound.gmcp) {
        connection.send_gmcp(&message).await?;
    }
    Ok(())
}
