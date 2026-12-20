use std::io::Write;

use halbarad_diagnostics::SessionSummary;
use serde_json::{Value, json};

use super::format::format_epoch;
pub(super) fn print_session_list_json(
    out: &mut impl Write,
    sessions: &[SessionSummary],
) -> anyhow::Result<()> {
    let values: Vec<Value> = sessions
        .iter()
        .map(|session| {
            json!({
                "uuid": session.uuid,
                "endpoint": session.endpoint,
                "started_at": session.started_at,
                "ended_at": session.ended_at,
                "end_reason": session.end_reason,
                "end_detail": session.end_detail,
                "event_count": session.event_count,
                "payload_bytes": session.payload_bytes,
            })
        })
        .collect();
    writeln!(out, "{}", Value::Array(values))?;
    Ok(())
}

pub(super) fn print_session_list(
    out: &mut impl Write,
    sessions: &[SessionSummary],
) -> anyhow::Result<()> {
    if sessions.is_empty() {
        writeln!(out, "no sessions")?;
        return Ok(());
    }
    writeln!(
        out,
        "{:<38}  {:<24}  {:<27}  {:>8}  {:>10}  END",
        "SESSION", "ENDPOINT", "STARTED (UTC)", "EVENTS", "BYTES"
    )?;
    for session in sessions {
        writeln!(
            out,
            "{:<38}  {:<24}  {:<27}  {:>8}  {:>10}  {}",
            session.uuid,
            session.endpoint,
            format_epoch(session.started_at),
            session.event_count,
            session.payload_bytes,
            session.end_reason.as_deref().unwrap_or("-"),
        )?;
    }
    Ok(())
}
