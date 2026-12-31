use std::cell::RefCell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use halbarad_text::wrap_to_width;
use halbarad_transcript::{DEFAULT_TRANSCRIPT_MAX_LINES, LineKind, Transcript, TranscriptLine};
use halbarad_tui::{DEFAULT_RESIZE_REPLAY_LINES, Renderer, Size, TerminalSurface};
use serial_test::serial;
use stats_alloc::Region;
use termlens::{Key, Terminal};

use crate::GLOBAL;

const DEFAULT_REPLAY_LINES: &str = "0,100,1000,10000,50000,100000";
const DEFAULT_E2E_WINDOWS: &str = "10000:5000,5000:2000,5000:500";
const DEFAULT_REPLAY_STYLES: &str = "plain,ansi";
const DEFAULT_REPLAY_SAMPLES: usize = 10;
const DEFAULT_STORM_EVENTS: usize = 60;
const DEFAULT_STORM_LINES: usize = 1_000;
const DEFAULT_TRANSCRIPT_PUSH_LINES: usize = 100_000;
const DEFAULT_LONG_LINE_BYTES: usize = 256 * 1024;
const DEFAULT_LONG_LINE_COLS: u16 = 20;

struct SurfaceState {
    size: Size,
    bytes: u64,
    write_calls: u64,
    flushes: u64,
}

impl SurfaceState {
    fn reset_counts(&mut self) {
        self.bytes = 0;
        self.write_calls = 0;
        self.flushes = 0;
    }
}

type SharedSurfaceState = Rc<RefCell<SurfaceState>>;

struct CountingSurface {
    state: SharedSurfaceState,
}

impl CountingSurface {
    fn new(size: Size) -> (Self, SharedSurfaceState) {
        let state = Rc::new(RefCell::new(SurfaceState {
            size,
            bytes: 0,
            write_calls: 0,
            flushes: 0,
        }));
        (
            Self {
                state: state.clone(),
            },
            state,
        )
    }
}

impl TerminalSurface for CountingSurface {
    type Error = Infallible;

    fn size(&mut self) -> Result<Size, Self::Error> {
        Ok(self.state.borrow().size)
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut state = self.state.borrow_mut();
        state.bytes += bytes.len() as u64;
        state.write_calls += 1;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.state.borrow_mut().flushes += 1;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineStyle {
    Plain,
    AnsiOsc,
}

impl LineStyle {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "plain" => Some(Self::Plain),
            "ansi" | "ansiosc" | "ansi_osc" => Some(Self::AnsiOsc),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::AnsiOsc => "ansi",
        }
    }
}

fn env_positive_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .filter(|&value| value > 0)
        .unwrap_or(default)
}

fn replay_line_counts() -> Vec<usize> {
    let Some(raw) = std::env::var("HALBARAD_TEST_PERF_RESIZE_LINES").ok() else {
        return DEFAULT_REPLAY_LINES
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect();
    };
    let parsed = raw
        .split(',')
        .filter_map(|value| value.trim().parse().ok())
        .collect::<Vec<_>>();
    if parsed.is_empty() {
        DEFAULT_REPLAY_LINES
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect()
    } else {
        parsed
    }
}

fn parse_replay_windows(raw: &str) -> Vec<(usize, usize)> {
    raw.split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            let (retained, replay) = value.split_once(':').unwrap_or_else(|| {
                panic!(
                    "invalid HALBARAD_TEST_PERF_RESIZE_WINDOWS entry {value:?}; expected retained:replay"
                )
            });
            let retained = retained.trim().parse::<usize>().unwrap_or_else(|error| {
                panic!("invalid retained line count in {value:?}: {error}")
            });
            let replay = replay.trim().parse::<usize>().unwrap_or_else(|error| {
                panic!("invalid replay line count in {value:?}: {error}")
            });
            assert!(
                retained > 0,
                "retained line count must be positive in {value:?}"
            );
            (retained, replay)
        })
        .collect()
}

fn replay_cases() -> Vec<(usize, usize, usize)> {
    if let Ok(raw) = std::env::var("HALBARAD_TEST_PERF_RESIZE_WINDOWS") {
        let windows = parse_replay_windows(&raw);
        if !windows.is_empty() {
            return windows
                .into_iter()
                .map(|(retained, replay)| (retained, retained, replay))
                .collect();
        }
    }

    replay_line_counts()
        .into_iter()
        .map(|count| (count, count.max(DEFAULT_TRANSCRIPT_MAX_LINES), count))
        .collect()
}

