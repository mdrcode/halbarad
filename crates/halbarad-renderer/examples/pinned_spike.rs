use halbarad_renderer::{CrosstermTerminal, PinnedRenderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut renderer = PinnedRenderer::new(CrosstermTerminal::new())?;

    let history = (0..18)
        .map(|index| format!("history {index}"))
        .collect::<Vec<_>>();
    renderer.push_history(history)?;
    renderer.set_live(vec!["DOCK-A".to_owned(), "DOCK-B".to_owned()])?;
    renderer.set_live(vec![
        "HELP-1".to_owned(),
        "HELP-2".to_owned(),
        "HELP-3".to_owned(),
        "COMPOSER".to_owned(),
        "STATUS".to_owned(),
    ])?;
    renderer.push_history(vec![
        "APPENDED-1".to_owned(),
        "APPENDED-2".to_owned(),
        "APPENDED-3".to_owned(),
    ])?;
    renderer.set_live(vec!["FINAL-DOCK".to_owned()])?;

    Ok(())
}
