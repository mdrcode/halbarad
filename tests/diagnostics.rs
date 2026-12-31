use std::path::Path;
use std::process::Command;

use halbarad_diagnostics::{Diagnostics, DiagnosticsOptions, SessionStore};
use halbarad_protocol::{
    Origin, ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart,
};
use halbarad_telnet::{CharacterEncoding, Negotiation, TelnetCommand, TelnetOption};

fn config(directory: &Path) -> DiagnosticsOptions {
    DiagnosticsOptions {
        max_queue_events: 1_000,
        prune_on_startup: false,
        ..DiagnosticsOptions::from_directory(directory)
    }
}

async fn seed(options: DiagnosticsOptions) -> String {
    let diagnostics = Diagnostics::open(options).await.unwrap();
    let id = diagnostics
        .start_session(SessionStart {
            endpoint: "test:4000".to_owned(),
            client_version: "test".to_owned(),
        })
        .unwrap();
    diagnostics.record(
        &id,
        ProtocolObservation::ApplicationData {
            origin: Origin::Server,
            encoding: CharacterEncoding::Utf8,
            payload: b"\x1b[31mred\x1b[0m\n".to_vec().into(),
        },
    );
    diagnostics.record(
        &id,
        ProtocolObservation::ApplicationData {
            origin: Origin::Server,
            encoding: CharacterEncoding::Utf8,
            payload: b"HP: 100> ".to_vec().into(),
        },
    );
    diagnostics.record(
        &id,
        ProtocolObservation::Command {
            origin: Origin::Server,
            command: halbarad_telnet::protocol::TelnetCommand::GoAhead,
        },
    );
    diagnostics.record(
        &id,
        ProtocolObservation::GmcpReady {
            origin: Origin::Server,
            advertised_specs: vec!["Core 1".to_owned()],
        },
    );
    diagnostics.record(
        &id,
        ProtocolObservation::Subnegotiation {
            origin: Origin::Server,
            option: TelnetOption::Gmcp,
            payload: b"Room.Info {\"name\":\"A dark room\"}".to_vec().into(),
        },
    );
    diagnostics.end_session(&id, SessionEndDetail::Closed);
    diagnostics.flush().await;
    diagnostics.shutdown().await;
    id
}

fn diagnostics(url: &str, args: &[&str]) -> std::process::Output {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        "[diagnostics]\nenabled = false\n",
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_halbarad"))
        .arg("diagnostics")
        .arg("--db")
        .arg(url)
        .args(args)
        .env("HALBARAD_HOME_DIR", home.path())
        .env("XDG_CACHE_HOME", home.path().join("xdg-cache"))
        .output()
        .unwrap()
}

#[tokio::test]
async fn renders_transcript_from_stored_session() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    let id = seed(options).await;

    let output = diagnostics(&url, &["show", "--latest"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&id));
    assert!(stdout.contains("red"));
    assert!(stdout.contains("[prompt] HP: 100> "));
}

#[tokio::test]
async fn lists_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    let id = seed(options).await;

    let output = diagnostics(&url, &["list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&id));
    assert!(stdout.contains("test:4000"));
    assert!(stdout.contains("5"));
}

#[tokio::test]
async fn read_only_commands_use_configured_directory_when_writes_disabled() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let id = seed(options).await;
    let home = tempfile::tempdir().unwrap();
    let diagnostics_dir = directory.path().display().to_string();
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "[diagnostics]\nenabled = false\ndirectory = {:?}\n",
            diagnostics_dir
        ),
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_halbarad"))
        .arg("diagnostics")
        .arg("list")
        .env("HALBARAD_HOME_DIR", home.path())
        .env("XDG_CACHE_HOME", home.path().join("xdg-cache"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&id));
}

