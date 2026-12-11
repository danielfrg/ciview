use laravel::prelude::*;

use crate::dashboard::Dashboard;
use crate::http::middleware::is_json;
use crate::http::text;
use crate::mcp::{self, Answer, PROTOCOL_VERSIONS};

/// The most an MCP request may send.
pub const MAX_BODY: usize = 1 << 20;

/// One JSON-RPC message (or a batch) in, its answer out.
pub async fn store(dashboard: Inject<Dashboard>, request: Request) -> Response {
    let accept = request.header("accept").unwrap_or_default();
    let accepts = |media: &str, family: &str| [media, family, "*/*"].iter().any(|kind| accept.contains(kind));
    if !(accepts("application/json", "application/*") && accepts("text/event-stream", "text/*")) {
        return text(
            StatusCode::BAD_REQUEST,
            "Accept must contain both 'application/json' and 'text/event-stream'",
        );
    }
    if !is_json(request.header("content-type")) {
        return text(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type must be 'application/json'",
        );
    }
    if let Some(version) = request.header("mcp-protocol-version")
        && !PROTOCOL_VERSIONS.contains(&version)
    {
        return text(
            StatusCode::BAD_REQUEST,
            &format!(
                "Bad Request: Unsupported protocol version (supported versions: {})",
                PROTOCOL_VERSIONS.join(",")
            ),
        );
    }
    let body = request.content().map(|bytes| bytes.as_ref()).unwrap_or_default();
    if body.len() > MAX_BODY {
        return text(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("request body exceeds {MAX_BODY} bytes"),
        );
    }

    match mcp::handle(&dashboard, body) {
        Answer::Json(answer) => answer.with_headers([
            ("content-type", "application/json"),
            ("cache-control", "no-cache, no-transform"),
        ]),
        Answer::Accepted => StatusCode::ACCEPTED.into_response(),
        Answer::BadRequest(reason) => text(StatusCode::BAD_REQUEST, &reason),
    }
}
