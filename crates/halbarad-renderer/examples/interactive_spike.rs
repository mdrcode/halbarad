use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::terminal;
use halbarad_renderer::{
    Composer, CrosstermTerminal, InputHistory, LiveCursor, PinnedRenderer, wrap_to_width,
};

type AppResult = Result<(), Box<dyn std::error::Error>>;

fn main() -> AppResult {
    terminal::enable_raw_mode()?;
    crossterm::execute!(std::io::stdout(), EnableBracketedPaste)?;

    let result = run();

    let disable_paste = crossterm::execute!(std::io::stdout(), DisableBracketedPaste);
    let restore = terminal::disable_raw_mode();

    println!();
    disable_paste?;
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

    let mut composer = Composer::new();
    let mut history = InputHistory::new();
    let mut help = false;

    let result = interactive(&mut renderer, &mut composer, &mut history, &mut help);

    let _ = renderer.clear_live();
    result
}

fn interactive(
    renderer: &mut PinnedRenderer<CrosstermTerminal>,
    composer: &mut Composer,
    history: &mut InputHistory,
    help: &mut bool,
) -> AppResult {
    loop {
        let (live, cursor) = compose(renderer, composer, *help);
        renderer.set_live_with_cursor(live, cursor)?;

        let key = match event::read()? {
            Event::Key(key) => key,
            Event::Paste(text) => {
                composer.insert_paste(&text);
                continue;
            }
            _ => continue,
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if control => return Ok(()),
            KeyCode::Char('a') if control => composer.move_home(),
            KeyCode::Char('e') if control => composer.move_end(),
            KeyCode::Char('w') if control => {
                composer.delete_word_left();
            }
            KeyCode::Char('u') if control => {
                composer.delete_to_start();
            }
            KeyCode::Char('k') if control => {
                composer.delete_to_end();
            }
            KeyCode::Char('z') if control => {
                composer.undo();
            }
            KeyCode::Char('y') if control => {
                composer.redo();
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) && !control => {
                composer.insert_char(ch);
            }
            KeyCode::Backspace => {
                composer.backspace();
            }
            KeyCode::Delete => {
                composer.delete();
            }
            KeyCode::Left if control => composer.move_word_left(),
            KeyCode::Left => {
                composer.move_left();
            }
            KeyCode::Right if control => composer.move_word_right(),
            KeyCode::Right => {
                composer.move_right();
            }
            KeyCode::Home => composer.move_home(),
            KeyCode::End => composer.move_end(),
            KeyCode::Enter => {
                let submitted = composer.take();
                if submitted.is_empty() {
                    continue;
                }
                history.record(&submitted);

                renderer.push_history(&[
                    format!("\x1b[36m>\x1b[0m {submitted}"),
                    format!("echo: {submitted}"),
                    String::new(),
                ])?;
            }
            KeyCode::Up => {
                if let Some(text) = history.previous_entry(composer.text()) {
                    composer.set_text(&text);
                }
            }
            KeyCode::Down => {
                if let Some(text) = history.next_entry() {
                    composer.set_text(&text);
                }
            }
            KeyCode::F(1) => {
                *help = !*help;
            }
            KeyCode::Esc => composer.clear(),
            _ => {}
        }
    }
}

fn compose(
    renderer: &PinnedRenderer<CrosstermTerminal>,
    composer: &Composer,
    help: bool,
) -> (Vec<String>, LiveCursor) {
    let width = renderer.size().cols as usize;
    let mut live = Vec::new();

    if help {
        live.push("\x1b[1mHelp\x1b[0m".to_owned());
        live.push("Enter submit | F1 help | Up/Down history | Ctrl-C quit".to_owned());
    }

    let rows_before_composer = live
        .iter()
        .map(|line| wrap_to_width(line, width).len())
        .sum::<usize>();
    let view = composer.render("\x1b[36m>\x1b[0m ", width);
    let cursor_row = rows_before_composer + view.cursor.row as usize;
    let cursor_col = view.cursor.col;

    live.extend(view.lines);
    live.push(format!(
        "\x1b[2mmain | help:{} | {}\x1b[0m",
        if help { "on" } else { "off" },
        if composer.is_empty() {
            "ready"
        } else {
            "editing"
        }
    ));

    (
        live,
        LiveCursor {
            row: cursor_row as u16,
            col: cursor_col,
        },
    )
}
