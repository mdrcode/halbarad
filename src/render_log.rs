use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use halbarad_text::ansi;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Template {
    Txt,
    Html,
}

impl Template {
    fn parse(name: &str) -> anyhow::Result<Self> {
        match name {
            "txt" => Ok(Self::Txt),
            "html" => Ok(Self::Html),
            other => bail!("unknown render-log template: {other} (expected txt or html)"),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Html => "html",
        }
    }
}

pub(crate) fn run(
    args: &[String],
    resolve_play_logs_dir: impl FnOnce() -> anyhow::Result<PathBuf>,
) -> anyhow::Result<()> {
    run_with(args, resolve_play_logs_dir, |path| open::that(path))
}

fn run_with(
    args: &[String],
    resolve_play_logs_dir: impl FnOnce() -> anyhow::Result<PathBuf>,
    open: impl FnOnce(&Path) -> std::io::Result<()>,
) -> anyhow::Result<()> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    let (template, path) = match args {
        [template] => (template.as_str(), None),
        [template, path] => (template.as_str(), Some(Path::new(path))),
        _ => bail!("usage: halbarad render-log <template> [path]"),
    };
    let template = Template::parse(template)?;
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => {
            let directory = resolve_play_logs_dir()?;
            let path = most_recent_play_log(&directory)?;
            println!(
                "No log file specified, using most recent: {}",
                path.display()
            );
            path
        }
    };
    let output = render_file(template, &path)?;
    match &output {
        RenderOutcome::Rendered(path) => println!("Rendered: {}", path.display()),
        RenderOutcome::AlreadyExisted(path) => {
            println!("Already exists, opening: {}", path.display());
        }
    }
    let path = output.path();
    open(path).with_context(|| format!("open rendered file {}", path.display()))?;
    Ok(())
}

fn most_recent_play_log(directory: &Path) -> anyhow::Result<PathBuf> {
    let entries = std::fs::read_dir(directory)
        .with_context(|| format!("read play logs directory {}", directory.display()))?;
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in entries {
        let entry =
            entry.with_context(|| format!("read play logs directory {}", directory.display()))?;
        let path = entry.path();
        let is_play_log = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".mud.jsonl"));
        if !is_play_log {
            continue;
        }
        let metadata = entry
            .metadata()
            .with_context(|| format!("inspect play log {}", path.display()))?;
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata
            .modified()
            .with_context(|| format!("read modification time for {}", path.display()))?;
        let is_newer = newest
            .as_ref()
            .is_none_or(|(newest_modified, newest_path)| {
                modified > *newest_modified || (modified == *newest_modified && path > *newest_path)
            });
        if is_newer {
            newest = Some((modified, path));
        }
    }
    newest
        .map(|(_, path)| path)
        .with_context(|| format!("no MUD JSONL play logs found in {}", directory.display()))
}

fn sibling_output_path(source: &Path, template: Template) -> PathBuf {
    let extension = template.extension();
    if let Some(file_name) = source.file_name().and_then(|name| name.to_str()) {
        if let Some(stem) = file_name.strip_suffix(".mud.jsonl") {
            return source.with_file_name(format!("{stem}.{extension}"));
        }
    }
    source.with_extension(extension)
}

#[derive(Debug)]
enum RenderOutcome {
    Rendered(PathBuf),
    AlreadyExisted(PathBuf),
}

impl RenderOutcome {
    fn path(&self) -> &Path {
        match self {
            Self::Rendered(path) | Self::AlreadyExisted(path) => path,
        }
    }
}

fn render_file(template: Template, path: &Path) -> anyhow::Result<RenderOutcome> {
    let output_path = sibling_output_path(path, template);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let output = match options.open(&output_path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if !output_path.is_file() {
                bail!(
                    "output path exists and is not a file: {}",
                    output_path.display()
                );
            }
            return Ok(RenderOutcome::AlreadyExisted(output_path));
        }
        Err(error) => {
            return Err(error).with_context(|| format!("create output {}", output_path.display()));
        }
    };
    let result = (|| -> anyhow::Result<()> {
        let source =
            File::open(path).with_context(|| format!("open play log {}", path.display()))?;
        let reader = BufReader::new(source);
        let mut out = BufWriter::new(output);
        match template {
            Template::Txt => render_txt(reader, &mut out),
            Template::Html => render_html(reader, &mut out, path),
        }
        .with_context(|| format!("render play log {}", path.display()))?;
        out.flush().context("flush rendered play log")?;
        Ok(())
    })();
    if let Err(error) = result {
        if let Err(cleanup) = std::fs::remove_file(&output_path) {
            return Err(error.context(format!(
                "also failed to remove partial output {}: {cleanup}",
                output_path.display()
            )));
        }
        return Err(error);
    }
    Ok(RenderOutcome::Rendered(output_path))
}

