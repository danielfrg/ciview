//! Tool arguments checked against their input schema, with the first problem worded the way the
//! Go MCP SDK's JSON Schema validator words it.

use serde_json::Value;

pub fn validate(schema: &Value, arguments: &Value) -> Result<(), String> {
    let Value::Object(arguments) = arguments else {
        let raw = crate::go::quote(&arguments.to_string());
        return Err(format!(
            "unmarshaling arguments: json: cannot unmarshal {raw} into Go value of type map[string]interface {{}}"
        ));
    };
    let properties = schema["properties"].as_object().cloned().unwrap_or_default();
    let mut names: Vec<&String> = properties.keys().collect();
    names.sort();
    for name in names {
        let Some(value) = arguments.get(name) else { continue };
        let wanted: Vec<&str> = match &properties[name]["type"] {
            Value::String(kind) => vec![kind.as_str()],
            Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
            _ => continue,
        };
        let actual = kind(value);
        if !wanted
            .iter()
            .any(|want| *want == actual || (*want == "number" && actual == "integer"))
        {
            let want = if wanted.len() == 1 {
                format!("want {:?}", wanted[0])
            } else {
                format!("want one of {:?}", wanted.join(", "))
            };
            return Err(format!(
                "validating root: validating /properties/{name}: type: {} has type {actual:?}, {want}",
                crate::go::value(value)
            ));
        }
    }
    let unexpected: Vec<String> = arguments
        .keys()
        .filter(|key| !properties.contains_key(*key))
        .map(|key| format!("{key:?}"))
        .collect();
    if !unexpected.is_empty() {
        return Err(format!(
            "validating root: unexpected additional properties [{}]",
            unexpected.join(" ")
        ));
    }
    let missing: Vec<String> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !arguments.contains_key(*name))
        .map(|name| format!("{name:?}"))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "validating root: required: missing properties: [{}]",
            missing.join(" ")
        ));
    }

    Ok(())
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
