use std::collections::HashSet;

use mlua::{Lua, Table, Value};
use serde_json::Value as JsonValue;

const GMCP_JSON_MAX_DEPTH: usize = 64;
const GLOBALS_JSON_MAX_DEPTH: usize = 64;
const GLOBALS_JSON_MAX_VALUES: usize = 10_000;
const GLOBALS_JSON_MAX_STRING_BYTES: usize = 2 * 1024 * 1024;
const GLOBALS_JSON_TRUNCATED: &str = "<truncated>";

pub(super) struct JsonBudget {
    values_remaining: usize,
    string_bytes_remaining: usize,
    pub(super) truncated: bool,
    pub(super) key_collision: bool,
}

impl JsonBudget {
    pub(super) fn new() -> Self {
        Self {
            values_remaining: GLOBALS_JSON_MAX_VALUES,
            string_bytes_remaining: GLOBALS_JSON_MAX_STRING_BYTES,
            truncated: false,
            key_collision: false,
        }
    }

    fn take_value(&mut self) -> bool {
        if self.values_remaining == 0 {
            self.truncated = true;
            false
        } else {
            self.values_remaining -= 1;
            true
        }
    }

    fn take_string(&mut self, text: &str) -> Option<String> {
        if text.len() > self.string_bytes_remaining {
            self.string_bytes_remaining = 0;
            self.truncated = true;
            None
        } else {
            self.string_bytes_remaining -= text.len();
            Some(text.to_owned())
        }
    }
}

fn truncated_marker() -> JsonValue {
    JsonValue::String(GLOBALS_JSON_TRUNCATED.to_owned())
}

pub(super) fn lua_value_to_json(
    value: &Value,
    visiting: &mut HashSet<usize>,
    budget: &mut JsonBudget,
    depth: usize,
) -> JsonValue {
    if !budget.take_value() {
        return truncated_marker();
    }
    match value {
        Value::Nil => JsonValue::Null,
        Value::Boolean(value) => JsonValue::Bool(*value),
        Value::Integer(value) => JsonValue::Number((*value).into()),
        Value::Number(value) => serde_json::Number::from_f64(*value)
            .map(JsonValue::Number)
            .unwrap_or_else(|| JsonValue::String(format!("<{value}>"))),
        Value::String(value) => {
            let text = value.to_string_lossy().to_string();
            budget
                .take_string(&text)
                .map_or_else(truncated_marker, JsonValue::String)
        }
        Value::Table(table) => lua_table_to_json(table, visiting, budget, depth),
        Value::Vector(_) => JsonValue::String("<vector>".to_owned()),
        other => JsonValue::String(format!("<{}>", other.type_name())),
    }
}

fn lua_table_to_json(
    table: &Table,
    visiting: &mut HashSet<usize>,
    budget: &mut JsonBudget,
    depth: usize,
) -> JsonValue {
    if depth >= GLOBALS_JSON_MAX_DEPTH {
        return JsonValue::String("<max-depth>".to_owned());
    }
    let pointer = table.to_pointer() as usize;
    if !visiting.insert(pointer) {
        return JsonValue::String("<cycle>".to_owned());
    }

    let max_entries = budget.values_remaining.max(1);
    let mut entries = Vec::new();
    let mut omitted_entries = false;
    for entry in table.pairs::<Value, Value>() {
        if entries.len() >= max_entries {
            omitted_entries = true;
            budget.truncated = true;
            break;
        }
        match entry {
            Ok(entry) => entries.push(entry),
            Err(_) => {
                visiting.remove(&pointer);
                return JsonValue::String("<error>".to_owned());
            }
        }
    }

    let json = if entries.is_empty() {
        JsonValue::Object(serde_json::Map::new())
    } else {
        let mut is_array = true;
        let mut max_index = 0usize;
        for (key, _) in &entries {
            if let Some(index) = lua_table_index(key) {
                max_index = max_index.max(index);
            } else {
                is_array = false;
            }
        }
        if is_array && max_index == entries.len() {
            let mut slots = vec![None; max_index];
            for (key, value) in entries {
                if let Some(index) = lua_table_index(&key) {
                    slots[index - 1] = Some(value);
                }
            }
            let mut values = Vec::new();
            let mut omitted = omitted_entries;
            for value in slots.into_iter().flatten() {
                if budget.values_remaining == 0 {
                    omitted = true;
                    budget.truncated = true;
                    break;
                }
                values.push(lua_value_to_json(&value, visiting, budget, depth + 1));
            }
            if omitted {
                values.push(truncated_marker());
            }
            JsonValue::Array(values)
        } else {
            let mut map = serde_json::Map::new();
            let mut omitted = omitted_entries;
            for (key, value) in entries {
                if budget.values_remaining == 0 {
                    omitted = true;
                    budget.truncated = true;
                    break;
                }
                let key = lua_table_key_to_string(&key, budget);
                if map.contains_key(&key) {
                    budget.key_collision = true;
                }
                map.insert(key, lua_value_to_json(&value, visiting, budget, depth + 1));
            }
            if omitted {
                let key = GLOBALS_JSON_TRUNCATED.to_owned();
                if map.contains_key(&key) {
                    budget.key_collision = true;
                }
                map.insert(key, truncated_marker());
            }
            JsonValue::Object(map)
        }
    };
    visiting.remove(&pointer);
    json
}

fn lua_table_index(key: &Value) -> Option<usize> {
    match key {
        Value::Integer(index) => usize::try_from(*index).ok().filter(|index| *index >= 1),
        Value::Number(number)
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= 1.0
                && *number <= usize::MAX as f64 =>
        {
            Some(*number as usize)
        }
        _ => None,
    }
}

fn lua_table_key_to_string(key: &Value, budget: &mut JsonBudget) -> String {
    match key {
        Value::String(key) => {
            let text = key.to_string_lossy().to_string();
            budget
                .take_string(&text)
                .unwrap_or_else(|| GLOBALS_JSON_TRUNCATED.to_owned())
        }
        Value::Integer(key) => key.to_string(),
        Value::Number(key) => key.to_string(),
        Value::Boolean(key) => key.to_string(),
        other => format!("<{}>", other.type_name()),
    }
}

pub(super) fn json_to_lua(lua: &Lua, value: &JsonValue, depth: usize) -> mlua::Result<Value> {
    if depth > GMCP_JSON_MAX_DEPTH {
        return Err(mlua::Error::RuntimeError(
            "gmcp json exceeds depth limit".to_owned(),
        ));
    }
    match value {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(value) => Ok(Value::Boolean(*value)),
        JsonValue::Number(number) => Ok(number.as_f64().map_or(Value::Nil, Value::Number)),
        JsonValue::String(value) => Ok(Value::String(lua.create_string(value)?)),
        JsonValue::Array(values) => {
            let table = lua.create_table()?;
            for (index, value) in values.iter().enumerate() {
                table.raw_set(index + 1, json_to_lua(lua, value, depth + 1)?)?;
            }
            Ok(Value::Table(table))
        }
        JsonValue::Object(values) => {
            let table = lua.create_table()?;
            for (key, value) in values {
                table.raw_set(key.as_str(), json_to_lua(lua, value, depth + 1)?)?;
            }
            Ok(Value::Table(table))
        }
    }
}
