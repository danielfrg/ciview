//! Error responses keep the Go app's shapes: plain text for unknown paths and methods, and the
//! MCP SDK's text for `/mcp`.

use laravel::prelude::*;

use crate::http::handlers::mcp::MAX_BODY;
use crate::http::{not_served, text};

pub fn respond(response: Response, error: &laravel::Error, request: &Request) -> Response {
    let status = response.status();

    if request.path() == "/mcp" {
        let message = error.to_string();
        let answer = match (status, message.strip_prefix("Invalid JSON body: ")) {
            (StatusCode::BAD_REQUEST, Some(reason)) => text(
                status,
                &format!("malformed payload: unmarshaling jsonrpc message: {reason}"),
            ),
            (StatusCode::PAYLOAD_TOO_LARGE, _) => text(status, &format!("request body exceeds {MAX_BODY} bytes")),
            _ => return response,
        };
        return answer.with_header("cache-control", "no-store");
    }
    match status {
        StatusCode::METHOD_NOT_ALLOWED => text(status, "Method not allowed"),
        StatusCode::NOT_FOUND => not_served(request.method()),
        _ => response,
    }
}
