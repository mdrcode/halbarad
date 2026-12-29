use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use halbarad_user_state::{UserContext, UserState, UserStateConfig};
use termlens::{Key, Terminal};

mod common;

fn harness_diagnostics_dir() -> &'static Path {
    static DIR: LazyLock<tempfile::TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());
    DIR.path()
}

fn fresh_home_dir() -> PathBuf {
    static ROOT: LazyLock<tempfile::TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let home = ROOT
        .path()
        .join(format!("home-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&home).unwrap();
    home
}

fn plain_builder_with_home(home: &Path) -> termlens::TerminalBuilder {
    Terminal::builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_HOME_DIR", home)
        .env("HALBARAD_DIAGNOSTICS_DIR", harness_diagnostics_dir())
        .env("HALBARAD_DIAGNOSTICS", "0")
        .timeout(Duration::from_secs(10))
}

fn builder_with_home(home: &Path) -> termlens::TerminalBuilder {
    plain_builder_with_home(home)
}

fn echo_builder_with_home(home: &Path) -> termlens::TerminalBuilder {
    plain_builder_with_home(home).arg(common::echo_endpoint())
}

fn builder() -> termlens::TerminalBuilder {
    let home = fresh_home_dir();
    builder_with_home(&home)
}

fn harness() -> termlens::Result<Terminal> {
    echo_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn echo_harness_with_home(home: &Path) -> termlens::Result<Terminal> {
    echo_builder_with_home(home).spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn silent_harness() -> termlens::Result<Terminal> {
    plain_builder_with_home(&fresh_home_dir())
        .arg(common::silent_endpoint())
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn write_context_script(dir: &Path) -> PathBuf {
    std::fs::write(
        dir.join("context.luau"),
        r#"
            gmcp.receive("Char.Name", function(data, raw)
                if raw == "" then
                    context.clear_character()
                    return
                end
                if type(data) ~= "table" then
                    return
                end
                local name = data.name or data.fullname
                if type(name) == "string" and name:match("%S") then
                    context.set_character(name)
                else
                    context.clear_character()
                end
            end)
        "#,
    )
    .unwrap();
    let config = dir.join("context.toml");
    std::fs::write(&config, "scripts = [\"context.luau\"]\n").unwrap();
    config
}

fn wait_for_recalled_composer(terminal: &mut Terminal, expected: &str) -> termlens::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        terminal.send(Key::Up)?;
        match terminal.wait_until_for(
            |screen| screen.row_text(20).contains(expected),
            Duration::from_millis(100),
        ) {
            Ok(()) => return Ok(()),
            Err(termlens::Error::Timeout { .. }) if std::time::Instant::now() < deadline => {}
            Err(error) => return Err(error),
        }
    }
}

#[test]
fn interactive_smoke_uses_the_rendered_screen() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("hello")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: hello"))?;

    terminal.send_str("stream 3")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("stream 00002"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn completion_ghost_preview_renders_inline() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("yourlong")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: yourlong"))?;

    terminal.send_str("your")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("yourlong"))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn no_endpoint_startup_persists_disconnected_history_without_mixing_endpoint_history()
-> termlens::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (release, hold) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let _stream = listener.accept().unwrap();
        let _ = hold.recv();
    });
    let home = tempfile::tempdir().unwrap();
    let mut terminal =
        plain_builder_with_home(home.path()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;

    terminal.send_str("hello")?;
    terminal.send(Key::Enter)?;
    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    release.send(()).unwrap();
    server.join().unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = UserState::open(UserStateConfig::from_path(home.path().join("halbarad.db")))
            .await
            .unwrap();
        let disconnected = UserContext::Disconnected;
        let rows = store.recent_raw_history(&disconnected, 10).await.unwrap();
        assert_eq!(
            rows.into_iter()
                .map(|row| row.raw_input)
                .collect::<Vec<_>>(),
            [format!("/connect {endpoint}"), "hello".to_owned()]
        );
        let endpoint_context = UserContext::endpoint_only(endpoint.to_string());
        assert!(
            store
                .recent_raw_history(&endpoint_context, 10)
                .await
                .unwrap()
                .is_empty()
        );
    });
    Ok(())
}

#[test]
fn disconnected_history_recalls_config_after_disconnect_and_restart() -> termlens::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (release, hold) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let _stream = listener.accept().unwrap();
        let _ = hold.recv();
    });
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(&config, format!("endpoint = \"{endpoint}\"\n")).unwrap();
    let home = tempfile::tempdir().unwrap();
    let config_line = format!("/config {}", config.display());

    {
        let mut terminal = plain_builder_with_home(home.path())
            .size(120, 24)
            .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
        terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
        terminal.send_str(&config_line)?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("Reloaded:"))?;
        terminal.send_str(&format!("/connect {endpoint}"))?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;
        terminal.send_str("/disconnect")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
        wait_for_recalled_composer(&mut terminal, &config_line)?;
        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
    }

    {
        let mut terminal = plain_builder_with_home(home.path())
            .size(120, 24)
            .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
        terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
        wait_for_recalled_composer(&mut terminal, &config_line)?;
        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
    }

    release.send(()).unwrap();
    server.join().unwrap();
    Ok(())
}

