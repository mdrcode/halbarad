use std::time::Instant;

use halbarad_protocol::{
    Origin, ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart,
};
use halbarad_telnet::{CharacterEncoding, Negotiation, TelnetOption};
use serial_test::serial;
use stats_alloc::Region;

use crate::GLOBAL;

const EVENTS: usize = 100_000;

struct DiscardJournal;

impl ProtocolJournal for DiscardJournal {
    fn start_session(&self, _start: SessionStart) -> Option<String> {
        Some("bench".to_owned())
    }

    fn record(&self, _session_id: &str, _observation: ProtocolObservation) {}

    fn end_session(&self, _session_id: &str, _detail: SessionEndDetail) {}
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

fn negotiation() -> ProtocolObservation {
    ProtocolObservation::Negotiation {
        origin: Origin::Client,
        command: Negotiation::Will,
        option: TelnetOption::Gmcp,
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

fn measure(name: &str, journal: &DiscardJournal, build: fn() -> ProtocolObservation) {
    let region = Region::new(GLOBAL);
    let started = Instant::now();
    for _ in 0..EVENTS {
        journal.record("bench", build());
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
    let journal = DiscardJournal;
    measure("application", &journal, application);
    measure("negotiation", &journal, negotiation);
    measure("subnegotiation", &journal, subnegotiation);
    measure("secret", &journal, secret);
}
