use std::error::Error;
use std::fmt;

use halbarad_transcript::{LineKind, NoticeLevel, TranscriptLine};
use serde::Serialize;

/// Failure encoding one transcript line as MUD JSONL.
#[derive(Debug)]
pub enum EncodeError {
    UnboundLine,
    Json(serde_json::Error),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnboundLine => formatter.write_str("cannot encode unbound transcript line"),
            Self::Json(error) => write!(formatter, "encode MUD JSONL: {error}"),
        }
    }
}

impl Error for EncodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::UnboundLine => None,
            Self::Json(error) => Some(error),
        }
    }
}

#[derive(Serialize)]
struct Record<'a> {
    id: u64,
    ts: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<&'static str>,
    text: &'a str,
}

/// Encode one bound transcript line as a single MUD JSONL object.
pub fn encode_line(line: &TranscriptLine) -> Result<String, EncodeError> {
    let id = line.id().ok_or(EncodeError::UnboundLine)?.get();
    let timestamp = line.timestamp().ok_or(EncodeError::UnboundLine)?;
    let (kind, level) = kind_fields(line.kind());
    let record = Record {
        id,
        ts: format_rfc3339_utc(timestamp.unix_millis()),
        kind,
        level,
        text: line.text(),
    };
    serde_json::to_string(&record).map_err(EncodeError::Json)
}

pub(crate) fn kind_fields(kind: LineKind) -> (&'static str, Option<&'static str>) {
    match kind {
        LineKind::ServerOutput => ("server_output", None),
        LineKind::ServerPromptEcho => ("server_prompt_echo", None),
        LineKind::UserInput => ("user_input", None),
        LineKind::ScriptOutput => ("script_output", None),
        LineKind::ClientNotice { level } => ("client_notice", Some(notice_level(level))),
        LineKind::ClientBanner => ("client_banner", None),
    }
}

fn notice_level(level: NoticeLevel) -> &'static str {
    match level {
        NoticeLevel::Info => "info",
        NoticeLevel::Warning => "warning",
        NoticeLevel::Error => "error",
    }
}

pub(crate) fn format_filename_timestamp(unix_millis: u64) -> String {
    let time = UtcTime::from_unix_millis(unix_millis);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

pub(crate) fn format_rfc3339_utc(unix_millis: u64) -> String {
    let time = UtcTime::from_unix_millis(unix_millis);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        time.year, time.month, time.day, time.hour, time.minute, time.second, time.millis
    )
}

struct UtcTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u64,
    minute: u64,
    second: u64,
    millis: u64,
}

impl UtcTime {
    fn from_unix_millis(unix_millis: u64) -> Self {
        let millis = unix_millis % 1_000;
        let total_seconds = unix_millis / 1_000;
        let days = total_seconds / 86_400;
        let seconds_of_day = total_seconds % 86_400;
        let hour = seconds_of_day / 3_600;
        let minute = (seconds_of_day % 3_600) / 60;
        let second = seconds_of_day % 60;
        let (year, month, day) = civil_from_days(days as i64);
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millis,
        }
    }
}

/// Convert days since 1970-01-01 into a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (
        year + if month <= 2 { 1 } else { 0 },
        month as u32,
        day as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_transcript::{Timestamp, Transcript};

    fn bound_line(text: &str, kind: LineKind, millis: u64) -> TranscriptLine {
        let mut transcript = Transcript::new(10).unwrap();
        transcript
            .push_at(
                TranscriptLine::new(text, kind),
                Timestamp::from_unix_millis(millis),
            )
            .unwrap();
        transcript.lines().next().unwrap().clone()
    }

    #[test]
    fn formats_rfc3339_and_filename_timestamps() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_rfc3339_utc(951_782_400_123),
            "2000-02-29T00:00:00.123Z"
        );
        assert_eq!(
            format_rfc3339_utc(1_000_000_000_000),
            "2001-09-09T01:46:40.000Z"
        );
        assert_eq!(
            format_filename_timestamp(951_782_400_123),
            "20000229-000000"
        );
    }

    #[test]
    fn encodes_all_line_kinds() {
        let server = bound_line("hello", LineKind::ServerOutput, 0);
        assert_eq!(
            encode_line(&server).unwrap(),
            r#"{"id":1,"ts":"1970-01-01T00:00:00.000Z","kind":"server_output","text":"hello"}"#
        );

        let notice = bound_line(
            "warning",
            LineKind::ClientNotice {
                level: NoticeLevel::Warning,
            },
            0,
        );
        assert_eq!(
            encode_line(&notice).unwrap(),
            r#"{"id":1,"ts":"1970-01-01T00:00:00.000Z","kind":"client_notice","level":"warning","text":"warning"}"#
        );

        for (kind, expected) in [
            (LineKind::ServerPromptEcho, "server_prompt_echo"),
            (LineKind::UserInput, "user_input"),
            (LineKind::ScriptOutput, "script_output"),
            (LineKind::ClientBanner, "client_banner"),
        ] {
            let line = bound_line("x", kind, 0);
            let value: serde_json::Value =
                serde_json::from_str(&encode_line(&line).unwrap()).unwrap();
            assert_eq!(value["kind"], expected);
            assert!(value.get("level").is_none());
        }
    }

    #[test]
    fn escapes_special_characters_and_preserves_unicode() {
        let line = bound_line("a\"b\n\u{1b}[32m✓\u{1b}[0m", LineKind::ServerOutput, 0);
        let encoded = encode_line(&line).unwrap();
        assert!(
            encoded.contains(r#"\"b\n\u001b[32m✓\u001b[0m"#),
            "{encoded}"
        );
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(value["text"], "a\"b\n\u{1b}[32m✓\u{1b}[0m");
    }

    #[test]
    fn rejects_unbound_lines() {
        let line = TranscriptLine::new("unbound", LineKind::ServerOutput);
        assert!(matches!(encode_line(&line), Err(EncodeError::UnboundLine)));
    }
}
