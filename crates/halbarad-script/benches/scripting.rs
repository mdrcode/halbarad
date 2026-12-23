//! Scripting engine benchmarks.
//!
//! ```sh
//! cargo bench -p halbarad-script --bench scripting
//! ```

use std::hint::black_box;
use std::time::{Duration, Instant};

use halbarad_connection::{ConnectionEvent, ServerLine};
use halbarad_engine::{Engine, EngineAction, EngineEvent};
use halbarad_script::ScriptedEngine;
use tempfile::TempDir;

const MATCHER_LINES: usize = 200_000;
const CALLBACK_LINES: usize = 100_000;
const COMPUTE_LINES: usize = 1_000;
const GMCP_MESSAGES: usize = 10_000;
const ROUNDS: usize = 5;
const MATCHER_WARMUP: usize = 10_000;
const CALLBACK_WARMUP: usize = 1_000;
const COMPUTE_WARMUP: usize = 10;
const GMCP_WARMUP: usize = 100;

struct NullEngine;

impl Engine for NullEngine {
    fn apply(&mut self, _event: EngineEvent) -> Vec<EngineAction> {
        Vec::new()
    }
}

fn load(source: &str) -> (ScriptedEngine<NullEngine>, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bench.luau");
    std::fs::write(&path, source).unwrap();

    let mut engine = ScriptedEngine::new(NullEngine).unwrap();
    let actions = engine.apply(EngineEvent::Input(format!(
        "/scripts load {}",
        path.display()
    )));
    assert!(
        actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Loaded:")
        )),
        "script failed to load: {actions:?}"
    );
    (engine, dir)
}

fn apply_line(engine: &mut ScriptedEngine<NullEngine>, line: &str) {
    let event = ConnectionEvent::ServerLine(ServerLine {
        text: line.to_owned(),
        generation: 1,
    });
    black_box(engine.apply(EngineEvent::Connection(event)));
}

fn apply_gmcp(engine: &mut ScriptedEngine<NullEngine>, module: &str, payload: &str) {
    let message = format!("{module} {payload}");
    let event = ConnectionEvent::gmcp(message.as_bytes()).expect("valid GMCP payload");
    black_box(engine.apply(EngineEvent::Connection(event)));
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

fn measure_gmcp(name: &str, source: &str, module: &str, payload: &str) {
    let (mut engine, _dir) = load(source);
    for _ in 0..GMCP_WARMUP {
        apply_gmcp(&mut engine, module, payload);
    }

    let mut samples = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let started = Instant::now();
        for _ in 0..GMCP_MESSAGES {
            apply_gmcp(&mut engine, module, payload);
        }
        samples.push(started.elapsed());
    }
    report(name, GMCP_MESSAGES, &samples);
}

fn main() {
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
        r#"trigger("^say (\\w+)$", function(matches, line) print(matches[1]) end)"#,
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
                print(tostring(sum))
            end)
        "#,
        &compute_lines,
        COMPUTE_WARMUP,
    );

    measure_gmcp(
        "gmcp/char_vitals/update",
        "",
        "Char.Vitals",
        r#"{"hp":1234,"mana":567,"moves":890}"#,
    );
    measure_gmcp(
        "gmcp/char_vitals/receive",
        r#"gmcp.receive("Char.Vitals", function(data) end)"#,
        "Char.Vitals",
        r#"{"hp":1234,"mana":567,"moves":890}"#,
    );
    measure_gmcp(
        "gmcp/room_info/update",
        "",
        "Room.Info",
        r#"{"num":123,"name":"A dark forest path","zone":"forest","exits":{"n":456,"s":122}}"#,
    );
    measure_gmcp(
        "gmcp/room_chars/update",
        "",
        "Room.Chars.Set",
        r#"[{"id":1,"name":"guard","flags":["hidden"]},{"id":2,"name":"snake","flags":["opponent"],"fighting":"you"},{"id":3,"name":"bat","flags":["flying"]},{"id":4,"name":"rat","flags":["hidden","opponent"]}]"#,
    );
    measure_gmcp("gmcp/invalid/update", "", "M", "not json");
}
