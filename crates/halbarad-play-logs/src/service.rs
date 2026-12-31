use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use halbarad_config::create_private_dir_all;
use halbarad_transcript::{Timestamp, TranscriptLine, TranscriptObserver};

use crate::mud_jsonl::{encode_line, format_filename_timestamp};

/// Maximum queued play log lines before overflow warnings begin.
pub const QUEUE_CAPACITY: usize = 10_000;
const WRITER_BUFFER_BYTES: usize = 64 * 1024;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolved runtime options for play logging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayLogsOptions {
    pub directory: PathBuf,
    pub flush_interval: Duration,
}

impl PlayLogsOptions {
    pub fn new(directory: impl Into<PathBuf>, flush_interval: Duration) -> Self {
        Self {
            directory: directory.into(),
            flush_interval,
        }
    }
}

#[derive(Default)]
struct WarningState {
    emitted: bool,
    pending: Option<String>,
}

struct Status {
    disabled: AtomicBool,
    warning: Mutex<WarningState>,
}

impl Status {
    fn new() -> Self {
        Self {
            disabled: AtomicBool::new(false),
            warning: Mutex::new(WarningState::default()),
        }
    }

    fn warn_once(&self, message: impl Into<String>) {
        let mut warning = self
            .warning
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !warning.emitted {
            warning.emitted = true;
            warning.pending = Some(message.into());
        }
    }

    fn take_warning(&self) -> Option<String> {
        self.warning
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
            .take()
    }

    fn disable(&self) {
        self.disabled.store(true, Ordering::SeqCst);
    }

    fn is_disabled(&self) -> bool {
        self.disabled.load(Ordering::Relaxed)
    }
}

/// Transcript observer that hands lines to the play log worker without blocking.
pub struct PlayLogObserver {
    sender: SyncSender<TranscriptLine>,
    status: Arc<Status>,
}

impl TranscriptObserver for PlayLogObserver {
    fn line_bound(&mut self, line: &TranscriptLine) {
        if self.status.is_disabled() {
            return;
        }
        match self.sender.try_send(line.clone()) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.status
                    .warn_once("play log queue full; some lines may be missing from the play log");
            }
            Err(TrySendError::Disconnected(_)) => {
                self.status.disable();
                self.status
                    .warn_once("play log writer stopped; further lines will not be logged");
            }
        }
    }
}

/// Owned background worker that writes play logs for one application run.
pub struct PlayLogsService {
    sender: SyncSender<TranscriptLine>,
    done: Receiver<()>,
    worker: Option<JoinHandle<()>>,
    status: Arc<Status>,
    path: PathBuf,
}

impl PlayLogsService {
    /// Create the play log file and start the writer thread.
    pub fn start(options: PlayLogsOptions) -> io::Result<Self> {
        if options.flush_interval.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "play log flush interval must be greater than zero",
            ));
        }
        create_private_dir_all(&options.directory)?;
        let (file, path) = create_log_file(&options.directory)?;
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let status = Arc::new(Status::new());
        let (done_tx, done) = mpsc::channel();
        let worker_status = Arc::clone(&status);
        let flush_interval = options.flush_interval;
        let worker = match thread::Builder::new()
            .name("halbarad-play-logs".to_owned())
            .spawn(move || {
                let writer = BufWriter::with_capacity(WRITER_BUFFER_BYTES, file);
                if let Err(error) = run_writer(writer, receiver, flush_interval) {
                    worker_status.disable();
                    worker_status.warn_once(format!("play logging disabled: {error}"));
                }
                let _ = done_tx.send(());
            }) {
            Ok(worker) => worker,
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                return Err(io::Error::new(
                    error.kind(),
                    format!("spawn play log writer: {error}"),
                ));
            }
        };
        Ok(Self {
            sender,
            done,
            worker: Some(worker),
            status,
            path,
        })
    }

    /// Create the transcript observer attached to the live transcript.
    pub fn observer(&self) -> PlayLogObserver {
        PlayLogObserver {
            sender: self.sender.clone(),
            status: Arc::clone(&self.status),
        }
    }

    /// Play log file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Take the one-shot warning, if any.
    pub fn take_warning(&self) -> Option<String> {
        self.status.take_warning()
    }

    /// Close the writer, drain queued lines, and flush the log.
    ///
    /// The caller must clear the transcript observer before calling this so the
    /// channel can disconnect after queued lines drain.
    pub fn shutdown(self) -> io::Result<()> {
        let Self {
            sender,
            done,
            mut worker,
            ..
        } = self;
        drop(sender);
        match done.recv_timeout(SHUTDOWN_TIMEOUT) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "play log writer did not finish in time",
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {}
        }
        if let Some(worker) = worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("play log writer panicked"))?;
        }
        Ok(())
    }
}