fn e2e_windows() -> Vec<(usize, usize)> {
    let raw = std::env::var("HALBARAD_TEST_PERF_RESIZE_WINDOWS")
        .unwrap_or_else(|_| DEFAULT_E2E_WINDOWS.to_owned());
    let windows = parse_replay_windows(&raw);
    if windows.is_empty() {
        parse_replay_windows(DEFAULT_E2E_WINDOWS)
    } else {
        windows
    }
}

fn replay_styles() -> Vec<LineStyle> {
    let Some(raw) = std::env::var("HALBARAD_TEST_PERF_RESIZE_STYLES").ok() else {
        return DEFAULT_REPLAY_STYLES
            .split(',')
            .filter_map(LineStyle::parse)
            .collect();
    };
    let parsed = raw
        .split(',')
        .filter_map(LineStyle::parse)
        .collect::<Vec<_>>();
    if parsed.is_empty() {
        DEFAULT_REPLAY_STYLES
            .split(',')
            .filter_map(LineStyle::parse)
            .collect()
    } else {
        parsed
    }
}

fn transcript_lines(lines: Vec<String>) -> Vec<TranscriptLine> {
    lines
        .into_iter()
        .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
        .collect()
}

fn lines(count: usize, style: LineStyle) -> Vec<String> {
    (0..count)
        .map(|index| match style {
            LineStyle::Plain => format!(
                "stream {index:05} | alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu"
            ),
            LineStyle::AnsiOsc if index % 10 == 0 => format!(
                "stream {index:05} | \x1b[32malpha beta\x1b[0m \x1b]8;;https://example.com/{index}\x07link\x1b]8;;\x07 delta epsilon zeta eta theta iota kappa lambda mu nu"
            ),
            LineStyle::AnsiOsc => format!(
                "stream {index:05} | \x1b[32malpha beta gamma\x1b[0m delta epsilon zeta eta theta iota kappa lambda mu nu"
            ),
        })
        .collect()
}

fn percentile(samples: &[u64], quantile: f64) -> u64 {
    let rank = ((samples.len() as f64 * quantile).ceil() as usize).saturating_sub(1);
    samples[rank.min(samples.len() - 1)]
}

fn latency_summary(samples: &[u64]) -> (u64, u64, u64) {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    (
        percentile(&sorted, 0.50),
        percentile(&sorted, 0.95),
        percentile(&sorted, 0.99),
    )
}

fn write_resize_config(
    home: &Path,
    diagnostics_dir: &Path,
    retention_lines: usize,
    replay_lines: usize,
) {
    fs::write(
        home.join("config.toml"),
        format!(
            "lines_transcript_memory = {retention_lines}\nlines_replay_resize = {replay_lines}\n\n[diagnostics]\nenabled = true\ndirectory = \"{}\"\n",
            diagnostics_dir.display()
        ),
    )
    .unwrap();
}

fn resize_e2e_harness(home: &Path) -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(120, 40)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_HOME_DIR", home)
        .env("XDG_CACHE_HOME", home.join("xdg-cache"))
        .env("RUST_LOG", "halbarad::latency=trace")
        .arg(crate::common::echo_endpoint())
        .timeout(Duration::from_secs(120))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn frame_trace_sample(line: &str) -> Option<(&str, u64)> {
    let metric = line.split_once("metric=\"")?.1.split_once('"')?.0;
    if !matches!(
        metric,
        "shell_frame_render" | "shell_frame_build" | "shell_frame_write" | "shell_frame_flush"
    ) {
        return None;
    }
    let duration = line
        .split_once("duration_us=")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some((metric, duration))
}

fn collect_frame_traces(log: &str) -> BTreeMap<String, Vec<u64>> {
    let mut groups = BTreeMap::new();
    for line in log.lines() {
        if let Some((metric, duration)) = frame_trace_sample(line) {
            groups
                .entry(metric.to_owned())
                .or_insert_with(Vec::new)
                .push(duration);
        }
    }
    groups
}

