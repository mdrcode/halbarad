//! Live dock composition: stream tail, prompt, help, composer, and status.

use crate::composer::ComposerView;
use crate::help::HelpPane;
use crate::renderer::LiveCursor;
use crate::text::{display_width, wrap_to_width};

/// Content supplied by the shell for one dock frame.
pub struct DockContent<'a> {
    pub stream_partial: &'a str,
    pub prompt: Option<&'a str>,
    pub help: &'a mut HelpPane,
    pub composer: ComposerView,
    pub status: &'a str,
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
/// The shell supplies content and policy; this function owns wrapping, row
/// reservation, help sizing, and cursor placement.
pub fn render_dock(width: usize, height: usize, content: DockContent<'_>) -> DockView {
    let stream_rows = if content.stream_partial.is_empty() {
        Vec::new()
    } else {
        wrap_to_width(content.stream_partial, width)
    };
    let prompt_rows = content
        .prompt
        .map(|prompt| wrap_to_width(prompt, width))
        .unwrap_or_default();

    let reserved = stream_rows.len() + prompt_rows.len() + content.composer.lines.len() + 1;
    let max_help = height.saturating_sub(reserved + 1);
    let help_rows = content.help.render(width, max_help);

    let (cursor_row, cursor_col) = if content.character_mode {
        if let Some(last) = prompt_rows.last() {
            (
                stream_rows.len() + prompt_rows.len().saturating_sub(1),
                display_width(last),
            )
        } else if let Some(last) = stream_rows.last() {
            (stream_rows.len().saturating_sub(1), display_width(last))
        } else if let Some(last) = help_rows.last() {
            (
                stream_rows.len() + prompt_rows.len() + help_rows.len().saturating_sub(1),
                display_width(last),
            )
        } else {
            (0, 0)
        }
    } else {
        (
            stream_rows.len()
                + prompt_rows.len()
                + help_rows.len()
                + content.composer.cursor.row as usize,
            content.composer.cursor.col as usize,
        )
    };

    let mut lines = stream_rows;
    lines.extend(prompt_rows);
    lines.extend(help_rows);
    lines.extend(content.composer.lines);
    lines.push(content.status.to_owned());

    DockView {
        lines,
        cursor: LiveCursor {
            row: cursor_row as u16,
            col: cursor_col as u16,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::ComposerView;
    use crate::renderer::LiveCursor;

    fn composer() -> ComposerView {
        ComposerView {
            lines: vec!["input".to_owned()],
            cursor: LiveCursor { row: 0, col: 5 },
        }
    }

    #[test]
    fn composition_keeps_status_last_and_places_cursor() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "tail",
                prompt: Some("server> "),
                help: &mut help,
                composer: composer(),
                status: "ready",
                character_mode: false,
            },
        );
        assert_eq!(
            view.lines,
            vec![
                "tail".to_owned(),
                "server> ".to_owned(),
                "input".to_owned(),
                "ready".to_owned()
            ]
        );
        assert_eq!(view.cursor, LiveCursor { row: 2, col: 5 });
    }

    #[test]
    fn character_mode_anchors_cursor_to_prompt() {
        let mut help = HelpPane::new(Vec::new());
        let view = render_dock(
            40,
            10,
            DockContent {
                stream_partial: "",
                prompt: Some("server> "),
                help: &mut help,
                composer: ComposerView {
                    lines: Vec::new(),
                    cursor: LiveCursor { row: 0, col: 0 },
                },
                status: "ready",
                character_mode: true,
            },
        );
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 8 });
    }
}
