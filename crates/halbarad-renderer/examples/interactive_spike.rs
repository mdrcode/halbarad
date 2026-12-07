use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;
use halbarad_renderer::{
    CrosstermTerminal, LiveCursor, PinnedRenderer, display_width, wrap_to_width,
};

type AppResult = Result<(), Box<dyn std::error::Error>>;

fn main() -> AppResult {
    terminal::enable_raw_mode()?;
    let result = run();
    let restore = terminal::disable_raw_mode();

    println!();
    restore?;
    result
}

fn run() -> AppResult {
    let mut renderer = PinnedRenderer::new(CrosstermTerminal::new())?;
    renderer.push_history(&[
        "\x1b[1mHalbarad renderer spike\x1b[0m".to_owned(),
        "Enter submits; F1 toggles help; Ctrl-C quits.".to_owned(),
        String::new(),
    ])?;

    let mut input = String::new();
    let mut help = false;

    let result = interactive(&mut renderer, &mut input, &mut help);

    let _ = renderer.clear_live();
    result
}

fn interactive(
    renderer: &mut PinnedRenderer<CrosstermTerminal>,
    input: &mut String,
    help: &mut bool,
) -> AppResult {
    loop {
        let (live, cursor) = compose(renderer, input, *help);
        renderer.set_live_with_cursor(live, cursor)?;

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Ok(()),
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                input.push(ch);
            }
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Enter => {
                let submitted = std::mem::take(input);
                if submitted.is_empty() {
                    continue;
                }

                renderer.push_history(&[
                    format!("> {submitted}"),
                    format!("echo: {submitted}"),
                    String::new(),
                ])?;
            }
            KeyCode::F(1) => {
                *help = !*help;
            }
            KeyCode::Esc => input.clear(),
            _ => {}
        }
    }
}

fn compose(
    renderer: &PinnedRenderer<CrosstermTerminal>,
    input: &str,
    help: bool,
) -> (Vec<String>, LiveCursor) {
    let width = renderer.size().cols as usize;
    let mut live = Vec::new();

    if help {
        live.push("\x1b[1mHelp\x1b[0m".to_owned());
        live.push("Enter submit | Backspace delete | F1 close | Ctrl-C quit".to_owned());
    }

    let rows_before_composer = live
        .iter()
        .map(|line| wrap_to_width(line, width).len())
        .sum::<usize>();
    let composer = format!("\x1b[36m>\x1b[0m {input}");
    let composer_rows = wrap_to_width(&composer, width);
    let cursor_row = rows_before_composer + composer_rows.len().saturating_sub(1);
    let cursor_col = display_width(composer_rows.last().map(String::as_str).unwrap_or(""));

    live.push(composer);
    live.push(format!(
        "\x1b[2mmain | help:{} | {}\x1b[0m",
        if help { "on" } else { "off" },
        if input.is_empty() { "ready" } else { "editing" }
    ));

    (
        live,
        LiveCursor {
            row: cursor_row as u16,
            col: cursor_col as u16,
        },
    )
}