fn replay_at_size(
    renderer: &mut Renderer<CountingSurface>,
    transcript: &Transcript,
    state: &SharedSurfaceState,
    target: Size,
    samples: usize,
) -> (Vec<u64>, f64, f64, f64, f64, f64) {
    let dock = vec!["\x1b[36m\u{276f}\x1b[0m ".to_owned(), "status".to_owned()];
    let other = if target.cols == 80 {
        Size {
            cols: 120,
            rows: 40,
        }
    } else {
        Size { cols: 80, rows: 24 }
    };
    let mut durations = Vec::with_capacity(samples);
    let mut total_bytes = 0.0;
    let mut total_writes = 0.0;
    let mut total_flushes = 0.0;
    let mut total_allocations = 0.0;
    let mut total_allocated_bytes = 0.0;

    for _ in 0..samples {
        // Force a pending resize without counting the two size queries.
        state.borrow_mut().size = other;
        renderer.refresh_size().unwrap();
        state.borrow_mut().size = target;
        renderer.refresh_size().unwrap();
        state.borrow_mut().reset_counts();

        let live = dock.clone();
        let region = Region::new(GLOBAL);
        let started = Instant::now();
        renderer.render(transcript, live, None).unwrap();
        let elapsed = started.elapsed();
        let stats = region.change();

        durations.push(elapsed.as_micros() as u64);
        let observed = state.borrow();
        total_bytes += observed.bytes as f64;
        total_writes += observed.write_calls as f64;
        total_flushes += observed.flushes as f64;
        total_allocations += stats.allocations as f64;
        total_allocated_bytes += stats.bytes_allocated as f64;
    }

    let n = samples as f64;
    (
        durations,
        total_bytes / n,
        total_writes / n,
        total_flushes / n,
        total_allocations / n,
        total_allocated_bytes / n,
    )
}

fn report_durations(label: &str, durations: &mut [u64], extra: &str) {
    durations.sort_unstable();
    let p50 = percentile(durations, 0.50);
    let p95 = percentile(durations, 0.95);
    let p99 = percentile(durations, 0.99);
    let max = durations[durations.len() - 1];
    println!(
        "{label}: n={} p50_duration_us={p50} p95_duration_us={p95} p99_duration_us={p99} max_duration_us={max}{extra}",
        durations.len()
    );
}

#[test]
#[serial]
#[ignore = "manual resize replay benchmark"]
fn measures_resize_replay() {
    let samples = env_positive_usize("HALBARAD_TEST_PERF_RESIZE_SAMPLES", DEFAULT_REPLAY_SAMPLES);
    for (line_count, retention_lines, resize_replay_lines) in replay_cases() {
        for style in replay_styles() {
            let (terminal, state) = CountingSurface::new(Size {
                cols: 100,
                rows: 30,
            });
            let history = lines(line_count, style);
            let mut transcript = Transcript::new(retention_lines).unwrap();
            let mut renderer = Renderer::new(terminal, resize_replay_lines).unwrap();
            let history = transcript_lines(history);
            transcript.commit(history).unwrap();
            renderer.render(&transcript, Vec::new(), None).unwrap();
            let retained = transcript.len();
            let replayed_lines = retained.min(resize_replay_lines);

            for target in [
                Size { cols: 80, rows: 24 },
                Size {
                    cols: 120,
                    rows: 40,
                },
            ] {
                let wrapped_rows = transcript
                    .lines()
                    .skip(retained.saturating_sub(replayed_lines))
                    .map(|line| wrap_to_width(line.text(), target.cols as usize).len())
                    .sum::<usize>();
                let (mut durations, bytes, writes, flushes, allocations, allocated_bytes) =
                    replay_at_size(&mut renderer, &transcript, &state, target, samples);
                let extra = format!(
                    " lines={line_count} retained_transcript_lines={retained} resize_replay_lines={resize_replay_lines} replayed_transcript_lines={replayed_lines} style={} cols={} terminal_rows={} wrapped_rows={wrapped_rows} output_bytes={bytes:.0} write_calls={writes:.1} flushes={flushes:.1} allocations={allocations:.1} bytes_allocated={allocated_bytes:.0}",
                    style.as_str(),
                    target.cols,
                    target.rows,
                );
                report_durations("renderer_resize_replay", &mut durations, &extra);
            }
        }
    }
}

