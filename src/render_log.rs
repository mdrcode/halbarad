use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use halbarad_play_logs::{Template, render_jsonl};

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
    let template = match Template::parse(template) {
        Some(template) => template,
        None => bail!("unknown render-log template: {template} (expected txt or html)"),
    };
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
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let reader = BufReader::new(source);
        let mut out = BufWriter::new(output);
        render_jsonl(template, &title, reader, &mut out)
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

#[cfg(test)]
mod tests {
    use super::*;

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
