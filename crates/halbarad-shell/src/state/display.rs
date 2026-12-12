//! Display state and display-only behavior.

use std::collections::BTreeMap;
use std::error::Error;

use halbarad_engine::GmcpView;
use halbarad_input::{ComposerView, LiveCursor};
use halbarad_renderer::{
    CrosstermTerminal, DockChrome, DockContent, DockView, HelpPane, PinnedRenderer, RuleChrome,
    render_dock,
};

use crate::chrome::{
    blank_leader, completion_line, conditions_label, name_label, room_chars_label_with_room,
    title_label_with_room, vitals_label,
};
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
    pub(crate) gmcp: GmcpView,
    pub(crate) mud_name: Option<String>,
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
            gmcp: GmcpView::default(),
            mud_name: None,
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
        if !config.bindings.title.is_empty() {
            return self.expand(&config.bindings.title, endpoint, input, shell_vars);
        }
        let name = self.gmcp.char_name.as_ref().and_then(|name| name.label());
        title_label_with_room(
            &config.title_template,
            &self.gmcp.room_chars,
            self.gmcp.room_info.as_ref(),
            self.mud_name.as_deref(),
            name,
            self.gmcp.vitals.as_ref(),
        )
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

    pub(super) fn reset_title(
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

    pub(super) fn name_text(&self, config: &ShellConfig) -> Option<String> {
        self.gmcp
            .char_name
            .as_ref()
            .and_then(|name| name.label())
            .map(|name| name_label(&config.name_template, name))
            .filter(|name| !name.is_empty())
    }

    pub(super) fn room_chars_text(&self, config: &ShellConfig) -> Option<String> {
        let text = room_chars_label_with_room(
            &config.room_chars_template,
            &self.gmcp.room_chars,
            self.gmcp.room_info.as_ref(),
        );
        (!text.is_empty()).then_some(text)
    }

    pub(super) fn conditions_text(&self, config: &ShellConfig) -> Option<String> {
        if self.gmcp.conditions.is_empty() {
            return None;
        }
        Some(conditions_label(
            &config.conditions_template,
            &self.gmcp.conditions,
        ))
    }

    pub(super) fn vitals_text(&self, config: &ShellConfig) -> Option<String> {
        self.gmcp
            .vitals
            .as_ref()
            .filter(|vitals| !vitals.is_empty())
            .map(|vitals| vitals_label(&config.vitals_template, vitals))
    }
}

impl DisplayState {
    fn expand(
        &self,
        template: &str,
        endpoint: &str,
        input: &InputState,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        let mut variables = vec![
            ("endpoint", endpoint),
            ("status", self.status.as_str()),
            ("mode", input.mode()),
            ("prompt", input.prompt_text()),
        ];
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
        (!template.is_empty()).then(|| self.expand(template, endpoint, input, shell_vars))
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
            self.expand(&config.input_leader, endpoint, input, shell_vars)
        )
    }

    fn status_text(
        &self,
        endpoint: &str,
        input: &InputState,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        self.expand(&config.status, endpoint, input, shell_vars)
    }

    pub(super) fn banner_text(
        &self,
        endpoint: &str,
        input: &InputState,
        config: &ShellConfig,
        shell_vars: &BTreeMap<String, String>,
    ) -> String {
        self.expand(&config.banner, endpoint, input, shell_vars)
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
                self.expand(&config.secret_leader, endpoint, input, shell_vars)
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
            .map(|line| expand_template(&config.completion_template, &[("completion", &line)]))
            .filter(|line| !line.is_empty());
        let status = self
            .binding_text(&config.bindings.status_right, endpoint, input, shell_vars)
            .unwrap_or_else(|| self.status_text(endpoint, input, config, shell_vars));
        let top = &config.chrome.top;
        let top_center = self.expand(&top.center, endpoint, input, shell_vars);
        let mut top_right = self.expand(&top.right, endpoint, input, shell_vars);
        if let Some(completion) = completion.as_deref() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(completion);
        } else if let Some(name) = self.name_text(config) {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(&name);
        }
        let top = RuleChrome {
            fill: top.fill.clone(),
            left: self.expand(&top.left, endpoint, input, shell_vars),
            center: top_center,
            right: top_right,
            style: top.style.clone(),
        };
        let status_left = if let Some(bound) =
            self.binding_text(&config.bindings.status_left, endpoint, input, shell_vars)
        {
            bound
        } else {
            let mut status_left = self.vitals_text(config).unwrap_or_default();
            if let Some(conditions) = self
                .conditions_text(config)
                .filter(|conditions| !conditions.is_empty())
            {
                if !status_left.is_empty() {
                    status_left.push(' ');
                }
                status_left.push_str(&conditions);
            }
            status_left
        };
        let bottom = config.chrome.bottom.as_ref().map(|bottom| RuleChrome {
            fill: bottom.fill.clone(),
            left: self.expand(&bottom.left, endpoint, input, shell_vars),
            center: self.expand(&bottom.center, endpoint, input, shell_vars),
            right: self.expand(&bottom.right, endpoint, input, shell_vars),
            style: bottom.style.clone(),
        });
        let chrome = DockChrome {
            blank_before: blank_leader(config.chrome.blank_before, self.last_transcript_blank),
            top,
            bottom,
        };
        let status2 = self
            .binding_text(&config.bindings.status2, endpoint, input, shell_vars)
            .unwrap_or_else(|| self.room_chars_text(config).unwrap_or_default());
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                stream_partial: self.stream.partial(),
                help: &mut self.help,
                composer,
                order: &config.dock_order,
                reserve_status2: true,
                status2: &status2,
                status_left: &status_left,
                status: &status,
                character_mode: input.character_mode,
                chrome,
            },
        )
    }
}
