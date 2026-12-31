use std::io::{self, BufRead, BufWriter, Write};
use std::path::PathBuf;

use halbarad_text::ansi;
use halbarad_transcript::TranscriptLine;
use serde_json::Value;

use crate::mud_jsonl::{format_rfc3339_utc, kind_fields};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Txt,
    Html,
}

impl Template {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "txt" => Some(Self::Txt),
            "html" => Some(Self::Html),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Html => "html",
        }
    }
}

#[derive(Debug)]
pub enum RenderError {
    Io(io::Error),
    InvalidLine { line: usize, message: String },
    UnboundLine { line: usize },
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::InvalidLine { line, message } => write!(formatter, "line {line}: {message}"),
            Self::UnboundLine { line } => {
                write!(formatter, "line {line}: transcript line is unbound")
            }
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidLine { .. } | Self::UnboundLine { .. } => None,
        }
    }
}

impl From<io::Error> for RenderError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Render a MUD JSONL play log as plain text or self-contained HTML.
pub fn render_jsonl<R: BufRead, W: Write>(
    template: Template,
    title: &str,
    reader: R,
    out: &mut W,
) -> Result<(), RenderError> {
    let mut records = RecordReader::new(reader);
    let mut renderer = Renderer::new(template, title, out);
    while let Some(record) = records.next()? {
        renderer.write_record(&record.line())?;
    }
    renderer.finish()
}

/// Render transcript lines as plain text or self-contained HTML.
pub fn render_transcript<W: Write>(
    template: Template,
    title: &str,
    lines: &[TranscriptLine],
    out: &mut W,
) -> Result<(), RenderError> {
    let mut renderer = Renderer::new(template, title, out);
    for (index, line) in lines.iter().enumerate() {
        let timestamp = line
            .timestamp()
            .ok_or(RenderError::UnboundLine { line: index + 1 })?;
        let timestamp = format_rfc3339_utc(timestamp.unix_millis());
        let (kind, level) = kind_fields(line.kind());
        renderer.write_record(&RenderLine {
            timestamp: &timestamp,
            kind,
            level,
            text: line.text(),
        })?;
    }
    renderer.finish()
}

/// Render transcript lines to a private temporary file and return its path.
pub fn render_transcript_to_temp(
    template: Template,
    lines: &[TranscriptLine],
) -> Result<PathBuf, RenderError> {
    let mut builder = tempfile::Builder::new();
    let suffix = format!(".{}", template.extension());
    builder.prefix("halbarad-transcript-tmp-").suffix(&suffix);
    let mut named = builder.tempfile().map_err(RenderError::Io)?;
    let title = named
        .path()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "transcript".to_owned());
    {
        let mut writer = BufWriter::new(named.as_file_mut());
        render_transcript(template, &title, lines, &mut writer)?;
        writer.flush()?;
    }
    let (_file, path) = named.keep().map_err(|error| RenderError::Io(error.error))?;
    Ok(path)
}

struct RenderLine<'a> {
    timestamp: &'a str,
    kind: &'a str,
    level: Option<&'a str>,
    text: &'a str,
}

struct Renderer<'a, W: Write> {
    template: Template,
    title: &'a str,
    out: &'a mut W,
    html_header_written: bool,
}

impl<'a, W: Write> Renderer<'a, W> {
    fn new(template: Template, title: &'a str, out: &'a mut W) -> Self {
        Self {
            template,
            title,
            out,
            html_header_written: false,
        }
    }

    fn write_record(&mut self, record: &RenderLine<'_>) -> Result<(), RenderError> {
        match self.template {
            Template::Txt => self.write_txt_record(record),
            Template::Html => {
                if !self.html_header_written {
                    self.write_html_header(Some(record.timestamp))?;
                    self.html_header_written = true;
                }
                self.write_html_record(record)
            }
        }
    }

    fn finish(mut self) -> Result<(), RenderError> {
        if self.template == Template::Html {
            if !self.html_header_written {
                self.write_html_header(None)?;
            }
            write!(
                self.out,
                "</main>
<script>{HTML_SCRIPT}</script>
</body>
</html>
"
            )?;
        }
        Ok(())
    }

