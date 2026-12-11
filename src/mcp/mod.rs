//! The MCP endpoint: JSON-RPC messages over HTTP POST, one answer per request, no sessions. It
//! answers the way the Go app's MCP SDK did, byte for byte where a client could tell, so agents
//! see the same protocol, tools and errors.

mod schema;
pub mod tools;

use serde_json::{Value, json};

use crate::dashboard::Dashboard;
use crate::go;

/// Newest first. A client that asks for one of these gets it; any other gets the newest.
pub const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INVALID_PARAMS: i64 = -32602;
const METHOD_NOT_FOUND: i64 = -32601;

/// Messages a client sends without expecting an answer.
const NOTIFICATIONS: [&str; 4] = [
    "notifications/initialized",
    "notifications/cancelled",
    "notifications/progress",
    "notifications/roots/list_changed",
];

/// The requests the SDK knew, with the name of the Go type their parameters were read into
/// and whether they must have parameters.
const REQUESTS: [(&str, &str, bool); 14] = [
    ("initialize", "initializeParamsV2", true),
    ("ping", "PingParams", false),
    ("logging/setLevel", "SetLoggingLevelParams", true),
    ("tools/list", "ListToolsParams", false),
    ("tools/call", "CallToolParamsRaw", true),
    ("resources/list", "ListResourcesParams", false),
    ("resources/templates/list", "ListResourceTemplatesParams", false),
    ("resources/read", "ReadResourceParams", true),
    ("resources/subscribe", "SubscribeParams", true),
    ("resources/unsubscribe", "UnsubscribeParams", true),
    ("prompts/list", "ListPromptsParams", false),
    ("prompts/get", "GetPromptParams", true),
    ("completion/complete", "CompleteParams", true),
    ("server/discover", "DiscoverParams", false),
];

/// What one POST is answered with.
pub enum Answer {
    /// A JSON-RPC answer, or a list of them for a batch, already written as JSON.
    Json(String),
    /// Only notifications: nothing to answer.
    Accepted,
    /// A message the endpoint does not handle, with the SDK's plain-text reason.
    BadRequest(String),
}

/// Answers a POST body: one JSON-RPC message, or a batch of them.
pub fn handle(dashboard: &Dashboard, body: &[u8]) -> Answer {
    if body.is_empty() {
        return Answer::BadRequest("POST requires a non-empty body".to_owned());
    }
    let message: Value = match serde_json::from_slice(body) {
        Ok(message) => message,
        Err(error) => return Answer::BadRequest(format!("{UNREADABLE}{error}")),
    };
    let messages = match message {
        Value::Null => return Answer::BadRequest("malformed payload: empty batch".to_owned()),
        Value::Array(messages) if messages.is_empty() => {
            return Answer::BadRequest("malformed payload: empty batch".to_owned());
        }
        Value::Array(messages) => messages,
        message => {
            return match answer(dashboard, &message) {
                Ok(Some(answer)) => Answer::Json(answer),
                Ok(None) => Answer::Accepted,
                Err(reason) => Answer::BadRequest(reason),
            };
        }
    };
    let mut answers = Vec::new();
    for message in &messages {
        match answer(dashboard, message) {
            Ok(Some(answer)) => answers.push(answer),
            Ok(None) => {}
            Err(reason) => return Answer::BadRequest(reason),
        }
    }
    if answers.is_empty() {
        Answer::Accepted
    } else {
        Answer::Json(format!("[{}]", answers.join(",")))
    }
}

const UNREADABLE: &str = "malformed payload: unmarshaling jsonrpc message: ";

/// Go's complaint about a JSON value of the wrong kind.
fn mismatch(value: &Value, wanted: &str) -> String {
    format!(
        "json: cannot unmarshal {} into Go {wanted}",
        go::quote(&value.to_string())
    )
}

/// A request's id as the SDK echoed it: text as it is, a number as a whole number.
#[allow(clippy::cast_possible_truncation)]
fn request_id(id: &Value) -> Result<String, String> {
    let invalid = |kind: &str| Err(format!("malformed payload: parse error: invalid ID type {kind}"));
    match id {
        Value::String(_) => Ok(go::json(id)),
        Value::Number(number) => Ok(number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64))
            .unwrap_or_default()
            .to_string()),
        Value::Bool(_) => invalid("bool"),
        Value::Array(_) => invalid("[]interface {}"),
        _ => invalid("map[string]interface {}"),
    }
}