#[test]
fn stream_command_keeps_partial_tail_live() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("stream")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Hello from the test connection."))?;
    terminal.wait_until(|screen| screen.contains("Partial tail stays live."))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn trigger_send_reaches_connection() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trigger.luau");
    std::fs::write(
        &path,
        r#"trigger_literal("echo: go", function() send("look") end)"#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("go")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: look"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn globals_commands_render_list_show_export_and_refuse_overwrite() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("globals.luau");
    std::fs::write(
        &script,
        r#"
            answer = 42
            mume_xp_per_kill = { orc = 12, troll = 30 }
        "#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("/globals list")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("globals: answer, mume_xp_per_kill"))?;

    terminal.send_str("/globals show mume_xp_per_kill")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.contains("mume_xp_per_kill = {")
            && screen.contains("\"orc\": 12")
            && screen.contains("\"troll\": 30")
            && screen.contains("bytes JSON")
    })?;

    let export = dir.path().join("state.json");
    terminal.send_str(&format!(
        "/globals export mume_xp_per_kill {}",
        export.display()
    ))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Exported mume_xp_per_kill to "))?;
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
    assert_eq!(value["orc"], 12);
    assert_eq!(value["troll"], 30);

    terminal.send_str(&format!(
        "/globals export mume_xp_per_kill {}",
        export.display()
    ))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("export failed: file already exists"))?;
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
    assert_eq!(value["orc"], 12);

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn globals_show_truncation_renders_status_on_screen() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("big.luau");
    let mut source = String::from("big = {");
    for index in 1..=30 {
        source.push_str(&format!("k{index:02} = {index}, "));
    }
    source.push('}');
    std::fs::write(&script, source).unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("/globals show big")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.contains("... truncated: showing 20 of ") && screen.contains("bytes JSON total")
    })?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn triggers_mutate_server_output() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mutate.luau");
    std::fs::write(
        &path,
        r#"
            trigger_literal("echo: visible", function(_, _, out)
                out:append(" [tag]")
            end)
            trigger_literal("echo: hidden", function(_, _, out)
                out:gag()
            end)
            trigger_literal("echo: replace", function(_, _, out)
                out:replace("replaced")
            end)
        "#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("visible")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: visible [tag]"))?;

    terminal.send_str("hidden")?;
    terminal.send(Key::Enter)?;
    terminal.send_str("stream 1")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("stream 00000"))?;
    assert!(!terminal.screen().full_text().contains("echo: hidden"));

    terminal.send_str("replace")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("replaced"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn trigger_style_match_styles_only_the_matched_span_on_screen() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("highlight.luau");
    std::fs::write(
        &path,
        r##"
            trigger_literal("highlight", function(_, _, out)
                out:style_match({ fg = "#ff0000", bold = true })
            end)
        "##,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("highlight")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: highlight"))?;

    let screen = terminal.screen();
    let (row, col) = screen.find("echo: highlight").unwrap();
    let highlight_col = col + "echo: ".len() as u16;
    for offset in 0.."highlight".len() {
        let cell = screen.cell(row, highlight_col + offset as u16).unwrap();
        assert!(cell.style().bold, "highlight should be bold at {offset}");
        assert_eq!(cell.style().fg, termlens::Color::Rgb(255, 0, 0));
    }
    let prefix = screen.cell(row, col).unwrap();
    assert!(!prefix.style().bold);
    assert_eq!(prefix.style().fg, termlens::Color::Default);

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn prompt_mutations_are_rejected_on_rendered_screen() -> termlens::Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration as StdDuration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    let (advance_tx, advance_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        accepted_tx.send(()).unwrap();
        let _ = advance_rx.recv_timeout(StdDuration::from_secs(5));
        socket.write_all(b"HP: 100> ").unwrap();
        socket.write_all(&[255, 249]).unwrap(); // IAC GA
        thread::sleep(StdDuration::from_millis(300));
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prompt.luau");
    std::fs::write(
        &path,
        r#"
            trigger_literal("HP:", function(_, _, out)
                print("prompt results "
                    .. tostring(out:is_prompt())
                    .. tostring(out:gag())
                    .. tostring(out:append("!"))
                    .. tostring(out:replace("MUTATED"))
                    .. tostring(out:style({ bold = true }))
                    .. tostring(out:style_match({ bold = true }))
                    .. "\n")
            end)
        "#,
    )
    .unwrap();

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    accepted_rx.recv_timeout(StdDuration::from_secs(5)).unwrap();

    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    advance_tx.send(()).unwrap();

    terminal.wait_until(|screen| {
        screen.contains("HP: 100>")
            && screen.contains("prompt results truefalsefalsefalsefalsefalse")
    })?;
    let screen = terminal.screen();
    assert!(!screen.contains("MUTATED"));
    assert!(!screen.contains("HP: 100> !"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn diagnostics_retains_raw_lines_when_scripts_mutate_server_output() -> termlens::Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration as StdDuration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    let (send_tx, send_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        accepted_tx.send(()).unwrap();
        let _ = send_rx.recv_timeout(StdDuration::from_secs(5));
        socket.write_all(b"RAW-VISIBLE\r\nRAW-HIDDEN\r\n").unwrap();
        let _ = release_rx.recv_timeout(StdDuration::from_secs(5));
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mutate.luau");
    std::fs::write(
        &path,
        r#"
            trigger_literal("RAW-VISIBLE", function(_, _, out)
                out:replace("SHOWN-MUTATED")
            end)
            trigger_literal("RAW-HIDDEN", function(_, _, out)
                out:gag()
                print("hidden-gagged\n")
            end)
        "#,
    )
    .unwrap();

    let home = tempfile::tempdir().unwrap();
    let diagnostics_dir = tempfile::tempdir().unwrap();
    let endpoint = address.to_string();
    let mut terminal = builder_with_home(home.path())
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_DIAGNOSTICS_DIR", diagnostics_dir.path())
        .env("HALBARAD_DIAGNOSTICS", "1")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    accepted_rx.recv_timeout(StdDuration::from_secs(5)).unwrap();

    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    send_tx.send(()).unwrap();

    terminal.wait_until(|screen| {
        screen.contains("SHOWN-MUTATED") && screen.contains("hidden-gagged")
    })?;
    let screen = terminal.screen();
    assert!(!screen.contains("RAW-VISIBLE"));
    assert!(!screen.contains("RAW-HIDDEN"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    release_tx.send(()).unwrap();
    let _ = server.join();

    let db_path = diagnostics_dir.path().join("halbarad-diagnostics.db");
    let db_path = db_path.to_string_lossy().into_owned();
    let events = block_on(async {
        let store = halbarad_diagnostics::SessionStore::open_read_only(&db_path)
            .await
            .unwrap();
        let summary = store.list_sessions(1).await.unwrap().pop().unwrap();
        store
            .load_session(&summary.uuid)
            .await
            .unwrap()
            .unwrap()
            .events
    });
    let raw: String = events
        .iter()
        .filter(|event| event.kind == "application_data")
        .filter_map(|event| event.payload.as_deref())
        .map(|payload| String::from_utf8_lossy(payload).into_owned())
        .collect();
    assert!(raw.contains("RAW-VISIBLE"));
    assert!(raw.contains("RAW-HIDDEN"));
    Ok(())
}

#[test]
fn diagnostics_journals_connection_started_without_initial_endpoint() -> termlens::Result<()> {
    let diagnostics_dir = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = config_dir.path().join("shell.toml");
    std::fs::write(
        &config,
        format!("endpoint = \"{}\"\n", common::echo_endpoint()),
    )
    .unwrap();

    let mut terminal = builder()
        .env("HALBARAD_DIAGNOSTICS_DIR", diagnostics_dir.path())
        .env("HALBARAD_DIAGNOSTICS", "1")
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.send_str(&format!("/config {}", config.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Reloaded:"))?;
    terminal.send_str(&format!("/connect {}", common::echo_endpoint()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.contains(&format!("Connection: {}", common::echo_endpoint()))
    })?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());

    let db_path = diagnostics_dir.path().join("halbarad-diagnostics.db");
    let db_path = db_path.to_string_lossy().into_owned();
    let sessions = block_on(async {
        let store = halbarad_diagnostics::SessionStore::open_read_only(&db_path)
            .await
            .unwrap();
        store.list_sessions(10).await.unwrap()
    });
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].endpoint, common::echo_endpoint());
    Ok(())
}

#[test]
fn alt_backspace_deletes_a_word() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("echo one two")?;
    terminal.send_str("\x1b\x7f")?;
    terminal.wait_until(|screen| screen.contains("echo one") && !screen.contains("two"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: echo one"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn grapheme_emoji_edits_as_a_unit() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("echo a👨‍👩‍👧‍👦b")?;
    terminal.send(Key::Backspace)?;
    terminal.send(Key::Backspace)?;
    terminal.wait_until(|screen| screen.contains("echo a") && !screen.contains("👨"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: echo a"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn tab_completes_history_words_and_escape_cancels() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("look")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: look"))?;
    terminal.send_str("loot")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: loot"))?;

    terminal.send_str("loo")?;
    // The first Tab accepts the ghost-preview candidate without revealing the carousel.
    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| {
        let (row, col, _) = screen.cursor();
        screen.row_text(20).contains("loot")
            && !screen.row_text(19).contains("look")
            && row == 20
            && col == 6
    })?;

    // Subsequent Tab presses cycle candidates and reveal the carousel.
    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| {
        screen.row_text(19).contains("look")
            && screen.row_text(19).contains("loot")
            && screen.row_text(20).contains("look")
    })?;

    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("loot"))?;

    terminal.send(Key::Esc)?;
    terminal.wait_until(|screen| !screen.row_text(19).contains("look"))?;
    // Escape restores the original token; the fixture may still show a busy leader.
    terminal.wait_until(|screen| screen.row_text(20).trim() == "❯ loo")?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn shift_tab_cycles_completion_candidates_backwards() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("northern")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: northern"))?;
    terminal.send_str("northward")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: northward"))?;

    terminal.send_str("nort")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("northward")
            && !screen.row_text(19).contains("northward")
            && !screen.row_text(19).contains("northern")
    })?;

    terminal.send(Key::BackTab)?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("northern") && screen.row_text(19).contains("northern")
    })?;

    terminal.send(Key::BackTab)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("northward"))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn tab_completes_using_preceding_words_and_resets_after_compound() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(&config, "[shell]\ncompletion_ghost_first_word_chars = 1\n").unwrap();
    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("k smuggler")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: k smuggler"))?;
    terminal.send_str("x smuggler")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: x smuggler"))?;
    terminal.send_str("south")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: south"))?;

    terminal.send_str("k s")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("k smuggler") && !screen.row_text(19).contains("smuggler")
    })?;
    terminal.send(Key::Tab)?;
    terminal.send_str("!")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("k smuggler!"))?;

    terminal.send(Key::Ctrl('u'))?;
    terminal.send_str("x s; s")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("x s; south")
            && !screen.row_text(20).contains("x s; smuggler")
            && !screen.row_text(19).contains("south")
    })?;
    terminal.send(Key::Tab)?;
    terminal.send_str("!")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("x s; south!")
            && !screen.row_text(20).contains("x s; smuggler")
    })?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn tab_completes_after_history_navigation_with_input() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("look")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: look"))?;

    terminal.send(Key::Up)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("look"))?;
    terminal.send(Key::Ctrl('u'))?;
    terminal.send_str("/pro")?;
    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("/prompt-echo"))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn reverse_history_search_renders_matches_and_accepts_or_cancels() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("alpha north")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: alpha north"))?;
    terminal.send_str("alpha south")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: alpha south"))?;

    terminal.send_str("draft")?;
    terminal.send(Key::Ctrl('r'))?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("(reverse-i-search)")
            && screen.row_text(20).contains("alpha south")
    })?;

    terminal.send_str("alpha")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("'alpha'"))?;
    terminal.send(Key::Ctrl('r'))?;
    terminal.wait_until(|screen| screen.row_text(20).contains("alpha north"))?;

    terminal.send(Key::Esc)?;
    terminal.wait_until(|screen| {
        screen.row_text(20).trim() == "❯ draft" && !screen.row_text(20).contains("reverse")
    })?;

    terminal.send(Key::Ctrl('r'))?;
    terminal.send_str("north")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("alpha north"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.row_text(20).trim() == "❯ alpha north" && !screen.row_text(20).contains("reverse")
    })?;
    assert_eq!(
        terminal
            .screen()
            .full_text()
            .matches("echo: alpha north")
            .count(),
        1
    );

    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.full_text().matches("echo: alpha north").count() >= 2)?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn editing_a_recalled_history_entry_disables_tab_history_mode() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("look")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: look"))?;

    terminal.send(Key::Up)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("look"))?;
    terminal.send_str(" north")?;
    terminal.send(Key::Tab)?;
    terminal.send_str("!")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("look north!"))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn accepting_ghost_preview_does_not_open_carousel_until_cycling() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        "[shell]\ncompletion_ghost = true\ncompletion_ghost_first_word_chars = 2\ncompletion_ghost_nth_word_chars = 1\ncompletion_carousel = true\ncompletion_carousel_chars = 5\n",
    )
    .unwrap();
    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("northern")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: northern"))?;
    terminal.send_str("northward")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: northward"))?;

    terminal.send_str("nort")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("northward")
            && !screen.row_text(19).contains("northward")
            && !screen.row_text(19).contains("northern")
    })?;

    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("northward")
            && !screen.row_text(19).contains("northward")
            && !screen.row_text(19).contains("northern")
    })?;

    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("northern") && screen.row_text(19).contains("northern")
    })?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn auto_preview_appears_after_first_word_threshold() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("north")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: north"))?;
    terminal.send(Key::Ctrl('u'))?;

    terminal.send_str("no")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("north"))?;
    assert!(terminal.screen().row_text(20).contains("no"));

    terminal.send(Key::Tab)?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn tab_completes_local_commands() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("/pro")?;
    terminal.wait_until(|screen| {
        screen.row_text(20).contains("/prompt-echo")
            && !screen.row_text(19).contains("/prompt-echo")
    })?;
    terminal.send(Key::Tab)?;
    terminal.send_str("!")?;
    terminal.wait_until(|screen| screen.row_text(20).contains("/prompt-echo!"))?;

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn gmcp_vitals_appear_in_the_chrome_and_name_is_hidden_by_default() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&[255, 251, 201]).unwrap(); // WILL GMCP
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    bytes.extend_from_slice(&buffer[..read]);
                    let supports = bytes
                        .windows(b"Core.Supports.Set".len())
                        .any(|w| w == b"Core.Supports.Set");
                    let ready = bytes
                        .windows(b"script-gmcp-go".len())
                        .any(|w| w == b"script-gmcp-go");
                    if supports && ready {
                        socket
                            .write_all(&[
                                255, 250, 70, 1, b'N', b'A', b'M', b'E', 2, b'M', b'U', b'M', b'E',
                                255, 240,
                            ])
                            .unwrap();
                        let name =
                            b"Char.Name {\"name\":\"Helfric\",\"fullname\":\"Helfric the Man\"}";
                        socket.write_all(&[255, 250, 201]).unwrap();
                        socket.write_all(name).unwrap();
                        socket.write_all(&[255, 240]).unwrap();
                        let group = b"Group.Set [{\"id\":1,\"type\":\"you\",\"poison\":true}]";
                        socket.write_all(&[255, 250, 201]).unwrap();
                        socket.write_all(group).unwrap();
                        socket.write_all(&[255, 240]).unwrap();
                        let mume_room_chars = b"Room.Chars.Set [{\"id\":2,\"name\":\"Guard\",\"flags\":[\"hidden\"]},{\"id\":3,\"name\":\"snake\",\"flags\":[\"opponent\"],\"fighting\":\"you\"}]";
                        socket.write_all(&[255, 250, 201]).unwrap();
                        socket.write_all(mume_room_chars).unwrap();
                        socket.write_all(&[255, 240]).unwrap();
                        let vitals = b"Char.Vitals {\"hp\":71,\"hp-string\":\"Fine\",\"maxhp\":100,\"mana\":90,\"mana-string\":\"Warm\",\"maxmana\":100,\"mp\":121,\"mp-string\":\"Tired\",\"maxmp\":121,\"mood\":\"wimpy\",\"position\":\"standing\"}";
                        socket.write_all(&[255, 250, 201]).unwrap();
                        socket.write_all(vitals).unwrap();
                        socket.write_all(&[255, 240]).unwrap();
                        let channels = b"Comm.Channel.List [{\"caption\":\"Tells\",\"command\":\"tell\",\"name\":\"tells\"}]";
                        socket.write_all(&[255, 250, 201]).unwrap();
                        socket.write_all(channels).unwrap();
                        socket.write_all(&[255, 240]).unwrap();

                        socket
                            .write_all(&[
                                255, 250, 201, b'C', b'o', b'r', b'e', b'.', b'P', b'i', b'n',
                                b'g', 255, 240,
                            ])
                            .unwrap();
                        thread::sleep(StdDuration::from_millis(1500));
                        break;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("mume.toml");
    std::fs::write(
        &config,
        r#"
            [shell.bindings]
            title = "${mume_app_title}"

            [shell.dock.content3]
            left = "${mume_char_status}"
            right = "${app_status}"

            [shell.dock.content4]
            right = "${mume_room_chars}"
        "#,
    )
    .unwrap();
    let room_chars =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mume/scripts/room_chars.luau");
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mume/scripts/shell_vars.luau");
    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args(["--config", config.to_str().unwrap(), endpoint.as_str()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", room_chars.display()))?;
    terminal.send(Key::Enter)?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:") && screen.contains("MUME GMCP"))?;
    terminal.send_str("script-gmcp-go")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("\u{f04fe}snake \u{f0787}YOU, Guard H"))?;
    terminal.wait_until(|screen| {
        screen.title() == "[snake \u{2694}YOU] Halbarad - MUME - Helfric [Fine Warm Tired]"
    })?;
    terminal.wait_until(|screen| screen.row_text(22).contains("wimpy"))?;
    terminal.wait_until(|screen| screen.row_text(22).contains("poison"))?;
    let text = terminal.screen().full_text();
    let status_row = terminal.screen().row_text(22);
    assert!(!text.contains("Helfric"));
    assert!(text.contains("standing"));
    assert!(status_row.starts_with("wimpy"));
    assert!(status_row.contains("wimpy standing poison"));
    assert!(
        terminal
            .screen()
            .row_text(23)
            .contains("\u{f04fe}snake \u{f0787}YOU, Guard H")
    );

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn scripted_gmcp_object_access_reaches_the_screen() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&[255, 251, 201]).unwrap(); // WILL GMCP
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();

        let mut bytes = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    bytes.extend_from_slice(&buffer[..read]);
                    let supports = bytes
                        .windows(b"Core.Supports.Set".len())
                        .any(|window| window == b"Core.Supports.Set");
                    let ready = bytes
                        .windows(b"script-gmcp-go".len())
                        .any(|window| window == b"script-gmcp-go");
                    if supports && ready {
                        break;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }

        let message = b"Char.Vitals {\"hp\":71}";
        socket.write_all(&[255, 250, 201]).unwrap();
        socket.write_all(message).unwrap();
        socket.write_all(&[255, 240]).unwrap();
        thread::sleep(StdDuration::from_millis(100));
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gmcp.luau");
    std::fs::write(
        &path,
        r#"gmcp.receive("Char.Vitals", function(data) print("gmcp hp " .. data.hp .. "\n") end)"#,
    )
    .unwrap();

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    terminal.send_str("script-gmcp-go")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("gmcp hp 71"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn secret_input_never_reaches_the_screen() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret.luau");
    std::fs::write(
        &path,
        r#"trigger_literal("hunter2", function() print("LEAK\n") end)"#,
    )
    .unwrap();

    let mut terminal = silent_harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", path.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    terminal.send_str("/password")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("password input"))?;

    terminal.send_str("hunter2")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.contains("password sent")
            && !screen.contains("password input (masked)")
            && screen.contains("secret input ended")
    })?;

    let text = terminal.screen().full_text();
    assert!(text.contains("secret input ended"));
    assert!(!text.contains("hunter2"));
    assert!(!text.contains("LEAK"));

    terminal.resize_and_wait(100, 30, |screen| {
        screen.size() == (100, 30) && screen.contains("secret input ended")
    })?;
    let text = terminal.screen().full_text();
    assert!(text.contains("secret input ended"));
    assert!(!text.contains("hunter2"));
    assert!(!text.contains("LEAK"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn resize_redraws_the_dock_at_the_new_bottom() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("stream 10")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("stream 00009"))?;

    let screen = terminal.resize_and_wait(120, 40, |screen| {
        screen.size() == (120, 40)
            && screen.contains("stream 00009")
            && screen.text().matches("connected:").count() == 1
    })?;
    let text = screen.text();
    assert_eq!(text.matches("connected:").count(), 1, "{text}");
    terminal.send_str("stream 3")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 3 lines"))?;

    let screen = terminal.screen();
    assert_eq!(screen.size(), (120, 40));
    assert!(screen.row_text(39).trim().is_empty());
    assert!(screen.full_text().contains("bulk stream: 3 lines"));
    assert!(screen.full_text().contains("stream 00009"));

    terminal.resize_and_wait(80, 24, |screen| {
        screen.size() == (80, 24) && screen.text().matches("connected:").count() == 1
    })?;
    terminal.send_str("stream 2")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 2 lines"))?;
    let screen = terminal.screen();
    assert_eq!(screen.size(), (80, 24));
    assert!(screen.row_text(23).trim().is_empty());
    assert!(screen.full_text().contains("bulk stream: 2 lines"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn shrink_resize_replays_transcript_without_stale_dock_row() -> termlens::Result<()> {
    let mut terminal = echo_builder_with_home(&fresh_home_dir())
        .size(100, 30)
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("stream 40")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 40 lines"))?;

    let screen = terminal.resize_and_wait(80, 24, |screen| {
        screen.size() == (80, 24)
            && screen.contains("stream 00039")
            && screen.text().matches("connected:").count() == 1
    })?;
    let text = screen.text();
    assert!(text.contains("stream 00039"), "{text}");
    assert!(text.contains("bulk stream: 40 lines"), "{text}");
    assert_eq!(text.matches('❯').count(), 1, "{text}");
    assert_eq!(text.matches("connected:").count(), 1, "{text}");

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn configured_resize_replay_limit_bounds_history_after_resize() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(&config, "[shell]\nresize_replay_lines = 2\n").unwrap();

    let mut terminal = builder()
        .size(100, 30)
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("stream 10")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 10 lines"))?;

    let screen = terminal.resize_and_wait(90, 28, |screen| {
        screen.size() == (90, 28)
            && screen.text().contains("bulk stream: 10 lines")
            && !screen.text().contains("stream 00008")
            && screen.text().matches("connected:").count() == 1
    })?;
    let text = screen.text();
    assert!(text.contains("stream 00009"), "{text}");
    assert!(text.contains("bulk stream: 10 lines"), "{text}");
    assert!(!text.contains("stream 00008"), "{text}");
    assert!(!text.contains("stream 00000"), "{text}");

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn rapid_resize_burst_preserves_input_and_final_frame() -> termlens::Result<()> {
    let mut terminal = echo_builder_with_home(&fresh_home_dir())
        .size(100, 30)
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("stream 40")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("bulk stream: 40 lines"))?;

    for (cols, rows) in [
        (80, 24),
        (120, 40),
        (90, 28),
        (110, 34),
        (80, 24),
        (120, 40),
        (80, 24),
        (120, 40),
    ] {
        terminal.resize(cols, rows)?;
    }

    terminal.send_str("after-burst")?;
    terminal.send(Key::Enter)?;
    let screen = terminal.resize_and_wait(80, 24, |screen| {
        screen.size() == (80, 24)
            && screen.contains("echo: after-burst")
            && screen.text().matches("connected:").count() == 1
    })?;
    let text = screen.text();
    assert!(text.contains("bulk stream: 40 lines"), "{text}");
    assert!(text.contains("echo: after-burst"), "{text}");
    assert_eq!(text.matches("connected:").count(), 1, "{text}");

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn multiline_paste_renders_and_submits() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.paste("first line\nsecond line")?;
    terminal
        .wait_until(|screen| screen.contains("first line") && screen.contains("second line"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: first line"))?;
    assert!(terminal.screen().full_text().contains("second line"));

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn character_mode_sends_raw_keys() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, received) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&[255, 251, 1, 255, 251, 3]).unwrap(); // WILL ECHO, WILL SGA
        socket.write_all(b"echo negotiation ready\r\n").unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();

        let mut bytes = Vec::new();
        let mut buffer = [0u8; 256];
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    bytes.extend_from_slice(&buffer[..read]);
                    if bytes.windows(3).any(|window| window == b"abc") {
                        break;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        sender.send(bytes).unwrap();
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal
        .wait_until(|screen| screen.contains("echo negotiation ready") && !screen.contains("❯"))?;
    terminal.send_str("abc")?;
    let bytes = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(bytes.windows(3).any(|window| window == b"abc"));
    terminal.wait_until(|screen| screen.contains("connection lost"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    server.join().unwrap();
    Ok(())
}

#[test]
fn password_prompt_repaint_keeps_stars_and_clears_on_next_prompt() -> termlens::Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration as StdDuration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (advance, wait_for_input) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let prompt = b"By what name do you wish to be known? Account password:";
        socket.write_all(prompt).unwrap();
        socket.write_all(&[255, 249]).unwrap(); // IAC GA
        thread::sleep(StdDuration::from_millis(100));
        socket.write_all(prompt).unwrap();
        socket.write_all(&[255, 249]).unwrap(); // repaint prompt
        socket.write_all(&[255, 251, 1, 255, 251, 3]).unwrap(); // WILL ECHO, WILL SGA
        let _ = wait_for_input.recv_timeout(StdDuration::from_secs(5));
        socket.write_all(b"\r\nAccount>").unwrap();
        socket.write_all(&[255, 249]).unwrap();
        thread::sleep(StdDuration::from_millis(500));
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(100, 30)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("\u{f023}"))?;
    let (_, lock_col) = terminal.screen().find("\u{f023}").unwrap();
    assert_eq!(lock_col, 0);
    terminal.send_str("abc")?;
    terminal.wait_until(|screen| screen.contains("\u{f023}") && screen.contains("***"))?;
    assert!(terminal.screen().full_text().contains("By what name"));
    assert!(terminal.screen().full_text().contains("Account password:"));
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("password sent"))?;
    advance.send(()).unwrap();
    terminal.wait_until(|screen| screen.contains("Account>") && !screen.contains("\u{f023}"))?;
    assert!(terminal.screen().full_text().contains("By what name"));
    assert!(terminal.screen().full_text().contains("Account password:"));

    terminal.wait_until(|screen| screen.contains("connection lost"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    server.join().unwrap();
    Ok(())
}

#[test]
fn credential_prompt_after_submit_is_not_duplicated() -> termlens::Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration as StdDuration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (advance, wait_for_name) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .write_all(b"By what name do you wish to be known?")
            .unwrap();
        socket.write_all(&[255, 249]).unwrap();
        let _ = wait_for_name.recv_timeout(StdDuration::from_secs(5));
        socket.write_all(b"\r\n").unwrap();
        socket.write_all(b"\r\nAccount password:").unwrap();
        socket.write_all(&[255, 249]).unwrap();
        thread::sleep(StdDuration::from_millis(300));
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(100, 30)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("By what name"))?;
    terminal.send_str("mdrcode")?;
    terminal.send(Key::Enter)?;
    terminal
        .wait_until(|screen| screen.contains("By what name do you wish to be known? mdrcode"))?;
    advance.send(()).unwrap();
    terminal.wait_until(|screen| screen.contains("Account password:"))?;

    let text = terminal.screen().full_text();
    assert_eq!(text.matches("By what name").count(), 1);
    let _ = server.join();
    Ok(())
}

#[test]
fn appended_password_prompt_after_submit_is_visible() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .write_all(b"By what name do you wish to be known? ")
            .unwrap();
        socket.write_all(&[255, 249]).unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();

        let mut received = Vec::new();
        let mut buffer = [0u8; 256];
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline && !received.windows(7).any(|window| window == b"mdrcode") {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => received.extend_from_slice(&buffer[..read]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        // MUME/MMapper appends the next prompt to the current live prompt
        // without a CR/LF boundary.
        socket.write_all(b"Account password: ").unwrap();
        socket.write_all(&[255, 249]).unwrap();
        thread::sleep(StdDuration::from_millis(300));
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(100, 30)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("By what name"))?;
    terminal.send_str("mdrcode")?;
    terminal.send(Key::Enter)?;
    terminal
        .wait_until(|screen| screen.contains("By what name do you wish to be known? mdrcode"))?;
    terminal.wait_until(|screen| screen.contains("Account password:"))?;

    terminal.wait_until(|screen| screen.contains("connection lost"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn busy_spinner_tracks_server_readiness() -> termlens::Result<()> {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration as StdDuration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (advance, wait_for_input) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(b"HP: 100> ").unwrap();
        socket.write_all(&[255, 249]).unwrap(); // IAC GA
        let _ = wait_for_input.recv_timeout(StdDuration::from_secs(5));
        socket.write_all(&[255, 249]).unwrap(); // bare IAC GA
        thread::sleep(StdDuration::from_millis(300));
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    let spinner = |screen: &termlens::Screen| {
        let text = screen.full_text();
        ["○", "◎"].into_iter().find(|frame| text.contains(frame))
    };
    let busy = |screen: &termlens::Screen| spinner(screen).is_some();

    terminal.wait_until(|screen| screen.contains("HP: 100>") && !busy(screen))?;
    terminal.send_str("look")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(busy)?;
    let first = spinner(&terminal.screen()).unwrap();
    let input_row = terminal.screen().row_text(20);
    assert!(input_row.contains(first));
    assert!(!input_row.contains('❯'));
    assert!(!terminal.screen().row_text(21).contains(first));
    terminal.wait_until(|screen| spinner(screen) != Some(first))?;

    advance.send(()).unwrap();
    terminal.wait_until(|screen| !busy(screen) && screen.row_text(20).contains('❯'))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn compound_input_sends_each_command_and_keeps_joined_history() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, received) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();
        let mut bytes = Vec::new();
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline {
            if bytes.windows(6).any(|window| window == b"look\r\n")
                && bytes.windows(7).any(|window| window == b"score\r\n")
            {
                break;
            }
            let mut buffer = [0u8; 256];
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => bytes.extend_from_slice(&buffer[..read]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        sender.send(bytes).unwrap();
        thread::sleep(StdDuration::from_millis(300));
    });

    let endpoint = address.to_string();
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .timeout(Duration::from_secs(10))
        .args([endpoint])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("look; score")?;
    terminal.send(Key::Enter)?;

    let bytes = received.recv_timeout(StdDuration::from_secs(5)).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    let look = text.find("look\r\n").expect("first command");
    let score = text.find("score\r\n").expect("second command");
    assert!(look < score);

    terminal.send(Key::Up)?;
    terminal.wait_until(|screen| screen.full_text().matches("look; score").count() >= 2)?;
    terminal.send(Key::Ctrl('u'))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn tab_cycles_backwards_through_history_when_input_is_empty() -> termlens::Result<()> {
    let mut terminal = harness()?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("one")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: one"))?;
    terminal.send_str("two")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: two"))?;

    let one = terminal.screen().full_text().matches("one").count();
    let two = terminal.screen().full_text().matches("two").count();
    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| screen.full_text().matches("two").count() > two)?;
    terminal.send(Key::Tab)?;
    terminal.wait_until(|screen| screen.full_text().matches("one").count() > one)?;

    terminal.send(Key::Ctrl('u'))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn default_harness_does_not_create_diagnostics_database() -> termlens::Result<()> {
    let db = harness_diagnostics_dir().join("halbarad-diagnostics.db");
    let _ = std::fs::remove_file(&db);

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    assert!(
        !db.exists(),
        "default TUI harness wrote a diagnostics database"
    );
    Ok(())
}

#[test]
fn tracing_writes_to_the_diagnostics_directory() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("halbarad-diagnostics.log");
    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_DIAGNOSTICS_DIR", dir.path())
        .env("RUST_LOG", "halbarad_shell=info")
        .arg(common::echo_endpoint())
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    let log = std::fs::read_to_string(&path).unwrap();
    assert!(log.contains("shell starting"));
    assert!(log.contains(&format!("endpoint={}", common::echo_endpoint())));
    Ok(())
}

#[test]
fn transcript_uses_configured_input_leader() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        r#"
            [shell.dock.input]
            leader = "LEAD> "
        "#,
    )
    .unwrap();

    let mut terminal = builder()
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("hello")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("LEAD> hello"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_loads_bindings_and_renders_lua_globals() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let bindings = dir.path().join("shell.toml");
    std::fs::write(
        &bindings,
        r#"
            [shell.bindings]
            title = "T:${mume_app_title}:${endpoint}"

            [shell.dock.content3]
            left = "VAR:${mume_char_status}"
            right = "${app_status}"

            [shell.dock.content4]
            right = "${mume_room_chars}"
        "#,
    )
    .unwrap();
    let script = dir.path().join("vars.luau");
    std::fs::write(
        &script,
        r#"
            mume_char_status = "poisoned"
            mume_room_chars = "an orc"
            mume_app_title = "Bound"
        "#,
    )
    .unwrap();

    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.send_str(&format!("/config {}", bindings.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("VAR:"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    terminal.wait_until(|screen| screen.contains("VAR:poisoned"))?;
    terminal.wait_until(|screen| screen.contains("an orc"))?;
    terminal.wait_until(|screen| screen.title() == "T:Bound:disconnected")?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn disconnect_keeps_shell_alive_and_connect_switches_endpoint() -> termlens::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (release, hold) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let _stream = listener.accept().unwrap();
        let _ = hold.recv();
    });

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;

    terminal.send_str("/disconnect")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;

    terminal.send_str("/connect")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("usage: /connect <endpoint>"))?;

    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    release.send(()).unwrap();
    server.join().unwrap();
    Ok(())
}

#[test]
fn connect_while_connected_reports_already_connected_without_reconnecting() -> termlens::Result<()>
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (probe, probe_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let _first = listener.accept().unwrap();
        probe_rx.recv().unwrap();
        listener.set_nonblocking(true).unwrap();
        result_tx.send(listener.accept().is_ok()).unwrap();
        let _ = release_rx.recv();
    });

    let mut terminal = builder()
        .args([endpoint.to_string()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    let connected = format!("already connected to {endpoint}; disconnect first");
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;
    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&connected))?;

    terminal.send_str("/connect other.example:4242")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.full_text().matches(&connected).count() >= 2)?;

    terminal.send_str("/connect")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.full_text().matches(&connected).count() >= 3)?;

    probe.send(()).unwrap();
    assert!(
        !result_rx.recv().unwrap(),
        "connected /connect must not open another connection"
    );

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    release.send(()).unwrap();
    server.join().unwrap();
    Ok(())
}

