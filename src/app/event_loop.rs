use std::error::Error;
use std::io;
use std::time::{Duration, Instant};

use crossterm::event::Event;
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::{ConnectionEvent, MudConnection};
use halbarad_engine::{EngineAction, EngineEvent, MudEngine};
use halbarad_shell::{Notice, ShellAction, ShellInput, TerminalShell};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::{Zeroize, Zeroizing};

use super::actions::{ActionOutcome, Outbound, apply_engine_action};
use super::commands::handle_submit;
use super::connection::AppConnection;
use super::context::{ContextTracker, character_name_from_gmcp};
use super::engine::AppEngine;
use super::latency::LatencyProbe;
use super::outcome::ShellOutcome;
use super::user_state::{UserStateService, load_history};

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
    user_state: Option<&UserStateService>,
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
        if let Some(user_state) = user_state
            && let Some(warning) = user_state.take_warning()
        {
            ui.apply_action(ShellAction::Notice(Notice::warning(warning)))?;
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
                    && let Some(character) = character_name_from_gmcp(payload)
                {
                    context_changed = context.observe_character(&character);
                }
                if context_changed {
                    load_history(ui, user_state, context.current()).await;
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
                let mut pending_submission = None;
                match input {
                    ShellInput::None => {}
                    ShellInput::Quit => {
                        probe.cancel_submit();
                        running = false;
                    }
                    ShellInput::SendBytes(bytes) => {
                        connection.send_bytes(&bytes).await?;
                    }
                    ShellInput::SendLine(line) => outbound.inputs.push(line),
                    ShellInput::SecretInput(password) => {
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
                    ShellInput::Submit(submission) => {
                        probe.begin_submit();
                        match handle_submit(
                            ui,
                            engine,
                            connection,
                            endpoint,
                            submission,
                            &mut outbound,
                        )? {
                            (Some(next_outcome), draft) => {
                                if let Some(user_state) = user_state {
                                    user_state.record(
                                        draft.into_record(context.current().clone(), false),
                                    );
                                }
                                probe.cancel_submit();
                                outcome = next_outcome;
                                running = false;
                            }
                            (None, draft) => {
                                let input_submitted = !outbound.inputs.is_empty();
                                ui.finish_submit(input_submitted);
                                pending_submission = Some(draft);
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
                if let Some(user_state) = user_state
                    && let Some(draft) = pending_submission
                {
                    user_state.record(draft.into_record(context.current().clone(), true));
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
