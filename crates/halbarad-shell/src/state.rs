use std::collections::HashMap;
use std::error::Error;

use halbarad_input::{
    Completion, Composer, ComposerView, InputHistory, LiveCursor, display_width, right_align,
};
use halbarad_renderer::{
    CrosstermTerminal, DockChrome, DockContent, DockView, HelpPane, PinnedRenderer, RuleChrome,
    render_dock,
};

use super::stream::StreamBuffer;

use halbarad_engine::{
    CharVitals, GmcpView, PromptEchoPolicy, RoomChars, RoomValue, ShellAction, VITALS_FIELDS,
};

use super::config::{ShellConfig, expand_template};
use super::keymap::InputAction;
use super::prompt::{LivePrompt, PromptTracker};
use super::status::format_status;

const BUSY_TICKS_PER_FRAME: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputOutcome {
    Continue,
    Quit,
    Submit,
}

pub(super) struct InputState {
    pub(super) composer: Composer,
    pub(super) history: InputHistory,
    prompt: PromptTracker,
    pub(super) prompt_echo: PromptEchoPolicy,
    pub(super) secret: bool,
    pub(super) character_mode: bool,
    pub(super) completion: Option<Completion>,
}

pub(super) struct DisplayState {
    pub(super) renderer: PinnedRenderer<CrosstermTerminal>,
    pub(super) help: HelpPane,
    pub(super) stream: StreamBuffer,
    pub(super) status: String,
    ready: bool,
    busy_frame: usize,
    busy_ticks: u8,
    gmcp: GmcpView,
    mud_name: Option<String>,
    title: Option<String>,
    last_transcript_blank: bool,
}

pub(super) struct ShellState {
    endpoint: String,
    config: ShellConfig,
    pub(super) input: InputState,
    pub(super) display: DisplayState,
    pub(super) pending_gmcp: Vec<String>,
}

impl ShellState {
    pub(super) fn new(endpoint: &str, config: ShellConfig) -> Result<Self, Box<dyn Error>> {
        let mut state = Self {
            endpoint: endpoint.to_owned(),
            input: InputState {
                composer: Composer::new(),
                history: InputHistory::new(),
                prompt: PromptTracker::default(),
                prompt_echo: PromptEchoPolicy::default(),
                secret: false,
                character_mode: false,
                completion: None,
            },
            display: DisplayState {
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
            },
            pending_gmcp: Vec::new(),
            config,
        };
        state.refresh_title()?;
        Ok(state)
    }

    pub(super) fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::Prompt(prompt) => self.input.prompt.receive(prompt),
            ShellAction::PromptLine(line) => {
                if !self.input.prompt.is_committed(line.generation) {
                    self.push_text(&line.text)?;
                }
            }
            ShellAction::ClearPrompt => self.input.prompt.clear(),
            ShellAction::Readiness(ready) => {
                if self.display.ready != ready {
                    self.display.ready = ready;
                    self.display.busy_frame = 0;
                    self.display.busy_ticks = 0;
                }
            }
            ShellAction::SetPromptEcho(policy) => self.input.prompt_echo = policy,
            ShellAction::Secret(enabled) => {
                if self.input.secret == enabled {
                    return Ok(true);
                }
                self.input.secret = enabled;
                self.input.completion = None;
                self.input.composer.set_sensitive(enabled);
                self.display.status = if enabled {
                    "password input (masked)".to_owned()
                } else {
                    "secret input ended".to_owned()
                };
            }
            ShellAction::CharacterMode(enabled) => {
                self.input.character_mode = enabled;
                self.input.completion = None;
                if enabled {
                    self.input.secret = false;
                    self.input.composer.set_sensitive(false);
                    self.input.composer.clear();
                }
            }
            ShellAction::StreamChunk(chunk) => self.apply_stream_chunk(&chunk)?,
            ShellAction::EndStream => {
                let remaining = self.display.stream.finish();
                if !remaining.is_empty() {
                    self.push_history_lines(remaining)?;
                }
            }
            ShellAction::Gmcp(view) => {
                self.display.gmcp = view;
                self.refresh_title()?;
            }
            ShellAction::MudName(name) => {
                self.display.mud_name = Some(name);
                self.refresh_title()?;
            }
            // Parsed for a future chat surface; never write channel text to the
            // transcript implicitly.
            ShellAction::CommText(_) => {}
            ShellAction::Status(status) => self.display.status = format_status(status),
            ShellAction::SendGmcp(message) => self.pending_gmcp.push(message),
            ShellAction::SubmitInput(_) | ShellAction::SubmitSecret => {}
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn has_completion(&self) -> bool {
        Completion::from_sources(
            self.input.composer.text(),
            self.input.composer.cursor(),
            self.config.completions.iter().map(String::as_str),
            self.input.history.entries(),
        )
        .is_some()
    }

