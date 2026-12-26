use std::collections::{BTreeSet, HashMap};

use halbarad_telnet::gmcp as gmcp_protocol;
use mlua::Value;
use serde_json::Value as JsonValue;

use super::json::json_to_lua;
use super::{GmcpSnapshot, HostState, ScriptCallback, ScriptHost};
use crate::ScriptAction;

pub(super) const GMCP_JSON_MAX_BYTES: usize = 1024 * 1024;
const GMCP_RESERVED_KEYS: &[&str] = &[
    "receive",
    "on_ready",
    "is_ready",
    "get_raw",
    "register",
    "unregister",
];

impl ScriptHost {
    /// Replace the host-owned GMCP baseline modules (full module specs).
    pub(crate) fn set_gmcp_baseline(&mut self, specs: &[String]) {
        let mut state = self.state.borrow_mut();
        state.gmcp_baseline_specs = specs.to_vec();
        state.gmcp_supports_dirty = true;
        drop(state);
        self.flush_gmcp_supports();
    }

    pub(crate) fn gmcp_baseline_specs(&self) -> Vec<String> {
        self.state.borrow().gmcp_baseline_specs.clone()
    }

    /// Effective desired GMCP modules from the baseline and all script owners.
    #[cfg(test)]
    pub(crate) fn effective_gmcp_modules(&self) -> Vec<String> {
        let state = self.state.borrow();
        desired_gmcp_set(&state).into_iter().collect()
    }

    /// Effective desired GMCP module specs, preserving baseline versions.
    pub(crate) fn effective_gmcp_specs(&self) -> Vec<String> {
        effective_gmcp_specs_from_state(&self.state.borrow())
    }

    pub(crate) fn gmcp_snapshot(&self) -> GmcpSnapshot {
        let state = self.state.borrow();
        GmcpSnapshot {
            ready: state.gmcp_ready,
            raw: state.gmcp_raw.clone(),
        }
    }

    pub(crate) fn seed_gmcp_cache(&mut self, raw: &HashMap<String, String>) {
        for (module, payload) in raw {
            if is_reserved_gmcp_module(module) {
                continue;
            }
            let json = serde_json::from_str::<JsonValue>(payload).ok();
            let value = self.decode_gmcp(module, payload, json.as_ref());
            if let Some(value) = value
                && let Err(error) = self.set_gmcp_value(module, value)
            {
                tracing::error!(module = %module, %error, "restore gmcp object");
            }
            self.state
                .borrow_mut()
                .gmcp_raw
                .insert(module.clone(), payload.clone());
        }
    }

    pub(super) fn flush_gmcp_supports(&self) {
        let mut state = self.state.borrow_mut();
        if !state.gmcp_ready || !state.gmcp_supports_dirty {
            return;
        }
        let specs = effective_gmcp_specs_from_state(&state);
        if state.gmcp_advertised_specs.as_deref() != Some(specs.as_slice()) {
            state.push_action(ScriptAction::SendGmcp(gmcp_protocol::core::supports_set(
                &specs,
            )));
            state.gmcp_advertised_specs = Some(specs);
        }
        state.gmcp_supports_dirty = false;
    }

    fn transition_gmcp_ready(&mut self, advertised_specs: Option<Vec<String>>) {
        if self.state.borrow().gmcp_ready {
            return;
        }
        self.clear_gmcp();
        {
            let mut state = self.state.borrow_mut();
            let effective_specs = effective_gmcp_specs_from_state(&state);
            state.gmcp_ready = true;
            state.gmcp_supports_dirty = true;
            state.gmcp_advertised_specs = Some(advertised_specs.unwrap_or(effective_specs));
        }
        self.run_gmcp_ready_callbacks();
        self.flush_gmcp_supports();
    }

    pub(super) fn transition_gmcp_unready(&mut self) {
        if !self.state.borrow().gmcp_ready {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.gmcp_ready = false;
            state.gmcp_supports_dirty = false;
            state.gmcp_advertised_specs = None;
        }
        self.clear_gmcp();
    }