#[tokio::test]
async fn lists_sessions_as_json() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    let id = seed(options).await;

    let output = diagnostics(&url, &["list", "--json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let sessions: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(sessions[0]["uuid"], id);
    assert_eq!(sessions[0]["event_count"], 5);
}

#[tokio::test]
async fn emits_jsonl_without_payload_by_default() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    seed(options).await;

    let output = diagnostics(&url, &["show", "--latest", "--format", "json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(r#""preview":"red\n""#));
    assert!(!stdout.contains("payload_hex"));
}

#[tokio::test]
async fn round_trips_every_observation_variant() {
    struct ExpectedEvent {
        origin: &'static str,
        kind: &'static str,
        preview: Option<&'static str>,
        payload: Option<Vec<u8>>,
        gmcp_module: Option<&'static str>,
        meta: Option<serde_json::Value>,
    }

    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    let journal = Diagnostics::open(options).await.unwrap();
    let id = journal
        .start_session(SessionStart {
            endpoint: "test:4000".to_owned(),
            client_version: "test".to_owned(),
        })
        .unwrap();

    let observations = vec![
        ProtocolObservation::ApplicationData {
            origin: Origin::Server,
            encoding: CharacterEncoding::Utf8,
            payload: b"\x1b[31mred\x1b[0m\n".to_vec().into(),
        },
        ProtocolObservation::Negotiation {
            origin: Origin::Client,
            command: Negotiation::Will,
            option: TelnetOption::Gmcp,
        },
        ProtocolObservation::Negotiation {
            origin: Origin::Server,
            command: Negotiation::Do,
            option: TelnetOption::Gmcp,
        },
        ProtocolObservation::Subnegotiation {
            origin: Origin::Server,
            option: TelnetOption::Gmcp,
            payload: b"Room.Info {\"name\":\"A dark room\"}".to_vec().into(),
        },
        ProtocolObservation::Subnegotiation {
            origin: Origin::Client,
            option: TelnetOption::Naws,
            payload: vec![0x00, 0x50, 0xff].into(),
        },
        ProtocolObservation::Compression {
            origin: Origin::Server,
            enabled: true,
            option: TelnetOption::Mccp3,
        },
        ProtocolObservation::Echo {
            origin: Origin::Server,
            enabled: true,
            sga: true,
        },
        ProtocolObservation::Charset {
            origin: Origin::Server,
            encoding: CharacterEncoding::Latin1,
        },
        ProtocolObservation::GmcpReady {
            origin: Origin::Server,
            advertised_specs: vec!["Core 1".to_owned(), "Room 1".to_owned()],
        },
        ProtocolObservation::GmcpDisabled {
            origin: Origin::Server,
        },
        ProtocolObservation::Command {
            origin: Origin::Server,
            command: TelnetCommand::GoAhead,
        },
        ProtocolObservation::Secret {
            origin: Origin::Client,
            bytes: 7,
            channel: "line",
        },
        ProtocolObservation::Error {
            origin: Origin::Server,
            message: "bad telnet sequence".to_owned(),
        },
    ];
    let expected = vec![
        ExpectedEvent {
            origin: "server",
            kind: "application_data",
            preview: Some("red\n"),
            payload: Some(b"\x1b[31mred\x1b[0m\n".to_vec()),
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "ansi": true,
                "encoding": "UTF-8",
            })),
        },
        ExpectedEvent {
            origin: "client",
            kind: "negotiation",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "command": "WILL",
                "option": "GMCP",
                "option_byte": 201,
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "negotiation",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "command": "DO",
                "option": "GMCP",
                "option_byte": 201,
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "subnegotiation",
            preview: None,
            payload: Some(b"Room.Info {\"name\":\"A dark room\"}".to_vec()),
            gmcp_module: Some("Room.Info"),
            meta: Some(serde_json::json!({
                "option": "GMCP",
                "option_byte": 201,
                "module": "Room.Info",
            })),
        },
        ExpectedEvent {
            origin: "client",
            kind: "subnegotiation",
            preview: None,
            payload: Some(vec![0x00, 0x50, 0xff]),
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "option": "NAWS",
                "option_byte": 31,
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "compression",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "enabled": true,
                "option": "MCCP3",
                "option_byte": 87,
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "echo",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "enabled": true,
                "sga": true,
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "charset",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "encoding": "ISO-8859-1",
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "gmcp_ready",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "advertised_specs": ["Core 1", "Room 1"],
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "gmcp_disabled",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: None,
        },
        ExpectedEvent {
            origin: "server",
            kind: "command",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "command": "GA",
            })),
        },
        ExpectedEvent {
            origin: "client",
            kind: "secret",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "redacted": true,
                "bytes": 7,
                "channel": "line",
            })),
        },
        ExpectedEvent {
            origin: "server",
            kind: "error",
            preview: None,
            payload: None,
            gmcp_module: None,
            meta: Some(serde_json::json!({
                "message": "bad telnet sequence",
            })),
        },
    ];
    assert_eq!(observations.len(), expected.len());

    for observation in observations {
        journal.record(&id, observation);
    }
    journal.end_session(&id, SessionEndDetail::Quit);
    journal.flush().await;
    journal.shutdown().await;

    let store = SessionStore::open_read_only(&url).await.unwrap();
    let replay = store.load_session(&id).await.unwrap().unwrap();
    assert_eq!(replay.session.end_reason.as_deref(), Some("normal"));
    assert_eq!(replay.session.end_detail.as_deref(), Some("quit"));
    assert_eq!(replay.events.len(), expected.len());
    for (index, (event, expected)) in replay.events.iter().zip(&expected).enumerate() {
        assert_eq!(event.seq, i64::try_from(index + 1).unwrap());
        assert_eq!(event.origin, expected.origin, "event {index} origin");
        assert_eq!(event.kind, expected.kind, "event {index} kind");
        assert_eq!(
            event.preview.as_deref(),
            expected.preview,
            "event {index} preview"
        );
        assert_eq!(
            event.payload.as_deref(),
            expected.payload.as_deref(),
            "event {index} payload"
        );
        assert_eq!(
            event.gmcp_module.as_deref(),
            expected.gmcp_module,
            "event {index} gmcp module"
        );
        assert_eq!(
            event.payload_bytes,
            expected
                .payload
                .as_ref()
                .map_or(0, |payload| i64::try_from(payload.len()).unwrap()),
            "event {index} payload bytes"
        );
        let meta = event
            .meta
            .as_deref()
            .map(|meta| serde_json::from_str::<serde_json::Value>(meta).unwrap());
        assert_eq!(meta.as_ref(), expected.meta.as_ref(), "event {index} meta");
    }

    let output = diagnostics(&url, &["show", &id, "--format", "json", "--payload"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), expected.len());
    assert_eq!(lines[0]["origin"], "server");
    assert_eq!(lines[0]["kind"], "application_data");
    assert_eq!(lines[0]["preview"], "red\n");
    assert_eq!(lines[1]["origin"], "client");
    assert_eq!(lines[1]["kind"], "negotiation");
    assert_eq!(lines[8]["kind"], "gmcp_ready");
    assert_eq!(lines[8]["meta"]["advertised_specs"][0], "Core 1");
    assert_eq!(lines[11]["kind"], "secret");
    assert!(lines[11].get("payload_hex").is_none());
    assert!(lines[3]["meta"].get("payload_text").is_none());

    let output = diagnostics(&url, &["show", &id, "--format", "json", "--no-client"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let lines: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines.len(),
        expected.iter().filter(|event| event.origin == "server").count()
    );
    assert!(lines.iter().all(|line| line["origin"] == "server"));
}

#[tokio::test]
async fn unknown_session_fails() {
    let directory = tempfile::tempdir().unwrap();
    let options = config(directory.path());
    let url = options.storage.read_write_url().unwrap();
    seed(options).await;

    let output = diagnostics(&url, &["show", "missing-session"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("session not found"));
}
