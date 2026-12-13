//! Live dock composition: stream tail, chrome rule, composer, help, and status.

use halbarad_input::{
    ComposerView, LiveCursor, display_width, right_align, truncate_to_width, wrap_to_width,
};

use crate::help::HelpPane;

/// Styled horizontal rule and labels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleChrome {
    /// Fill character; an empty string renders labels without a visible line.
    pub fill: String,
    pub left: String,
    pub center: String,
    pub right: String,
    pub style: String,
}

impl Default for RuleChrome {
    fn default() -> Self {
        Self {
            fill: "─".to_owned(),
            left: String::new(),
            center: String::new(),
            right: String::new(),
            style: "\x1b[2m".to_owned(),
        }
    }
}

/// Chrome for the dock rules above and below the composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockChrome {
    pub blank_before: bool,
    pub top: RuleChrome,
    pub bottom: Option<RuleChrome>,
}

impl Default for DockChrome {
    fn default() -> Self {
        Self {
            blank_before: true,
            top: RuleChrome::default(),
            bottom: Some(RuleChrome::default()),
        }
    }
}

/// Ordered sections of the live dock below the stream/help area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSlot {
    Chrome1,
    Input,
    Chrome2,
    Status1,
    Status2,
}

/// Default dock order; preserves the established layout.
pub const DEFAULT_DOCK_ORDER: &[DockSlot] = &[
    DockSlot::Chrome1,
    DockSlot::Input,
    DockSlot::Chrome2,
    DockSlot::Status1,
    DockSlot::Status2,
];

/// A dock order that is guaranteed to contain exactly one input slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockOrder {
    slots: Vec<DockSlot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockOrderError {
    MissingInput,
    DuplicateInput,
}

impl std::fmt::Display for DockOrderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingInput => f.write_str("dock order requires exactly one input slot"),
            Self::DuplicateInput => f.write_str("dock order contains more than one input slot"),
        }
    }
}

impl std::error::Error for DockOrderError {}

impl DockOrder {
    pub fn new(slots: impl IntoIterator<Item = DockSlot>) -> Result<Self, DockOrderError> {
        let slots: Vec<_> = slots.into_iter().collect();
        let input_count = slots
            .iter()
            .filter(|slot| **slot == DockSlot::Input)
            .count();
        match input_count {
            0 => Err(DockOrderError::MissingInput),
            1 => Ok(Self { slots }),
            _ => Err(DockOrderError::DuplicateInput),
        }
    }

    pub fn slots(&self) -> &[DockSlot] {
        &self.slots
    }
}

impl Default for DockOrder {
    fn default() -> Self {
        Self::new(DEFAULT_DOCK_ORDER.iter().copied())
            .expect("DEFAULT_DOCK_ORDER contains exactly one Input slot")
    }
}

/// Content supplied by the shell for one dock frame.
pub struct DockContent<'a> {
    pub stream_partial: &'a str,
    pub help: &'a mut HelpPane,
    pub composer: ComposerView,
    pub order: &'a DockOrder,
    /// Whether Status2 owns a row even when its text is empty.
    pub reserve_status2: bool,
    pub status1_left: &'a str,
    pub status1_right: &'a str,
    pub status2_left: &'a str,
    pub status2_right: &'a str,
    pub character_mode: bool,
    pub chrome: DockChrome,
}

/// Rendered live tail and terminal cursor position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockView {
    pub lines: Vec<String>,
    pub cursor: LiveCursor,
}