fn print_help() {
    println!(
        "Usage: halbarad render-log <template> [path]

Render a MUD JSONL play log next to its source file.

If path is omitted, the most recent .mud.jsonl log in the resolved play
logs directory is used.

Output paths:
  Replace the source's .mud.jsonl suffix with .txt or .html; otherwise
  replace its extension. Existing output files are opened again without
  being overwritten.

Templates:
  txt       Plain text with ANSI/OSC sequences stripped
  html      Self-contained HTML document with light/dark mode toggle

The rendered file is opened with the system default application.

Options:
  -h, --help        Show this help"
    );
}

struct LogRecord {
    timestamp: String,
    kind: String,
    level: Option<String>,
    text: String,
}

fn parse_record(line: &str) -> anyhow::Result<LogRecord> {
    let value: Value = serde_json::from_str(line).context("invalid JSON")?;
    let object = value.as_object().context("record must be a JSON object")?;
    let string_field = |name: &str| -> anyhow::Result<&str> {
        let value = object
            .get(name)
            .with_context(|| format!("missing field `{name}`"))?;
        value
            .as_str()
            .with_context(|| format!("field `{name}` must be a string"))
    };
    let timestamp = string_field("ts")?.to_owned();
    let kind = string_field("kind")?.to_owned();
    let text = string_field("text")?.to_owned();
    let level = match object.get("level") {
        Some(value) => Some(
            value
                .as_str()
                .context("field `level` must be a string")?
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

    fn next(&mut self) -> anyhow::Result<Option<LogRecord>> {
        self.line.clear();
        let read = self
            .reader
            .read_line(&mut self.line)
            .context("read play log")?;
        if read == 0 {
            return Ok(None);
        }
        self.number += 1;
        let trimmed = self.line.trim_end_matches(|ch| ch == '\r' || ch == '\n');
        if trimmed.is_empty() {
            bail!("line {}: empty record", self.number);
        }
        parse_record(trimmed)
            .map(Some)
            .with_context(|| format!("line {}", self.number))
    }
}

fn read_records<R: BufRead>(
    reader: R,
    mut on_record: impl FnMut(LogRecord) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut records = RecordReader::new(reader);
    while let Some(record) = records.next()? {
        let number = records.number;
        on_record(record).with_context(|| format!("line {number}"))?;
    }
    Ok(())
}

fn render_txt<R: BufRead, W: Write>(reader: R, out: &mut W) -> anyhow::Result<()> {
    read_records(reader, |record| {
        let (text, _) = ansi::strip(&record.text);
        match record.kind.as_str() {
            "user_input" => writeln!(out, "> {text}")?,
            "client_notice" => {
                let level = record.level.as_deref().unwrap_or("info");
                writeln!(out, "[{level}] {text}")?;
            }
            "server_output" | "server_prompt_echo" | "script_output" | "client_banner" => {
                writeln!(out, "{text}")?
            }
            kind => writeln!(out, "[{kind}] {text}")?,
        }
        Ok(())
    })
}

fn render_html<R: BufRead, W: Write>(reader: R, out: &mut W, path: &Path) -> anyhow::Result<()> {
    let mut records = RecordReader::new(reader);
    let first = records.next()?;
    let title = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let title = escape_html(&title);
    write!(
        out,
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
    if let Some(first) = &first {
        let start = escape_html(&first.timestamp);
        write!(
            out,
            "<p class=\"started\">Starting on <time datetime=\"{start}\">{start}</time></p>"
        )?;
    }
    write!(out, "</header>\n")?;
    if let Some(record) = first {
        let number = records.number;
        write_html_record(out, &record).with_context(|| format!("line {number}"))?;
    }
    while let Some(record) = records.next()? {
        let number = records.number;
        write_html_record(out, &record).with_context(|| format!("line {number}"))?;
    }
    write!(
        out,
        "</main>
<script>{HTML_SCRIPT}</script>
</body>
</html>
"
    )?;
    Ok(())
}

fn write_html_record<W: Write>(out: &mut W, record: &LogRecord) -> anyhow::Result<()> {
    let (text, _) = ansi::strip(&record.text);
    let text = escape_html(&text);
    let timestamp = escape_html(&record.timestamp);
    let time_of_day = escape_html(time_of_day(&record.timestamp));
    let kind_class = kind_class(&record.kind);
    write!(
        out,
        "<div class=\"line kind-{kind_class}\"><time datetime=\"{timestamp}\">{time_of_day}</time><div class=\"content\">"
    )?;
    match record.kind.as_str() {
        "user_input" => write!(
            out,
            "<span class=\"prefix\">&gt; </span><span class=\"text\">{text}</span>"
        )?,
        "client_notice" => {
            let level = record.level.as_deref().unwrap_or("info");
            let escaped_level = escape_html(level);
            write!(
                out,
                "<span class=\"level {}\">[{escaped_level}]</span> <span class=\"text\">{text}</span>",
                level_class(level)
            )?;
        }
        "server_output" | "server_prompt_echo" | "script_output" | "client_banner" => {
            write!(out, "<span class=\"text\">{text}</span>")?;
        }
        kind => {
            let escaped_kind = escape_html(kind);
            write!(
                out,
                "<span class=\"kind\">[{escaped_kind}]</span> <span class=\"text\">{text}</span>"
            )?;
        }
    }
    writeln!(out, "</div></div>")?;
    Ok(())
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

    fn render_txt_for(input: &str) -> anyhow::Result<String> {
        let mut out = Vec::new();
        render_txt(Cursor::new(input.as_bytes()), &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn render_html_for(input: &str, path: &str) -> anyhow::Result<String> {
        let mut out = Vec::new();
        render_html(Cursor::new(input.as_bytes()), &mut out, Path::new(path))?;
        Ok(String::from_utf8(out).unwrap())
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
        assert!(
            format!("{err:#}").contains("line 1: invalid JSON"),
            "{err:#}"
        );

        let err = render_txt_for(
            "{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"ok\"}\n{}\n",
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("line 2: missing field `ts`"),
            "{err:#}"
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
        assert!(
            format!("{err:#}").contains("line 1: empty record"),
            "{err:#}"
        );
    }

    #[test]
    fn derives_sibling_output_paths() {
        assert_eq!(
            sibling_output_path(
                Path::new("logs/halbarad-20261231-075419.mud.jsonl"),
                Template::Html
            ),
            PathBuf::from("logs/halbarad-20261231-075419.html")
        );
        assert_eq!(
            sibling_output_path(
                Path::new("logs/halbarad-20261231-075419.mud.jsonl"),
                Template::Txt
            ),
            PathBuf::from("logs/halbarad-20261231-075419.txt")
        );
        assert_eq!(
            sibling_output_path(Path::new("play.jsonl"), Template::Html),
            PathBuf::from("play.html")
        );
        assert_eq!(
            sibling_output_path(Path::new("play"), Template::Html),
            PathBuf::from("play.html")
        );
    }

    #[test]
    fn writes_sibling_file_and_reuses_existing_output() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("game.mud.jsonl");
        std::fs::write(
            &source,
            "{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"Hello\"}\n",
        )
        .unwrap();

        let outcome = render_file(Template::Txt, &source).unwrap();
        assert!(matches!(&outcome, RenderOutcome::Rendered(_)));
        let output = outcome.path().to_path_buf();
        assert_eq!(output, dir.path().join("game.txt"));
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "Hello\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        std::fs::write(&output, "keep me\n").unwrap();
        let outcome = render_file(Template::Txt, &source).unwrap();
        assert!(matches!(&outcome, RenderOutcome::AlreadyExisted(_)));
        assert_eq!(outcome.path(), output);
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "keep me\n");
    }

    #[test]
    fn removes_partial_output_when_input_is_malformed() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("bad.mud.jsonl");
        std::fs::write(&source, "not json\n").unwrap();

        let err = render_file(Template::Html, &source).unwrap_err();
        assert!(
            format!("{err:#}").contains("line 1: invalid JSON"),
            "{err:#}"
        );
        assert!(!dir.path().join("bad.html").exists());
    }

    #[test]
    fn opens_rendered_file_after_writing_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("game.mud.jsonl");
        std::fs::write(
            &source,
            "{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"Hello\"}\n",
        )
        .unwrap();
        let opened = std::cell::RefCell::new(None);

        run_with(
            &["txt".to_owned(), source.display().to_string()],
            || unreachable!("explicit path must not resolve the play logs directory"),
            |path| {
                assert_eq!(std::fs::read_to_string(path).unwrap(), "Hello\n");
                *opened.borrow_mut() = Some(path.to_path_buf());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(opened.into_inner(), Some(dir.path().join("game.txt")));
    }

    #[test]
    fn reports_open_failure_after_rendering() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("game.mud.jsonl");
        std::fs::write(
            &source,
            "{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"Hello\"}\n",
        )
        .unwrap();

        let err = run_with(
            &["txt".to_owned(), source.display().to_string()],
            || unreachable!("explicit path must not resolve the play logs directory"),
            |_| Err(std::io::Error::other("no opener")),
        )
        .unwrap_err();

        assert!(format!("{err:#}").contains("open rendered file"), "{err:#}");
        assert!(dir.path().join("game.txt").exists());
    }

    fn write_file_at(path: &Path, text: &str, modified_secs: u64) {
        std::fs::write(path, text).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified_secs))
            .unwrap();
    }

    fn log_record(text: &str) -> String {
        format!(
            "{{\"id\":1,\"ts\":\"2026-12-30T12:34:56.123Z\",\"kind\":\"server_output\",\"text\":\"{text}\"}}\n"
        )
    }

    #[test]
    fn finds_most_recent_mud_jsonl_play_log() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("halbarad-20261230-120000.mud.jsonl");
        let newer = dir.path().join("halbarad-20261231-120000.mud.jsonl");
        let rendered = dir.path().join("halbarad-20261231-120000.html");
        let unrelated = dir.path().join("notes.txt");
        write_file_at(&older, &log_record("older"), 100);
        write_file_at(&newer, &log_record("newer"), 200);
        write_file_at(&rendered, "rendered", 300);
        write_file_at(&unrelated, "notes", 400);

        assert_eq!(most_recent_play_log(dir.path()).unwrap(), newer);
    }

    #[test]
    fn omitting_path_renders_latest_play_log() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("halbarad-20261230-120000.mud.jsonl");
        let newer = dir.path().join("halbarad-20261231-120000.mud.jsonl");
        write_file_at(&older, &log_record("older"), 100);
        write_file_at(&newer, &log_record("newer"), 200);
        let opened = std::cell::RefCell::new(None);

        run_with(
            &["txt".to_owned()],
            || Ok(dir.path().to_path_buf()),
            |path| {
                *opened.borrow_mut() = Some(path.to_path_buf());
                Ok(())
            },
        )
        .unwrap();

        let expected_output = dir.path().join("halbarad-20261231-120000.txt");
        assert_eq!(opened.into_inner(), Some(expected_output.clone()));
        assert_eq!(std::fs::read_to_string(expected_output).unwrap(), "newer\n");
    }

    #[test]
    fn omitting_path_opens_existing_rendered_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("halbarad-20261231-120000.mud.jsonl");
        let existing = dir.path().join("halbarad-20261231-120000.html");
        write_file_at(&log, &log_record("newer"), 200);
        write_file_at(&existing, "already rendered", 300);
        let opened = std::cell::RefCell::new(None);

        run_with(
            &["html".to_owned()],
            || Ok(dir.path().to_path_buf()),
            |path| {
                *opened.borrow_mut() = Some(path.to_path_buf());
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(opened.into_inner(), Some(existing.clone()));
        assert_eq!(
            std::fs::read_to_string(existing).unwrap(),
            "already rendered"
        );
    }

    #[test]
    fn reports_when_no_play_logs_exist() {
        let dir = tempfile::tempdir().unwrap();
        write_file_at(
            &dir.path().join("halbarad-20261231-120000.html"),
            "rendered",
            300,
        );

        let err = most_recent_play_log(dir.path()).unwrap_err();

        assert!(
            format!("{err:#}").contains("no MUD JSONL play logs found"),
            "{err:#}"
        );
    }
}