    fn write_txt_record(&mut self, record: &RenderLine<'_>) -> Result<(), RenderError> {
        let (text, _) = ansi::strip(record.text);
        match record.kind {
            "user_input" => writeln!(self.out, "> {text}")?,
            "client_notice" => {
                let level = record.level.unwrap_or("info");
                writeln!(self.out, "[{level}] {text}")?;
            }
            "server_output" | "server_prompt_echo" | "script_output" | "client_banner" => {
                writeln!(self.out, "{text}")?
            }
            kind => writeln!(self.out, "[{kind}] {text}")?,
        }
        Ok(())
    }

    fn write_html_header(&mut self, started: Option<&str>) -> Result<(), RenderError> {
        let title = escape_html(self.title);
        write!(
            self.out,
            "<!doctype html>
<html lang=\"en\">
<head>
<meta charset=\"utf-8\">
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">
<title>Halbarad play log — {title}</title>
<style>{HTML_STYLE}</style>
</head>
<body>
<main class=\"log\">
<header>
<div class=\"header-row\">
<h1>{title}</h1>
<button id=\"theme-toggle\" class=\"theme-toggle\" type=\"button\">☀️ Light mode</button>
</div>
"
        )?;
        if let Some(timestamp) = started {
            let start = escape_html(timestamp);
            write!(
                self.out,
                "<p class=\"started\">Starting on <time datetime=\"{start}\">{start}</time></p>"
            )?;
        }
        write!(self.out, "</header>\n")?;
        Ok(())
    }

    fn write_html_record(&mut self, record: &RenderLine<'_>) -> Result<(), RenderError> {
        let (text, _) = ansi::strip(record.text);
        let text = escape_html(&text);
        let timestamp = escape_html(record.timestamp);
        let time_of_day = escape_html(time_of_day(record.timestamp));
        let kind_class = kind_class(record.kind);
        write!(
            self.out,
            "<div class=\"line kind-{kind_class}\"><time datetime=\"{timestamp}\">{time_of_day}</time><div class=\"content\">"
        )?;
        match record.kind {
            "user_input" => write!(
                self.out,
                "<span class=\"prefix\">&gt; </span><span class=\"text\">{text}</span>"
            )?,
            "client_notice" => {
                let level = record.level.unwrap_or("info");
                let escaped_level = escape_html(level);
                write!(
                    self.out,
                    "<span class=\"level {}\">[{escaped_level}]</span> <span class=\"text\">{text}</span>",
                    level_class(level)
                )?;
            }
            "server_output" | "server_prompt_echo" | "script_output" | "client_banner" => {
                write!(self.out, "<span class=\"text\">{text}</span>")?;
            }
            kind => {
                let escaped_kind = escape_html(kind);
                write!(
                    self.out,
                    "<span class=\"kind\">[{escaped_kind}]</span> <span class=\"text\">{text}</span>"
                )?;
            }
        }
        writeln!(self.out, "</div></div>")?;
        Ok(())
    }
}

struct LogRecord {
    timestamp: String,
    kind: String,
    level: Option<String>,
    text: String,
}

impl LogRecord {
    fn line(&self) -> RenderLine<'_> {
        RenderLine {
            timestamp: &self.timestamp,
            kind: &self.kind,
            level: self.level.as_deref(),
            text: &self.text,
        }
    }
}

struct RecordReader<R> {
    reader: R,
    line: String,
    number: usize,
}

impl<R: BufRead> RecordReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            line: String::new(),
            number: 0,
        }
    }

    fn next(&mut self) -> Result<Option<LogRecord>, RenderError> {
        self.line.clear();
        let read = self.reader.read_line(&mut self.line)?;
        if read == 0 {
            return Ok(None);
        }
        self.number += 1;
        let trimmed = self.line.trim_end_matches(|ch| ch == '\r' || ch == '\n');
        if trimmed.is_empty() {
            return Err(RenderError::InvalidLine {
                line: self.number,
                message: "empty record".to_owned(),
            });
        }
        parse_record(trimmed)
            .map(Some)
            .map_err(|message| RenderError::InvalidLine {
                line: self.number,
                message,
            })
    }
}

