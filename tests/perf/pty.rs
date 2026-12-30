use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serial_test::serial;
use termlens::{Key, Terminal};

fn write_home_config(home: &Path, text: &str) {
    std::fs::write(home.join("config.toml"), text).unwrap();
}

fn harness(home: &Path) -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_HOME_DIR", home)
        .env("XDG_CACHE_HOME", home.join("xdg-cache"))
        .arg(crate::common::echo_endpoint())
        .timeout(Duration::from_secs(10))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn sample_count() -> usize {
    std::env::var("HALBARAD_TEST_PERF_SAMPLES")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|&value| value > 0)
        .unwrap_or(1_000)
}

fn flood_rates() -> Vec<u64> {
    std::env::var("HALBARAD_TEST_PERF_FLOOD_RATES")
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter_map(|rate| rate.trim().parse().ok())
                .filter(|&rate| rate > 0)
                .collect::<Vec<_>>()
        })
        .filter(|rates| !rates.is_empty())
        .unwrap_or_else(|| vec![1_000])
}

fn flood_sample_count() -> usize {
    std::env::var("HALBARAD_TEST_PERF_FLOOD_SAMPLES")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|&value| value > 0)
        .unwrap_or(100)
}

fn flood_budget_us() -> Option<u64> {
    std::env::var("HALBARAD_TEST_PERF_FLOOD_P99_BUDGET_US")
        .ok()
        .and_then(|value| value.parse().ok())
}

fn composer_row(screen: &termlens::Screen) -> Option<u16> {
    (0..screen.rows())
        .rev()
        .find(|&row| screen.row_text(row).contains('\u{276f}'))
}

fn on_composer(screen: &termlens::Screen, predicate: impl Fn(&str) -> bool) -> bool {
    composer_row(screen).is_some_and(|row| predicate(&screen.row_text(row)))
}

fn trace_harness(
    endpoint: &str,
    diagnostics_dir: &Path,
    home: &Path,
) -> termlens::Result<Terminal> {
    write_home_config(
        home,
        &format!(
            "[diagnostics]\nenabled = true\ndirectory = \"{}\"\n",
            diagnostics_dir.display()
        ),
    );
    Terminal::builder()
        .size(80, 24)
        .env("TERM", "xterm-256color")
        .env("HALBARAD_HOME_DIR", home)
        .env("XDG_CACHE_HOME", home.join("xdg-cache"))
        .env("RUST_LOG", "halbarad::latency=trace")
        .arg(endpoint)
        .timeout(Duration::from_secs(600))
        .spawn(env!("CARGO_BIN_EXE_halbarad"))
}

fn trace_sample(line: &str) -> Option<(String, u64)> {
    let metric = line.split_once("metric=\"")?.1.split_once('"')?.0;
    let duration = line
        .split_once("duration_us=")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let key = if metric == "shell_server_event_to_render" {
        let kind = line
            .split_once("event_kind=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map_or("unknown", |(kind, _)| kind);
        format!("{metric}:{kind}")
    } else {
        metric.to_owned()
    };
    Some((key, duration))
}

fn report_trace(groups: &BTreeMap<String, Vec<u64>>) {
    for (key, samples) in groups {
        let mut samples = samples.clone();
        samples.sort_unstable();
        let n = samples.len();
        let percentile = |q: f64| {
            let rank = ((n as f64 * q).ceil() as usize).saturating_sub(1);
            samples[rank.min(n - 1)]
        };
        println!(
            "{key}: n={n} p50_duration_us={} p95_duration_us={} p99_duration_us={} max_duration_us={}",
            percentile(0.50),
            percentile(0.95),
            percentile(0.99),
            samples[n - 1],
        );
    }
}

fn collect_trace(
    endpoint: &str,
    samples: usize,
    groups: &mut BTreeMap<String, Vec<u64>>,
) -> termlens::Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let log = dir.path().join("halbarad-diagnostics.log");
    let mut terminal = trace_harness(endpoint, dir.path(), home.path())?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| composer_row(screen).is_some())?;

    for _ in 0..samples {
        terminal.send_str("x")?;
        terminal.send(Key::Enter)?;
    }
    terminal.send_str("/quit")?;
    terminal.send(Key::Enter)?;
    assert!(terminal.wait_exit()?.success());

    let text = fs::read_to_string(&log).unwrap();
    for line in text.lines() {
        if let Some((key, duration)) = trace_sample(line) {
            groups.entry(key).or_default().push(duration);
        }
    }
    Ok(())
}

#[test]
#[serial]
#[ignore = "manual trace latency measurement"]
fn measures_trace_latency() -> termlens::Result<()> {
    let samples = sample_count();
    let mut groups: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    collect_trace(crate::common::echo_endpoint(), samples, &mut groups)?;
    collect_trace(crate::common::prompt_endpoint(), samples, &mut groups)?;
    assert!(!groups.is_empty(), "no latency metrics recorded");
    report_trace(&groups);
    Ok(())
}

