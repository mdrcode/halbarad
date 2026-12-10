//! GMCP session state and lifecycle.

use std::collections::BTreeSet;

use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::telnet::gmcp;

use crate::actions::{ShellAction, StatusEvent};
use crate::gmcp::{
    CHAR_NAME, CHAR_STATUS_VARS, CHAR_VITALS, COMM_CHANNEL_LIST, COMM_CHANNEL_TEXT, CharName,
    CharStatusVars, CharVitals, CommChannel, Conditions, GMCP_MODULES, GROUP_ADD, GROUP_REMOVE,
    GROUP_SET, GROUP_UPDATE, GmcpParser, GmcpState, Group, ROOM_CHARS_ADD, ROOM_CHARS_REMOVE,
    ROOM_CHARS_SET, ROOM_CHARS_UPDATE, ROOM_INFO, RoomChars, RoomInfo, comm_channel_enable,
    parse_char_name, parse_char_status_vars, parse_char_vitals, parse_comm_channel_list,
    parse_comm_text, parse_group_id, parse_group_set, parse_group_update, parse_room_char_id,
    parse_room_char_update, parse_room_chars_set, parse_room_info,
};

pub(super) const KEEPALIVE_INTERVAL_MS: u64 = 60_000;

#[derive(Debug)]
pub(super) struct GmcpSession {
    pub(super) package: Option<String>,
    pub(super) ready: bool,
    pub(super) keepalive_at: Option<u64>,
    pub(super) state: GmcpState,
    pub(super) msdp: Option<msdp::Msdp>,
    pub(super) mssp: Option<mssp::Mssp>,
    enabled: BTreeSet<&'static str>,
}

impl Default for GmcpSession {
    fn default() -> Self {
        Self {
            package: None,
            ready: false,
            keepalive_at: None,
            state: GmcpState::default(),
            msdp: None,
            mssp: None,
            enabled: GMCP_MODULES
                .iter()
                .map(|module| module.package.name)
                .collect(),
        }
    }
}

impl GmcpSession {
    pub(super) fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    pub(super) fn command(&mut self, args: &str) -> Vec<ShellAction> {
        let mut parts = args.split_whitespace();
        let (Some(name), Some(state), None) = (parts.next(), parts.next(), parts.next()) else {
            return vec![ShellAction::Status(StatusEvent::Text(format!(
                "usage: {}",
                crate::commands::LocalCommand::Gmcp.usage()
            )))];
        };
        match state {
            "on" => self.set_module(name, true),
            "off" => self.set_module(name, false),
            _ => vec![ShellAction::Status(StatusEvent::Text(format!(
                "usage: {}",
                crate::commands::LocalCommand::Gmcp.usage()
            )))],
        }
    }

    pub(super) fn set_module(&mut self, name: &str, enabled: bool) -> Vec<ShellAction> {
        let Some(module) = GMCP_MODULES
            .iter()
            .find(|module| module.package.name.eq_ignore_ascii_case(name))
        else {
            return vec![ShellAction::Status(StatusEvent::Text(format!(
                "gmcp: unknown module {name}"
            )))];
        };
        let package = module.package.name;
        if package.eq_ignore_ascii_case("Core") && !enabled {
            return vec![ShellAction::Status(StatusEvent::Text(
                "gmcp: Core cannot be disabled".to_owned(),
            ))];
        }
        let currently_enabled = self.enabled.contains(package);
        if currently_enabled == enabled {
            return vec![ShellAction::Status(StatusEvent::Text(format!(
                "gmcp {package}: {}",
                if enabled { "on" } else { "off" }
            )))];
        }

        let mut actions = Vec::new();
        if enabled {
            self.enabled.insert(package);
            actions.push(ShellAction::SendGmcp(gmcp::core::supports_add(&[
                module.package
            ])));
        } else {
            self.enabled.remove(package);
            self.clear_module(module.parser);
            actions.push(ShellAction::SendGmcp(gmcp::core::supports_remove(&[
                package,
            ])));
            actions.push(self.action());
        }
        actions.push(ShellAction::Status(StatusEvent::Text(format!(
            "gmcp {package}: {}",
            if enabled { "on" } else { "off" }
        ))));
        actions
    }

    fn clear_module(&mut self, parser: GmcpParser) {
        match parser {
            GmcpParser::Core => {}
            GmcpParser::Char => {
                self.state.char_name = None;
                self.state.vitals = None;
                self.state.status_vars = None;
            }
            GmcpParser::Room => self.state.room_info = None,
            GmcpParser::RoomChars => self.state.room_chars = RoomChars::default(),
            GmcpParser::Group => {
                self.state.group = Group::default();
                self.state.conditions = Conditions::default();
            }
            GmcpParser::CommChannel => {
                self.state.comm_channels.clear();
                self.state.comm_enabled.clear();
            }
        }
    }

    pub(super) fn char_name(&self) -> Option<&CharName> {
        self.state.char_name.as_ref()
    }

    pub(super) fn vitals(&self) -> Option<&CharVitals> {
        self.state.vitals.as_ref()
    }

    pub(super) fn status_vars(&self) -> Option<&CharStatusVars> {
        self.state.status_vars.as_ref()
    }

    pub(super) fn room_info(&self) -> Option<&RoomInfo> {
        self.state.room_info.as_ref()
    }

    pub(super) fn room_chars(&self) -> &RoomChars {
        &self.state.room_chars
    }

    pub(super) fn group(&self) -> &Group {
        &self.state.group
    }

