use std::alloc::System;
use std::time::Instant;

use halbarad_connection::telnet::{CharacterEncoding, Negotiation, OutboundFrame, TelnetOption};
use halbarad_connection::{
    Origin, ProtocolEmitter, ProtocolEvent, ProtocolKind, ProtocolMeta, SessionEndDetail,
    SessionEndReason, SessionStart,
};
use serial_test::serial;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const EVENTS: usize = 100_000;

struct DiscardEmitter;

impl ProtocolEmitter for DiscardEmitter {
    fn start_session(&self, _start: SessionStart) -> Option<String> {
        Some("bench".to_owned())
    }

    fn emit(&self, _session_id: &str, _event: ProtocolEvent) {}

    fn end_session(
        &self,
        _session_id: &str,
        _reason: SessionEndReason,
        _detail: Option<SessionEndDetail>,
    ) {
    }
}

fn application() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Server, ProtocolKind::ApplicationData)
        .with_payload(b"\x1b[31mA dark room with a narrow passage.\x1b[0m\r\n".to_vec())
        .with_meta(ProtocolMeta::ApplicationData {
            encoding: CharacterEncoding::Utf8,
        })
}

fn telnet_send() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Client, ProtocolKind::TelnetSend)
        .with_payload(vec![255, 251, 201])
        .with_frames(vec![OutboundFrame::Negotiation {
            command: Negotiation::Will,
            option: TelnetOption::Gmcp,
        }])
}

fn subnegotiation() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Server, ProtocolKind::Subnegotiation)
        .with_payload(b"Room.Info {\"name\":\"A dark room\"}".to_vec())
        .with_meta(ProtocolMeta::Subnegotiation {
            option: TelnetOption::Gmcp,
        })
}

fn secret() -> ProtocolEvent {
    ProtocolEvent::new(Origin::Client, ProtocolKind::Secret).with_meta(ProtocolMeta::Secret {
        bytes: 12,
        channel: "line",
    })
}

fn measure(name: &str, emitter: &DiscardEmitter, build: fn() -> ProtocolEvent) {
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for _ in 0..EVENTS {
        emitter.emit("bench", build());
    }
    let elapsed = started.elapsed();
    let stats = region.change();
    println!(
        "protocol_event_{name}: events={EVENTS} ns_per_event={} allocations_per_event={:.2} bytes_per_event={:.2}",
        elapsed.as_nanos() / EVENTS as u128,
        stats.allocations as f64 / EVENTS as f64,
        stats.bytes_allocated as f64 / EVENTS as f64,
    );
}

#[test]
#[serial]
#[ignore = "manual protocol event overhead measurement"]
fn measures_protocol_event_overhead() {
    let emitter = DiscardEmitter;
    measure("application", &emitter, application);
    measure("telnet_send", &emitter, telnet_send);
    measure("subnegotiation", &emitter, subnegotiation);
    measure("secret", &emitter, secret);
}