#[test]
#[serial]
#[ignore = "manual resize storm benchmark"]
fn measures_resize_storm() {
    let events = env_positive_usize(
        "HALBARAD_TEST_PERF_RESIZE_STORM_EVENTS",
        DEFAULT_STORM_EVENTS,
    );
    let line_count =
        env_positive_usize("HALBARAD_TEST_PERF_RESIZE_STORM_LINES", DEFAULT_STORM_LINES);
    let (terminal, state) = CountingSurface::new(Size {
        cols: 100,
        rows: 30,
    });
    let history = lines(line_count, LineStyle::Plain);
    let max_lines = line_count.max(DEFAULT_TRANSCRIPT_MAX_LINES);
    let resize_replay_lines = line_count;
    let mut transcript = Transcript::new(max_lines).unwrap();
    let mut renderer = Renderer::new(terminal, resize_replay_lines).unwrap();
    let history = transcript_lines(history);
    transcript.commit(history).unwrap();
    renderer.render(&transcript, Vec::new(), None).unwrap();
    let retained = transcript.len();

    let dock = vec!["\x1b[36m\u{276f}\x1b[0m ".to_owned(), "status".to_owned()];
    let mut durations = Vec::with_capacity(events);
    let mut total_bytes = 0.0;
    let mut total_writes = 0.0;
    let mut total_allocations = 0.0;
    let total_started = Instant::now();

    for event in 0..events {
        let target = if event % 2 == 0 {
            Size { cols: 80, rows: 24 }
        } else {
            Size {
                cols: 120,
                rows: 40,
            }
        };
        state.borrow_mut().size = target;
        renderer.refresh_size().unwrap();
        state.borrow_mut().reset_counts();

        let live = dock.clone();
        let region = Region::new(GLOBAL);
        let started = Instant::now();
        renderer.render(&transcript, live, None).unwrap();
        let elapsed = started.elapsed();
        let stats = region.change();

        durations.push(elapsed.as_micros() as u64);
        let observed = state.borrow();
        total_bytes += observed.bytes as f64;
        total_writes += observed.write_calls as f64;
        total_allocations += stats.allocations as f64;
    }

    let total = total_started.elapsed();
    let n = events as f64;
    let replays_per_second = events as f64 / total.as_secs_f64();
    durations.sort_unstable();
    let p50 = percentile(&durations, 0.50);
    let p95 = percentile(&durations, 0.95);
    let p99 = percentile(&durations, 0.99);
    let max = durations[durations.len() - 1];
    println!(
        "renderer_resize_storm: events={events} lines={line_count} retained_transcript_lines={retained} resize_replay_lines={resize_replay_lines} total_duration_us={} p50_duration_us={p50} p95_duration_us={p95} p99_duration_us={p99} max_duration_us={max} replays_per_second={replays_per_second:.1} output_bytes_per_replay={:.0} write_calls_per_replay={:.1} allocations_per_replay={:.1}",
        total.as_micros(),
        total_bytes / n,
        total_writes / n,
        total_allocations / n,
    );
}

#[test]
#[serial]
#[ignore = "manual transcript recording overhead measurement"]
fn measures_transcript_push() {
    let count = env_positive_usize(
        "HALBARAD_TEST_PERF_TRANSCRIPT_LINES",
        DEFAULT_TRANSCRIPT_PUSH_LINES,
    );
    let mut transcript = Transcript::default();
    for index in 0..DEFAULT_TRANSCRIPT_MAX_LINES {
        transcript
            .push(TranscriptLine::new(
                format!("line {index:05} | alpha beta gamma delta epsilon zeta eta theta"),
                LineKind::ServerOutput,
            ))
            .unwrap();
    }
    let pending = (0..count)
        .map(|index| {
            TranscriptLine::new(
                format!("line {index:05} | alpha beta gamma delta epsilon zeta eta theta"),
                LineKind::ServerOutput,
            )
        })
        .collect::<Vec<_>>();

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for line in pending {
        transcript.push(line).unwrap();
    }
    let elapsed = started.elapsed();
    let stats = region.change();

    let line_count = count as f64;
    println!(
        "transcript_push: lines={count} retained_transcript_lines={} ns_per_line={} alloc_calls_per_line={:.5} realloc_calls_per_line={:.5} bytes_allocated_per_line={:.2}",
        transcript.len(),
        elapsed.as_nanos() / count as u128,
        stats.allocations as f64 / line_count,
        stats.reallocations as f64 / line_count,
        stats.bytes_allocated as f64 / line_count,
    );
}