    fn complete(&mut self) {
        if let Some(completion) = self.input.completion.as_mut() {
            let (range, candidate) = completion.select_next();
            self.input.composer.replace_range(range, &candidate);
            return;
        }

        let Some(mut completion) = Completion::from_sources(
            self.input.composer.text(),
            self.input.composer.cursor(),
            self.config.completions.iter().map(String::as_str),
            self.input.history.entries(),
        ) else {
            return;
        };
        let (range, candidate) = completion.select_next();
        self.input.composer.replace_range(range, &candidate);
        self.input.completion = Some(completion);
    }

    pub(super) fn apply_input_action(&mut self, action: InputAction) -> InputOutcome {
        use InputAction::*;

        if !matches!(action, Tab | Escape) {
            self.input.completion = None;
        }

        match action {
            Quit => return InputOutcome::Quit,
            Submit => return InputOutcome::Submit,
            ToggleHelp => self.display.help.toggle(),
            HelpPageUp => self.display.help.scroll_up(5),
            HelpPageDown => self.display.help.scroll_down(5),
            MoveHome => self.input.composer.move_home(),
            MoveHomeSelecting => self.input.composer.move_home_selecting(),
            MoveEnd => self.input.composer.move_end(),
            MoveEndSelecting => self.input.composer.move_end_selecting(),
            MoveLeft => {
                self.input.composer.move_left();
            }
            MoveLeftSelecting => {
                self.input.composer.move_left_selecting();
            }
            MoveRight => {
                self.input.composer.move_right();
            }
            MoveRightSelecting => {
                self.input.composer.move_right_selecting();
            }
            MoveWordLeft => self.input.composer.move_word_left(),
            MoveWordLeftSelecting => self.input.composer.move_word_left_selecting(),
            MoveWordRight => self.input.composer.move_word_right(),
            MoveWordRightSelecting => self.input.composer.move_word_right_selecting(),
            MoveUp => {
                if !self.input.composer.move_up()
                    && let Some(text) = self
                        .input
                        .history
                        .previous_entry(self.input.composer.text())
                {
                    self.input.composer.set_text(&text);
                }
            }
            MoveUpSelecting => {
                self.input.composer.move_up_selecting();
            }
            MoveDown => {
                if !self.input.composer.move_down()
                    && let Some(text) = self.input.history.next_entry()
                {
                    self.input.composer.set_text(&text);
                }
            }
            MoveDownSelecting => {
                self.input.composer.move_down_selecting();
            }
            HistoryPrevious => {
                if let Some(text) = self
                    .input
                    .history
                    .previous_entry(self.input.composer.text())
                {
                    self.input.composer.set_text(&text);
                }
            }
            HistoryNext => {
                if let Some(text) = self.input.history.next_entry() {
                    self.input.composer.set_text(&text);
                }
            }
            Tab => {
                if self.input.composer.is_empty()
                    || (self.input.history.is_navigating() && !self.has_completion())
                {
                    self.input.completion = None;
                    if let Some(text) = self
                        .input
                        .history
                        .previous_entry(self.input.composer.text())
                    {
                        self.input.composer.set_text(&text);
                    }
                } else {
                    self.complete();
                }
            }
            DeleteWordLeft => {
                self.input.composer.delete_word_left();
            }
            DeleteWordRight => {
                self.input.composer.delete_word_right();
            }
            DeleteToStart => {
                self.input.composer.delete_to_start();
            }
            DeleteToEnd => {
                self.input.composer.delete_to_end();
            }
            Undo => {
                self.input.composer.undo();
            }
            Redo => {
                self.input.composer.redo();
            }
            InsertNewline => self.input.composer.insert_char('\n'),
            InsertChar(ch) => self.input.composer.insert_char(ch),
            Backspace => {
                self.input.composer.backspace();
            }
            Delete => {
                self.input.composer.delete();
            }
            Escape => {
                if self.input.completion.take().is_some() {
                } else if self.input.secret {
                    self.input.secret = false;
                    self.input.composer.set_sensitive(false);
                    self.display.status = "password input cancelled".to_owned();
                } else if self.input.composer.selection_range().is_some() {
                    self.input.composer.clear_selection();
                } else {
                    self.input.composer.clear();
                }
            }
        }
        InputOutcome::Continue
    }

