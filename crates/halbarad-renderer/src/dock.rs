//! Live dock composition: stream tail, content rows, composer, and help.

use halbarad_input::{ComposerView, LiveCursor, display_width, wrap_to_width};

use crate::help::HelpPane;

/// One content row in the live dock.
///
/// `fill` is a single character repeated to occupy unused cells; an empty fill
/// renders the row with spaces. `base_style` is an ANSI SGR prefix applied to
/// every segment of the row, including labels. Label content is responsible for
/// cancelling or replacing that base style when it needs its own styling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentRow {
    pub fill: String,
    pub base_style: String,
    pub left: String,
    pub center: String,
    pub right: String,
    pub hide_if_empty: bool,
}

impl Default for ContentRow {
    fn default() -> Self {
        Self {
            fill: "─".to_owned(),
            base_style: "\x1b[2m".to_owned(),
            left: String::new(),
            center: String::new(),
            right: String::new(),
            hide_if_empty: false,
        }
    }
}

/// Live-dock layout: blank-line policy and four content rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockLayout {
    pub blank_before: bool,
    pub rows: [ContentRow; 4],
}

impl Default for DockLayout {
    fn default() -> Self {
        Self {
            blank_before: true,
            rows: [
                ContentRow {
                    fill: String::new(),
                    base_style: String::new(),
                    left: "${prompt}".to_owned(),
                    right: "\x1b[2m${completion}\x1b[0m".to_owned(),
                    ..ContentRow::default()
                },
                ContentRow::default(),
                ContentRow {
                    fill: String::new(),
                    right: "${app_status}".to_owned(),
                    ..ContentRow::default()
                },
                ContentRow {
                    fill: String::new(),
                    ..ContentRow::default()
                },
            ],
        }
    }
}

/// Ordered sections of the live dock below the stream/help area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSlot {
    Content1,
    Input,
    Content2,
    Content3,
    Content4,
}

impl DockSlot {
    fn content_index(self) -> Option<usize> {
        match self {
            Self::Content1 => Some(0),
            Self::Input => None,
            Self::Content2 => Some(1),
            Self::Content3 => Some(2),
            Self::Content4 => Some(3),
        }
    }
}

