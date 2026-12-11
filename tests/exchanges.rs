//! Every request the Go app was recorded answering, sent to this app over the same overview:
//! the JSON API, the probes, unknown paths and methods, the host and origin rules of MCP, and
//! every MCP message and tool call. Go: `internal/httpapi` and `internal/mcp`.

mod common;

use common::{dashboard, fixture, unavailable};
use laravel::http::Method;
use laravel::testing::prelude::*;
use serde_json::Value;

/// Routes the Go app generated documentation at; this app has none.
const GONE: [&str; 4] = [
    "/api/docs",
    "/api/openapi.json",
    "/api/openapi.yaml",
    "/api/schemas/Overview.json",
];

/// A `Host` the test client cannot send as it is written; the policy tests cover its rule.
const UNSENDABLE: [&str; 1] = ["ci.example.net/x"];

/// The headers a client could depend on.
const HEADERS: [&str; 4] = ["content-type", "cache-control", "allow", "x-content-type-options"];

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}

/// The dashboard's views.
const PAGES: [&str; 3] = ["/", "/workflows", "/runners"];

/// The Go app served its built frontend as files: the page, its assets, and a redirect for a
/// path that needed cleaning. Here the page is rendered and the assets are the framework's.
fn served_as_a_file(exchange: &Value) -> bool {
    let path = exchange["path"].as_str().unwrap();
    if PAGES.contains(&path) && matches!(exchange["method"].as_str(), Some("GET" | "HEAD")) {
        return true;
    }
    let api = ["/api", "/healthz", "/readyz", "/mcp"].iter().any(|prefix| {
        path == *prefix || path.starts_with(&format!("{prefix}/")) || path.starts_with(&format!("{prefix}?"))
    });

    !api && matches!(exchange["status"].as_u64(), Some(200 | 307 | 503))
}

/// A JSON syntax error is worded by the parser, the names of properties that are not allowed
/// come in no particular order, and the draft protocol version the Go SDK listed (and then
/// refused without its draft-only fields) is not offered.
fn comparable(body: &str) -> String {
    let body = &body.replace("supported versions: 2026-07-28,", "supported versions: ");
    const MALFORMED: &str = "malformed payload: unmarshaling jsonrpc message: ";
    const UNEXPECTED: &str = "unexpected additional properties [";
    if body.starts_with(MALFORMED) && !body.contains("jsonrpc2.wireDecode") {
        return MALFORMED.to_owned();
    }
    if let Some(at) = body.find(UNEXPECTED) {
        let start = at + UNEXPECTED.len();
        let end = start + body[start..].find(']').unwrap();
        let mut names: Vec<&str> = body[start..end].split(' ').collect();
        names.sort_unstable();
        return format!("{}{}{}", &body[..start], names.join(" "), &body[end..]);
    }

    body.to_owned()
}

/// Replays a recording; the number of exchanges compared, and of those the Go app answered
/// from its built frontend.
async fn replay(app: &Application, file: &str) -> (usize, usize) {
    let exchanges = fixture(file);
    let (mut compared, mut files) = (0, 0);
    for (index, exchange) in exchanges.as_array().unwrap().iter().enumerate() {
        let text = |name: &str| exchange[name].as_str().unwrap();
        let (verb, path) = (text("method"), text("path"));
        if GONE.contains(&path) || UNSENDABLE.contains(&text("host")) {
            continue;
        }
        if served_as_a_file(exchange) {
            files += 1;
            continue;
        }
        let what = format!("{file} #{index} [{}] {verb} {path} host {}", text("name"), text("host"));

        let mut request = app.request(method(verb), path).header("host", text("host"));
        for (name, value) in exchange["headers"].as_object().unwrap() {
            request = request.header(name, value.as_str().unwrap());
        }
        for origin in exchange["origins"].as_array().into_iter().flatten() {
            request = request.header("origin", origin.as_str().unwrap());
        }
        if !text("body").is_empty() {
            request = request.body(text("body").to_owned());
        }
        let response = request.await;

        assert_eq!(
            u64::from(response.status().as_u16()),
            exchange["status"].as_u64().unwrap(),
            "{what}: {}",
            response.text()
        );
        for name in HEADERS {
            assert_eq!(
                response.header(name),
                exchange["response_headers"][name].as_str(),
                "{what}: header {name}"
            );
        }
        if verb != "HEAD" {
            assert_eq!(
                comparable(&response.text()),
                comparable(text("response_body")),
                "{what}"
            );
        }
        compared += 1;
    }

    (compared, files)
}

#[laravel::test]
async fn the_api_and_mcp_answer_as_the_go_app_did(app: Application) {
    app.swap(dashboard("overview.json"));

    assert_eq!(replay(&app, "exchanges.json").await, (201, 9));
}

#[laravel::test(app = localhost_only)]
async fn an_overview_that_cannot_be_read_is_reported_as_unavailable(app: Application) {
    app.swap(unavailable());

    assert_eq!(replay(&app, "exchanges-unavailable.json").await, (16, 2));
}

#[laravel::test(app = localhost_only)]
async fn an_empty_overview_is_still_an_answer(app: Application) {
    app.swap(dashboard("overview-empty.json"));

    assert_eq!(replay(&app, "exchanges-empty.json").await, (7, 0));
}

/// The recordings were made with no hosts allowed besides localhost.
fn localhost_only() -> Application {
    app::testing::configure()
        .with_env("CIVIEW_MCP_ALLOWED_HOSTS", "")
        .create()
}