/// Compose the live dock for the given terminal size.
///
/// The shell supplies content, order, and policy; this function owns wrapping,
/// row reservation, chrome rendering, help sizing, and cursor placement.
pub fn render_dock(width: usize, height: usize, content: DockContent<'_>) -> DockView {
    let stream_rows = if content.stream_partial.is_empty() {
        Vec::new()
    } else {
        wrap_to_width(content.stream_partial, width)
    };
    let rule = render_rule(width, &content.chrome.top);
    let bottom_rule = content
        .chrome
        .bottom
        .as_ref()
        .map(|chrome| render_rule(width, chrome));

    let slot_rows = |slot: DockSlot| match slot {
        DockSlot::Chrome1 => 1,
        DockSlot::Input => content.composer.lines.len(),
        DockSlot::Chrome2 => usize::from(bottom_rule.is_some()),
        DockSlot::Status1 => 1,
        DockSlot::Status2 => usize::from(content.reserve_status2),
    };
    let dock_rows = usize::from(content.chrome.blank_before)
        + content
            .order
            .slots()
            .iter()
            .copied()
            .map(slot_rows)
            .sum::<usize>();
    let reserved = stream_rows.len() + dock_rows;
    let max_help = height.saturating_sub(reserved + 1);
    let help_rows = content.help.render(width, max_help);

    let mut lines = stream_rows;
    lines.extend(help_rows);
    if content.chrome.blank_before {
        lines.push(String::new());
    }

    let mut input_line = None;
    let mut chrome1_line = None;
    for slot in content.order.slots().iter().copied() {
        match slot {
            DockSlot::Chrome1 => {
                chrome1_line = Some(lines.len());
                lines.push(rule.clone());
            }
            DockSlot::Input => {
                if input_line.is_none() {
                    input_line = Some(lines.len());
                    lines.extend(content.composer.lines.iter().cloned());
                }
            }
            DockSlot::Chrome2 => {
                if let Some(bottom_rule) = &bottom_rule {
                    lines.push(bottom_rule.clone());
                }
            }
            DockSlot::Status1 => {
                lines.push(status_line(
                    width,
                    content.status1_left,
                    content.status1_right,
                ));
            }
            DockSlot::Status2 => {
                if content.reserve_status2 {
                    lines.push(status_line(
                        width,
                        content.status2_left,
                        content.status2_right,
                    ));
                }
            }
        }
    }

    let input_line = input_line.expect("DockOrder guarantees exactly one Input slot");
    let cursor_row = if content.character_mode {
        chrome1_line.unwrap_or(input_line)
    } else {
        input_line + content.composer.cursor.row as usize
    };
    let cursor_col = if content.character_mode {
        display_width(&rule).saturating_sub(1)
    } else {
        content.composer.cursor.col as usize
    };

    DockView {
        lines,
        cursor: LiveCursor {
            row: cursor_row as u16,
            col: cursor_col as u16,
        },
    }
}

fn status_line(width: usize, left: &str, right: &str) -> String {
    let left = left.trim_end();
    let right = right.trim_end();
    if left.is_empty() {
        return right_align(right, width);
    }
    if right.is_empty() {
        return left.to_owned();
    }

    let left = truncate_to_width(left, width);
    let left_width = display_width(left);
    let right = truncate_to_width(right, width.saturating_sub(left_width + 1));
    let right_width = display_width(right);
    let gap = width.saturating_sub(left_width + right_width);
    format!("{left}{}{right}", " ".repeat(gap))
}

