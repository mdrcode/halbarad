//! GMCP lifecycle and non-gameplay extension state.

use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::telnet::gmcp;

use crate::actions::{ShellAction, StatusEvent};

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

    pub(super) fn set_module(&mut self, name: &str, enabled: bool) -> Vec<ShellAction> {
        if name.eq_ignore_ascii_case("Core") && !enabled {
            return vec![ShellAction::Status(StatusEvent::Text(
                "gmcp: Core cannot be disabled".to_owned(),
            ))];
        }
        let mut actions = Vec::new();
        if enabled {
            actions.push(ShellAction::SendGmcp(gmcp::core::supports_add_names(&[
                name,
            ])));
        } else {
            actions.push(ShellAction::SendGmcp(gmcp::core::supports_remove(&[name])));
        }
        actions.push(ShellAction::Status(StatusEvent::Text(format!(
            "gmcp {name}: {}",
            if enabled { "on" } else { "off" }
        ))));
        actions
    }

    pub(super) fn ready(&mut self) -> Vec<ShellAction> {
        self.ready = true;
        self.keepalive_at = None;
        vec![ShellAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
    }

    pub(super) fn disabled(&mut self) -> Vec<ShellAction> {
        self.ready = false;
        self.keepalive_at = None;
        self.package = None;
        vec![ShellAction::Status(StatusEvent::Gmcp(
            "disabled".to_owned(),
        ))]
    }

    pub(super) fn tick(&mut self, now: u64) -> Vec<ShellAction> {
        if !self.ready {
            return Vec::new();
        }

        let mut actions = Vec::new();
        match self.keepalive_at {
            None => {
                self.keepalive_at = Some(now.saturating_add(KEEPALIVE_INTERVAL_MS));
            }
            Some(at) if now >= at => {
                actions.push(ShellAction::SendGmcp(gmcp::core::keepalive()));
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
    ) -> Option<Vec<ShellAction>> {
        if option == TelnetOption::Gmcp {
            let message = gmcp::parse(payload)?;
            tracing::trace!(package = %message.package, "gmcp message");
            self.package = Some(message.package.to_owned());
            if message.package.eq_ignore_ascii_case(gmcp::core::GOODBYE) {
                let reason = gmcp::core::goodbye_reason(message.json)
                    .unwrap_or_else(|| message.json.trim_matches('"').to_owned());
                let mut actions = Vec::new();
                if !reason.is_empty() {
                    actions.push(ShellAction::Print(reason));
                }
                actions.push(ShellAction::Status(StatusEvent::ServerClosing));
                return Some(actions);
            }
            return Some(Vec::new());
        }
        if option == TelnetOption::Msdp {
            if let Some(message) = msdp::parse(payload) {
                let count = message.variables.len();
                self.msdp = Some(message);
                return Some(vec![ShellAction::Status(StatusEvent::Msdp {
                    variables: count,
                })]);
            }
            return Some(vec![ShellAction::Status(StatusEvent::MsdpMalformed)]);
        }
        if option == TelnetOption::Mssp {
            if let Some(message) = mssp::parse(payload) {
                let count = message.variables.len();
                let name = message
                    .get("NAME")
                    .and_then(|values| {
                        values
                            .iter()
                            .map(|value| value.trim())
                            .find(|v| !v.is_empty())
                    })
                    .map(str::to_owned);
                self.mssp = Some(message);
                let mut actions = Vec::new();
                if let Some(name) = name {
                    actions.push(ShellAction::MudName(name));
                }
                actions.push(ShellAction::Status(StatusEvent::Mssp { variables: count }));
                return Some(actions);
            }
            return Some(vec![ShellAction::Status(StatusEvent::MsspMalformed)]);
        }
        None
    }
}
