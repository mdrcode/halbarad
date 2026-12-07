use std::error::Error;

use zeroize::Zeroize;

use halbarad_engine::{EngineEvent, MudEngine, ShellAction};

use super::state::{ShellState, echo_plan};

pub(super) enum SubmitOutcome {
    None,
    Quit,
    Secret(String),
    Lines(Vec<String>),
}

pub(super) fn submit<E>(
    state: &mut ShellState,
    engine: &mut E,
) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    if state.input.secret {
        return submit_secret(state, engine);
    }
    submit_line(state, engine)
}

fn submit_secret<E>(state: &mut ShellState, engine: &mut E) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let mut password = state.input.composer.take();
    state.input.composer.set_sensitive(false);
    state.input.secret = false;

    if let Some(prompt) = state.take_echo_prompt() {
        state.echo_prompt(&prompt)?;
    }
    let mut send_secret = false;
    for action in engine.apply(EngineEvent::SecretInput) {
        match action {
            ShellAction::SubmitSecret => send_secret = true,
            ShellAction::SubmitInput(_) => {}
            other => {
                if !state.apply(other)? {
                    password.zeroize();
                    return Ok(SubmitOutcome::Quit);
                }
            }
        }
    }
    if send_secret {
        state.display.status = "password sent".to_owned();
        Ok(SubmitOutcome::Secret(password))
    } else {
        password.zeroize();
        Ok(SubmitOutcome::None)
    }
}

fn submit_line<E>(state: &mut ShellState, engine: &mut E) -> Result<SubmitOutcome, Box<dyn Error>>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let line = state.input.composer.take();
    let prompt = state.take_echo_prompt();
    if line.is_empty() {
        if let Some(prompt) = &prompt {
            state.echo_prompt(prompt)?;
        }
        return Ok(SubmitOutcome::Lines(vec![String::new()]));
    }

    state.input.history.record(&line);
    let (prompt_echo, input_echo) = echo_plan(state.input.prompt_echo, prompt.as_ref(), &line);
    if let Some(prompt_echo) = prompt_echo {
        state.push_text(&prompt_echo)?;
    }
    state.push_text(&input_echo)?;

    let mut submitted = Vec::new();
    for command in state.split_input(&line) {
        for action in engine.apply(EngineEvent::Input(command)) {
            match action {
                ShellAction::SubmitInput(text) => submitted.push(text),
                ShellAction::SubmitSecret => {}
                other => {
                    if !state.apply(other)? {
                        return Ok(SubmitOutcome::Quit);
                    }
                }
            }
        }
    }
    Ok(SubmitOutcome::Lines(submitted))
}
