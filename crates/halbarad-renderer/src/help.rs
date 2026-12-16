use halbarad_input::wrap_to_width;

/// Scrollable help content rendered as part of the live dock.
#[derive(Debug, Default)]
pub struct HelpPane {
    lines: Vec<String>,
    open: bool,
    scroll: usize,
}

impl HelpPane {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            lines,
            open: false,
            scroll: 0,
        }
    }

    /// Replace help content while preserving open state and clamping scroll.
    pub fn set_lines(&mut self, lines: Vec<String>) {
        if self.lines == lines {
            return;
        }
        self.lines = lines;
        self.scroll = self.scroll.min(self.lines.len().saturating_sub(1));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn scroll_up(&mut self, rows: usize) {
        self.scroll = self.scroll.saturating_sub(rows);
    }

    pub fn scroll_down(&mut self, rows: usize) {
        self.scroll = self.scroll.saturating_add(rows);
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Render at most `max_rows` wrapped rows for the current viewport.
    ///
    /// Scroll is clamped to the available content. Closed panes render nothing.
    pub fn render(&mut self, width: usize, max_rows: usize) -> Vec<String> {
        if !self.open || max_rows == 0 {
            return Vec::new();
        }

        let rows = self
            .lines
            .iter()
            .flat_map(|line| wrap_to_width(line, width))
            .collect::<Vec<_>>();
        let max_scroll = rows.len().saturating_sub(max_rows);
        self.scroll = self.scroll.min(max_scroll);

        rows.into_iter().skip(self.scroll).take(max_rows).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_scrolls_viewport() {
        let mut help = HelpPane::new(vec!["abcdef".to_owned(), "gh".to_owned()]);
        assert!(help.render(5, 2).is_empty());
        help.open();

        assert_eq!(help.render(5, 2), ["abcde", "f"]);
        help.scroll_down(1);
        assert_eq!(help.render(5, 2), ["f", "gh"]);
        help.scroll_down(100);
        assert_eq!(help.render(5, 2), ["f", "gh"]);
        assert_eq!(help.scroll(), 1);

        help.scroll_up(100);
        assert_eq!(help.render(5, 2), ["abcde", "f"]);
    }

    #[test]
    fn closed_pane_preserves_scroll() {
        let mut help = HelpPane::new(vec!["one".to_owned(), "two".to_owned()]);
        help.open();
        help.scroll_down(1);
        assert_eq!(help.render(5, 1), ["two"]);
        help.close();
        assert!(help.render(5, 1).is_empty());
        help.open();
        assert_eq!(help.render(5, 1), ["two"]);
    }
}
