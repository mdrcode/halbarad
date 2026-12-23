use std::io::Write;

use halbarad_diagnostics::ReplaySession;
use halbarad_telnet::{CharacterEncoding, prompt::ServerOutputBuffer};
use serde_json::{Map, Value, json};

use super::cli::ShowArgs;
use super::format::{format_epoch, hex, seconds};

pub(super) fn render_transcript(
    out: &mut impl Write,
    session: &ReplaySession,
    args: &ShowArgs,
) -> anyhow::Result<()> {
    print_header(out, session)?;
    let mut output = ServerOutputBuffer::new();
    let mut encoding = CharacterEncoding::Utf8;

    for event in &session.events {
        if !args.client && event.origin == "client" {
            continue;
        }
        let meta = parse_meta(event);
        match event.kind.as_str() {
            "application_data" if event.origin == "server" => {
                let payload = event.payload.as_deref().unwrap_or_default();
                encoding = encoding_from_meta(meta.as_ref()).unwrap_or(encoding);
                let decoded = encoding.decode(payload);
                let mut lines = Vec::new();
                output.feed(&decoded, &mut lines);
                for line in lines {
                    writeln!(out, "{}", line.text)?;
                }
            }
            "application_data" => {
                if args.client {
                    let text = event
                        .preview
                        .as_deref()
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            String::from_utf8_lossy(event.payload.as_deref().unwrap_or_default())
                                .into_owned()
                        });
                    writeln!(out, "→ {text}")?;
                }
            }
            "command" => {
                if matches!(meta_str(meta.as_ref(), "command"), Some("GA" | "GoAhead"))
                    && let Some(prompt) = output.take_prompt()
                {
                    writeln!(out, "[prompt] {}", prompt.text)?;
                }
            }
            "charset" => {
                if let Some(next) = encoding_from_meta(meta.as_ref()) {
                    encoding = next;
                }
                writeln!(
                    out,
                    "[charset] {}",
                    meta_str(meta.as_ref(), "encoding").unwrap_or("?")
                )?;
            }
            "subnegotiation" => {
                let option = meta_str(meta.as_ref(), "option").unwrap_or("?");
                let text = String::from_utf8_lossy(event.payload.as_deref().unwrap_or_default());
                writeln!(out, "[subnegotiation {option}] {text}")?;
            }
            "negotiation" => {
                writeln!(
                    out,
                    "[telnet] {} {}",
                    meta_str(meta.as_ref(), "command").unwrap_or("?"),
                    meta_str(meta.as_ref(), "option").unwrap_or("?"),
                )?;
            }
            "compression" => {
                writeln!(
                    out,
                    "[compression] {} enabled={}",
                    meta_str(meta.as_ref(), "option").unwrap_or("?"),
                    meta_bool(meta.as_ref(), "enabled").unwrap_or(false),
                )?;
            }
            "echo" => {
                writeln!(
                    out,
                    "[echo] enabled={} sga={}",
                    meta_bool(meta.as_ref(), "enabled").unwrap_or(false),
                    meta_bool(meta.as_ref(), "sga").unwrap_or(false),
                )?;
            }
            "gmcp_ready" => writeln!(out, "[gmcp] ready")?,
            "gmcp_disabled" => writeln!(out, "[gmcp] disabled")?,
            "error" => writeln!(
                out,
                "[error] {}",
                meta_str(meta.as_ref(), "message").unwrap_or("unknown error")
            )?,
            "secret" => writeln!(
                out,
                "[secret] {} bytes on {}",
                meta_i64(meta.as_ref(), "bytes").unwrap_or(0),
                meta_str(meta.as_ref(), "channel").unwrap_or("?"),
            )?,
            // Legacy journals stored outbound frame batches as one event.
            "telnet_send" => {
                let frames = meta
                    .as_ref()
                    .and_then(|meta| meta.get("frames"))
                    .map(Value::to_string)
                    .unwrap_or_else(|| "[]".to_owned());
                writeln!(out, "[telnet_send] {frames}")?;
            }
            other => writeln!(out, "[{other}]")?,
        }
    }

    if let Some(prompt) = output.snapshot_prompt() {
        writeln!(out, "[prompt] {}", prompt.text)?;
    }
    Ok(())
}