/// Default dock order; preserves the established layout.
pub const DEFAULT_DOCK_ORDER: &[DockSlot] = &[
    DockSlot::Content1,
    DockSlot::Input,
    DockSlot::Content2,
    DockSlot::Content3,
    DockSlot::Content4,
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
    pub layout: DockLayout,
    pub character_mode: bool,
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
/// row reservation, content-row rendering, help sizing, and cursor placement.
pub fn render_dock(width: usize, height: usize, content: DockContent<'_>) -> DockView {
    let stream_rows = if content.stream_partial.is_empty() {
        Vec::new()
    } else {
        wrap_to_width(content.stream_partial, width)
    };
    let content_lines: [Option<String>; 4] =
        std::array::from_fn(|index| render_content_row(width, &content.layout.rows[index]));

    let slot_rows = |slot: DockSlot| match slot {
        DockSlot::Content1 => usize::from(content_lines[0].is_some()),
        DockSlot::Input => content.composer.lines.len(),
        DockSlot::Content2 => usize::from(content_lines[1].is_some()),
        DockSlot::Content3 => usize::from(content_lines[2].is_some()),
        DockSlot::Content4 => usize::from(content_lines[3].is_some()),
    };
    let dock_rows = usize::from(content.layout.blank_before)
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
    if content.layout.blank_before {
        lines.push(String::new());
    }

    let mut input_line = None;
    let mut content1_line = None;
    for slot in content.order.slots().iter().copied() {
        if let Some(index) = slot.content_index() {
            if let Some(line) = &content_lines[index] {
                if slot == DockSlot::Content1 {
                    content1_line = Some(lines.len());
                }
                lines.push(line.clone());
            }
            continue;
        }
        if input_line.is_none() {
            input_line = Some(lines.len());
            lines.extend(content.composer.lines.iter().cloned());
        }
    }

    let input_line = input_line.expect("DockOrder guarantees exactly one Input slot");
    let cursor_row = if content.character_mode {
        content1_line.unwrap_or(input_line)
    } else {
        input_line + content.composer.cursor.row as usize
    };
    let cursor_col = if content.character_mode {
        width.saturating_sub(1)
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

fn render_content_row(width: usize, row: &ContentRow) -> Option<String> {
    let left = row.left.trim_end();
    let center = row.center.trim_end();
    let right = row.right.trim_end();
    let left_width = display_width(left);
    let center_width = display_width(center);
    let right_width = display_width(right);

    if row.hide_if_empty
        && row.fill.is_empty()
        && left_width == 0
        && center_width == 0
        && right_width == 0
    {
        return None;
    }

    let fill = row.fill.chars().next().unwrap_or(' ');
    let mut line = String::new();
    let label_width = left_width + center_width + right_width;
    let spaces = usize::from(left_width > 0)
        + usize::from(center_width > 0) * 2
        + usize::from(right_width > 0);
    let minimum_fill = usize::from(center_width > 0);
    if label_width + spaces + minimum_fill > width {
        push_fill(&mut line, fill, width, &row.base_style);
        return Some(line);
    }

    let remaining = width - label_width - spaces;
    if left_width > 0 {
        push_styled(&mut line, left, &row.base_style);
        push_styled(&mut line, " ", &row.base_style);
    }
    if center_width == 0 {
        push_fill(&mut line, fill, remaining, &row.base_style);
    } else {
        let left_fill = remaining / 2;
        push_fill(&mut line, fill, left_fill, &row.base_style);
        push_styled(&mut line, " ", &row.base_style);
        push_styled(&mut line, center, &row.base_style);
        push_styled(&mut line, " ", &row.base_style);
        push_fill(&mut line, fill, remaining - left_fill, &row.base_style);
    }
    if right_width > 0 {
        push_styled(&mut line, " ", &row.base_style);
        push_styled(&mut line, right, &row.base_style);
    }
    Some(line)
}

fn push_styled(line: &mut String, text: &str, style: &str) {
    if text.is_empty() {
        return;
    }
    if !style.is_empty() {
        line.push_str(style);
    }
    line.push_str(text);
    if !style.is_empty() {
        line.push_str("\x1b[0m");
    }
}

fn push_fill(line: &mut String, fill: char, cells: usize, style: &str) {
    if cells == 0 {
        return;
    }
    let fill = if display_width(&fill.to_string()) == 1 {
        fill
    } else {
        ' '
    };
    if !style.is_empty() {
        line.push_str(style);
    }
    for _ in 0..cells {
        line.push(fill);
    }
    if !style.is_empty() {
        line.push_str("\x1b[0m");
    }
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

    fn row(left: &str) -> ContentRow {
        ContentRow {
            fill: String::new(),
            base_style: String::new(),
            left: left.to_owned(),
            ..ContentRow::default()
        }
    }

    fn layout(rows: [ContentRow; 4]) -> DockLayout {
        DockLayout {
            blank_before: false,
            rows,
        }
    }

    #[test]
    fn composition_places_content1_between_stream_and_composer() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            row("server>"),
            ContentRow {
                base_style: String::new(),
                ..ContentRow::default()
            },
            ContentRow {
                base_style: String::new(),
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "tail",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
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
    fn wide_fill_falls_back_to_single_cell_space() {
        let line = render_content_row(
            5,
            &ContentRow {
                fill: "界".to_owned(),
                base_style: String::new(),
                ..ContentRow::default()
            },
        )
        .unwrap();
        assert_eq!(display_width(&line), 5);
        assert_eq!(line, "     ");
    }

    #[test]
    fn base_style_applies_to_labels_and_fill() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                base_style: "\x1b[2m".to_owned(),
                left: "server>".to_owned(),
                ..ContentRow::default()
            },
            ContentRow {
                base_style: String::new(),
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        let line = &view.lines[0];
        assert!(line.starts_with("\x1b[2mserver>"));
        assert!(line.contains("\x1b[2m─"));
    }

    #[test]
    fn base_style_is_reapplied_after_slot_ansi() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                base_style: "\x1b[2m".to_owned(),
                left: "\x1b[0mP\x1b[0m".to_owned(),
                ..ContentRow::default()
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            8,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        let line = &view.lines[0];
        assert!(line.starts_with("\x1b[2m\x1b[0mP\x1b[0m"));
        assert!(line.contains("\x1b[2m─"));
    }

    #[test]
    fn content3_left_and_right_share_a_row() {
        let rows = [
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                left: "HP 71/100".to_owned(),
                right: "connected".to_owned(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            6,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert_eq!(view.lines.last().unwrap(), "HP 71/100  connected");
    }

    #[test]
    fn content4_left_and_right_share_a_row() {
        let rows = [
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                left: "left".to_owned(),
                right: "right".to_owned(),
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert_eq!(view.lines.last().unwrap(), "left           right");
    }

    #[test]
    fn custom_order_controls_dock_geometry() {
        let rows = [
            ContentRow {
                base_style: String::new(),
                ..ContentRow::default()
            },
            ContentRow {
                base_style: String::new(),
                ..ContentRow::default()
            },
            ContentRow {
                left: "poison".to_owned(),
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                right: "room: Guard".to_owned(),
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            8,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::new([
                    DockSlot::Content1,
                    DockSlot::Input,
                    DockSlot::Content2,
                    DockSlot::Content3,
                    DockSlot::Content4,
                ])
                .unwrap(),
                layout: layout(rows),
                character_mode: false,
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
            DockOrder::new([DockSlot::Content1, DockSlot::Content2]),
            Err(DockOrderError::MissingInput)
        );
        assert_eq!(
            DockOrder::new([DockSlot::Input, DockSlot::Input]),
            Err(DockOrderError::DuplicateInput)
        );
        assert!(DockOrder::new(DEFAULT_DOCK_ORDER.iter().copied()).is_ok());
    }

    #[test]
    fn empty_hidden_content4_is_not_rendered() {
        let rows = [
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                left: "poison".to_owned(),
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert_eq!(view.lines.last().unwrap(), "poison         ready");
    }

    #[test]
    fn empty_visible_content4_keeps_a_reserved_row() {
        let rows = [
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                left: "poison".to_owned(),
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: false,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert!(view.lines.last().unwrap().trim().is_empty());
        assert_eq!(view.lines[view.lines.len() - 2], "poison         ready");
    }

    #[test]
    fn content4_sits_below_content3() {
        let rows = [
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                left: "poison".to_owned(),
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                right: "room: Guard".to_owned(),
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            7,
            DockContent {
                stream_partial: "",
                help: &mut HelpPane::new(Vec::new()),
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert_eq!(
            view.lines.last().unwrap(),
            &format!("{:>20}", "room: Guard")
        );
        assert_eq!(view.lines[view.lines.len() - 2], "poison         ready");
    }

    #[test]
    fn content2_sits_between_input_and_content3() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                left: "server>".to_owned(),
                base_style: String::new(),
                ..row("")
            },
            ContentRow {
                base_style: String::new(),
                ..ContentRow::default()
            },
            ContentRow {
                right: "ready".to_owned(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert!(view.lines[0].starts_with("server>"));
        assert_eq!(view.lines[1], "input");
        assert!(view.lines[2].starts_with("─"));
        assert!(view.lines[3].ends_with("ready"));
    }

    #[test]
    fn content1_and_content2_use_separate_fills() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                fill: "=".to_owned(),
                base_style: String::new(),
                ..row("")
            },
            ContentRow {
                fill: "-".to_owned(),
                base_style: String::new(),
                ..ContentRow::default()
            },
            ContentRow {
                right: "ready".to_owned(),
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert!(view.lines[0].starts_with("="));
        assert!(view.lines[2].starts_with("-"));
    }

    #[test]
    fn empty_fill_keeps_labels_without_a_visible_line() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                fill: String::new(),
                left: "server>".to_owned(),
                right: "spin".to_owned(),
                base_style: String::new(),
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            20,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert!(view.lines[0].starts_with("server>"));
        assert!(view.lines[0].ends_with("spin"));
        assert!(!view.lines[0].contains('─'));
    }

    #[test]
    fn long_labels_fall_back_to_plain_rule() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            ContentRow {
                base_style: String::new(),
                left: "a very long prompt".to_owned(),
                ..ContentRow::default()
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
        let view = render_dock(
            5,
            10,
            DockContent {
                stream_partial: "",
                help: &mut help,
                composer: composer(),
                order: &DockOrder::default(),
                layout: layout(rows),
                character_mode: false,
            },
        );
        assert_eq!(view.lines[0], "─────");
    }

    #[test]
    fn character_mode_anchors_cursor_to_content1() {
        let mut help = HelpPane::new(Vec::new());
        let rows = [
            row("server>"),
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
            ContentRow {
                hide_if_empty: true,
                ..row("")
            },
        ];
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
                layout: layout(rows),
                character_mode: true,
            },
        );
        assert_eq!(view.cursor.row, 0);
        assert_eq!(view.cursor.col, 39);
    }
}
