use std::io::{self, BufRead, Write};

use halbarad_sam::{Projection, ProjectionMode};
use halbarad_transcript::{LineKind, TranscriptLine};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mode = match std::env::args().nth(1).as_deref() {
        Some("target") => ProjectionMode::Target,
        Some("context") => ProjectionMode::Context,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: project_lines <target|context>",
            )
            .into());
        }
    };

    let projection = Projection::new();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = line?;
        let transcript_line = TranscriptLine::new(line, LineKind::ServerOutput);
        let projected = projection.project(&transcript_line, mode);
        writeln!(out, "{}", projected.text)?;
    }
    Ok(())
}
