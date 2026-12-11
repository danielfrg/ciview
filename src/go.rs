//! Text the way Go writes it, for the messages agents were given before.

use serde::Serialize;
use serde_json::Value;

/// Go's `strconv.Quote`.
pub fn quote(text: &str) -> String {
    let mut out = String::from('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{b}' => out.push_str("\\v"),
            character if character == ' ' || !(character.is_control() || character.is_whitespace()) => {
                out.push(character);
            }
            character if (character as u32) < 0x80 => out.push_str(&format!("\\x{:02x}", character as u32)),
            character if (character as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", character as u32)),
            character => out.push_str(&format!("\\U{:08x}", character as u32)),
        }
    }
    out.push('"');

    out
}

/// JSON with Go's escaping of `<`, `>`, `&`, U+2028 and U+2029, which only appear inside strings.
pub fn json(value: &impl Serialize) -> String {
    let json = serde_json::to_string(value).unwrap_or_default();
    let mut out = String::with_capacity(json.len());
    for character in json.chars() {
        match character {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            character => out.push(character),
        }
    }

    out
}

/// A JSON value the way Go's `%v` prints it once decoded.
pub fn value(value: &Value) -> String {
    match value {
        Value::Null => "<invalid reflect.Value>".into(),
        Value::String(text) => text.clone(),
        Value::Array(items) => format!("[{}]", items.iter().map(self::value).collect::<Vec<_>>().join(" ")),
        Value::Object(object) => {
            let mut entries: Vec<String> = object
                .iter()
                .map(|(key, item)| format!("{key}:{}", self::value(item)))
                .collect();
            entries.sort();
            format!("map[{}]", entries.join(" "))
        }
        other => other.to_string(),
    }
}

/// A JSON value with every object's keys in order, as Go writes a map.
pub fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(key, value)| (key, sorted(value))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}