#[test]
fn disconnect_then_reconnect_same_endpoint_keeps_vm() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("marker.luau");
    std::fs::write(
        &script,
        r#"
            connection.on_connect(function() print("hook connected\n") end)
            connection.on_disconnect(function() print("hook disconnected\n") end)
            trigger_literal("echo: marker", function() print("script ran\n") end)
        "#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    terminal.wait_until(|screen| screen.contains("hook connected"))?;

    terminal.send_str("/disconnect")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.wait_until(|screen| screen.contains("hook disconnected"))?;
    terminal.send_str(&format!("/connect {}", common::echo_endpoint()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        screen.contains(&format!("Connection: {}", common::echo_endpoint()))
    })?;
    terminal.wait_until(|screen| screen.full_text().matches("hook connected").count() >= 2)?;

    terminal.send_str("echo: marker")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("script ran"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn server_disconnect_keeps_shell_and_vm_for_reconnect() -> termlens::Result<()> {
    use std::io::Write;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    let (close_first, close_first_rx) = std::sync::mpsc::channel();
    let (accepted, accepted_rx) = std::sync::mpsc::channel();
    let (release, hold) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (first, _) = listener.accept().unwrap();
        accepted.send(()).unwrap();
        close_first_rx.recv().unwrap();
        drop(first);
        let (mut second, _) = listener.accept().unwrap();
        second.write_all(b"script marker\r\n").unwrap();
        let _ = hold.recv();
    });

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("marker.luau");
    std::fs::write(
        &script,
        r#"
            connection.on_connect(function() print("hook connected\n") end)
            connection.on_disconnect(function() print("hook disconnected\n") end)
            trigger_literal("script marker", function() print("vm kept\n") end)
        "#,
    )
    .unwrap();

    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    accepted_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;
    terminal.wait_until(|screen| screen.contains("hook connected"))?;
    close_first.send(()).unwrap();
    terminal.wait_until(|screen| screen.contains("connection lost"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.wait_until(|screen| screen.contains("hook disconnected"))?;

    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;
    terminal.wait_until(|screen| screen.full_text().matches("hook connected").count() >= 2)?;
    terminal.wait_until(|screen| screen.contains("vm kept"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    release.send(()).unwrap();
    server.join().unwrap();
    Ok(())
}

#[test]
fn disconnect_while_disconnected_is_noop_and_notice_only() -> termlens::Result<()> {
    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;

    terminal.send_str("/disconnect")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("not connected"))?;
    let text = terminal.screen().full_text();
    assert_eq!(text.matches("Halbarad shell").count(), 1);

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_path_while_connected_applies_shell_and_scripts() -> termlens::Result<()> {
    let active = common::echo_endpoint().to_string();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("marker.luau");
    std::fs::write(
        &script,
        r#"
            connection.on_connect(function() print("config connect hook\n") end)
            trigger_literal("echo: marker", function() print("config script ran\n") end)
        "#,
    )
    .unwrap();
    let config = dir.path().join("other.toml");
    std::fs::write(
        &config,
        r#"
            endpoint = "other.example:4242"
            scripts = ["marker.luau"]

            [shell.dock.content3]
            left = "MUTATED"

            [shell.bindings]
            title = "MUTATED"
        "#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {active}")))?;

    terminal.send_str(&format!("/config {}", config.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Reloaded:"))?;
    terminal.wait_until(|screen| screen.contains("MUTATED"))?;
    assert!(terminal.screen().title().contains("MUTATED"));
    assert!(!terminal.screen().full_text().contains("config endpoint"));

    terminal.wait_until(|screen| screen.contains("config connect hook"))?;
    terminal.send_str("echo: marker")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("config script ran"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn reset_restores_live_server_prompt() -> termlens::Result<()> {
    let endpoint = common::prompt_endpoint().to_string();
    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .arg(endpoint)
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str("look")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.row_text(19).contains("prompt>"))?;

    terminal.send_str("/reset")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Reset: script VM cleared"))?;
    terminal.wait_until(|screen| screen.row_text(19).contains("prompt>"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn reset_clears_scripts_without_disconnecting() -> termlens::Result<()> {
    let active = common::echo_endpoint().to_string();
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("marker.luau");
    std::fs::write(
        &script,
        r#"trigger_literal("echo: marker", function() print("before reset\n") end)"#,
    )
    .unwrap();

    let mut terminal = harness()?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {active}")))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;

    terminal.send_str("echo: marker")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("before reset"))?;

    terminal.send_str("/reset")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Reset: script VM cleared"))?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {active}")))?;

    terminal.send_str("/scripts")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("no scripts loaded"))?;

    terminal.send_str("echo: marker")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: marker"))?;
    assert_eq!(
        terminal
            .screen()
            .full_text()
            .matches("before reset")
            .count(),
        1
    );

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_reload_with_endpoint_does_not_connect() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = reserved.local_addr().unwrap();
    drop(reserved);
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("gmcp.luau");
    std::fs::write(
        &script,
        r#"
            send_gmcp("Char.Vitals {}")
            connection.on_connect(function() print("config connect hook\n") end)
            gmcp.on_ready(function()
                print("prepared gmcp ready\n")
            end)
        "#,
    )
    .unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        format!("endpoint = \"{endpoint}\"\nscripts = [\"gmcp.luau\"]\n"),
    )
    .unwrap();

    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;

    terminal.send_str(&format!("/config {}", config.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded: gmcp.luau"))?;
    let text = terminal.screen().full_text();
    assert!(text.contains("Connection: disconnected"));
    assert!(!text.contains("connect failed:"));
    assert!(!text.contains("config connect hook"));
    assert!(!text.contains("ignored during config load"));
    assert_eq!(text.matches("Halbarad shell").count(), 1);

    let listener = TcpListener::bind(endpoint).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&[255, 251, 201]).unwrap(); // WILL GMCP
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();
        let deadline = Instant::now() + StdDuration::from_secs(10);
        let mut buffer = [0u8; 64];
        while Instant::now() < deadline {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    });

    terminal.send_str(&format!("/connect {endpoint}"))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&format!("Connection: {endpoint}")))?;
    terminal.wait_until(|screen| screen.contains("config connect hook"))?;
    terminal.wait_until(|screen| screen.contains("prepared gmcp ready"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    server.join().unwrap();
    Ok(())
}

#[test]
fn telemetry_failure_leaves_shell_running_with_notice() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked");
    std::fs::write(&blocked, "not a directory").unwrap();

    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .env("HALBARAD_DIAGNOSTICS_DIR", blocked.join("diagnostics"))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| {
        screen.contains("Halbarad shell") && screen.contains("telemetry disabled")
    })?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn failed_startup_config_leaves_shell_running() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.toml");

    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .args(["--config", missing.to_str().unwrap()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| {
        screen.contains("Halbarad shell")
            && screen.contains("config failed:")
            && screen.contains("Connection: disconnected")
    })?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn failed_startup_endpoint_leaves_shell_running() -> termlens::Result<()> {
    use std::net::TcpListener;

    let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = reserved.local_addr().unwrap();
    drop(reserved);
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("startup.luau");
    std::fs::write(&script, r#"print("startup script loaded\n")"#).unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        format!("endpoint = \"{endpoint}\"\nscripts = [\"startup.luau\"]\n"),
    )
    .unwrap();

    let mut terminal = plain_builder_with_home(&fresh_home_dir())
        .args(["--config", config.to_str().unwrap()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| {
        screen.contains("Connection: disconnected")
            && screen.contains("connect failed:")
            && screen.contains("startup script loaded")
            && screen.contains("Loaded: startup.luau")
    })?;
    assert_eq!(
        terminal
            .screen()
            .full_text()
            .matches("Halbarad shell")
            .count(),
        1
    );

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_failure_notice_is_rendered() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.toml");
    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Connection: disconnected"))?;
    terminal.send_str("/config")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("no config loaded"))?;
    terminal.send_str(&format!("/config {}", missing.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("config failed:"))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_flag_loads_bindings_at_startup() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        r#"
            [shell.bindings]
            title = "T:${mume_app_title}:${endpoint}"

            [shell.dock.content3]
            left = "VAR:${mume_char_status}"
            right = "${app_status}"

            [shell.dock.content4]
            right = "${mume_room_chars}"
        "#,
    )
    .unwrap();
    let script = dir.path().join("vars.luau");
    std::fs::write(
        &script,
        r#"
            mume_char_status = "poisoned"
            mume_room_chars = "an orc"
            mume_app_title = "Flag"
        "#,
    )
    .unwrap();

    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.send_str(&format!("/scripts load {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded:"))?;
    terminal.wait_until(|screen| screen.contains("VAR:poisoned"))?;
    terminal.wait_until(|screen| screen.contains("an orc"))?;
    terminal
        .wait_until(|screen| screen.title() == format!("T:Flag:{}", common::echo_endpoint()))?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_scripts_load_and_reload() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("vars.luau");
    std::fs::write(
        &script,
        r#"
            script_banner("auto")
            mume_char_status = "auto"
            mume_room_chars = "auto room"
            mume_app_title = "Auto"
            print("auto script loaded\n")
        "#,
    )
    .unwrap();
    let config = dir.path().join("shell.toml");
    std::fs::write(
        &config,
        r#"
            scripts = ["vars.luau"]

            [shell.bindings]
            title = "T:${mume_app_title}"

            [shell.dock.content3]
            left = "VAR:${mume_char_status}"

            [shell.dock.content4]
            right = "${mume_room_chars}"
        "#,
    )
    .unwrap();

    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .args([
            "--config",
            config.to_str().unwrap(),
            common::echo_endpoint(),
        ])
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    let config_notice = format!("Loaded: {}", config.display());
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains(&config_notice))?;
    terminal.wait_until(|screen| screen.contains("Loaded: vars.luau [auto]"))?;
    let text = terminal.screen().full_text();
    let config_at = text.find(&config_notice).expect("config notice");
    let script_at = text
        .find("Loaded: vars.luau [auto]")
        .expect("script notice");
    assert!(
        config_at < script_at,
        "config notice should precede script notices"
    );
    terminal.wait_until(|screen| screen.contains("auto script loaded"))?;
    terminal.wait_until(|screen| screen.contains("VAR:auto"))?;
    terminal.wait_until(|screen| screen.contains("auto room"))?;
    terminal.wait_until(|screen| screen.title() == "T:Auto")?;

    std::fs::write(
        &script,
        r#"
            script_banner("reloaded")
            mume_char_status = "reloaded"
            mume_room_chars = "reloaded room"
            mume_app_title = "Reloaded"
            print("auto script reloaded\n")
        "#,
    )
    .unwrap();
    let config_show = format!("Config: {}", config.display());
    terminal.send_str("/config")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains(&config_show))?;
    let text = terminal.screen().full_text();
    assert!(!text.contains(&format!("Reloaded: {}", config.display())));
    assert!(!text.contains("auto script reloaded"));
    assert_eq!(terminal.screen().title(), "T:Auto");
    terminal.send_str(&format!("/scripts reload {}", script.display()))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("[reloaded]"))?;
    terminal.wait_until(|screen| screen.contains("auto script reloaded"))?;
    terminal.wait_until(|screen| screen.contains("VAR:reloaded"))?;
    terminal.wait_until(|screen| screen.contains("reloaded room"))?;
    terminal.wait_until(|screen| screen.title() == "T:Reloaded")?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn config_endpoint_auto_connects() -> termlens::Result<()> {
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(100)))
            .unwrap();
        let mut buffer = [0u8; 64];
        let deadline = Instant::now() + StdDuration::from_secs(5);
        while Instant::now() < deadline {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => {}
            }
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hook.luau");
    std::fs::write(
        &script,
        r#"connection.on_connect(function() print("startup hook connected\n") end)"#,
    )
    .unwrap();
    let config = dir.path().join("mume.toml");
    std::fs::write(
        &config,
        format!("endpoint = \"{address}\"\nscripts = [\"hook.luau\"]\n"),
    )
    .unwrap();

    let mut terminal = builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .args(["--config", config.to_str().unwrap()])
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains("startup hook connected"))?;
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    server.join().unwrap();
    Ok(())
}

