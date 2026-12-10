//! Lightweight capture/writer baseline.
//!
//! Run with:
//! `cargo run -p halbarad-persist --release --example persist_bench`

use std::time::Instant;

use halbarad_connection::{Origin, ProtocolEvent, ProtocolKind, ProtocolSink, SessionStart};
use halbarad_persist::{Persist, PersistConfig, QueueConfig, RetentionConfig};
use serde_json::json;
use tokio::runtime::Builder;

const EVENTS: usize = 50_000;

fn config() -> PersistConfig {
    PersistConfig {
        database_url: "sqlite::memory:".to_owned(),
        queue: QueueConfig {
            max_bytes: 256 * 1024 * 1024,
            max_events: EVENTS * 2,
        },
        retention: RetentionConfig {
            prune_on_startup: false,
            ..RetentionConfig::default()
        },
        ..PersistConfig::default()
    }
}

fn event() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
        .with_payload(vec![b'x'; 256])
        .with_detail(json!({
            "text": "A dark room with a narrow passage.",
            "ansi": false,
            "encoding": "UTF-8",
        }))
}

fn main() -> anyhow::Result<()> {
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let persist = runtime.block_on(Persist::open(config()))?;
    let id = persist
        .start_session(SessionStart {
            endpoint: "bench:4000".to_owned(),
            client_version: "bench".to_owned(),
        })
        .expect("capture enabled");

    for _ in 0..1_000 {
        persist.record(&id, event());
    }

    let start = Instant::now();
    for _ in 0..EVENTS {
        persist.record(&id, event());
    }
    let enqueue = start.elapsed();

    let start = Instant::now();
    runtime.block_on(persist.shutdown());
    let drain = start.elapsed();

    let per_event = enqueue / EVENTS as u32;
    let total = enqueue + drain;
    println!("events: {EVENTS}");
    println!("enqueue: {enqueue:?} ({per_event:?}/event)");
    println!("drain: {drain:?}");
    println!("total: {total:?}");
    println!(
        "throughput: {:.0} events/s",
        EVENTS as f64 / total.as_secs_f64()
    );
    println!("disabled: {}", persist.is_disabled());
    Ok(())
}