/// The answer to one message, `None` when it needs none, or why it cannot be handled.
fn answer(dashboard: &Dashboard, message: &Value) -> Result<Option<String>, String> {
    let empty = serde_json::Map::new();
    let fields = match message {
        Value::Object(fields) => fields,
        Value::Null => &empty,
        other => {
            return Err(format!(
                "{UNREADABLE}{}",
                mismatch(other, "value of type jsonrpc2.wireDecode")
            ));
        }
    };
    let version = match fields.get("jsonrpc") {
        None | Some(Value::Null) => "",
        Some(Value::String(version)) => version,
        Some(other) => {
            let field = "struct field jsonrpc2.wireDecode.jsonrpc of type string";
            return Err(format!("{UNREADABLE}{}", mismatch(other, field)));
        }
    };
    if version != "2.0" {
        return Err(format!(
            "malformed payload: invalid message version tag {}; expected \"2.0\"",
            go::quote(version)
        ));
    }
    let id = fields
        .get("id")
        .filter(|id| !id.is_null())
        .map(request_id)
        .transpose()?;
    let method = match fields.get("method") {
        // A response to something the server never asked: nothing to do with it.
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(method)) => method.as_str(),
        Some(other) => return Err(format!("{UNREADABLE}{}", mismatch(other, "value of type string"))),
    };
    let notification = NOTIFICATIONS.contains(&method);
    let request = REQUESTS.iter().find(|(name, ..)| *name == method);
    let Some(id) = id else {
        return match request {
            _ if notification => Ok(None),
            Some(_) => Err(format!("invalid request: missing id for {}", go::quote(method))),
            None => Err(unsupported(method)),
        };
    };
    if notification {
        return Err(format!("invalid request: unexpected id for {}", go::quote(method)));
    }
    let Some((_, kind, needs_params)) = request else {
        return Err(unsupported(method));
    };
    let params = fields.get("params").filter(|params| !params.is_null());
    if *needs_params && params.is_none() {
        return Err("invalid request: missing required \"params\"".to_owned());
    }
    let nothing = Value::Object(serde_json::Map::new());
    let params = params.unwrap_or(&nothing);
    // What the SDK said of parameters it could not read into its own type.
    let unreadable = |problem: &str| {
        let raw = go::quote(&params.to_string());
        if method == "initialize" {
            error(
                &id,
                0,
                &format!("handling 'initialize': unmarshaling {raw} into a *mcp.{kind}: {problem}"),
            )
        } else {
            let reason =
                format!("handling '{method}': invalid params: unmarshaling {raw} into a *mcp.{kind}: {problem}");
            error(&id, INVALID_PARAMS, &reason)
        }
    };
    if !params.is_object() {
        return Ok(Some(unreadable(&mismatch(
            params,
            &format!("value of type mcp.{kind}"),
        ))));
    }
    // A field that must be text: the SDK quoted what followed it in the message.
    let text = |name: &str| match params.get(name) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(text)) => Ok(text.as_str()),
        Some(_) => {
            let raw = params.to_string();
            let rest = raw
                .find(&format!("\"{name}\":"))
                .map_or("", |at| &raw[at + name.len() + 3..]);
            Err(unreadable(&format!(
                "json: cannot unmarshal {} into Go struct field mcp.{kind}.{name} of type string",
                go::quote(rest)
            )))
        }
    };
    let field = |name: &str| text(name).map(str::to_owned);

    Ok(Some(match method {
        "initialize" => match field("protocolVersion") {
            Ok(asked) => result(&id, &go::json(&initialize(&asked))),
            Err(refusal) => refusal,
        },
        "ping" | "logging/setLevel" => result(&id, "{}"),
        "tools/list" => match field("cursor") {
            Ok(cursor) if cursor.is_empty() => result(&id, &list("tools", tools::definitions())),
            Ok(_) => error(&id, INVALID_PARAMS, "invalid params"),
            Err(refusal) => refusal,
        },
        "resources/list" => result(&id, &list("resources", "[]")),
        "resources/templates/list" => result(&id, &list("resourceTemplates", "[]")),
        "prompts/list" => result(&id, &list("prompts", "[]")),
        "tools/call" => match field("name") {
            Ok(name) => call(dashboard, &id, &name, params),
            Err(refusal) => refusal,
        },
        // There are no resources or prompts to find.
        "resources/read" => match field("uri") {
            Ok(uri) => format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":{INVALID_PARAMS},\"message\":\"Resource not found\",\"data\":{{\"uri\":{}}}}}}}",
                go::json(&uri)
            ),
            Err(refusal) => refusal,
        },
        "prompts/get" => match field("name") {
            Ok(name) => error(&id, INVALID_PARAMS, &format!("unknown prompt {}", go::quote(&name))),
            Err(refusal) => refusal,
        },
        "completion/complete" if params.get("ref").is_none_or(Value::is_null) => {
            error(&id, INVALID_PARAMS, "invalid params: missing required 'ref' field")
        }
        _ => error(
            &id,
            METHOD_NOT_FOUND,
            &format!("method not found: {}", go::quote(method)),
        ),
    }))
}

fn unsupported(method: &str) -> String {
    format!("JSON RPC not handled: {} unsupported", go::quote(method))
}

fn list(name: &str, items: &str) -> String {
    format!("{{\"ttlMs\":0,\"cacheScope\":\"public\",\"{name}\":{items}}}")
}

fn initialize(asked: &str) -> Value {
    let version = PROTOCOL_VERSIONS
        .into_iter()
        .find(|version| *version == asked)
        .unwrap_or(PROTOCOL_VERSIONS[0]);

    go::sorted(json!({
        "protocolVersion": version,
        "capabilities": { "logging": {}, "tools": { "listChanged": true } },
        "serverInfo": { "name": "ciview", "version": "0.1.0" },
    }))
}

fn call(dashboard: &Dashboard, id: &str, name: &str, params: &Value) -> String {
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(arguments) => arguments.clone(),
    };
    let Some(schema) = tools::input_schema(name) else {
        return error(id, INVALID_PARAMS, &format!("unknown tool {}", go::quote(name)));
    };
    if let Err(problem) = schema::validate(&schema, &arguments) {
        return result(id, &failed(&format!("validating \"arguments\": {problem}")));
    }

    match tools::call(dashboard, name, &arguments) {
        Ok(output) => {
            let output = go::json(&output);
            result(
                id,
                &format!(
                    "{{\"content\":[{{\"type\":\"text\",\"text\":{}}}],\"structuredContent\":{output}}}",
                    go::json(&output)
                ),
            )
        }
        Err(message) => result(id, &failed(&message)),
    }
}

/// A tool error the agent reads and can act on.
fn failed(message: &str) -> String {
    format!(
        "{{\"content\":[{{\"type\":\"text\",\"text\":{}}}],\"isError\":true}}",
        go::json(&message)
    )
}

fn result(id: &str, result: &str) -> String {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{result}}}")
}

fn error(id: &str, code: i64, message: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":{code},\"message\":{}}}}}",
        go::json(&message)
    )
}