#[test]
fn input_history_persists_and_recalls_between_runs() -> termlens::Result<()> {
    let home = tempfile::tempdir().unwrap();

    {
        let mut terminal = echo_harness_with_home(home.path())?;
        terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
        terminal.send_str("hello")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("echo: hello"))?;
        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
    }

    {
        let mut terminal = echo_harness_with_home(home.path())?;
        terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
        wait_for_recalled_composer(&mut terminal, "hello")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("echo: hello"))?;
        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = UserState::open(UserStateConfig::from_path(home.path().join("halbarad.db")))
            .await
            .unwrap();
        let context = UserContext::endpoint_only(common::echo_endpoint());
        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        let hello_rows = rows
            .into_iter()
            .filter(|row| row.raw_input == "hello")
            .collect::<Vec<_>>();
        assert_eq!(hello_rows.len(), 2);
        assert!(hello_rows[0].recalled_history);
        assert!(!hello_rows[1].recalled_history);

        let submissions = store.stored_submitted_lines(&context, 10).await.unwrap();
        let hello_submissions = submissions
            .into_iter()
            .filter(|submission| submission.raw_input == "hello")
            .collect::<Vec<_>>();
        assert_eq!(hello_submissions.len(), 2);
        for submission in hello_submissions {
            assert_eq!(submission.fragments.len(), 1);
            assert_eq!(submission.fragments[0].fragment, "hello");
            assert_eq!(submission.fragments[0].repeat_count, 1);
            assert_eq!(submission.fragments[0].expansions.len(), 1);
            assert_eq!(
                submission.fragments[0].expansions[0].expanded_input,
                "hello"
            );
        }
    });
    Ok(())
}

