//! Opt-in GMCP wire trace.
//!
//! Set `HALBARAD_GMCP_LOG` to a file path, or to `1` for
//! `/tmp/halbarad-gmcp.log`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

pub fn inbound(payload: &[u8]) {
    record("IN", &String::from_utf8_lossy(payload));
}

pub fn outbound(payload: &str) {
    record("OUT", payload);
}

pub fn negotiation(command: &str, option: &str) {
    record("NEG", &format!("{command} {option}"));
}

fn record(direction: &str, text: &str) {
    let Some(lock) = LOG.get_or_init(open_log).as_ref() else {
        return;
    };
    let Ok(mut file) = lock.lock() else {
        return;
    };
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let _ = writeln!(file, "{seconds} {direction} {text}");
    let _ = file.flush();
}

fn open_log() -> Option<Mutex<File>> {
    let value = std::env::var("HALBARAD_GMCP_LOG").ok()?;
    let path = if value == "1" || value.eq_ignore_ascii_case("true") {
        "/tmp/halbarad-gmcp.log".to_owned()
    } else {
        value
    };
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
        .map(Mutex::new)
}