#[test]
#[serial]
#[ignore = "manual transcript retention truncation overhead measurement"]
fn measures_transcript_retention_truncation() {
    let retention = env_positive_usize(
        "HALBARAD_TEST_PERF_TRANSCRIPT_RETENTION_LINES",
        DEFAULT_TRANSCRIPT_MAX_LINES,
    );
    let churn = env_positive_usize(
        "HALBARAD_TEST_PERF_TRANSCRIPT_CHURN_LINES",
        DEFAULT_TRANSCRIPT_PUSH_LINES,
    );
    let line = |index: usize| {
        TranscriptLine::new(
            format!("line {index:05} | alpha beta gamma delta epsilon zeta eta theta"),
            LineKind::ServerOutput,
        )
    };

    let mut evicting = Transcript::new(retention).unwrap();
    for index in 0..retention {
        evicting.push(line(index)).unwrap();
    }
    let pending = (0..churn).map(line).collect::<Vec<_>>();
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for line in pending {
        evicting.push(line).unwrap();
    }
    let evicting_elapsed = started.elapsed();
    let evicting_stats = region.change();

    let capacity = retention
        .checked_add(churn)
        .expect("transcript retention plus churn fits in usize");
    let mut growing = Transcript::new(capacity).unwrap();
    for index in 0..retention {
        growing.push(line(index)).unwrap();
    }
    let pending = (0..churn).map(line).collect::<Vec<_>>();
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for line in pending {
        growing.push(line).unwrap();
    }
    let growing_elapsed = started.elapsed();
    let growing_stats = region.change();

    let line_count = churn as f64;
    let evicting_ns = evicting_elapsed.as_nanos() / churn as u128;
    let growing_ns = growing_elapsed.as_nanos() / churn as u128;
    let delta_ns = evicting_ns as i128 - growing_ns as i128;
    println!(
        "transcript_retention_truncation: retention_lines={retention} churn_lines={churn} evicting_ns_per_line={evicting_ns} growing_ns_per_line={growing_ns} eviction_delta_ns_per_line={delta_ns} evicting_alloc_calls_per_line={:.5} growing_alloc_calls_per_line={:.5} evicting_realloc_calls_per_line={:.5} growing_realloc_calls_per_line={:.5} evicting_bytes_allocated_per_line={:.2} growing_bytes_allocated_per_line={:.2}",
        evicting_stats.allocations as f64 / line_count,
        growing_stats.allocations as f64 / line_count,
        evicting_stats.reallocations as f64 / line_count,
        growing_stats.reallocations as f64 / line_count,
        evicting_stats.bytes_allocated as f64 / line_count,
        growing_stats.bytes_allocated as f64 / line_count,
    );
}

#[test]
#[serial]
#[ignore = "manual resize replay long-line stress measurement"]
fn measures_resize_long_line() {
    let bytes = env_positive_usize(
        "HALBARAD_TEST_PERF_RESIZE_STRESS_BYTES",
        DEFAULT_LONG_LINE_BYTES,
    );
    let cols = u16::try_from(env_positive_usize(
        "HALBARAD_TEST_PERF_RESIZE_STRESS_COLS",
        DEFAULT_LONG_LINE_COLS as usize,
    ))
    .unwrap_or(DEFAULT_LONG_LINE_COLS)
    .max(2);
    let rows = 24;
    let initial_cols = if cols == 80 { 81 } else { 80 };
    let (terminal, state) = CountingSurface::new(Size {
        cols: initial_cols,
        rows,
    });
    let mut transcript = Transcript::new(DEFAULT_TRANSCRIPT_MAX_LINES).unwrap();
    let mut renderer = Renderer::new(terminal, DEFAULT_RESIZE_REPLAY_LINES).unwrap();
    let line = "x".repeat(bytes);
    let requested_rows = wrap_to_width(&line, cols as usize).len();
    let lines = transcript_lines(vec![line]);
    transcript.commit(lines).unwrap();
    renderer.render(&transcript, Vec::new(), None).unwrap();
    let retained = transcript.len();

    state.borrow_mut().size = Size { cols, rows };
    renderer.refresh_size().unwrap();
    state.borrow_mut().reset_counts();

    let region = Region::new(GLOBAL);
    let started = Instant::now();
    renderer
        .render(&transcript, vec!["dock".to_owned()], None)
        .unwrap();
    let elapsed = started.elapsed();
    let stats = region.change();
    let observed = state.borrow();
    println!(
        "resize_long_line: bytes={bytes} cols={cols} terminal_rows={rows} retained_transcript_lines={retained} resize_replay_lines={DEFAULT_RESIZE_REPLAY_LINES} wrapped_rows={requested_rows} duration_us={} output_bytes={} write_calls={} allocations={} bytes_allocated={}",
        elapsed.as_micros(),
        observed.bytes,
        observed.write_calls,
        stats.allocations,
        stats.bytes_allocated,
    );
}