    pub(super) fn comm_channels(&self) -> &[CommChannel] {
        &self.state.comm_channels
    }

    pub(super) fn action(&self) -> ShellAction {
        ShellAction::Gmcp(self.state.view())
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
        self.state = GmcpState::default();
        self.enabled = GMCP_MODULES
            .iter()
            .map(|module| module.package.name)
            .collect();
        vec![
            ShellAction::Gmcp(self.state.view()),
            ShellAction::Status(StatusEvent::Gmcp("disabled".to_owned())),
        ]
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
        if option == TelnetOption::Gmcp
            && let Some(message) = gmcp::parse(payload)
        {
            tracing::trace!(package = %message.package, "gmcp message");
            self.package = Some(message.package.to_owned());
            let Some(module) = crate::gmcp::module_for(message.package) else {
                return Some(vec![ShellAction::Status(StatusEvent::Gmcp(
                    message.package.to_owned(),
                ))]);
            };
            if !self.enabled.contains(module.package.name) {
                return Some(vec![ShellAction::Status(StatusEvent::Gmcp(
                    message.package.to_owned(),
                ))]);
            }
            match module.parser {
                GmcpParser::Char => {
                    if message.package.eq_ignore_ascii_case(CHAR_NAME)
                        && let Some(name) = parse_char_name(message.json)
                    {
                        self.state.char_name = Some(name);
                        return Some(vec![self.action()]);
                    }
                    if message.package.eq_ignore_ascii_case(CHAR_VITALS)
                        && let Some(update) = parse_char_vitals(message.json)
                    {
                        self.state.vitals.get_or_insert_default().merge(update);
                        return Some(vec![self.action()]);
                    }
                    if message.package.eq_ignore_ascii_case(CHAR_STATUS_VARS)
                        && let Some(update) = parse_char_status_vars(message.json)
                    {
                        self.state
                            .status_vars
                            .get_or_insert_default()
                            .extend(update);
                        return Some(Vec::new());
                    }
                }
                GmcpParser::Room => {
                    if message.package.eq_ignore_ascii_case(ROOM_INFO)
                        && let Some(room) = parse_room_info(message.json)
                    {
                        self.state.room_info = Some(room);
                        return Some(vec![self.action()]);
                    }
                }
                GmcpParser::RoomChars => {
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_SET)
                        && let Some(chars) = parse_room_chars_set(message.json)
                    {
                        self.state.room_chars.replace(chars);
                        return Some(vec![self.action()]);
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_ADD)
                        && let Some((id, character)) = parse_room_char_update(message.json)
                    {
                        self.state.room_chars.insert(id, character);
                        return Some(vec![self.action()]);
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_UPDATE)
                        && let Some((id, update)) = parse_room_char_update(message.json)
                    {
                        self.state.room_chars.update(id, update);
                        return Some(vec![self.action()]);
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_REMOVE)
                        && let Some(id) = parse_room_char_id(message.json)
                    {
                        self.state.room_chars.remove(id);
                        return Some(vec![self.action()]);
                    }
                }
                GmcpParser::CommChannel => {
                    if message.package.eq_ignore_ascii_case(COMM_CHANNEL_LIST)
                        && let Some(channels) = parse_comm_channel_list(message.json)
                    {
                        self.state.comm_channels = channels;
                        let mut actions = Vec::new();
                        for channel in &self.state.comm_channels {
                            if self.state.comm_enabled.insert(channel.name.clone()) {
                                actions.push(ShellAction::SendGmcp(comm_channel_enable(
                                    &channel.name,
                                )));
                            }
                        }
                        return Some(actions);
                    }
                    if message.package.eq_ignore_ascii_case(COMM_CHANNEL_TEXT)
                        && let Some(text) = parse_comm_text(message.json)
                    {
                        return Some(vec![ShellAction::CommText(text)]);
                    }
                }
                GmcpParser::Group => {
                    if message.package.eq_ignore_ascii_case(GROUP_SET)
                        && let Some(group) = parse_group_set(message.json)
                    {
                        self.state.group.replace(group);
                        return Some(self.group_actions());
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_ADD)
                        && let Some((id, character)) = parse_group_update(message.json)
                    {
                        self.state.group.insert(id, character);
                        return Some(self.group_actions());
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_UPDATE)
                        && let Some((id, update)) = parse_group_update(message.json)
                    {
                        self.state.group.update(id, update);
                        return Some(self.group_actions());
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_REMOVE)
                        && let Some(id) = parse_group_id(message.json)
                    {
                        self.state.group.remove(id);
                        return Some(self.group_actions());
                    }
                }
                GmcpParser::Core if message.package.eq_ignore_ascii_case(gmcp::core::GOODBYE) => {
                    let reason = gmcp::core::goodbye_reason(message.json)
                        .unwrap_or_else(|| message.json.trim_matches('"').to_owned());
                    let mut actions = Vec::new();
                    if !reason.is_empty() {
                        actions.push(ShellAction::Print(reason));
                    }
                    actions.push(ShellAction::Status(StatusEvent::ServerClosing));
                    return Some(actions);
                }
                _ => {}
            }
            return Some(vec![ShellAction::Status(StatusEvent::Gmcp(
                message.package.to_owned(),
            ))]);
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

    pub(super) fn group_actions(&mut self) -> Vec<ShellAction> {
        let conditions = Conditions::from_group(&self.state.group);
        if conditions == self.state.conditions {
            return Vec::new();
        }
        self.state.conditions = conditions;
        vec![self.action()]
    }
}