    pub(super) fn tick_busy(&mut self) -> bool {
        if self.display.ready || self.config.busy_frames.len() <= 1 {
            return false;
        }
        self.display.busy_ticks = (self.display.busy_ticks + 1) % BUSY_TICKS_PER_FRAME;
        if self.display.busy_ticks != 0 {
            return false;
        }
        self.display.busy_frame = self.display.busy_frame.wrapping_add(1);
        true
    }

    pub(super) fn apply_stream_chunk(&mut self, chunk: &str) -> Result<(), Box<dyn Error>> {
        self.display.stream.push_chunk(chunk);
        let complete = self.display.stream.take_complete();
        if !complete.is_empty() {
            self.push_history_lines(complete)?;
        }
        Ok(())
    }

    pub(super) fn push_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        let lines = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>();
        self.push_history_lines(lines)?;
        Ok(())
    }

    fn push_history_lines(&mut self, lines: Vec<String>) -> Result<(), Box<dyn Error>> {
        if lines.is_empty() {
            return Ok(());
        }
        self.display.last_transcript_blank = lines.last().is_some_and(|line| is_blank_line(line));
        let dock = self.compose();
        self.display
            .renderer
            .push_history_with_live(&lines, dock.lines, Some(dock.cursor))?;
        Ok(())
    }

    pub(super) fn take_echo_prompt(&mut self) -> Option<LivePrompt> {
        self.input.prompt.take()
    }

    pub(super) fn echo_prompt(&mut self, prompt: &LivePrompt) -> Result<(), Box<dyn Error>> {
        if self.input.prompt_echo != PromptEchoPolicy::Off {
            self.push_text(&prompt.text)?;
        }
        Ok(())
    }

    fn mode(&self) -> &'static str {
        if self.input.character_mode {
            "character"
        } else if self.input.secret {
            "secret"
        } else {
            "line"
        }
    }

    fn expand(&self, template: &str) -> String {
        expand_template(
            template,
            &[
                ("endpoint", &self.endpoint),
                ("status", &self.display.status),
                ("mode", self.mode()),
                ("prompt", self.input.prompt.text().unwrap_or("")),
            ],
        )
    }

    pub(super) fn input_leader_text(&self) -> String {
        self.expand(&self.config.input_leader)
    }

    pub(super) fn take_gmcp(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_gmcp)
    }

    fn title_text(&self) -> String {
        let name = self
            .display
            .gmcp
            .char_name
            .as_ref()
            .and_then(|name| name.label());
        title_label(
            &self.config.title_template,
            &self.display.gmcp.room_chars,
            self.display.mud_name.as_deref(),
            name,
            self.display.gmcp.vitals.as_ref(),
        )
    }

    fn refresh_title(&mut self) -> Result<(), Box<dyn Error>> {
        let title = self.title_text();
        if self.display.title.as_deref() != Some(title.as_str()) {
            self.display.renderer.set_title(&title)?;
            self.display.title = Some(title);
        }
        Ok(())
    }

    pub(super) fn reset_title(&mut self) -> Result<(), Box<dyn Error>> {
        let title = title_label(
            &self.config.title_template,
            &RoomChars::default(),
            None,
            None,
            None,
        );
        if self.display.title.as_deref() != Some(title.as_str()) {
            self.display.renderer.set_title(&title)?;
            self.display.title = Some(title);
        }
        Ok(())
    }

    fn name_text(&self) -> Option<String> {
        self.display
            .gmcp
            .char_name
            .as_ref()
            .and_then(|name| name.label())
            .map(|name| name_label(&self.config.name_template, name))
            .filter(|name| !name.is_empty())
    }

    fn room_chars_text(&self) -> Option<String> {
        let text = room_chars_label(
            &self.config.room_chars_template,
            &self.display.gmcp.room_chars,
        );
        (!text.is_empty()).then_some(text)
    }

    fn conditions_text(&self) -> Option<String> {
        if self.display.gmcp.conditions.is_empty() {
            return None;
        }
        let labels = self.display.gmcp.conditions.labels().join(" ");
        Some(expand_template(
            &self.config.conditions_template,
            &[("conditions", &labels)],
        ))
    }

    fn vitals_text(&self) -> Option<String> {
        self.display
            .gmcp
            .vitals
            .as_ref()
            .filter(|vitals| !vitals.is_empty())
            .map(|vitals| vitals_label(&self.config.vitals_template, vitals))
    }

    pub(super) fn split_input(&self, line: &str) -> Vec<String> {
        split_compound_input(line, self.config.compound_delimiter)
    }

    fn status_text(&self) -> String {
        self.expand(&self.config.status)
    }

    pub(super) fn banner_text(&self) -> String {
        self.expand(&self.config.banner)
    }

    fn busy_indicator(&self) -> Option<String> {
        if self.display.ready {
            return None;
        }
        let frames = &self.config.busy_frames;
        frames
            .get(self.display.busy_frame % frames.len().max(1))
            .map(|frame| {
                format!(
                    "\x1b[2m{}\x1b[0m",
                    right_align(frame, self.config.busy_width)
                )
            })
    }

    pub(super) fn compose(&mut self) -> DockView {
        let size = self.display.renderer.size();
        let width = size.cols as usize;
        let leader = if self.input.secret {
            self.expand(&self.config.secret_leader)
        } else {
            self.input_leader_text()
        };
        let composer = if self.input.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if self.input.secret {
            self.input.composer.render_masked(&leader, width, '*')
        } else {
            self.input.composer.render(&leader, width)
        };
        let completion = self
            .input
            .completion
            .as_ref()
            .map(completion_line)
            .map(|line| expand_template(&self.config.completion_template, &[("completion", &line)]))
            .filter(|line| !line.is_empty());
        let status = self.status_text();
        let top = &self.config.chrome.top;
        let top_center = self.expand(&top.center);
        let mut top_right = self.expand(&top.right);
        if let Some(completion) = completion.as_deref() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(completion);
        } else if let Some(name) = self.name_text() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(&name);
        }
        let top = RuleChrome {
            fill: top.fill.clone(),
            left: self.expand(&top.left),
            center: top_center,
            right: top_right,
            style: top.style.clone(),
        };
        let mut status_left = self.vitals_text().unwrap_or_default();
        if let Some(conditions) = self
            .conditions_text()
            .filter(|conditions| !conditions.is_empty())
        {
            if !status_left.is_empty() {
                status_left.push(' ');
            }
            status_left.push_str(&conditions);
        }
        let bottom = self.config.chrome.bottom.as_ref().map(|bottom| {
            let mut right = self.expand(&bottom.right);
            if let Some(indicator) = self.busy_indicator() {
                if !right.is_empty() {
                    right.push(' ');
                }
                right.push_str(&indicator);
            }
            RuleChrome {
                fill: bottom.fill.clone(),
                left: self.expand(&bottom.left),
                center: self.expand(&bottom.center),
                right,
                style: bottom.style.clone(),
            }
        });
        let chrome = DockChrome {
            blank_before: blank_leader(
                self.config.chrome.blank_before,
                self.display.last_transcript_blank,
            ),
            top,
            bottom,
        };
        let status2 = self.room_chars_text().unwrap_or_default();
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                stream_partial: self.display.stream.partial(),
                help: &mut self.display.help,
                composer,
                order: &self.config.dock_order,
                status2: Some(&status2),
                status_left: &status_left,
                status: &status,
                character_mode: self.input.character_mode,
                chrome,
            },
        )
    }
}

