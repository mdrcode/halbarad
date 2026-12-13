//! Display state and display-only behavior.

use std::collections::BTreeMap;
use std::error::Error;

use halbarad_input::{ComposerView, LiveCursor};
use halbarad_renderer::{
    CrosstermTerminal, DockChrome, DockContent, DockView, HelpPane, PinnedRenderer, RuleChrome,
    render_dock,
};

use crate::chrome::{blank_leader, completion_line};
use crate::config::{ShellConfig, expand_template};
use crate::stream::StreamBuffer;

use super::InputState;

const BUSY_TICKS_PER_FRAME: u8 = 8;

pub(crate) struct DisplayState {
    pub(crate) renderer: PinnedRenderer<CrosstermTerminal>,
    pub(crate) help: HelpPane,
    pub(crate) stream: StreamBuffer,
    pub(crate) status: String,
    pub(crate) ready: bool,
    pub(crate) busy_frame: usize,
    pub(crate) busy_ticks: u8,
    pub(crate) title: Option<String>,
    pub(crate) last_transcript_blank: bool,
}

impl DisplayState {
    pub(crate) fn new(endpoint: &str, config: &ShellConfig) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
            help: HelpPane::new(config.help.clone()),
            stream: StreamBuffer::new(),
            status: format!("connected: {endpoint}"),
            ready: true,
            busy_frame: 0,
            busy_ticks: 0,
            title: None,
            last_transcript_blank: false,
        })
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
    ) -> Result<(), Box<dyn Error>> {
        let title = self.title_text(config, endpoint, input, shell_vars);
        if self.title.as_deref() != Some(title.as_str()) {
            self.renderer.set_title(&title)?;
            self.title = Some(title);
        }
        Ok(())
    }
}

impl DisplayState {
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
            ("app_status", self.status.as_str()),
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
        self.expand(&config.input_leader, endpoint, input, shell_vars, &[])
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
                .busy_leader
                .get(self.busy_frame % config.busy_leader.len().max(1))
                .map(String::as_str)
        };
        format!(
            "{}{}",
            activity.unwrap_or(" "),
            self.expand(&config.input_leader, endpoint, input, shell_vars, &[])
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
                self.expand(&config.secret_leader, endpoint, input, shell_vars, &[])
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
            input.composer.render_masked(&leader, width, '*')
        } else {
            input.composer.render(&leader, width)
        };
        let completion = input
            .completion
            .as_ref()
            .map(completion_line)
            .map(|line| {
                self.expand(
                    &config.completion_template,
                    endpoint,
                    input,
                    shell_vars,
                    &[("completion", &line)],
                )
            })
            .filter(|line| !line.is_empty());
        let status1_right = self
            .binding_text(&config.bindings.status1_right, endpoint, input, shell_vars)
            .unwrap_or_default();
        let top = &config.chrome.top;
        let top_center = self.expand(&top.center, endpoint, input, shell_vars, &[]);
        let mut top_right = self.expand(&top.right, endpoint, input, shell_vars, &[]);
        if let Some(completion) = completion.as_deref() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(completion);
        }
        let top = RuleChrome {
            fill: top.fill.clone(),
            left: self.expand(&top.left, endpoint, input, shell_vars, &[]),
            center: top_center,
            right: top_right,
            style: top.style.clone(),
        };
        let status1_left = self
            .binding_text(&config.bindings.status1_left, endpoint, input, shell_vars)
            .unwrap_or_default();
        let bottom = config.chrome.bottom.as_ref().map(|bottom| RuleChrome {
            fill: bottom.fill.clone(),
            left: self.expand(&bottom.left, endpoint, input, shell_vars, &[]),
            center: self.expand(&bottom.center, endpoint, input, shell_vars, &[]),
            right: self.expand(&bottom.right, endpoint, input, shell_vars, &[]),
            style: bottom.style.clone(),
        });
        let chrome = DockChrome {
            blank_before: blank_leader(config.chrome.blank_before, self.last_transcript_blank),
            top,
            bottom,
        };
        let status2_left = self
            .binding_text(&config.bindings.status2_left, endpoint, input, shell_vars)
            .unwrap_or_default();
        let status2_right = self
            .binding_text(&config.bindings.status2_right, endpoint, input, shell_vars)
            .unwrap_or_default();
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                stream_partial: self.stream.partial(),
                help: &mut self.help,
                composer,
                order: &config.dock_order,
                reserve_status2: true,
                status1_left: &status1_left,
                status1_right: &status1_right,
                status2_left: &status2_left,
                status2_right: &status2_right,
                character_mode: input.character_mode,
                chrome,
            },
        )
    }
}
