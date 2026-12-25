use std::io::{self, Stdout, Write};

use halbarad_renderer::{DEFAULT_RESIZE_REPLAY_LINES, Renderer, Size, TerminalSurface};
use halbarad_transcript::{LineKind, Transcript, TranscriptLine};

struct StdoutSurface {
    out: Stdout,
}

impl StdoutSurface {
    fn new() -> Self {
        Self { out: io::stdout() }
    }
}

impl TerminalSurface for StdoutSurface {
    type Error = io::Error;

    fn size(&mut self) -> Result<Size, Self::Error> {
        Ok(Size { cols: 80, rows: 24 })
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.out.write_all(bytes)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.out.flush()
    }
}

fn lines(values: impl IntoIterator<Item = String>) -> Vec<TranscriptLine> {
    values
        .into_iter()
        .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut renderer = Renderer::new(StdoutSurface::new(), DEFAULT_RESIZE_REPLAY_LINES)?;
    let mut transcript = Transcript::default();

    let history = lines((0..18).map(|index| format!("history {index}")));
    transcript.commit(history)?;
    renderer.render(&transcript, Vec::new(), None)?;
    renderer.render(
        &transcript,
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
    renderer.render(&transcript, help_dock.clone(), None)?;
    let appended = lines([
        "APPENDED-1".to_owned(),
        "APPENDED-2".to_owned(),
        "APPENDED-3".to_owned(),
    ]);
    transcript.commit(appended)?;
    renderer.render(&transcript, help_dock, None)?;
    renderer.render(&transcript, vec!["FINAL-DOCK".to_owned()], None)?;

    Ok(())
}