#[test]
#[serial]
#[ignore = "manual end-to-end resize replay measurement"]
fn measures_resize_end_to_end() -> termlens::Result<()> {
    let samples = env_positive_usize("HALBARAD_TEST_PERF_RESIZE_SAMPLES", DEFAULT_REPLAY_SAMPLES);
    let geometries = [(80u16, 24u16), (120u16, 40u16)];

    for (retention_lines, replay_lines) in e2e_windows() {
        let diagnostics = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        write_resize_config(
            home.path(),
            diagnostics.path(),
            retention_lines,
            replay_lines,
        );
        let log = diagnostics.path().join("halbarad-diagnostics.log");
        let mut terminal = resize_e2e_harness(home.path())?;

        terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
        let marker = format!("bulk stream: {retention_lines} lines");
        terminal.send_str(&format!("stream {retention_lines}"))?;
        terminal.send(Key::Enter)?;
        terminal.wait_frame(|screen| screen.contains(&marker))?;
        terminal.wait_idle_for(Duration::from_millis(20), Duration::from_secs(10))?;

        for (cols, rows) in geometries {
            terminal.resize(cols, rows)?;
            terminal.wait_frame(|screen| screen.text().matches("connected:").count() == 1)?;
        }

        let mut measured = Vec::with_capacity(samples * geometries.len());
        for _ in 0..samples {
            for (cols, rows) in geometries {
                let started = Instant::now();
                terminal.resize(cols, rows)?;
                terminal.wait_frame(|screen| screen.text().matches("connected:").count() == 1)?;
                measured.push((cols, rows, started.elapsed().as_micros() as u64));
            }
        }

        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());

        let log_text = fs::read_to_string(&log).unwrap();
        let groups = collect_frame_traces(&log_text);
        let frame_count = samples * geometries.len();
        let tail = |metric: &str| {
            let values = groups
                .get(metric)
                .unwrap_or_else(|| panic!("missing trace metric {metric}"));
            assert!(
                values.len() >= frame_count,
                "expected at least {frame_count} {metric} samples, got {}",
                values.len()
            );
            values[values.len() - frame_count..].to_vec()
        };
        let render_tail = tail("shell_frame_render");
        let build_tail = tail("shell_frame_build");
        let write_tail = tail("shell_frame_write");
        let flush_tail = tail("shell_frame_flush");

        for (target_cols, target_rows) in geometries {
            let indices = measured
                .iter()
                .enumerate()
                .filter(|(_, (cols, rows, _))| *cols == target_cols && *rows == target_rows)
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let wall = indices
                .iter()
                .map(|&index| measured[index].2)
                .collect::<Vec<_>>();
            let render = indices
                .iter()
                .map(|&index| render_tail[index])
                .collect::<Vec<_>>();
            let build = indices
                .iter()
                .map(|&index| build_tail[index])
                .collect::<Vec<_>>();
            let write = indices
                .iter()
                .map(|&index| write_tail[index])
                .collect::<Vec<_>>();
            let flush = indices
                .iter()
                .map(|&index| flush_tail[index])
                .collect::<Vec<_>>();
            let terminal_side = wall
                .iter()
                .zip(&render)
                .map(|(&wall, &render)| wall.saturating_sub(render))
                .collect::<Vec<_>>();
            let (wall_p50, wall_p95, wall_p99) = latency_summary(&wall);
            let (render_p50, render_p95, _) = latency_summary(&render);
            let (build_p50, _, _) = latency_summary(&build);
            let (write_p50, _, _) = latency_summary(&write);
            let (flush_p50, _, _) = latency_summary(&flush);
            let (terminal_p50, terminal_p95, _) = latency_summary(&terminal_side);
            println!(
                "resize_end_to_end: retained_transcript_lines={retention_lines} resize_replay_lines={replay_lines} cols={target_cols} terminal_rows={target_rows} samples={} wall_p50_duration_us={wall_p50} wall_p95_duration_us={wall_p95} wall_p99_duration_us={wall_p99} render_p50_duration_us={render_p50} render_p95_duration_us={render_p95} build_p50_duration_us={build_p50} write_p50_duration_us={write_p50} flush_p50_duration_us={flush_p50} terminal_p50_duration_us={terminal_p50} terminal_p95_duration_us={terminal_p95}",
                indices.len(),
            );
        }
    }
    Ok(())
}
