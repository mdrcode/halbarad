use std::collections::BTreeMap;
use std::error::Error;
use std::future::Future;
use std::io;
use std::time::Duration;

use halbarad_protocol::TerminalSize;
use halbarad_transcript::Transcript;

use halbarad_config::{NotificationWhen, RuntimeConfig};
use halbarad_input::CompletionConfig;

use crate::{PromptEchoPolicy, ShellAction, ShellInput};

pub type ShellError = Box<dyn Error + Send + Sync>;

/// Time spent rendering the last frame, split into app work and surface I/O.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameTimings {
    pub build: Duration,
    pub write: Duration,
    pub flush: Duration,
}

/// Interactive shell surface owned by the supervisor event loop.
pub trait Shell {
    type InputEvent;

    fn open(
        endpoint: &str,
        config: RuntimeConfig,
        resize_replay_lines: usize,
        notifications: NotificationWhen,
        completion: CompletionConfig,
        transcript: &mut Transcript,
    ) -> Result<Self, ShellError>
    where
        Self: Sized;

    fn apply_config(&mut self, config: RuntimeConfig) -> Result<(), ShellError>;

    fn reset_session(
        &mut self,
        endpoint: &str,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError>;

    /// Clear live and restored input history for a context transition.
    fn clear_history(&mut self);

    /// Apply older restored history below the live session entries.
    fn restore_history(&mut self, entries: Vec<String>);

    fn next_input(&mut self) -> impl Future<Output = Option<io::Result<Self::InputEvent>>> + Send;

    fn apply_action(
        &mut self,
        action: ShellAction,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError>;

    fn render(
        &mut self,
        transcript: &mut Transcript,
    ) -> Result<(usize, TerminalSize, FrameTimings), ShellError>;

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
}