fn parse_record(line: &str) -> Result<LogRecord, String> {
    let value: Value =
        serde_json::from_str(line).map_err(|error| format!("invalid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "record must be a JSON object".to_owned())?;
    let string_field = |name: &str| -> Result<&str, String> {
        let value = object
            .get(name)
            .ok_or_else(|| format!("missing field `{name}`"))?;
        value
            .as_str()
            .ok_or_else(|| format!("field `{name}` must be a string"))
    };
    let timestamp = string_field("ts")?.to_owned();
    let kind = string_field("kind")?.to_owned();
    let text = string_field("text")?.to_owned();
    let level = match object.get("level") {
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| "field `level` must be a string".to_owned())?
                .to_owned(),
        ),
        None => None,
    };
    Ok(LogRecord {
        timestamp,
        kind,
        level,
        text,
    })
}

fn kind_class(kind: &str) -> &'static str {
    match kind {
        "server_output" => "server-output",
        "server_prompt_echo" => "server-prompt-echo",
        "user_input" => "user-input",
        "script_output" => "script-output",
        "client_notice" => "client-notice",
        "client_banner" => "client-banner",
        _ => "unknown",
    }
}

fn level_class(level: &str) -> &'static str {
    match level {
        "warning" => "level-warning",
        "error" => "level-error",
        _ => "level-info",
    }
}

