use std::thread;
use std::time::Duration;

use halbarad_renderer::{CrosstermTerminal, PinnedRenderer, StreamBuffer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut renderer = PinnedRenderer::new(CrosstermTerminal::new())?;
    let mut stream = StreamBuffer::new();

    renderer.push_history(&["Streaming demo".to_owned(), String::new()])?;

    for chunk in [
        "Hel",
        "lo from ",
        "stream\nSec",
        "ond line\npart",
        "ial tail",
    ] {
        stream.push_chunk(chunk);

        let complete = stream.take_complete();
        if !complete.is_empty() {
            renderer.push_history(&complete)?;
        }

        let mut live = stream.lines();
        live.push("\x1b[2mstreaming...\x1b[0m".to_owned());
        renderer.set_live(live)?;
        thread::sleep(Duration::from_millis(30));
    }

    let remaining = stream.finish();
    if !remaining.is_empty() {
        renderer.push_history(&remaining)?;
    }
    renderer.clear_live()?;

    Ok(())
}