fn render_rule(width: usize, chrome: &RuleChrome) -> String {
    let fill = chrome.fill.chars().next().unwrap_or(' ').to_string();
    let style = if chrome.style.is_empty() {
        String::new()
    } else {
        chrome.style.clone()
    };
    let reset = if style.is_empty() {
        String::new()
    } else {
        "\x1b[0m".to_owned()
    };
    let fill_segment = |cells: usize| {
        if cells == 0 {
            String::new()
        } else {
            format!("{style}{}{reset}", fill.repeat(cells))
        }
    };
    let left = chrome.left.trim_end();
    let center = chrome.center.trim_end();
    let right = chrome.right.trim_end();

    if left.is_empty() && center.is_empty() && right.is_empty() {
        return fill_segment(width);
    }

    let left_width = display_width(left);
    let center_width = display_width(center);
    let right_width = display_width(right);
    let label_width = left_width + center_width + right_width;
    let spaces = usize::from(!left.is_empty())
        + usize::from(!center.is_empty()) * 2
        + usize::from(!right.is_empty());
    let minimum_fill = usize::from(!center.is_empty());
    if label_width + spaces + minimum_fill > width {
        return fill_segment(width);
    }

    let remaining = width - label_width - spaces;
    let mut line = String::new();
    if !left.is_empty() {
        line.push_str(left);
        line.push(' ');
    }
    if center.is_empty() {
        line.push_str(&fill_segment(remaining));
    } else {
        let left_fill = remaining / 2;
        line.push_str(&fill_segment(left_fill));
        line.push(' ');
        line.push_str(center);
        line.push(' ');
        line.push_str(&fill_segment(remaining - left_fill));
    }
    if !right.is_empty() {
        line.push(' ');
        line.push_str(right);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_input::{ComposerView, LiveCursor};

    fn composer() -> ComposerView {
        ComposerView {
            lines: vec!["input".to_owned()],
            cursor: LiveCursor { row: 0, col: 5 },
        }
    }

    fn chrome(left: &str) -> DockChrome {
        DockChrome {
            blank_before: false,
            top: RuleChrome {
                left: left.to_owned(),
                style: String::new(),
                ..RuleChrome::default()
            },
            bottom: None,
        }
    }

    #[test]
    fn composition_places_rule_between_stream_and_composer() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "tail",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome("server>"),
            },
        );
        assert_eq!(view.lines[0], "tail");
        assert!(view.lines[1].starts_with("server> "));
        assert_eq!(view.lines[2], "input");
        assert!(
            view.lines
                .last()
                .is_some_and(|line| line.ends_with("ready"))
        );
        assert_eq!(view.lines.last().map(String::len), Some(40));
        assert_eq!(view.cursor, LiveCursor { row: 2, col: 5 });
    }

    #[test]
    fn rule_style_applies_to_fill_not_labels() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: DockChrome {
                    top: RuleChrome {
                        style: "\x1b[2m".to_owned(),
                        left: "server>".to_owned(),
                        ..RuleChrome::default()
                    },
                    ..DockChrome::default()
                },
            },
        );
        let rule = view.lines.iter().find(|line| line.contains('─')).unwrap();
        assert!(rule.starts_with("server> "));
        assert!(!rule.starts_with("\x1b[2m"));
        assert!(rule.contains("\x1b[2m"));
    }

    #[test]
    fn status1_left_and_right_share_a_row() {
        let view = render_dock(
            20,
            6,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "HP 71/100",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "connected",
                character_mode: false,
                chrome: chrome(""),
            },
        );
        assert_eq!(view.lines.last().unwrap(), "HP 71/100  connected");
    }

    #[test]
    fn status2_left_and_right_share_a_row() {
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "poison",
                reserve_status2: true,
                status2_left: "left",
                status2_right: "right",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome(""),
            },
        );
        assert_eq!(view.lines.last().unwrap(), "left           right");
    }

    #[test]
    fn custom_order_controls_dock_geometry() {
        let view = render_dock(
            20,
            8,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::new([
                    DockSlot::Chrome1,
                    DockSlot::Input,
                    DockSlot::Chrome2,
                    DockSlot::Status1,
                    DockSlot::Status2,
                ])
                .unwrap(),
                status1_left: "poison",
                reserve_status2: true,
                status2_left: "",
                status2_right: "room: Guard",
                status1_right: "ready",
                character_mode: false,
                chrome: DockChrome {
                    blank_before: false,
                    ..DockChrome::default()
                },
            },
        );
        assert!(view.lines[0].contains('─'));
        assert_eq!(view.lines[1], "input");
        assert!(view.lines[2].contains('─'));
        assert_eq!(view.lines[3], "poison         ready");
        assert_eq!(view.lines[4], format!("{:>20}", "room: Guard"));
        assert_eq!(view.cursor.row, 1);
    }

    #[test]
    fn dock_order_requires_exactly_one_input() {
        assert_eq!(
            DockOrder::new([DockSlot::Chrome1, DockSlot::Chrome2]),
            Err(DockOrderError::MissingInput)
        );
        assert_eq!(
            DockOrder::new([DockSlot::Input, DockSlot::Input]),
            Err(DockOrderError::DuplicateInput)
        );
        assert!(DockOrder::new(DEFAULT_DOCK_ORDER.iter().copied()).is_ok());
    }

    #[test]
    fn unreserved_status2_text_is_hidden() {
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                reserve_status2: false,
                status2_left: "",
                status2_right: "room: Guard",
                status1_left: "poison",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome(""),
            },
        );
        assert_eq!(view.lines.last().unwrap(), "poison         ready");
    }

    #[test]
    fn empty_status2_keeps_a_reserved_row() {
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "poison",
                reserve_status2: true,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome(""),
            },
        );
        assert!(view.lines.last().unwrap().trim().is_empty());
        assert_eq!(view.lines[view.lines.len() - 2], "poison         ready");
    }

    #[test]
    fn status2_sits_below_primary_status() {
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "poison",
                reserve_status2: true,
                status2_left: "",
                status2_right: "room: Guard",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome(""),
            },
        );
        assert_eq!(
            view.lines.last().unwrap(),
            &format!("{:>20}", "room: Guard")
        );
        assert_eq!(view.lines[view.lines.len() - 2], "poison         ready");
    }

    #[test]
    fn bottom_rule_sits_between_input_and_status() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: DockChrome {
                    blank_before: false,
                    top: RuleChrome {
                        left: "server>".to_owned(),
                        style: String::new(),
                        ..RuleChrome::default()
                    },
                    bottom: Some(RuleChrome {
                        style: String::new(),
                        ..RuleChrome::default()
                    }),
                },
            },
        );
        assert!(view.lines[0].starts_with("server>"));
        assert_eq!(view.lines[1], "input");
        assert!(view.lines[2].starts_with("─"));
        assert!(view.lines[3].ends_with("ready"));
    }

    #[test]
    fn top_and_bottom_rules_use_separate_chrome() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: DockChrome {
                    blank_before: false,
                    top: RuleChrome {
                        fill: "=".to_owned(),
                        style: String::new(),
                        ..RuleChrome::default()
                    },
                    bottom: Some(RuleChrome {
                        fill: "-".to_owned(),
                        style: String::new(),
                        ..RuleChrome::default()
                    }),
                },
            },
        );
        assert!(view.lines[0].starts_with("="));
        assert!(view.lines[2].starts_with("-"));
    }

    #[test]
    fn empty_fill_keeps_labels_without_a_visible_line() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: DockChrome {
                    blank_before: false,
                    top: RuleChrome {
                        fill: String::new(),
                        left: "server>".to_owned(),
                        right: "spin".to_owned(),
                        style: String::new(),
                        ..RuleChrome::default()
                    },
                    bottom: None,
                },
            },
        );
        assert!(view.lines[0].starts_with("server>"));
        assert!(view.lines[0].ends_with("spin"));
        assert!(!view.lines[0].contains('─'));
    }

    #[test]
    fn long_labels_fall_back_to_plain_rule() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            5,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: false,
                chrome: chrome("a very long prompt"),
            },
        );
        assert_eq!(view.lines[0], "─────");
    }

    #[test]
    fn character_mode_anchors_cursor_to_rule() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: ComposerView {
                    lines: Vec::new(),
                    cursor: LiveCursor { row: 0, col: 0 },
                },
                order: &DockOrder::default(),
                status1_left: "",
                reserve_status2: false,
                status2_left: "",
                status2_right: "",
                status1_right: "ready",
                character_mode: true,
                chrome: chrome("server>"),
            },
        );
        assert_eq!(view.cursor.row, 0);
        assert_eq!(view.cursor.col, 39);
    }
}
