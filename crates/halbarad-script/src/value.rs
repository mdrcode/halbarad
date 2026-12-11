use std::collections::BTreeMap;

/// Conversion boundary for values crossing the Lua boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptValue {
    Nil,
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
    Array(Vec<ScriptValue>),
    Table(BTreeMap<String, ScriptValue>),
}

impl From<mlua::Value> for ScriptValue {
    fn from(value: mlua::Value) -> Self {
        match value {
            mlua::Value::Nil => Self::Nil,
            mlua::Value::Boolean(value) => Self::Bool(value),
            mlua::Value::Integer(value) => Self::Integer(value),
            mlua::Value::Number(value) => Self::Number(value),
            mlua::Value::String(value) => Self::String(
                value
                    .to_str()
                    .map(|text| text.to_string())
                    .unwrap_or_default(),
            ),
            mlua::Value::Table(table) => {
                let mut map = BTreeMap::new();
                for pair in table.pairs::<mlua::Value, mlua::Value>() {
                    let Ok((key, value)) = pair else {
                        continue;
                    };
                    let key = match key {
                        mlua::Value::String(value) => value
                            .to_str()
                            .map(|text| text.to_string())
                            .unwrap_or_default(),
                        mlua::Value::Integer(value) => value.to_string(),
                        mlua::Value::Number(value) => value.to_string(),
                        _ => continue,
                    };
                    map.insert(key, ScriptValue::from(value));
                }
                Self::Table(map)
            }
            _ => Self::Nil,
        }
    }
}