pub(super) fn print_events(
    out: &mut impl Write,
    session: &ReplaySession,
    args: &ShowArgs,
) -> anyhow::Result<()> {
    print_header(out, session)?;
    for event in &session.events {
        if !args.client && event.origin == "client" {
            continue;
        }
        let meta = parse_meta(event);
        write!(
            out,
            "seq={} t=+{:.3}s origin={} kind={}",
            event.seq,
            relative_seconds(session, event.recorded_at),
            event.origin,
            event.kind,
        )?;
        if let Some(preview) = &event.preview {
            write!(out, " preview={preview:?}")?;
        }
        if let Some(meta) = meta {
            write!(out, " meta={meta}")?;
        }
        if args.payload
            && let Some(payload) = &event.payload
        {
            write!(out, " payload_hex={}", hex(payload))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub(super) fn print_json(
    out: &mut impl Write,
    session: &ReplaySession,
    args: &ShowArgs,
) -> anyhow::Result<()> {
    for event in &session.events {
        if !args.client && event.origin == "client" {
            continue;
        }
        let mut object = Map::new();
        object.insert("seq".to_owned(), json!(event.seq));
        object.insert("recorded_at".to_owned(), json!(event.recorded_at));
        object.insert("origin".to_owned(), json!(event.origin));
        object.insert("kind".to_owned(), json!(event.kind));
        if let Some(preview) = &event.preview {
            object.insert("preview".to_owned(), json!(preview));
        }
        if let Some(meta) = parse_meta(event) {
            object.insert("meta".to_owned(), meta);
        }
        if args.payload
            && let Some(payload) = &event.payload
        {
            object.insert("payload_hex".to_owned(), json!(hex(payload)));
        }
        writeln!(out, "{}", Value::Object(object))?;
    }
    Ok(())
}

fn print_header(out: &mut impl Write, session: &ReplaySession) -> anyhow::Result<()> {
    let row = &session.session;
    writeln!(out, "session {}", row.uuid)?;
    writeln!(out, "endpoint {}", row.endpoint)?;
    writeln!(out, "started {}", format_epoch(row.started_at))?;
    if let Some(ended_at) = row.ended_at {
        writeln!(out, "duration {:.3}s", seconds(ended_at - row.started_at))?;
    } else {
        writeln!(out, "duration open")?;
    }
    writeln!(
        out,
        "events {} ({})",
        session.events.len(),
        row.end_reason.as_deref().unwrap_or("open")
    )?;
    writeln!(out)?;
    Ok(())
}

fn parse_meta(event: &halbarad_diagnostics::protocol_logical::Model) -> Option<Value> {
    event
        .meta
        .as_deref()
        .and_then(|meta| serde_json::from_str(meta).ok())
}

fn meta_str<'a>(meta: Option<&'a Value>, key: &str) -> Option<&'a str> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_str)
}

fn meta_bool(meta: Option<&Value>, key: &str) -> Option<bool> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_bool)
}

fn meta_i64(meta: Option<&Value>, key: &str) -> Option<i64> {
    meta.and_then(|meta| meta.get(key)).and_then(Value::as_i64)
}

fn encoding_from_meta(meta: Option<&Value>) -> Option<CharacterEncoding> {
    meta_str(meta, "encoding").and_then(CharacterEncoding::from_name)
}

fn relative_seconds(session: &ReplaySession, recorded_at: i64) -> f64 {
    seconds(recorded_at - session.session.started_at)
}

#[cfg(test)]
mod tests {
    use super::super::cli::Format;
    use super::*;
    use halbarad_diagnostics::{protocol_logical, sessions};

    fn session() -> ReplaySession {
        ReplaySession {
            session: sessions::Model {
                id: 1,
                uuid: "session".to_owned(),
                started_at: 0,
                ended_at: Some(1_000_000),
                end_reason: Some("normal".to_owned()),
                end_detail: Some("closed".to_owned()),
                endpoint: "test:4000".to_owned(),
                client_version: "test".to_owned(),
                journal: "{}".to_owned(),
                event_count: 3,
                payload_bytes: 22,
            },
            events: vec![
                protocol_logical::Model {
                    id: 1,
                    session_id: 1,
                    seq: 1,
                    origin: "server".to_owned(),
                    recorded_at: 0,
                    kind: "application_data".to_owned(),
                    payload: Some(b"\x1b[31mred\x1b[0m\n".to_vec()),
                    meta: Some(r#"{"ansi":true,"encoding":"UTF-8"}"#.to_owned()),
                    preview: Some("red\n".to_owned()),
                    gmcp_module: None,
                    payload_bytes: 13,
                },
                protocol_logical::Model {
                    id: 2,
                    session_id: 1,
                    seq: 2,
                    origin: "server".to_owned(),
                    recorded_at: 1000,
                    kind: "application_data".to_owned(),
                    payload: Some(b"HP: 100> ".to_vec()),
                    meta: Some(r#"{"ansi":false,"encoding":"UTF-8"}"#.to_owned()),
                    preview: Some("HP: 100> ".to_owned()),
                    gmcp_module: None,
                    payload_bytes: 9,
                },
                protocol_logical::Model {
                    id: 3,
                    session_id: 1,
                    seq: 3,
                    origin: "server".to_owned(),
                    recorded_at: 2000,
                    kind: "command".to_owned(),
                    payload: None,
                    meta: Some(r#"{"command":"GA"}"#.to_owned()),
                    preview: None,
                    gmcp_module: None,
                    payload_bytes: 0,
                },
            ],
        }
    }

    fn args() -> ShowArgs {
        ShowArgs {
            latest: false,
            format: Format::Transcript,
            client: false,
            payload: false,
            session: Some("session".to_owned()),
        }
    }

    #[test]
    fn renders_transcript_with_prompt() {
        let mut output = Vec::new();
        render_transcript(&mut output, &session(), &args()).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("red"));
        assert!(output.contains("[prompt] HP: 100> "));
    }

    #[test]
    fn json_omits_payload_by_default() {
        let mut output = Vec::new();
        print_json(&mut output, &session(), &args()).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains(r#""preview":"red\n""#));
        assert!(!output.contains("payload_hex"));
    }
}