fn combine_prompt_input(prompt: &str, input: &str) -> String {
    let mut line = prompt.to_owned();
    if !line.chars().next_back().is_some_and(char::is_whitespace) {
        line.push(' ');
    }
    line.push_str(input);
    line
}

const HIDDEN_MARKER: char = 'H';
const TARGET_MARKER: char = '\u{f04fe}';
const FIGHTING_MARKER: char = '\u{f0787}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RoomCharOrder {
    Target,
    FightingYou,
    Fighting,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fighting {
    None,
    You,
    Other,
}

fn room_chars_label(template: &str, chars: &RoomChars) -> String {
    let mut groups: HashMap<String, (usize, u64, RoomCharOrder)> = HashMap::new();
    for (id, character) in chars.iter() {
        let Some(RoomValue::Text(name)) = character.get("name") else {
            continue;
        };
        let target = has_flag(character, "opponent");
        let fighting = match character.get("fighting") {
            Some(RoomValue::Text(target)) if target == "you" => Fighting::You,
            Some(RoomValue::Text(target)) if !target.is_empty() => Fighting::Other,
            Some(RoomValue::Number(_)) => Fighting::Other,
            _ => Fighting::None,
        };
        let mut label = String::new();
        if target {
            label.push(TARGET_MARKER);
        }
        label.push_str(name);
        let mut marks = String::new();
        if has_flag(character, "hidden") {
            marks.push(HIDDEN_MARKER);
        }
        if fighting != Fighting::None {
            marks.push(FIGHTING_MARKER);
            if fighting == Fighting::You {
                marks.push_str("YOU");
            }
        }
        if !marks.is_empty() {
            label.push(' ');
            label.push_str(&marks);
        }
        let order = match (target, fighting) {
            (true, _) => RoomCharOrder::Target,
            (false, Fighting::You) => RoomCharOrder::FightingYou,
            (false, Fighting::Other) => RoomCharOrder::Fighting,
            (false, Fighting::None) => RoomCharOrder::Default,
        };
        groups
            .entry(label)
            .and_modify(|(count, _, _)| *count += 1)
            .or_insert((1, id, order));
    }
    if groups.is_empty() {
        return String::new();
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(_, (_, id, order))| (*order, *id));
    let names = groups
        .into_iter()
        .map(|(label, (count, _, _))| {
            if count > 1 {
                format!("{count}x {label}")
            } else {
                label
            }
        })
        .collect::<Vec<_>>();
    expand_template(template, &[("chars", &names.join(", "))])
}

