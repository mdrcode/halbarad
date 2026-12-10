use std::time::{Duration, Instant};

use termlens::{Key, Terminal};

fn harness() -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

#[test]
#[ignore = "manual interaction timing measurement"]
fn measures_keypress_to_render_timing() -> termlens::Result<()> {
    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.row_text(20).contains('\u{276f}'))?;

    let mut samples = Vec::new();
    for _ in 0..30 {
        let started = Instant::now();
        terminal.send_str("x")?;
        // Row 20 is the composer, not scrollback.
        terminal.wait_until(|screen| screen.row_text(20).contains('x'))?;
        samples.push(started.elapsed());
        terminal.send(Key::Backspace)?;
        terminal.wait_until(|screen| !screen.row_text(20).contains('x'))?;
    }

    samples.sort_unstable();
    let n = samples.len();
    let percentile = |q: f64| {
        let rank = ((n as f64 * q).ceil() as usize).saturating_sub(1);
        samples[rank.min(n - 1)]
    };
    let micros = |duration: Duration| duration.as_micros();
    println!(
        "keypress_to_render: n={n} p50_duration_us={} p95_duration_us={} p99_duration_us={} max_duration_us={}",
        micros(percentile(0.50)),
        micros(percentile(0.95)),
        micros(percentile(0.99)),
        micros(samples[n - 1]),
    );

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}