    /// Mark a freshly replaced host ready on an already-live connection and
    /// advertise its full effective module list with one Supports.Set.
    pub(crate) fn activate_connected_gmcp(&mut self) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        if !self.state.borrow().gmcp_ready {
            {
                let mut state = self.state.borrow_mut();
                state.gmcp_ready = true;
                state.gmcp_supports_dirty = true;
                state.gmcp_advertised_specs = None;
            }
            self.run_gmcp_ready_callbacks();
            self.flush_gmcp_supports();
        }
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub(crate) fn on_gmcp_ready(&mut self, advertised_specs: Vec<String>) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        self.transition_gmcp_ready(Some(advertised_specs));
        self.flush_gmcp_supports();
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub(super) fn on_gmcp(&mut self, module: &str, payload: &str, json: Option<&JsonValue>) {
        if !self.state.borrow().gmcp_ready {
            tracing::trace!(module = %module, "ignoring GMCP payload while not ready");
            return;
        }
        if is_reserved_gmcp_module(module) {
            tracing::warn!(module = %module, "ignoring reserved GMCP module name");
            return;
        }
        let value = self.decode_gmcp(module, payload, json);
        self.state
            .borrow_mut()
            .gmcp_raw
            .insert(module.to_owned(), payload.to_owned());

        if let Some(value) = &value {
            if let Err(error) = self.set_gmcp_value(module, value.clone()) {
                tracing::error!(module = %module, %error, "set gmcp object");
            }
        } else if payload.is_empty()
            && let Err(error) = self.set_gmcp_value(module, Value::Nil)
        {
            tracing::error!(module = %module, %error, "clear empty gmcp object");
        }

        self.run_gmcp_callbacks(module, value, payload);
        let _ = self.run_triggers(module, false);
    }

    fn decode_gmcp(&self, module: &str, payload: &str, json: Option<&JsonValue>) -> Option<Value> {
        if payload.is_empty() {
            return None;
        }
        if payload.len() > GMCP_JSON_MAX_BYTES {
            tracing::warn!(
                module = %module,
                bytes = payload.len(),
                limit = GMCP_JSON_MAX_BYTES,
                "gmcp json too large"
            );
            return None;
        }
        let parsed = json?;
        match json_to_lua(&self.lua, parsed, 0) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(module = %module, %error, "gmcp json conversion failed");
                None
            }
        }
    }

    fn set_gmcp_value(&self, module: &str, value: Value) -> mlua::Result<()> {
        if is_reserved_gmcp_module(module) {
            return Err(mlua::Error::RuntimeError(format!(
                "GMCP module {module} uses a reserved key"
            )));
        }
        let mut table = self.gmcp.clone();
        let mut parts = module.split('.').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                table.raw_set(part, value)?;
                return Ok(());
            }
            let next = match table.raw_get::<Value>(part)? {
                Value::Table(next) => next,
                _ => {
                    let next = self.lua.create_table()?;
                    table.raw_set(part, &next)?;
                    next
                }
            };
            table = next;
        }
        Ok(())
    }

    fn run_gmcp_callbacks(&self, module: &str, value: Option<Value>, raw: &str) {
        let callbacks = {
            let state = self.state.borrow();
            state
                .gmcp_callbacks
                .iter()
                .filter(|callback| callback.module == module)
                .cloned()
                .collect::<Vec<_>>()
        };
        let context = self.callback_context();
        for callback in callbacks {
            let data = value.clone().unwrap_or(Value::Nil);
            callback
                .callback
                .call_with_timeout(&context, (data, raw.to_owned()), "gmcp callback");
        }
    }

    fn run_gmcp_phase_callbacks(&self, callbacks: Vec<ScriptCallback>, phase: &str) {
        let context = self.callback_context();
        let label = format!("gmcp {phase} callback");
        for callback in callbacks {
            callback.call_with_timeout(&context, (), &label);
        }
    }

    fn run_gmcp_ready_callbacks(&self) {
        let callbacks = self.state.borrow().gmcp_ready_callbacks.clone();
        self.run_gmcp_phase_callbacks(callbacks, "ready");
    }

    fn clear_gmcp(&self) {
        let keys = self
            .gmcp
            .pairs::<String, Value>()
            .filter_map(|entry| entry.ok())
            .map(|(key, _)| key)
            .filter(|key| !GMCP_RESERVED_KEYS.contains(&key.as_str()))
            .collect::<Vec<_>>();
        for key in keys {
            if let Err(error) = self.gmcp.raw_set(key, Value::Nil) {
                tracing::error!(%error, "clear gmcp object");
            }
        }
        self.state.borrow_mut().gmcp_raw.clear();
    }
}

fn is_reserved_gmcp_module(module: &str) -> bool {
    module
        .split('.')
        .next()
        .is_some_and(|key| GMCP_RESERVED_KEYS.contains(&key))
}

pub(crate) fn default_gmcp_baseline_specs() -> Vec<String> {
    gmcp_protocol::DEFAULT_MODULES
        .iter()
        .map(|module| format!("{} {}", module.name, module.version))
        .collect()
}

fn gmcp_spec_name(spec: &str) -> String {
    spec.split_once(' ')
        .map_or(spec, |(name, _)| name)
        .to_owned()
}

fn effective_gmcp_specs_from_state(state: &HostState) -> Vec<String> {
    let mut specs = state.gmcp_baseline_specs.clone();
    let mut known = specs
        .iter()
        .map(|spec| gmcp_spec_name(spec))
        .collect::<BTreeSet<_>>();
    for module in desired_gmcp_set(state) {
        if known.insert(module.clone()) {
            specs.push(format!("{module} 1"));
        }
    }
    specs
}