fn run_writer(
    mut writer: BufWriter<File>,
    receiver: Receiver<TranscriptLine>,
    flush_interval: Duration,
) -> Result<(), String> {
    let mut last_flush = Instant::now();
    let mut pending = false;
    loop {
        let timeout = flush_interval.saturating_sub(last_flush.elapsed());
        match receiver.recv_timeout(timeout) {
            Ok(line) => {
                write_line(&mut writer, &line)?;
                pending = true;
                while let Ok(line) = receiver.try_recv() {
                    write_line(&mut writer, &line)?;
                    pending = true;
                    if last_flush.elapsed() >= flush_interval {
                        writer.flush().map_err(|error| error.to_string())?;
                        pending = false;
                        last_flush = Instant::now();
                    }
                }
                if pending && last_flush.elapsed() >= flush_interval {
                    writer.flush().map_err(|error| error.to_string())?;
                    pending = false;
                    last_flush = Instant::now();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if pending {
                    writer.flush().map_err(|error| error.to_string())?;
                    pending = false;
                }
                last_flush = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => {
                if pending {
                    writer.flush().map_err(|error| error.to_string())?;
                }
                break;
            }
        }
    }
    Ok(())
}

fn write_line(writer: &mut impl Write, line: &TranscriptLine) -> Result<(), String> {
    let encoded = encode_line(line).map_err(|error| error.to_string())?;
    writer
        .write_all(encoded.as_bytes())
        .map_err(|error| error.to_string())?;
    writer.write_all(b"\n").map_err(|error| error.to_string())
}

fn create_log_file(directory: &Path) -> io::Result<(File, PathBuf)> {
    create_log_file_at(directory, Timestamp::now().unix_millis())
}

fn create_log_file_at(directory: &Path, unix_millis: u64) -> io::Result<(File, PathBuf)> {
    let timestamp = format_filename_timestamp(unix_millis);
    for index in 0..=9_999u32 {
        let name = if index == 0 {
            format!("halbarad-{timestamp}.mud.jsonl")
        } else {
            format!("halbarad-{timestamp}-{index}.mud.jsonl")
        };
        let path = directory.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique play log filename",
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use halbarad_transcript::{LineKind, Timestamp, Transcript, TranscriptLine};

    use super::*;

    #[test]
    fn writes_file_with_private_permissions_and_flushes_on_shutdown() {
        let directory = tempfile::tempdir().unwrap();
        let service = PlayLogsService::start(PlayLogsOptions::new(
            directory.path(),
            Duration::from_secs(60),
        ))
        .unwrap();
        let path = service.path().to_path_buf();
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".mud.jsonl")
        );

        let observer = service.observer();
        let mut transcript = Transcript::with_observer(10, observer).unwrap();
        transcript
            .commit_at(
                [TranscriptLine::new("hello", LineKind::ServerOutput)],
                Timestamp::from_unix_millis(0),
            )
            .unwrap();
        transcript.clear_observer();
        service.shutdown().unwrap();

        let contents = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(contents.trim()).unwrap();
        assert_eq!(value["id"], 1);
        assert_eq!(value["ts"], "1970-01-01T00:00:00.000Z");
        assert_eq!(value["kind"], "server_output");
        assert_eq!(value["text"], "hello");
    }

    #[test]
    fn idle_interval_flushes_buffered_records() {
        let directory = tempfile::tempdir().unwrap();
        let service = PlayLogsService::start(PlayLogsOptions::new(
            directory.path(),
            Duration::from_millis(50),
        ))
        .unwrap();
        let path = service.path().to_path_buf();
        let observer = service.observer();
        let mut transcript = Transcript::with_observer(10, observer).unwrap();
        transcript
            .commit_at(
                [TranscriptLine::new("buffered", LineKind::ServerOutput)],
                Timestamp::from_unix_millis(0),
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let contents = fs::read_to_string(&path).unwrap();
            if contents.ends_with('\n') {
                assert!(contents.contains("\"text\":\"buffered\""));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "play log was not flushed: {contents:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }

        transcript.clear_observer();
        service.shutdown().unwrap();
    }

    #[test]
    fn collision_uses_suffix_and_does_not_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let (_first, first_path) = create_log_file_at(directory.path(), 0).unwrap();
        let (_second, second_path) = create_log_file_at(directory.path(), 0).unwrap();
        assert_eq!(
            first_path.file_name().unwrap().to_str().unwrap(),
            "halbarad-19700101-000000.mud.jsonl"
        );
        assert_eq!(
            second_path.file_name().unwrap().to_str().unwrap(),
            "halbarad-19700101-000000-1.mud.jsonl"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&first_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn overflow_warns_once_and_disconnect_disables_observer() {
        let (sender, _receiver) = mpsc::sync_channel(1);
        let status = Arc::new(Status::new());
        let mut observer = PlayLogObserver {
            sender,
            status: Arc::clone(&status),
        };
        let mut transcript = Transcript::new(10).unwrap();
        transcript
            .push_at(
                TranscriptLine::new("line", LineKind::ServerOutput),
                Timestamp::from_unix_millis(0),
            )
            .unwrap();
        let line = transcript.lines().next().unwrap().clone();

        observer.line_bound(&line);
        observer.line_bound(&line);
        assert!(status.take_warning().is_some());
        observer.line_bound(&line);
        assert!(status.take_warning().is_none());

        drop(_receiver);
        observer.line_bound(&line);
        assert!(status.is_disabled());
    }
}
