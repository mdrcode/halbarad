//! Scripting engine benchmarks.
//!
//! ```sh
//! cargo bench -p halbarad-script --bench scripting
//! cargo bench -p halbarad-script --features luau-jit --bench scripting
//! ```

use std::hint::black_box;
use std::time::{Duration, Instant};

use halbarad_connection::ConnectionEvent;
use halbarad_engine::{EngineEvent, MudEngine, ShellAction};
use halbarad_script::ScriptedEngine;
use tempfile::TempDir;

const MATCHER_LINES: usize = 200_000;
const CALLBACK_LINES: usize = 100_000;
const COMPUTE_LINES: usize = 1_000;
const ROUNDS: usize = 5;
const MATCHER_WARMUP: usize = 10_000;
const CALLBACK_WARMUP: usize = 1_000;
const COMPUTE_WARMUP: usize = 10;

struct NullEngine;

impl MudEngine for NullEngine {
    type Event = EngineEvent;
    type Action = ShellAction;

    fn apply(&mut self, _event: EngineEvent) -> Vec<ShellAction> {
        Vec::new()
    }
}

fn load(source: &str) -> (ScriptedEngine<NullEngine>, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bench.luau");
    std::fs::write(&path, source).unwrap();

    let mut engine = ScriptedEngine::new(NullEngine).unwrap();
    let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
    assert!(
        matches!(actions.as_slice(), [ShellAction::Status(_)]),
        "script failed to load: {actions:?}"
    );
    (engine, dir)
}

fn apply_line(engine: &mut ScriptedEngine<NullEngine>, line: &str) {
    black_box(engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
        line.to_owned(),
    ))));
}

fn report(name: &str, ops: usize, samples: &[Duration]) {
    let mut ns_per_op = samples
        .iter()
        .map(|sample| sample.as_nanos() as f64 / ops as f64)
        .collect::<Vec<_>>();
    ns_per_op.sort_by(f64::total_cmp);
    let min = ns_per_op[0];
    let median = ns_per_op[ns_per_op.len() / 2];
    let max = ns_per_op[ns_per_op.len() - 1];
    println!(
        "{name}: ops={ops} rounds={} ns/op min={min:.1} median={median:.1} max={max:.1} ops/s={:.0}",
        samples.len(),
        1e9 / median,
    );
}

fn measure(name: &str, source: &str, lines: &[String], warmup: usize) {
    let (mut engine, _dir) = load(source);
    for line in lines.iter().take(warmup) {
        apply_line(&mut engine, line);
    }

    let mut samples = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let started = Instant::now();
        for line in lines {
            apply_line(&mut engine, line);
        }
        samples.push(started.elapsed());
    }
    report(name, lines.len(), &samples);
}

fn main() {
    let backend = if cfg!(feature = "luau-jit") {
        "luau-jit"
    } else {
        "luau-interpreter"
    };
    println!("backend={backend}");

    let matcher_lines = (0..MATCHER_LINES)
        .map(|index| format!("A dark forest path {index} with moss and stone."))
        .collect::<Vec<_>>();
    measure("matcher/baseline", "", &matcher_lines, MATCHER_WARMUP);
    measure(
        "matcher/literal/miss",
        r#"trigger_literal("needle", function() end)"#,
        &matcher_lines,
        MATCHER_WARMUP,
    );
    measure(
        "matcher/glob/miss",
        r#"trigger_glob("*needle*", function() end)"#,
        &matcher_lines,
        MATCHER_WARMUP,
    );
    measure(
        "matcher/regex/miss",
        r#"trigger("^say (\\w+)$", function() end)"#,
        &matcher_lines,
        MATCHER_WARMUP,
    );
    measure(
        "matcher/mixed/miss",
        r#"
            trigger_literal("needle", function() end)
            trigger_glob("*needle*", function() end)
            trigger("^say (\\w+)$", function() end)
        "#,
        &matcher_lines,
        MATCHER_WARMUP,
    );

    let callback_lines = (0..CALLBACK_LINES)
        .map(|index| format!("say target{index}"))
        .collect::<Vec<_>>();
    measure(
        "callback/empty",
        r#"trigger("^say (\\w+)$", function(matches, line) end)"#,
        &callback_lines,
        CALLBACK_WARMUP,
    );
    measure(
        "callback/captures",
        r#"trigger("^say (\\w+)$", function(matches, line) echo(matches[1]) end)"#,
        &callback_lines,
        CALLBACK_WARMUP,
    );

    let compute_lines = vec!["compute".to_owned(); COMPUTE_LINES];
    measure(
        "callback/compute",
        r#"
            trigger_literal("compute", function()
                local sum = 0
                for i = 1, 10000 do
                    sum = sum + i
                end
                echo(tostring(sum))
            end)
        "#,
        &compute_lines,
        COMPUTE_WARMUP,
    );
}
