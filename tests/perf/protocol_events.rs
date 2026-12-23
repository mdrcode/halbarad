use std::time::Instant;

use halbarad_protocol::{
    Origin, ProtocolEmitter, ProtocolObservation, SessionEndDetail, SessionEndReason, SessionStart,
};
use halbarad_telnet::{CharacterEncoding, Negotiation, OutboundFrame, TelnetOption};
use serial_test::serial;
use stats_alloc::Region;

use crate::GLOBAL;

const EVENTS: usize = 100_000;

struct DiscardEmitter;

impl ProtocolEmitter for DiscardEmitter {
    fn start_session(&self, _start: SessionStart) -> Option<String> {
        Some("bench".to_owned())
    }

    fn emit(&self, _session_id: &str, _event: ProtocolObservation) {}

    fn end_session(
        &self,
        _session_id: &str,
        _reason: SessionEndReason,
        _detail: Option<SessionEndDetail>,
    ) {
    }
}

fn application() -> ProtocolObservation {
    ProtocolObservation::ApplicationData {
        origin: Origin::Server,
        encoding: CharacterEncoding::Utf8,
        payload: b"\x1b[31mA dark room with a narrow passage.\x1b[0m\r\n"
            .to_vec()
            .into(),
    }
}

fn telnet_send() -> ProtocolObservation {
    ProtocolObservation::TelnetSend {
        origin: Origin::Client,
        frames: vec![OutboundFrame::Negotiation {
            command: Negotiation::Will,
            option: TelnetOption::Gmcp,
        }],
        payload: vec![255, 251, 201].into(),
    }
}

fn subnegotiation() -> ProtocolObservation {
    ProtocolObservation::Subnegotiation {
        origin: Origin::Server,
        option: TelnetOption::Gmcp,
        payload: b"Room.Info {\"name\":\"A dark room\"}".to_vec().into(),
    }
}

fn secret() -> ProtocolObservation {
    ProtocolObservation::Secret {
        origin: Origin::Client,
        bytes: 12,
        channel: "line",
    }
}

fn measure(name: &str, emitter: &DiscardEmitter, build: fn() -> ProtocolObservation) {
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