fn mud_label(name: &str) -> &str {
    name.split_once(" - ")
        .map_or(name, |(short, _)| short)
        .trim()
}

fn title_label(
    template: &str,
    chars: &RoomChars,
    mud: Option<&str>,
    name: Option<&str>,
    vitals: Option<&CharVitals>,
) -> String {
    let attackers = attacker_names(chars);
    let attacker_count = attackers.len().to_string();
    let attackers = attackers.join(", ");
    let combat = if attackers.is_empty() { "" } else { " ⚔YOU" };
    let threat = if attackers.is_empty() {
        String::new()
    } else {
        format!("[{attackers}{combat}] ")
    };
    let mud = mud.map(mud_label);
    let mud_suffix = mud.map(|mud| format!(" - {mud}")).unwrap_or_default();
    let mud = mud.unwrap_or("");
    let name_suffix = name.map(|name| format!(" - {name}")).unwrap_or_default();
    let name = name.unwrap_or("");
    let hp = vital_value(vitals, "hp");
    let hp_string = vital_value(vitals, "hp-string");
    let maxhp = vital_value(vitals, "maxhp");
    let mana = vital_value(vitals, "mana");
    let mana_string = vital_value(vitals, "mana-string");
    let maxmana = vital_value(vitals, "maxmana");
    let moves = vital_value(vitals, "mp");
    let moves_string = vital_value(vitals, "mp-string");
    let maxmoves = vital_value(vitals, "maxmp");
    let vitals = [
        vital_summary("HP", hp_string.as_deref(), hp.as_deref(), maxhp.as_deref()),
        vital_summary(
            "Mana",
            mana_string.as_deref(),
            mana.as_deref(),
            maxmana.as_deref(),
        ),
        vital_summary(
            "Moves",
            moves_string.as_deref(),
            moves.as_deref(),
            maxmoves.as_deref(),
        ),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    let vitals_suffix = if vitals.is_empty() {
        String::new()
    } else {
        format!(" [{vitals}]")
    };
    expand_template(
        template,
        &[
            ("threat", &threat),
            ("combat", combat),
            ("attackers", &attackers),
            ("attacker_count", &attacker_count),
            ("mud", mud),
            ("mud_suffix", &mud_suffix),
            ("name", name),
            ("name_suffix", &name_suffix),
            ("hp", hp.as_deref().unwrap_or("")),
            ("hp-string", hp_string.as_deref().unwrap_or("")),
            ("maxhp", maxhp.as_deref().unwrap_or("")),
            ("mana", mana.as_deref().unwrap_or("")),
            ("mana-string", mana_string.as_deref().unwrap_or("")),
            ("maxmana", maxmana.as_deref().unwrap_or("")),
            ("moves", moves.as_deref().unwrap_or("")),
            ("mp-string", moves_string.as_deref().unwrap_or("")),
            ("maxmoves", maxmoves.as_deref().unwrap_or("")),
            ("vitals", &vitals),
            ("vitals_suffix", &vitals_suffix),
        ],
    )
}

fn vital_value(vitals: Option<&CharVitals>, key: &str) -> Option<String> {
    vitals
        .and_then(|vitals| vitals.get(key))
        .map(ToString::to_string)
        .filter(|value| !value.is_empty())
}

fn vital_summary(
    label: &str,
    description: Option<&str>,
    current: Option<&str>,
    max: Option<&str>,
) -> Option<String> {
    if let Some(description) = description {
        return Some(description.to_owned());
    }
    let current = current?;
    Some(match max {
        Some(max) => format!("{label} {current}/{max}"),
        None => format!("{label} {current}"),
    })
}

fn attacker_names(chars: &RoomChars) -> Vec<&str> {
    chars
        .iter()
        .filter_map(|(_, character)| {
            let RoomValue::Text(name) = character.get("name")? else {
                return None;
            };
            matches!(
                character.get("fighting"),
                Some(RoomValue::Text(target)) if target == "you"
            )
            .then_some(name.as_str())
        })
        .collect()
}

fn has_flag(character: &halbarad_engine::RoomChar, flag: &str) -> bool {
    matches!(
        character.get("flags"),
        Some(RoomValue::Array(flags)) if flags.iter().any(|value| value == flag)
    )
}

fn name_label(template: &str, name: &str) -> String {
    expand_template(template, &[("name", name)])
}

fn vitals_label(template: &str, vitals: &CharVitals) -> String {
    if vitals.is_empty() {
        return String::new();
    }
    let mut values = VITALS_FIELDS
        .iter()
        .map(|key| ((*key).to_owned(), String::new()))
        .collect::<Vec<_>>();
    for (key, value) in vitals.iter() {
        if let Some((_, slot)) = values.iter_mut().find(|(name, _)| name == key) {
            *slot = value.to_string();
        } else {
            values.push((key.to_owned(), value.to_string()));
        }
    }
    let variables = values
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect::<Vec<_>>();
    expand_template(template, &variables)
}

fn completion_line(completion: &Completion) -> String {
    let mut line = String::new();
    for (index, candidate) in completion.candidates().iter().enumerate() {
        if index > 0 {
            line.push_str("  ");
        }
        if index == completion.selected() {
            // Keep the muted carousel palette; underline only the selection.
            line.push_str("\x1b[4m");
            line.push_str(candidate);
            line.push_str("\x1b[24m");
        } else {
            line.push_str(candidate);
        }
    }
    line
}

fn blank_leader(configured: bool, transcript_ends_blank: bool) -> bool {
    configured && !transcript_ends_blank
}

fn is_blank_line(line: &str) -> bool {
    display_width(line) == 0
}

/// Fixed transcript marker. The configurable dock prompt must not leak into history.
const TRANSCRIPT_PROMPT: &str = "\x1b[36m>\x1b[0m ";

fn split_compound_input(line: &str, delimiter: char) -> Vec<String> {
    if !line.contains(delimiter) {
        return vec![line.to_owned()];
    }
    line.split(delimiter)
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn echo_plan(
    policy: PromptEchoPolicy,
    prompt: Option<&LivePrompt>,
    input: &str,
) -> (Option<String>, String) {
    let local = format!("{TRANSCRIPT_PROMPT}{input}");
    match (policy, prompt) {
        (PromptEchoPolicy::Inline, Some(prompt)) => {
            (None, combine_prompt_input(&prompt.text, input))
        }
        (PromptEchoPolicy::Separate, Some(prompt)) => (Some(prompt.text.clone()), local),
        _ => (None, local),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::Conditions;

    #[test]
    fn compound_input_splits_trimmed_nonempty_segments() {
        assert_eq!(
            split_compound_input("look; score ; ;say hi", ';'),
            ["look", "score", "say hi"]
        );
        assert_eq!(split_compound_input("say hi", ';'), ["say hi"]);
        assert!(split_compound_input(" ; ", ';').is_empty());
    }

    #[test]
    fn name_labels_use_the_configured_template() {
        assert_eq!(
            name_label("\x1b[2m{name}\x1b[0m", "Helfric"),
            "\x1b[2mHelfric\x1b[0m"
        );
    }

    #[test]
    fn title_labels_include_threat_mud_character_and_vitals() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":2,"name":"wolf","fighting":"you"},{"id":3,"name":"snake","fighting":"you"}]"#,
        )
        .unwrap();
        let vitals = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"maxhp":100,"mana":90,"maxmana":100,"mp":121,"maxmp":121}"#,
        )
        .unwrap();
        let template = "{threat}Halbarad{mud_suffix}{name_suffix}{vitals_suffix}";
        assert_eq!(
            title_label(
                template,
                &chars,
                Some("MUME"),
                Some("Aragorn"),
                Some(&vitals)
            ),
            "[wolf, snake ⚔YOU] Halbarad - MUME - Aragorn [HP 71/100 Mana 90/100 Moves 121/121]"
        );
        let descriptive = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"hp-string":"Fine","maxhp":100,"mana":90,"mana-string":"Warm","maxmana":100,"mp":121,"mp-string":"Tired","maxmp":121}"#,
        )
        .unwrap();
        assert_eq!(
            title_label(
                template,
                &chars,
                Some("MUME"),
                Some("Aragorn"),
                Some(&descriptive)
            ),
            "[wolf, snake ⚔YOU] Halbarad - MUME - Aragorn [Fine Warm Tired]"
        );
        assert_eq!(
            title_label(
                "{hp-string} {mana-string} {mp-string}",
                &RoomChars::default(),
                None,
                None,
                Some(&descriptive)
            ),
            "Fine Warm Tired"
        );
        assert_eq!(
            title_label(
                template,
                &RoomChars::default(),
                Some("MUME"),
                Some("Aragorn"),
                None
            ),
            "Halbarad - MUME - Aragorn"
        );
        assert_eq!(
            title_label(
                template,
                &RoomChars::default(),
                Some("MUME - Multi-Users in Middle-earth"),
                Some("Aragorn"),
                None
            ),
            "Halbarad - MUME - Aragorn"
        );
        assert_eq!(
            title_label(template, &RoomChars::default(), None, None, None),
            "Halbarad"
        );
        assert_eq!(
            title_label(
                "{attackers} ({attacker_count}) {mud}",
                &chars,
                Some("MUME"),
                None,
                None
            ),
            "wolf, snake (2) MUME"
        );
        assert_eq!(
            title_label(
                "{hp}/{maxhp} {mana}/{maxmana} {moves}/{maxmoves}",
                &RoomChars::default(),
                None,
                None,
                Some(&vitals)
            ),
            "71/100 90/100 121/121"
        );
    }

    #[test]
    fn collects_names_of_room_characters_fighting_you() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":1,"name":"a"},{"id":2,"name":"b","fighting":"you"},{"id":3,"name":"c","fighting":"you"},{"id":4,"name":"d","fighting":2}]"#,
        )
        .unwrap();
        assert_eq!(attacker_names(&chars), ["b", "c"]);
    }

    #[test]
    fn room_chars_label_folds_and_sorts_marked_chars() {
        let chars = halbarad_engine::gmcp::parse_room_chars_set(
            r#"[{"id":1,"name":"grey wolf"},{"id":2,"name":"rabbit"},{"id":3,"name":"grey wolf","fighting":"you"},{"id":4,"name":"grey wolf","fighting":"you"},{"id":5,"name":"boar","flags":["opponent"]},{"id":6,"name":"rat","fighting":7},{"id":7,"name":"guard","flags":["hidden"]},{"id":8,"name":"guard","flags":["hidden"]}]"#,
        )
        .unwrap();
        assert_eq!(
            room_chars_label("room: {chars}", &chars),
            "room: \u{f04fe}boar, 2x grey wolf \u{f0787}YOU, rat \u{f0787}, grey wolf, rabbit, 2x guard H"
        );
    }

    #[test]
    fn conditions_labels_use_template() {
        let conditions = Conditions {
            poison: true,
            snared: true,
            hungry: true,
            ..Conditions::default()
        };
        assert_eq!(
            expand_template(
                "\x1b[2m{conditions}\x1b[0m",
                &[("conditions", &conditions.labels().join(" "))]
            ),
            "\x1b[2msnared poison hungry\x1b[0m"
        );
    }

    #[test]
    fn empty_vitals_hide_the_status_text() {
        assert_eq!(
            vitals_label("{mood} {position}", &CharVitals::default()),
            ""
        );
    }

    #[test]
    fn vitals_labels_expose_every_field() {
        let vitals = halbarad_engine::gmcp::parse_char_vitals(
            r#"{"hp":71,"maxhp":100,"mana-string":"fine","mp":121,"maxmp":121,"xp":937072,"position":"standing","weather":null}"#,
        )
        .unwrap();
        assert_eq!(
            vitals_label(
                "HP {hp}/{maxhp}  Mana {mana-string}  MV {mp}/{maxmp}  XP {xp}  {position}{weather}",
                &vitals
            ),
            "HP 71/100  Mana fine  MV 121/121  XP 937072  standing"
        );
    }

    #[test]
    fn busy_width_pads_and_clips_frames() {
        assert_eq!(right_align("◉", 4), "   ◉");
        assert_eq!(right_align("abcdef", 4), "abcd");
    }

    #[test]
    fn completion_selection_is_underlined() {
        let completion = Completion::from_sources("lo", 2, ["look", "loot"], []).unwrap();
        assert_eq!(completion_line(&completion), "\x1b[4mlook\x1b[24m  loot");
    }

    #[test]
    fn blank_leader_is_skipped_after_blank_transcript() {
        assert!(blank_leader(true, false));
        assert!(!blank_leader(true, true));
        assert!(!blank_leader(false, false));
        assert!(is_blank_line(""));
        assert!(is_blank_line("\x1b[0m"));
        assert!(!is_blank_line("text"));
    }

    #[test]
    fn echo_policy_plans_inline_separate_and_off() {
        let prompt = LivePrompt {
            text: "HP: 100>".to_owned(),
            generation: 1,
        };
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, Some(&prompt), "look"),
            (None, "HP: 100> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Separate, Some(&prompt), "look"),
            (
                Some("HP: 100>".to_owned()),
                format!("{TRANSCRIPT_PROMPT}look")
            )
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Off, Some(&prompt), "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, None, "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
    }
}
