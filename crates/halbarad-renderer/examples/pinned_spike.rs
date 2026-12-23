use halbarad_renderer::{CrosstermTerminal, DEFAULT_RESIZE_REPLAY_LINES, PinnedRenderer};
use halbarad_transcript::{LineKind, Transcript, TranscriptLine};

fn lines(values: impl IntoIterator<Item = String>) -> Vec<TranscriptLine> {
    values
        .into_iter()
        .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut renderer = PinnedRenderer::new(CrosstermTerminal::new(), DEFAULT_RESIZE_REPLAY_LINES)?;
    let mut transcript = Transcript::default();

    let history = lines((0..18).map(|index| format!("history {index}")));
    let committed = transcript.commit(history)?;
    renderer.render(&transcript, Some(&committed), Vec::new(), None)?;
    renderer.render(
        &transcript,
        None,
        vec!["DOCK-A".to_owned(), "DOCK-B".to_owned()],
        None,
    )?;
    let help_dock = vec![
        "HELP-1".to_owned(),
        "HELP-2".to_owned(),
        "HELP-3".to_owned(),
        "COMPOSER".to_owned(),
        "STATUS".to_owned(),
    ];
    renderer.render(&transcript, None, help_dock.clone(), None)?;
    let appended = lines([
        "APPENDED-1".to_owned(),
        "APPENDED-2".to_owned(),
        "APPENDED-3".to_owned(),
    ]);
    let committed = transcript.commit(appended)?;
    renderer.render(&transcript, Some(&committed), help_dock, None)?;
    renderer.render(&transcript, None, vec!["FINAL-DOCK".to_owned()], None)?;

    Ok(())
}