#[test]
#[serial]
#[ignore = "manual interaction timing measurement"]
fn measures_keypress_to_render_timing() -> termlens::Result<()> {
    let home = tempfile::tempdir().unwrap();
    let mut terminal = harness(home.path())?;
    terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
    terminal.wait_until(|screen| composer_row(screen).is_some())?;

    let mut samples = Vec::new();
    for _ in 0..sample_count() {
        let started = Instant::now();
        terminal.send_str("x")?;
        terminal.wait_until(|screen| on_composer(screen, |line| line.contains('x')))?;
        samples.push(started.elapsed());
        terminal.send(Key::Backspace)?;
        terminal.wait_until(|screen| on_composer(screen, |line| !line.contains('x')))?;
    }

    samples.sort_unstable();
    let n = samples.len();
    let percentile = |q: f64| {
        let rank = ((n as f64 * q).ceil() as usize).saturating_sub(1);
        samples[rank.min(n - 1)]
    };
    let micros = |duration: Duration| duration.as_micros();
    println!(
        "pty_keypress_to_render: n={n} p50_duration_us={} p95_duration_us={} p99_duration_us={} max_duration_us={}",
        micros(percentile(0.50)),
        micros(percentile(0.95)),
        micros(percentile(0.99)),
        micros(samples[n - 1]),
    );

    terminal.send(Key::Ctrl('c'))?;
    assert!(terminal.wait_exit()?.success());
    Ok(())
}

#[test]
#[serial]
#[ignore = "manual keypress latency under server flood measurement"]
fn measures_keypress_to_render_under_server_flood() -> termlens::Result<()> {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn run(enabled: bool, rate_hz: u64) -> termlens::Result<Vec<Duration>> {
        let interval = Duration::from_secs_f64(1.0 / rate_hz as f64);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let start = Arc::new(AtomicBool::new(false));
        let server_start = start.clone();
        let server = thread::spawn(move || {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            while !server_start.load(Ordering::Relaxed) {
                if server_stop.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(1));
            }
            let mut reader = socket.try_clone().unwrap();
            reader
                .set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let reader_stop = server_stop.clone();
            let reader = thread::spawn(move || {
                let mut buffer = [0u8; 1024];
                while !reader_stop.load(Ordering::Relaxed) {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    }
                }
            });
            let mut sequence = 0u64;
            while !server_stop.load(Ordering::Relaxed) {
                if writeln!(socket, "\x1b[32mforest line {sequence}\x1b[0m\r").is_err() {
                    break;
                }
                sequence += 1;
                thread::sleep(interval);
            }
            let _ = reader.join();
        });

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let diagnostics_dir =
            std::env::temp_dir().join(format!("halbarad-perf-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&diagnostics_dir).unwrap();
        let home = tempfile::tempdir().unwrap();
        write_home_config(
            home.path(),
            &format!(
                "[diagnostics]\nenabled = {enabled}\ndirectory = \"{}\"\n",
                diagnostics_dir.display()
            ),
        );
        let mut terminal = Terminal::builder()
            .size(80, 24)
            .env("TERM", "xterm-256color")
            .env("HALBARAD_HOME_DIR", home.path())
            .env("XDG_CACHE_HOME", home.path().join("xdg-cache"))
            .timeout(Duration::from_secs(10))
            .arg(address.to_string())
            .spawn(env!("CARGO_BIN_EXE_halbarad"))?;

        terminal.wait_until(|screen| screen.contains("Halbarad shell"))?;
        terminal.wait_until(|screen| composer_row(screen).is_some())?;
        start.store(true, Ordering::Relaxed);
        terminal.wait_until(|screen| screen.full_text().contains("forest line"))?;

        let mut samples = Vec::new();
        for _ in 0..flood_sample_count() {
            let started = Instant::now();
            terminal.send_str("x")?;
            terminal.wait_until(|screen| on_composer(screen, |line| line.contains('x')))?;
            samples.push(started.elapsed());
            terminal.send(Key::Backspace)?;
            terminal.wait_until(|screen| on_composer(screen, |line| !line.contains('x')))?;
        }

        terminal.send(Key::Ctrl('c'))?;
        assert!(terminal.wait_exit()?.success());
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(
                diagnostics_dir.join(format!("halbarad-diagnostics.db{suffix}")),
            );
        }
        let _ = std::fs::remove_dir(&diagnostics_dir);
        Ok(samples)
    }

    fn report(name: &str, mut samples: Vec<Duration>) -> u64 {
        samples.sort_unstable();
        let n = samples.len();
        let percentile = |q: f64| {
            let rank = ((n as f64 * q).ceil() as usize).saturating_sub(1);
            samples[rank.min(n - 1)]
        };
        let p99 = percentile(0.99).as_micros() as u64;
        println!(
            "pty_keypress_to_render_load_{name}: n={n} p50_duration_us={} p95_duration_us={} p99_duration_us={p99} max_duration_us={}",
            percentile(0.50).as_micros(),
            percentile(0.95).as_micros(),
            samples[n - 1].as_micros(),
        );
        p99
    }

    let budget = flood_budget_us();
    for rate_hz in flood_rates() {
        for (name, enabled) in [("diagnostics_on", true), ("diagnostics_off", false)] {
            let label = format!("{name}_{rate_hz}hz");
            let p99 = report(&label, run(enabled, rate_hz)?);
            if let Some(budget) = budget {
                assert!(
                    p99 <= budget,
                    "{label} p99 {p99}us exceeds budget {budget}us"
                );
            }
        }
    }
    Ok(())
}
