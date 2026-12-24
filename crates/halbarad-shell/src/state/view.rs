//! View state and display-only behavior.

use std::collections::BTreeMap;
use std::error::Error;

use halbarad_input::{ComposerView, LiveCursor};
use halbarad_renderer::{
    ContentRow, DockContent, DockLayout, DockView, HelpPane, Renderer, render_dock,
};

use crate::chrome::{completion_line, reverse_search_leader};
use crate::config::{ShellConfig, expand_template};
use crate::output_line_buffer::OutputLineBuffer;
use crate::terminal_session::CrosstermTerminal;

use super::input::InputState;

const BUSY_TICKS_PER_FRAME: u8 = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AppStatus {
    Connection,
    SecretInput,
    SecretEnded,
    SecretCancelled,
    PromptEcho(String),
}

pub(crate) struct ViewState {
    pub(crate) renderer: Renderer<CrosstermTerminal>,
    pub(crate) help: HelpPane,
    pub(crate) script_output: OutputLineBuffer,
    pub(super) status: AppStatus,
    connection_status: String,
    pub(crate) ready: bool,
    pub(crate) busy_frame: usize,
    pub(crate) busy_ticks: u8,
    pub(crate) title: Option<String>,
}

impl ViewState {
    pub(crate) fn new(
        endpoint: &str,
        config: &ShellConfig,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        Ok(Self {
            renderer: Renderer::new(CrosstermTerminal::new(), config.resize_replay_lines)?,
            help: HelpPane::new(config.help.clone()),
            script_output: OutputLineBuffer::new(),
            status: AppStatus::Connection,
            connection_status: connection_status(endpoint),
            ready: true,
            busy_frame: 0,
            busy_ticks: 0,
            title: None,
        })
    }

    pub(super) fn set_replay_lines(&mut self, config: &ShellConfig) {
        self.renderer.set_replay_lines(config.resize_replay_lines);
    }

    pub(crate) fn reset_session(&mut self, endpoint: &str) {
        self.ready = true;
        self.busy_frame = 0;
        self.busy_ticks = 0;
        self.status = AppStatus::Connection;
        self.connection_status = connection_status(endpoint);
    }

    pub(super) fn status_text(&self) -> &str {
        match &self.status {
            AppStatus::Connection => &self.connection_status,
            AppStatus::SecretInput => "password input (masked)",
            AppStatus::SecretEnded => "secret input ended",
            AppStatus::SecretCancelled => "password input cancelled",
            AppStatus::PromptEcho(text) => text,
        }
    }

    pub(super) fn tick_busy(&mut self, busy_leader: &[String]) -> bool {
        if self.ready || busy_leader.len() <= 1 {
            return false;
        }
        self.busy_ticks = (self.busy_ticks + 1) % BUSY_TICKS_PER_FRAME;
        if self.busy_ticks != 0 {
            return false;
        }
        self.busy_frame = self.busy_frame.wrapping_add(1);
        true
    }

    fn title_text(
        &self,
        config: &ShellConfig,
        endpoint: &str,
        input: &InputState,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        self.binding_text(&config.bindings.title, endpoint, input, shell_vars)
            .unwrap_or_default()
    }

    pub(super) fn refresh_title(
        &mut self,
        config: &ShellConfig,
        endpoint: &str,
        input: &InputState,
        shell_vars: &BTreeMap<String, String>,
    ) {
        let title = self.title_text(config, endpoint, input, shell_vars);
        if self.title.as_deref() != Some(title.as_str()) {
            if let Err(error) = self.renderer.set_title(&title) {
                tracing::warn!(%error, "window title update failed");
            }
            self.title = Some(title);
        }
    }
}

impl ViewState {
    fn expand(
        &self,
        template: &str,
        endpoint: &str,
        input: &InputState,
        shell_vars: &BTreeMap<String, String>,
        extra: &[(&str, &str)],
    ) -> String {
        let mut variables = vec![
            ("endpoint", endpoint),
            ("app_status", self.status_text()),
            ("mode", input.mode()),
            ("prompt", input.prompt_text()),
        ];
        variables.extend(extra.iter().copied());
        variables.extend(
            shell_vars
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        );
        expand_template(template, &variables)
    }

    fn binding_text(
        &self,
        template: &str,
        endpoint: &str,
        input: &InputState,
        shell_vars: &BTreeMap<String, String>,
    ) -> Option<String> {
        if template.is_empty() {
            return None;
        }
        Some(self.expand(template, endpoint, input, shell_vars, &[]))
    }

    pub(super) fn transcript_leader(
        &self,
        endpoint: &str,
        input: &InputState,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        self.expand(&config.input.leader, endpoint, input, shell_vars, &[])
    }

    fn input_leader_text(
        &self,
        endpoint: &str,
        input: &InputState,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        let activity = if self.ready {
            None
        } else {
            config
                .input
                .busy_leader
                .get(self.busy_frame % config.input.busy_leader.len().max(1))
                .map(String::as_str)
        };
        format!(
            "{}{}",
            activity.unwrap_or(" "),
            self.expand(&config.input.leader, endpoint, input, shell_vars, &[])
        )
    }

    pub(super) fn banner_text(
        &self,
        endpoint: &str,
        input: &InputState,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        self.expand(&config.banner, endpoint, input, shell_vars, &[])
    }

    pub(super) fn compose(
        &mut self,
        input: &InputState,
        endpoint: &str,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> DockView {
        let size = self.renderer.size();
        let width = size.cols as usize;
        let leader = if input.secret {
            format!(
                " {}",
                self.expand(
                    &config.input.secret_leader,
                    endpoint,
                    input,
                    shell_vars,
                    &[]
                )
            )
        } else {
            self.input_leader_text(endpoint, input, config, shell_vars)
        };
        let composer = if input.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if input.secret {
            input.model.composer().render_masked(&leader, width, '*')
        } else if input.model.is_history_searching() {
            let leader = reverse_search_leader(
                input.model.history_search_query().unwrap_or(""),
                input.model.history_search_failed(),
            );
            input.model.render(&leader, width)
        } else {
            input.model.render(&leader, width)
        };
        let completion = input
            .model
            .completion()
            .filter(|completion| completion.carousel_visible())
            .map(completion_line)
            .filter(|line| !line.is_empty());
        let completion_extra = completion.as_deref().map(|value| [("completion", value)]);
        let extra: &[(&str, &str)] = completion_extra
            .as_ref()
            .map_or(&[], |extra| extra.as_slice());
        let rows = std::array::from_fn(|index| {
            let row = &config.dock.rows[index];
            ContentRow {
                fill: row.fill.clone(),
                base_style: row.base_style.clone(),
                left: self.expand(&row.left, endpoint, input, shell_vars, extra),
                center: self.expand(&row.center, endpoint, input, shell_vars, extra),
                right: self.expand(&row.right, endpoint, input, shell_vars, extra),
                hide_if_empty: row.hide_if_empty,
            }
        });
        let layout = DockLayout { rows };
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                output_partial: self.script_output.partial(),
                help: &mut self.help,
                composer,
                order: &config.dock_order,
                layout,
                character_mode: input.character_mode,
            },
        )
    }
}

fn connection_status(endpoint: &str) -> String {
    if endpoint == "disconnected" {
        "disconnected".to_owned()
    } else {
        format!("connected: {endpoint}")
    }
}
