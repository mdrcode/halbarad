use std::process::Command;

use halbarad_connection::telnet::{CharacterEncoding, TelnetOption};
use halbarad_connection::{
    Origin, ProtocolEmitter, ProtocolEvent, ProtocolKind, ProtocolMeta, SessionEndReason,
    SessionStart,
};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig, QueueConfig, RetentionConfig};

fn config(database_url: String) -> DiagnosticsConfig {
    DiagnosticsConfig {
        database_url,
        queue: QueueConfig { max_events: 1_000 },
        retention: RetentionConfig {
            prune_on_startup: false,
            ..RetentionConfig::default()
        },
        ..DiagnosticsConfig::default()
    }
}

async fn seed(url: &str) -> String {
    let diagnostics = Diagnostics::open(config(url.to_owned())).await.unwrap();
    let id = diagnostics
        .start_session(SessionStart {
            endpoint: "test:4000".to_owned(),
            client_version: "test".to_owned(),
        })
        .unwrap();
    diagnostics.emit(
        &id,
        ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
            .with_payload(b"\x1b[31mred\x1b[0m\n".to_vec())
            .with_meta(ProtocolMeta::ApplicationData {
                encoding: CharacterEncoding::Utf8,
            }),
    );
    diagnostics.emit(
        &id,
        ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
            .with_payload(b"HP: 100> ".to_vec())
            .with_meta(ProtocolMeta::ApplicationData {
                encoding: CharacterEncoding::Utf8,
            }),
    );
    diagnostics.emit(
        &id,
        ProtocolEvent::new(Origin::Server, ProtocolKind::Command).with_meta(
            ProtocolMeta::Command {
                command: halbarad_connection::telnet::protocol::TelnetCommand::GoAhead,
            },
        ),
    );
    diagnostics.emit(
        &id,
        ProtocolEvent::new(Origin::Server, ProtocolKind::GmcpReady),
    );
    diagnostics.emit(
        &id,
        ProtocolEvent::new(Origin::Server, ProtocolKind::Subnegotiation)
            .with_payload(b"Room.Info {\"name\":\"A dark room\"}".to_vec())
            .with_meta(ProtocolMeta::Subnegotiation {
                option: TelnetOption::Gmcp,
            }),
    );
    diagnostics.end_session(&id, SessionEndReason::Normal);
    diagnostics.flush().await;
    diagnostics.shutdown().await;
    id
}

fn session(url: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_halbarad"))
        .arg("session")
        .arg("--db")
        .arg(url)
        .args(args)
        .output()
        .unwrap()
}

#[tokio::test]
async fn renders_transcript_from_stored_session() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let id = seed(&url).await;

    let output = session(&url, &["replay", "--latest"]);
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
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let id = seed(&url).await;

    let output = session(&url, &["list"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(&id));
    assert!(stdout.contains("test:4000"));
    assert!(stdout.contains("5"));
}

#[tokio::test]
async fn lists_sessions_as_json() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let id = seed(&url).await;

    let output = session(&url, &["list", "--json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let sessions: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(sessions[0]["uuid"], id);
    assert_eq!(sessions[0]["event_count"], 5);
}

#[tokio::test]
async fn emits_jsonl_without_payload_by_default() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    seed(&url).await;

    let output = session(&url, &["replay", "--latest", "--format", "json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(r#""preview":"red\n""#));
    assert!(!stdout.contains("payload_hex"));
}

#[tokio::test]
async fn emits_engine_state() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    seed(&url).await;

    let output = session(&url, &["simulate", "--latest", "--format", "state"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("final state="));
    assert!(stdout.contains("ready=true"));
    assert!(stdout.contains("room=A dark room"));
    assert!(stdout.contains(r#"gmcp=Some("Room.Info")"#));
}

#[tokio::test]
async fn emits_engine_actions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    seed(&url).await;

    let output = session(&url, &["simulate", "--latest", "--format", "actions"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("actions="));
}

#[tokio::test]
async fn unknown_session_fails() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("replay.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    seed(&url).await;

    let output = session(&url, &["replay", "missing-session"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("session not found"));
}
