use std::collections::BTreeMap;
use std::error::Error;
use std::future::Future;
use std::io;

use halbarad_connection::TerminalSize;
use halbarad_transcript::Transcript;
use halbarad_user_state::{ContextAware, SubmittedLine, UserStateHandle};

use crate::{PromptEchoPolicy, ShellAction, ShellConfig, ShellInput};

pub type ShellError = Box<dyn Error + Send + Sync>;

/// Interactive shell surface owned by the supervisor event loop.
pub trait Shell: ContextAware {
    type InputEvent;

    fn open(
        endpoint: &str,
        config: ShellConfig,
        user_state: Option<UserStateHandle>,
        transcript: &mut Transcript,
    ) -> Result<Self, ShellError>
    where
        Self: Sized;

    fn apply_config(&mut self, config: ShellConfig) -> Result<(), ShellError>;

    fn reset_session(
        &mut self,
        endpoint: &str,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError>;

    fn next_input(&mut self) -> impl Future<Output = Option<io::Result<Self::InputEvent>>> + Send;

    fn apply_action(
        &mut self,
        action: ShellAction,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError>;

    fn render(&mut self, transcript: &mut Transcript) -> Result<(usize, TerminalSize), ShellError>;

    fn handle_input(
        &mut self,
        event: Self::InputEvent,
        transcript: &mut Transcript,
    ) -> Result<ShellInput, ShellError>;

    fn finish(&mut self, transcript: &mut Transcript) -> Result<(), ShellError>;

    fn set_prompt_echo(&mut self, policy: PromptEchoPolicy);

    fn shell_var_names(&self) -> &[String];

    fn set_shell_vars(&mut self, values: BTreeMap<String, String>) -> bool;

    fn tick_busy(&mut self) -> bool;

    fn finish_submit(&mut self, input_submitted: bool);

    fn record_submitted_line(&self, submitted_line: SubmittedLine) -> Result<(), ShellError>;

    fn drain_persistence_warning(&mut self) -> Result<bool, ShellError>;
}
