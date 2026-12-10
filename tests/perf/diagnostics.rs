use std::time::Instant;

use halbarad_connection::telnet::CharacterEncoding;
use halbarad_connection::{
    Origin, ProtocolDetail, ProtocolEmitter, ProtocolEvent, ProtocolKind, SessionStart,
};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig, QueueConfig, RetentionConfig};
use serial_test::serial;
use tokio::runtime::Builder;

const EVENTS: usize = 50_000;

fn config() -> DiagnosticsConfig {
    DiagnosticsConfig {
        database_url: "sqlite::memory:".to_owned(),
        queue: QueueConfig {
            max_bytes: 256 * 1024 * 1024,
            max_events: EVENTS * 2,
        },
        retention: RetentionConfig {
            prune_on_startup: false,
            ..RetentionConfig::default()
        },
        ..DiagnosticsConfig::default()
    }
}

fn event() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
        .with_payload(vec![b'x'; 256])
        .with_detail(ProtocolDetail::ApplicationData {
            encoding: CharacterEncoding::Utf8,
        })
}

#[test]
#[serial]
#[ignore = "manual diagnostics throughput measurement"]
fn measures_diagnostics_throughput() {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let diagnostics = runtime.block_on(Diagnostics::open(config())).unwrap();
    let id = diagnostics
        .start_session(SessionStart {
            endpoint: "bench:4000".to_owned(),
            client_version: "bench".to_owned(),
        })
        .expect("journaling enabled");

    for _ in 0..1_000 {
        diagnostics.emit(&id, event());
    }

    let start = Instant::now();
    for _ in 0..EVENTS {
        diagnostics.emit(&id, event());
    }
    let enqueue = start.elapsed();

    let start = Instant::now();
    runtime.block_on(diagnostics.shutdown());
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
    println!("disabled: {}", diagnostics.is_disabled());
}
