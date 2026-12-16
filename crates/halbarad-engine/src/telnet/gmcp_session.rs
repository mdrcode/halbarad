//! GMCP lifecycle and non-gameplay extension state.

use halbarad_connection::StatusEvent;
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::telnet::gmcp;

use crate::actions::EngineAction;

pub(super) const KEEPALIVE_INTERVAL_MS: u64 = 60_000;

#[derive(Debug, Default)]
pub(super) struct GmcpSession {
    pub(super) package: Option<String>,
    pub(super) ready: bool,
    pub(super) keepalive_at: Option<u64>,
    pub(super) msdp: Option<msdp::Msdp>,
    pub(super) mssp: Option<mssp::Mssp>,
}

impl GmcpSession {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    pub(super) fn set_module(&mut self, name: &str, enabled: bool) -> Vec<EngineAction> {
        if name.eq_ignore_ascii_case("Core") && !enabled {
            return vec![EngineAction::Warning(
                "gmcp: Core cannot be disabled".to_owned(),
            )];
        }
        let mut actions = Vec::new();
        if enabled {
            actions.push(EngineAction::SendGmcp(gmcp::core::supports_add_names(&[
                name,
            ])));
        } else {
            actions.push(EngineAction::SendGmcp(gmcp::core::supports_remove(&[name])));
        }
        actions.push(EngineAction::Notice(format!(
            "gmcp {name}: {}",
            if enabled { "on" } else { "off" }
        )));
        actions
    }

    pub(super) fn ready(&mut self) -> Vec<EngineAction> {
        self.ready = true;
        self.keepalive_at = None;
        vec![EngineAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
    }

    pub(super) fn disabled(&mut self) -> Vec<EngineAction> {
        self.ready = false;
        self.keepalive_at = None;
        self.package = None;
        vec![EngineAction::Status(StatusEvent::Gmcp(
            "disabled".to_owned(),
        ))]
    }

    pub(super) fn tick(&mut self, now: u64) -> Vec<EngineAction> {
        if !self.ready {
            return Vec::new();
        }

        let mut actions = Vec::new();
        match self.keepalive_at {
            None => {
                self.keepalive_at = Some(now.saturating_add(KEEPALIVE_INTERVAL_MS));
            }
            Some(at) if now >= at => {
                actions.push(EngineAction::SendGmcp(gmcp::core::keepalive()));
                self.keepalive_at = Some(now.saturating_add(KEEPALIVE_INTERVAL_MS));
            }
            Some(_) => {}
        }
        actions
    }

    pub(super) fn handle_subnegotiation(
        &mut self,
        option: TelnetOption,
        payload: &[u8],
    ) -> Option<Vec<EngineAction>> {
        if option == TelnetOption::Gmcp {
            let message = gmcp::parse(payload)?;
            tracing::trace!(package = %message.package, "gmcp message");
            self.package = Some(message.package.to_owned());
            let mut actions = Vec::new();
            if message.package.eq_ignore_ascii_case(gmcp::char::NAME)
                && let Some(name) = gmcp::char::decode(message.json)
            {
                actions.push(EngineAction::GmcpCharName(name));
            }
            if message.package.eq_ignore_ascii_case(gmcp::core::GOODBYE) {
                let reason = gmcp::core::goodbye_reason(message.json)
                    .unwrap_or_else(|| message.json.trim_matches('"').to_owned());
                if !reason.is_empty() {
                    actions.push(EngineAction::Print(reason));
                }
                actions.push(EngineAction::Status(StatusEvent::ServerClosing));
                return Some(actions);
            }
            return Some(actions);
        }
        if option == TelnetOption::Msdp {
            if let Some(message) = msdp::parse(payload) {
                let count = message.variables.len();
                self.msdp = Some(message);
                return Some(vec![EngineAction::Status(StatusEvent::Msdp {
                    variables: count,
                })]);
            }
            return Some(vec![EngineAction::Status(StatusEvent::MsdpMalformed)]);
        }
        if option == TelnetOption::Mssp {
            if let Some(message) = mssp::parse(payload) {
                let count = message.variables.len();
                self.mssp = Some(message);
                return Some(vec![EngineAction::Status(StatusEvent::Mssp {
                    variables: count,
                })]);
            }
            return Some(vec![EngineAction::Status(StatusEvent::MsspMalformed)]);
        }
        None
    }
}