fn desired_gmcp_set(state: &HostState) -> BTreeSet<String> {
    let mut desired = state
        .gmcp_baseline_specs
        .iter()
        .map(|spec| gmcp_spec_name(spec))
        .collect::<BTreeSet<_>>();
    for modules in state.gmcp_desired.values() {
        desired.extend(modules.iter().cloned());
    }
    desired
}

pub(super) fn validate_gmcp_module(module: &str) -> mlua::Result<()> {
    if module.trim().is_empty() || module.chars().any(char::is_whitespace) {
        return Err(mlua::Error::RuntimeError(
            "invalid GMCP module name".to_owned(),
        ));
    }
    if is_reserved_gmcp_module(module) {
        return Err(mlua::Error::RuntimeError(format!(
            "GMCP module {module} uses a reserved key"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use halbarad_telnet::gmcp as gmcp_protocol;

    use super::GMCP_JSON_MAX_BYTES;
    use crate::host::ScriptHost;
    use crate::{ScriptAction, ScriptEvent};

    fn on_line(host: &mut ScriptHost, text: &str) -> Vec<ScriptAction> {
        host.on_line(text, false).0
    }

    fn on_gmcp_ready(host: &mut ScriptHost) -> Vec<ScriptAction> {
        let specs = host.effective_gmcp_specs();
        host.on_gmcp_ready(specs)
    }

    fn gmcp(module: &str, payload: &str) -> ScriptEvent {
        let json = (!payload.is_empty())
            .then(|| gmcp_protocol::parse_json(module, payload))
            .flatten();
        ScriptEvent::Gmcp {
            module: module.to_owned(),
            payload: payload.to_owned(),
            json,
        }
    }

    #[test]
    fn gmcp_oversize_payload_is_non_fatal() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function(data, raw) print(tostring(data) .. ":" .. #raw) end)"#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);
        let payload = format!("\"{}\"", "x".repeat(GMCP_JSON_MAX_BYTES + 1));

        assert_eq!(
            host.on_event(&gmcp("M", &payload)),
            [ScriptAction::Print(format!("nil:{}", payload.len()))]
        );
    }

    #[test]
    fn gmcp_register_and_unregister_emit_supports_messages() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.on_ready(function()
                    gmcp.register("Group")
                    gmcp.unregister("Room.Chars")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            on_gmcp_ready(&mut host),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn activate_connected_gmcp_emits_one_supports_set_after_ready_callbacks() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.on_ready(function()
                    gmcp.register("Group")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.activate_connected_gmcp(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn activate_connected_gmcp_emits_one_supports_set_after_ready_unregister() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.register("Group")
                gmcp.on_ready(function()
                    gmcp.unregister("Group")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.activate_connected_gmcp(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_ready_reconciles_mismatched_handshake_specs() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert_eq!(
            host.on_gmcp_ready(vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned()
            ]),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_ready_with_matching_handshake_sends_no_correction() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert!(
            host.on_gmcp_ready(vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned(),
                "Group 1".to_owned()
            ])
            .is_empty()
        );
    }

    #[test]
    fn gmcp_register_at_load_is_allowed() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(
            host.load_source("gmcp.luau", r#"gmcp.register("Room")"#)
                .is_ok()
        );
    }

    #[test]
    fn gmcp_on_ready_runs_immediately_when_ready() {
        let mut host = ScriptHost::new(0).unwrap();
        on_gmcp_ready(&mut host);
        host.load_source(
            "gmcp.luau",
            r#"gmcp.on_ready(function() gmcp.register("Group") end)"#,
        )
        .unwrap();

        assert_eq!(
            host.take_actions(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_register_rejects_reserved_api_keys() {
        let mut host = ScriptHost::new(0).unwrap();
        let error = host
            .load_source("register.luau", r#"gmcp.register("receive.Foo")"#)
            .unwrap_err();
        assert!(format!("{error:#}").contains("uses a reserved key"));
        let error = host
            .load_source("unregister.luau", r#"gmcp.unregister("receive")"#)
            .unwrap_err();
        assert!(format!("{error:#}").contains("uses a reserved key"));
    }

    #[test]
    fn reserved_gmcp_modules_do_not_replace_api_functions() {
        let mut host = ScriptHost::new(0).unwrap();
        on_gmcp_ready(&mut host);
        host.on_event(&gmcp("receive", r#"{"value":1}"#));

        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function() print("ok") end)"#,
        )
        .unwrap();
        assert!(host.take_actions().is_empty());
    }

    #[test]
    fn gmcp_object_callbacks_and_raw_are_exposed() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("Char.Vitals", function(data, raw)
                    print(gmcp.Char.Vitals.hp .. ":" .. data.mana .. ":" .. raw .. ":" .. gmcp.get_raw("Char.Vitals"))
                end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        assert_eq!(
            host.on_event(&gmcp("Char.Vitals", r#"{"hp":10,"mana":20}"#)),
            [ScriptAction::Print(
                "10:20:{\"hp\":10,\"mana\":20}:{\"hp\":10,\"mana\":20}".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_nested_arrays_and_null_are_exposed() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("Room.Info", function(data)
                    print(data.name .. ":" .. data.exits.north .. ":" .. data.tags[2] .. ":" .. tostring(data.missing))
                end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        assert_eq!(
            host.on_event(&gmcp(
                "Room.Info",
                r#"{"name":"room","exits":{"north":7},"tags":["a","b"],"missing":null}"#
            )),
            [ScriptAction::Print("room:7:b:nil".to_owned())]
        );
    }

    #[test]
    fn gmcp_invalid_json_preserves_object_and_delivers_raw() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function(data, raw)
                    print(tostring(data and data.value) .. ":" .. tostring(gmcp.M.value) .. ":" .. raw)
                end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        host.on_event(&gmcp("M", r#"{"value":7}"#));
        assert_eq!(
            host.on_event(&gmcp("M", "not json")),
            [ScriptAction::Print("nil:7:not json".to_owned())]
        );
    }

    #[test]
    fn gmcp_empty_payload_clears_the_module() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function(data, raw)
                    print(tostring(data) .. ":" .. tostring(gmcp.M) .. ":" .. raw)
                end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        assert_eq!(
            host.on_event(&gmcp("M", "")),
            [ScriptAction::Print("nil:nil:".to_owned())]
        );
    }

    #[test]
    fn gmcp_ready_is_edge_triggered() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.on_ready(function() print("ready") end)"#,
        )
        .unwrap();

        assert_eq!(
            on_gmcp_ready(&mut host),
            [ScriptAction::Print("ready".to_owned())]
        );
        assert!(on_gmcp_ready(&mut host).is_empty());
    }

    #[test]
    fn gmcp_payload_is_ignored_while_not_ready() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function() print("received") end)
                trigger_literal("raw", function() print(tostring(gmcp.get_raw("M"))) end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&gmcp("M", r#"{"value":1}"#)).is_empty());
        assert_eq!(
            on_line(&mut host, "raw"),
            [ScriptAction::Print("nil".to_owned())]
        );
    }

    #[test]
    fn gmcp_is_ready_tracks_transitions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "ready.luau",
            r#"
                trigger_literal("check", function()
                    print(tostring(gmcp.is_ready()))
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            on_line(&mut host, "check"),
            [ScriptAction::Print("false".to_owned())]
        );
        on_gmcp_ready(&mut host);
        assert_eq!(
            on_line(&mut host, "check"),
            [ScriptAction::Print("true".to_owned())]
        );
        host.on_event(&ScriptEvent::GmcpDisabled);
        assert_eq!(
            on_line(&mut host, "check"),
            [ScriptAction::Print("false".to_owned())]
        );
    }

    #[test]
    fn gmcp_register_before_ready_is_declarative() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert!(host.effective_gmcp_modules().contains(&"Group".to_owned()));
        assert!(on_gmcp_ready(&mut host).is_empty());
        assert_eq!(
            host.effective_gmcp_modules(),
            vec![
                "Char".to_owned(),
                "Core".to_owned(),
                "Group".to_owned(),
                "Room".to_owned()
            ]
        );
    }

    #[test]
    fn gmcp_runtime_registration_emits_full_supports_once() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                trigger_literal("flap", function()
                    gmcp.register("Group")
                    gmcp.unregister("Group")
                end)
                trigger_literal("add", function()
                    gmcp.register("Group")
                end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        assert!(on_line(&mut host, "flap").is_empty());
        assert_eq!(
            on_line(&mut host, "add"),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_depth_limit_is_non_fatal() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function(data, raw) print(tostring(data) .. ":" .. #raw) end)"#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);
        let payload = format!("{}1{}", "[".repeat(66), "]".repeat(66));

        assert_eq!(
            host.on_event(&gmcp("M", &payload)),
            [ScriptAction::Print("nil:133".to_owned())]
        );
    }

    #[test]
    fn gmcp_callback_error_does_not_stop_later_callbacks() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function() error("boom") end)
                gmcp.receive("M", function() print("after") end)
            "#,
        )
        .unwrap();
        on_gmcp_ready(&mut host);

        let actions = host.on_event(&gmcp("M", "{}"));
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("gmcp callback failed: gmcp.luau:")
        ));
        assert_eq!(actions[1], ScriptAction::Print("after".to_owned()));
    }
}