#[test]
fn history_reloads_when_character_context_changes() -> termlens::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let home = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = write_context_script(config_dir.path());
    block_on(async {
        let store = UserState::open(UserStateConfig::from_path(home.path().join("halbarad.db")))
            .await
            .unwrap();
        let endpoint_context = UserContext::endpoint_only(&endpoint);
        store
            .record_submitted_line(&endpoint_context, "endpoint-only-entry", false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &endpoint_context.with_character("Helfric"),
                "helfric-entry",
                false,
                1,
                &[],
            )
            .await
            .unwrap();
    });

    let (clear_context_tx, clear_context_rx) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(&[255, 251, 201]).unwrap(); // WILL GMCP
        socket
            .write_all(b"\xff\xfa\xc9Char.Name {\"name\":\"Helfric\"}\xff\xf0")
            .unwrap();
        socket.write_all(b"context switched\n").unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(50)))
            .unwrap();
        let mut clear_context = false;
        let mut buffer = [0u8; 64];
        let deadline = Instant::now() + StdDuration::from_secs(10);
        while Instant::now() < deadline {
            if !clear_context && clear_context_rx.try_recv().is_ok() {
                socket
                    .write_all(b"\xff\xfa\xc9Char.Name {\"name\":\"\"}\xff\xf0")
                    .unwrap();
                socket.write_all(b"context cleared\n").unwrap();
                clear_context = true;
            }
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    });

    let mut terminal = builder_with_home(home.path())
        .args(["--config", config.to_str().unwrap(), endpoint.as_str()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains("context switched"))?;
    wait_for_recalled_composer(&mut terminal, "helfric-entry")?;
    assert!(!terminal.screen().contains("endpoint-only-entry"));

    clear_context_tx.send(()).unwrap();
    terminal.wait_until(|screen| screen.contains("context cleared"))?;
    wait_for_recalled_composer(&mut terminal, "endpoint-only-entry")?;
    assert!(!terminal.screen().row_text(20).contains("helfric-entry"));

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

#[test]
fn context_switch_history_load_is_async_and_preserves_local_input() -> termlens::Result<()> {
    use sea_orm::{ConnectOptions, ConnectionTrait, Database};
    use std::io::{ErrorKind, Read, Write};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration as StdDuration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let home = tempfile::tempdir().unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = write_context_script(config_dir.path());
    let db_path = home.path().join("halbarad.db");
    block_on(async {
        let store = UserState::open(UserStateConfig::from_path(&db_path))
            .await
            .unwrap();
        let endpoint_context = UserContext::endpoint_only(&endpoint);
        store
            .record_submitted_line(&endpoint_context, "endpoint-only-entry", false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &endpoint_context.with_character("Helfric"),
                "helfric-entry",
                false,
                1,
                &[],
            )
            .await
            .unwrap();
    });

    let (send_context_tx, send_context_rx) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(StdDuration::from_millis(50)))
            .unwrap();
        let deadline = Instant::now() + StdDuration::from_secs(10);
        let mut context_sent = false;
        let mut buffer = [0u8; 64];
        while Instant::now() < deadline {
            if !context_sent && send_context_rx.try_recv().is_ok() {
                socket.write_all(&[255, 251, 201]).unwrap();
                socket
                    .write_all(b"\xff\xfa\xc9Char.Name {\"name\":\"Helfric\"}\xff\xf0")
                    .unwrap();
                socket.write_all(b"context switched\n").unwrap();
                context_sent = true;
            }
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(bytes) => {
                    let chunk = String::from_utf8_lossy(&buffer[..bytes]);
                    if chunk.contains("queued-before-switch") {
                        socket.write_all(b"echo: queued-before-switch\n").unwrap();
                    } else if chunk.contains("after-switch") {
                        socket.write_all(b"echo: after-switch\n").unwrap();
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    });

    let mut terminal = builder_with_home(home.path())
        .args(["--config", config.to_str().unwrap(), endpoint.as_str()])
        .spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let locker = runtime.block_on(async {
        let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", db_path.display()));
        options.max_connections(1);
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared("BEGIN IMMEDIATE").await.unwrap();
        db
    });

    terminal.send_str("queued-before-switch")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: queued-before-switch"))?;
    send_context_tx.send(()).unwrap();
    terminal.wait_until(|screen| screen.contains("context switched"))?;

    // The service is blocked on the earlier write, so the GMCP context's
    // history load is still pending. Up must not recall stale endpoint history.
    terminal.send(Key::Up)?;
    terminal.send_str("after-switch")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: after-switch"))?;
    assert!(!terminal.screen().contains("endpoint-only-entry"));

    runtime.block_on(async {
        locker.execute_unprepared("ROLLBACK").await.unwrap();
    });
    let observer = runtime
        .block_on(UserState::open_reader(UserStateConfig::from_path(&db_path)))
        .unwrap();
    let character_context = UserContext::endpoint_only(&endpoint).with_character("Helfric");
    let deadline = Instant::now() + StdDuration::from_secs(5);
    runtime.block_on(async {
        loop {
            let rows = observer
                .recent_raw_history(&character_context, 10)
                .await
                .unwrap();
            if rows.iter().any(|row| row.raw_input == "after-switch") {
                break;
            }
            assert!(Instant::now() < deadline, "after-switch was not persisted");
            tokio::time::sleep(StdDuration::from_millis(10)).await;
        }
    });

    // The queued load has now been answered and applied. The local submission
    // survived the merge, with loaded history available behind it.
    terminal.send(Key::Up)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("after-switch"))?;
    terminal.send(Key::Up)?;
    terminal.wait_until(|screen| screen.row_text(20).contains("helfric-entry"))?;
    assert!(!terminal.screen().row_text(20).contains("after-switch"));
    assert!(!terminal.screen().contains("endpoint-only-entry"));

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    let _ = server.join();
    Ok(())
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn alias_trigger_and_secret_persistence_paths() -> termlens::Result<()> {
    let home = tempfile::tempdir().unwrap();
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("state.luau");
    std::fs::write(
        &script,
        r#"
            alias_literal("shoot", function()
                send("shoot bear")
                send("look")
            end)
            alias_literal("t", function() print("local only\n") end)
            trigger_literal("echo: marker", function() send("from trigger") end)
        "#,
    )
    .unwrap();

    {
        let mut terminal = echo_harness_with_home(home.path())?;
        terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
        terminal.send_str(&format!("/scripts load {}", script.display()))?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("Loaded:"))?;

        terminal.send_str("shoot")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("echo: shoot bear"))?;
        terminal.wait_until(|screen| screen.contains("echo: look"))?;

        terminal.send_str("t")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("local only"))?;

        terminal.send_str("marker")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("echo: marker"))?;
        terminal.wait_until(|screen| screen.contains("echo: from trigger"))?;

        terminal.send_str("/password")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| screen.contains("password input"))?;
        terminal.send_str("hunter2")?;
        terminal.send(Key::Enter)?;
        terminal.wait_until(|screen| {
            screen.contains("password sent") && !screen.contains("password input (masked)")
        })?;

        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
    }

    block_on(async {
        let store = UserState::open(UserStateConfig::from_path(home.path().join("halbarad.db")))
            .await
            .unwrap();
        let context = UserContext::endpoint_only(common::echo_endpoint());
        let submissions = store.stored_submitted_lines(&context, 20).await.unwrap();
        let find = |raw: &str| {
            submissions
                .iter()
                .find(|submission| submission.raw_input == raw)
                .unwrap()
        };

        let shoot = find("shoot");
        assert_eq!(shoot.fragments.len(), 1);
        assert_eq!(shoot.fragments[0].fragment, "shoot");
        assert_eq!(
            shoot.fragments[0]
                .expansions
                .iter()
                .map(|expansion| expansion.expanded_input.as_str())
                .collect::<Vec<_>>(),
            ["shoot bear", "look"]
        );

        let local = find("t");
        assert_eq!(local.fragments.len(), 1);
        assert_eq!(local.fragments[0].fragment, "t");
        assert!(local.fragments[0].expansions.is_empty());

        let marker = find("marker");
        assert_eq!(marker.fragments.len(), 1);
        assert_eq!(marker.fragments[0].fragment, "marker");
        assert_eq!(
            marker.fragments[0]
                .expansions
                .iter()
                .map(|expansion| expansion.expanded_input.as_str())
                .collect::<Vec<_>>(),
            ["marker"]
        );

        let leaked = submissions.iter().any(|submission| {
            submission.raw_input.contains("hunter2")
                || submission.fragments.iter().any(|fragment| {
                    fragment.fragment.contains("hunter2")
                        || fragment
                            .expansions
                            .iter()
                            .any(|expansion| expansion.expanded_input.contains("hunter2"))
                })
        });
        assert!(!leaked);
    });
    Ok(())
}

