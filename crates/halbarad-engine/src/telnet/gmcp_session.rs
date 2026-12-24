//! GMCP lifecycle and non-gameplay extension logging.

use halbarad_telnet::TelnetOption;
use halbarad_telnet::extensions::{msdp, mssp};
use halbarad_telnet::gmcp;
use serde_json::Value;

use crate::actions::EngineAction;

pub(super) const KEEPALIVE_INTERVAL_MS: u64 = 60_000;

#[derive(Debug, Default)]
pub(super) struct GmcpSession {
    pub(super) ready: bool,
    pub(super) keepalive_at: Option<u64>,
}

impl GmcpSession {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn ready(&mut self) {
        tracing::debug!("gmcp ready");
        self.ready = true;
        self.keepalive_at = None;
    }

    pub(super) fn disabled(&mut self) {
        tracing::debug!("gmcp disabled");
        self.ready = false;
        self.keepalive_at = None;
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

    pub(super) fn handle_gmcp(
        &mut self,
        module: &str,
        raw: &str,
        json: Option<&Value>,
    ) -> Vec<EngineAction> {
        tracing::trace!(module = %module, "gmcp message");
        let mut actions = Vec::new();
        if module.eq_ignore_ascii_case(gmcp::char::NAME)
            && let Some(name) = gmcp::char::decode(raw, json)
        {
            actions.push(EngineAction::GmcpCharName(name));
        }
        if module.eq_ignore_ascii_case(gmcp::core::GOODBYE) {
            let reason = gmcp::core::goodbye_reason(raw, json)
                .unwrap_or_else(|| raw.trim_matches('"').to_owned());
            if !reason.is_empty() {
                actions.push(EngineAction::EngineOutput(format!("{reason}\n")));
            }
            tracing::info!(module = gmcp::core::GOODBYE, "server closing");
        }
        actions
    }

    pub(super) fn handle_subnegotiation(&self, option: TelnetOption, payload: &[u8]) -> Option<()> {
        if option == TelnetOption::Msdp {
            if let Some(message) = msdp::parse(payload) {
                tracing::trace!(variables = message.variables.len(), "msdp parsed");
            } else {
                tracing::warn!(option = ?option, bytes = payload.len(), "malformed MSDP payload");
            }
            return Some(());
        }
        if option == TelnetOption::Mssp {
            if let Some(message) = mssp::parse(payload) {
                tracing::trace!(variables = message.variables.len(), "mssp parsed");
            } else {
                tracing::warn!(option = ?option, bytes = payload.len(), "malformed MSSP payload");
            }
            return Some(());
        }
        None
    }
}
