use std::time::Duration;

use termlens::{Key, Terminal};

fn harness() -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

#[test]
fn interactive_smoke_uses_the_rendered_screen() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("hello")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: hello"))?;

    terminal.send_str("/stream 3")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("stream 00002"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn secret_input_never_reaches_the_screen() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("/password")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("password input"))?;

    terminal.send_str("hunter2")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("password sent"))?;

    assert!(!terminal.screen().full_text().contains("hunter2"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn resize_redraws_the_dock_at_the_new_bottom() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("/stream 10")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("stream 00009"))?;

    terminal.resize_and_wait(120, 40, |screen| screen.size() == (120, 40))?;
    terminal.send_str("/stream 3")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 3 lines"))?;

    let screen = terminal.screen();
    assert_eq!(screen.size(), (120, 40));
    assert!(screen.row_text(39).contains("bulk stream: 3 lines"));
    assert!(screen.full_text().contains("stream 00009"));

    terminal.resize_and_wait(80, 24, |screen| screen.size() == (80, 24))?;
    terminal.send_str("/stream 2")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 2 lines"))?;
    let screen = terminal.screen();
    assert_eq!(screen.size(), (80, 24));
    assert!(screen.row_text(23).contains("bulk stream: 2 lines"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}