#[test]
fn packages_add_local_renders_runtime_state() -> termlens::Result<()> {
    let package = tempfile::tempdir().unwrap();
    std::fs::write(
        package.path().join("halbarad-package.toml"),
        "schema = 1\nscripts = [\"main.luau\"]\n",
    )
    .unwrap();
    std::fs::write(package.path().join("main.luau"), "pkg_marker = 1").unwrap();

    let mut terminal =
        plain_builder_with_home(&fresh_home_dir()).spawn(env!("CARGO_BIN_EXE_halbarad"))?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;

    terminal.send_str(&format!(
        "/packages add-local {} as dev",
        package.path().display()
    ))?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("Loaded: dev"))?;

    terminal.send_str("/packages")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| {
        let text = screen.full_text().replace(['\n', '\r'], "");
        text.contains("dev local") && text.contains("(loaded)")
    })?;

    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
fn persistence_open_failure_warns_without_breaking_shell() -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let blocking_home = dir.path().join("not-a-directory");
    std::fs::write(&blocking_home, "not a directory").unwrap();

    let mut terminal = echo_harness_with_home(&blocking_home)?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| screen.contains("input history persistence disabled"))?;

    terminal.send_str("hello")?;
    terminal.send(Key::Enter)?;
    terminal.wait_until(|screen| screen.contains("echo: hello"))?;
    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}
