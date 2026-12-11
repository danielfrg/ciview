//! The files under `tests/fixtures/go` were written by the Go app this one replaces: what it
//! was configured with, what a fake provider API answered it, and what it then said. See the
//! commit that added them for the code that wrote them.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use app::ci::Failure;
use app::providers::Http;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/go/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));

    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Where two JSON values first differ, reading a number the way a client does: `1` and `1.0`
/// are the same.
pub fn first_difference(actual: &Value, expected: &Value, path: &str) -> Option<String> {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => {
            for key in a.keys().chain(e.keys()) {
                let here = format!("{path}/{key}");
                match (a.get(key), e.get(key)) {
                    (Some(a), Some(e)) => {
                        if let Some(difference) = first_difference(a, e, &here) {
                            return Some(difference);
                        }
                    }
                    (Some(a), None) => return Some(format!("{here}: unexpected {a}")),
                    (None, Some(e)) => return Some(format!("{here}: missing {e}")),
                    (None, None) => {}
                }
            }
            None
        }
        (Value::Array(a), Value::Array(e)) => {
            if a.len() != e.len() {
                return Some(format!("{path}: {} items, expected {}", a.len(), e.len()));
            }
            a.iter()
                .zip(e)
                .enumerate()
                .find_map(|(index, (a, e))| first_difference(a, e, &format!("{path}/{index}")))
        }
        (Value::Number(a), Value::Number(e)) if a.as_f64() == e.as_f64() => None,
        (a, e) if a == e => None,
        (a, e) => Some(format!("{path}: {a}, expected {e}")),
    }
}

#[track_caller]
pub fn assert_same(actual: &Value, expected: &Value, what: &str) {
    assert_eq!(first_difference(actual, expected, ""), None, "{what}");
}

/// Instants taken from the clock while collecting: only whether there is one can be compared.
pub fn without_clock(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let clock = matches!(
                        key.as_str(),
                        "generated_at" | "last_attempt_at" | "last_success_at" | "last_discovery_at" | "as_of"
                    );
                    let value = if clock && value.is_string() {
                        json!("<clock>")
                    } else {
                        without_clock(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_clock).collect()),
        other => other.clone(),
    }
}

/// A failure the way the fixtures describe one.
pub fn failure(failure: Option<&Failure>) -> Value {
    match failure {
        None => Value::Null,
        Some(Failure::Provider(error)) => json!({
            "kind": error.kind,
            "message": error.message,
            "retry": error.retry_at.is_some(),
        }),
        Some(Failure::TimedOut) => json!({ "kind": "", "message": "context deadline exceeded", "retry": false }),
    }
}

/// A fake provider API serving the routes a fixture describes, the way the recording's did.
/// The app reaches it as a proxy, so the base URLs are the same on every run.
pub struct Upstream {
    address: String,
    routes: Arc<Mutex<Vec<Value>>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Upstream {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let routes: Arc<Mutex<Vec<Value>>> = Arc::default();
        let requests: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (shared_routes, shared_requests) = (routes.clone(), requests.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let (routes, requests) = (shared_routes.clone(), shared_requests.clone());
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buffer).into_owned();
                    let answer = Self::answer(&head, &routes, &requests);
                    let _ = stream.write_all(answer.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        Self {
            address,
            routes,
            requests,
        }
    }

    fn answer(head: &str, routes: &Mutex<Vec<Value>>, requests: &Mutex<Vec<Value>>) -> String {
        let mut lines = head.split("\r\n");
        let mut request_line = lines.next().unwrap_or_default().split(' ');
        let method = request_line.next().unwrap_or_default();
        let target = request_line.next().unwrap_or_default();
        let header = |name: &str| {
            head.split("\r\n")
                .skip(1)
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim().to_owned())
                .unwrap_or_default()
        };
        let (host, rest) = match target.strip_prefix("http://") {
            Some(absolute) => match absolute.find('/') {
                Some(slash) => (absolute[..slash].to_owned(), &absolute[slash..]),
                None => (absolute.to_owned(), "/"),
            },
            None => (header("host"), target),
        };
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = percent_decode(path);
        requests.lock().unwrap().push(json!({
            "method": method,
            "host": host,
            "path": path,
            "query": query,
            "accept": header("accept"),
            "authorization": header("authorization"),
            "api_version": header("x-github-api-version"),
            "if_none_match": header("if-none-match"),
        }));

        let text = |route: &Value, name: &str| route[name].as_str().unwrap_or_default().to_owned();
        let found = routes
            .lock()
            .unwrap()
            .iter()
            .find(|route| {
                text(route, "path") == path
                    && (text(route, "host").is_empty() || text(route, "host") == host)
                    && (text(route, "query").is_empty() || text(route, "query") == query)
            })
            .cloned();
        let respond = |status: u64, headers: &[(String, String)], body: &str| {
            let mut out = format!("HTTP/1.1 {status} Fake\r\ncontent-type: application/json\r\nconnection: close\r\n");
            for (name, value) in headers {
                out.push_str(&format!("{name}: {value}\r\n"));
            }
            out.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
            out
        };
        // GitHub refuses a request that names no client.
        if header("user-agent").is_empty() {
            return respond(403, &[], r#"{"message":"Request forbidden by administrative rules"}"#);
        }
        let Some(route) = found else {
            return respond(404, &[], r#"{"message":"Not Found"}"#);
        };
        if !text(&route, "token").is_empty() && header("authorization") != text(&route, "token") {
            return respond(401, &[], r#"{"message":"Bad credentials"}"#);
        }
        let mut headers: Vec<(String, String)> = route["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        let etag = text(&route, "etag");
        if !etag.is_empty() {
            headers.push(("ETag".to_owned(), etag.clone()));
            if header("if-none-match") == etag {
                return respond(304, &headers, "");
            }
        }

        respond(route["status"].as_u64().unwrap_or(200), &headers, &text(&route, "body"))
    }

    pub fn set(&self, routes: &Value) {
        *self.routes.lock().unwrap() = routes.as_array().cloned().unwrap_or_default();
    }

    /// The requests received since the last call.
    pub fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }

    pub fn http(&self) -> Http {
        Http {
            timeout: Duration::from_secs(10),
            proxy: Some(format!("http://{}", self.address)),
        }
    }
}

/// A proxy nothing listens on: every request fails to connect.
pub async fn unreachable() -> Http {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);

    Http {
        timeout: Duration::from_secs(10),
        proxy: Some(format!("http://{address}")),
    }
}

/// An overview that was read before, or one that cannot be read.
pub struct Recorded(pub Option<app::ci::Overview>);

impl app::ci::OverviewReader for Recorded {
    fn overview(&self) -> Option<app::ci::Overview> {
        self.0.clone()
    }
}

/// A dashboard over a recorded overview.
pub fn dashboard(name: &str) -> app::dashboard::Dashboard {
    let overview = serde_json::from_value(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));

    app::dashboard::Dashboard::reading(Arc::new(Recorded(Some(overview))))
}

/// A dashboard whose overview cannot be read.
pub fn unavailable() -> app::dashboard::Dashboard {
    app::dashboard::Dashboard::reading(Arc::new(Recorded(None)))
}