fn time_of_day(timestamp: &str) -> &str {
    let Some((_, time)) = timestamp.split_once('T') else {
        return timestamp;
    };
    let time = time.split('.').next().unwrap_or(time);
    time.trim_end_matches('Z')
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

const HTML_STYLE: &str = r#"
:root {
  color-scheme: dark;
  --bg: #2b2b2b;
  --fg: #a9b7c6;
  --muted: #8b949e;
  --border: #4a4d4f;
  --input: #6897bb;
  --notice: #cc7832;
  --error: #e06c75;
  --banner: #9876aa;
  --script: #7fa56a;
}
:root[data-theme="light"] {
  color-scheme: light;
  --bg: #fffcf0;
  --fg: #100f0f;
  --muted: #6f6e69;
  --border: #e6e4d9;
  --input: #205ea6;
  --notice: #bc5215;
  --error: #af3029;
  --banner: #5e409d;
  --script: #66800b;
}
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--fg);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 14px;
  line-height: 1.3;
}
main { max-width: 80rem; margin: 0 auto; padding: 1rem 1.5rem 3rem; }
header { border-bottom: 1px solid var(--border); margin-bottom: 1rem; padding-bottom: .75rem; }
.header-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 1rem;
}
h1 { margin: 0; font-size: 1rem; font-weight: 600; overflow-wrap: anywhere; }
.theme-toggle {
  border: 1px solid var(--border);
  border-radius: 999px;
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: .78rem;
  line-height: 1.2;
  padding: .35rem .65rem;
  cursor: pointer;
  white-space: nowrap;
}
.theme-toggle:hover {
  color: var(--fg);
  border-color: var(--fg);
}
.theme-toggle:focus-visible {
  outline: 2px solid var(--input);
  outline-offset: 2px;
}
.started { margin: .35rem 0 0; color: var(--muted); font-size: .8rem; }
.started time { color: inherit; font-size: inherit; padding-top: 0; }
.line {
  display: grid;
  grid-template-columns: 4.5rem minmax(0, 1fr);
  gap: .4rem;
  padding: .03rem 0;
}
time { color: var(--muted); font-size: .72rem; padding-top: .12rem; white-space: nowrap; }
.content { min-width: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
.prefix { color: var(--input); font-weight: 600; }
.kind-user-input .text { color: var(--input); }
.kind-client-notice .text { color: var(--notice); }
.kind-client-banner .text { color: var(--banner); }
.kind-script-output .text { color: var(--script); }
.kind-server-prompt-echo .text { color: var(--muted); }
.level { font-weight: 600; }
.level-warning { color: var(--notice); }
.level-error { color: var(--error); }
.level-info { color: var(--muted); }
.kind { color: var(--muted); }
@media (max-width: 600px) {
  .header-row { flex-wrap: wrap; }
  .line { grid-template-columns: 1fr; gap: .1rem; }
}
"#;

const HTML_SCRIPT: &str = r#"
(() => {
  const root = document.documentElement;
  const button = document.getElementById('theme-toggle');
  const currentTheme = () => root.dataset.theme || 'dark';
  const updateButton = () => {
    const dark = currentTheme() === 'dark';
    button.textContent = dark ? '☀️ Light mode' : '🌙 Dark mode';
    button.setAttribute('aria-label', dark ? 'Switch to light mode' : 'Switch to dark mode');
    button.setAttribute('aria-pressed', String(dark));
  };
  button.addEventListener('click', () => {
    root.dataset.theme = currentTheme() === 'dark' ? 'light' : 'dark';
    updateButton();
  });
  updateButton();
})();
"#;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use halbarad_transcript::{LineKind, NoticeLevel, Timestamp, Transcript, TranscriptLine};

    use super::*;

    const SAMPLE: &str = concat!(
        r#"{"id":1,"ts":"2026-12-30T12:34:56.123Z","kind":"server_output","text":"Hello"}"#,
        "\n",
        r#"{"id":2,"ts":"2026-12-30T12:34:56.250Z","kind":"user_input","text":"north"}"#,
        "\n",
        r#"{"id":3,"ts":"2026-12-30T12:34:56.400Z","kind":"client_notice","level":"warning","text":"Connection lost"}"#,
        "\n",
        r#"{"id":4,"ts":"2026-12-30T12:34:56.500Z","kind":"script_output","text":"\u001b[1;32mScript says hi\u001b[0m","extra":true}"#,
        "\n",
        r#"{"id":5,"ts":"2026-12-30T12:34:56.600Z","kind":"future_kind","text":"new"}"#,
        "\n",
    );

    fn render_txt_for(input: &str) -> Result<String, RenderError> {
        let mut out = Vec::new();
        render_jsonl(
            Template::Txt,
            "session.mud.jsonl",
            Cursor::new(input.as_bytes()),
            &mut out,
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn render_html_for(input: &str, title: &str) -> Result<String, RenderError> {
        let mut out = Vec::new();
        render_jsonl(
            Template::Html,
            title,
            Cursor::new(input.as_bytes()),
            &mut out,
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn transcript_with_lines() -> Vec<TranscriptLine> {
        let mut transcript = Transcript::new(10).unwrap();
        transcript
            .push_at(
                TranscriptLine::new("Hello", LineKind::ServerOutput),
                Timestamp::from_unix_millis(951_782_400_123),
            )
            .unwrap();
        transcript
            .push_at(
                TranscriptLine::new("north", LineKind::UserInput),
                Timestamp::from_unix_millis(951_782_400_250),
            )
            .unwrap();
        transcript
            .push_at(
                TranscriptLine::new(
                    "Connection lost",
                    LineKind::ClientNotice {
                        level: NoticeLevel::Warning,
                    },
                ),
                Timestamp::from_unix_millis(951_782_400_400),
            )
            .unwrap();
        transcript.lines().cloned().collect()
    }

    #[test]
    fn renders_plain_text_with_kind_prefixes_and_stripped_ansi() {
        assert_eq!(
            render_txt_for(SAMPLE).unwrap(),
            "Hello\n> north\n[warning] Connection lost\nScript says hi\n[future_kind] new\n"
        );
    }

    #[test]
    fn renders_html_document_with_kind_classes_and_stripped_ansi() {
        let html = render_html_for(SAMPLE, "session.mud.jsonl").unwrap();
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<title>Halbarad play log — session.mud.jsonl</title>"));
        assert!(html.contains(
            "<p class=\"started\">Starting on <time datetime=\"2026-12-30T12:34:56.123Z\">2026-12-30T12:34:56.123Z</time></p>"
        ));
        assert!(html.contains("<time datetime=\"2026-12-30T12:34:56.123Z\">12:34:56</time>"));
        assert!(html.contains("<time datetime=\"2026-12-30T12:34:56.250Z\">12:34:56</time>"));
        assert!(html.contains("<div class=\"line kind-user-input\">"));
        assert!(
            html.contains("<span class=\"prefix\">&gt; </span><span class=\"text\">north</span>")
        );
        assert!(html.contains("Script says hi"));
        assert!(!html.contains('\u{1b}'));
        assert!(html.contains(
            "<button id=\"theme-toggle\" class=\"theme-toggle\" type=\"button\">☀️ Light mode</button>"
        ));
        assert!(html.contains("root.dataset.theme || 'dark'"));
    }

    #[test]
    fn renders_empty_html_without_start_time() {
        let html = render_html_for("", "empty.mud.jsonl").unwrap();
        assert!(!html.contains("Starting on"));
        assert!(html.contains("</main>"));
    }

    #[test]
    fn escapes_html_and_title() {
        let input = concat!(
            r#"{"id":1,"ts":"2026-12-30T12:34:56.123Z","kind":"server_output","text":"<script>alert(\"x\") & 'y'</script>"}"#,
            "\n",
        );
        let html = render_html_for(input, "<log>.mud.jsonl").unwrap();
        assert!(html.contains("<title>Halbarad play log — &lt;log&gt;.mud.jsonl</title>"));
        assert!(
            html.contains("&lt;script&gt;alert(&quot;x&quot;) &amp; &#39;y&#39;&lt;/script&gt;")
        );
        assert!(!html.contains("<script>alert"));
    }

    #[test]
    fn reports_malformed_or_incomplete_records_with_line_number() {
        let err = render_txt_for("not json\n").unwrap_err();
        assert!(format!("{err}").contains("line 1: invalid JSON"), "{err}");

        let err = render_txt_for(
            "{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"ok\"}\n{}\n",
        )
        .unwrap_err();
        assert!(
            format!("{err}").contains("line 2: missing field `ts`"),
            "{err}"
        );
    }

    #[test]
    fn extracts_time_of_day() {
        assert_eq!(time_of_day("2026-12-30T12:34:56.123Z"), "12:34:56");
        assert_eq!(time_of_day("2026-12-30T12:34:56Z"), "12:34:56");
        assert_eq!(time_of_day("not-a-timestamp"), "not-a-timestamp");
    }

    #[test]
    fn rejects_empty_lines() {
        let err = render_txt_for("\n").unwrap_err();
        assert!(format!("{err}").contains("line 1: empty record"), "{err}");
    }

    #[test]
    fn renders_bound_transcript_lines() {
        let lines = transcript_with_lines();
        let mut txt = Vec::new();
        render_transcript(Template::Txt, "transcript", &lines, &mut txt).unwrap();
        assert_eq!(
            String::from_utf8(txt).unwrap(),
            "Hello\n> north\n[warning] Connection lost\n"
        );

        let mut html = Vec::new();
        render_transcript(Template::Html, "transcript", &lines, &mut html).unwrap();
        let html = String::from_utf8(html).unwrap();
        let timestamp = format_rfc3339_utc(951_782_400_123);
        assert!(html.contains("<title>Halbarad play log — transcript</title>"));
        assert!(html.contains(&format!(
            "<p class=\"started\">Starting on <time datetime=\"{timestamp}\">{timestamp}</time></p>"
        )));
        assert!(html.contains("<div class=\"line kind-user-input\">"));
        assert!(html.contains("Connection lost"));
    }

    #[test]
    fn rejects_unbound_transcript_lines() {
        let lines = vec![TranscriptLine::new("unbound", LineKind::ServerOutput)];
        let mut out = Vec::new();
        let err = render_transcript(Template::Html, "transcript", &lines, &mut out).unwrap_err();
        assert!(matches!(err, RenderError::UnboundLine { line: 1 }), "{err}");
    }

    #[test]
    fn writes_transcript_to_private_temp_file() {
        let lines = transcript_with_lines();
        let path = render_transcript_to_temp(Template::Html, &lines).unwrap();
        let html = std::fs::read_to_string(&path).unwrap();
        assert!(html.contains("Hello"));
        assert!(html.contains("north"));
        assert_eq!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("html")
        );
        assert!(
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("halbarad-transcript-tmp-"))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(path).unwrap();
    }
}
