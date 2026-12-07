use halbarad_renderer::{CrosstermTerminal, Renderer};

fn main() -> std::io::Result<()> {
    let mut renderer = Renderer::new(CrosstermTerminal::new())?;

    let history = (0..30)
        .map(|index| format!("history {index}"))
        .collect::<Vec<_>>();
    renderer.push_history(&history)?;

    renderer.set_live(vec!["LIVE-A".to_owned(), "LIVE-B".to_owned()])?;
    renderer.push_history(&["APPENDED".to_owned()])?;
    renderer.set_live(vec!["LIVE-C".to_owned()])?;

    Ok(())
}
