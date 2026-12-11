mod handle_inertia_requests;

use laravel::http::{Method, Next, middleware};
use laravel::prelude::*;

use crate::config::ciview::Settings;
use crate::http::{not_served, text};
use crate::url::Url;

pub use handle_inertia_requests::HandleInertiaRequests;

fn settings() -> Settings {
    laravel::config().section::<Settings>().clone()
}

fn content_length(request: &Request) -> Option<usize> {
    request.header("content-length")?.parse().ok()
}

/// Whether a `Content-Type` is JSON, with any parameters.
pub fn is_json(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

/// What every answer carries, as the Go app's outermost handler set it: no content sniffing,
/// and nothing of the API or the probes kept by a cache.
#[middleware]
pub async fn response_headers(request: Request, next: Next) -> Response {
    let path = request.path().to_owned();
    let uncached = path == "/api" || path.starts_with("/api/") || path == "/healthz" || path == "/readyz";
    // Nothing here is for other origins to call, so a preflight is refused like any other
    // method; MCP answers its own.
    let response = if *request.method() == Method::OPTIONS && path != "/mcp" {
        text(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed").with_header("allow", "GET, HEAD")
    } else if path.len() > 1 && path.ends_with('/') {
        // A path is served as it is written: with a slash added it is another path.
        not_served(request.method())
    } else {
        next.run(request).await
    };
    let response = response.with_header("x-content-type-options", "nosniff");
    if uncached && !response.headers().contains_key("cache-control") {
        return response.with_header("cache-control", "no-store");
    }

    response
}

/// The methods a path allows, listed the way the Go app listed them: sorted, separated by `, `.
#[middleware]
pub async fn sorted_allow(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let Some(allow) = response.headers().get("allow").and_then(|allow| allow.to_str().ok()) else {
        return response;
    };
    let mut methods: Vec<&str> = allow.split(',').map(str::trim).collect();
    methods.sort_unstable();
    let allow = methods.join(", ");

    response.with_header("allow", allow)
}

/// Guards `/mcp`, which has no authentication: it only answers on localhost and the hosts of
/// `CIVIEW_MCP_ALLOWED_HOSTS`, never to a web page of another site, and only to POST.
#[middleware]
pub async fn protect_mcp(request: Request, next: Next) -> Response {
    let authority = request.header("host").unwrap_or_default();
    let allowed = request_host(authority).is_some_and(|host| settings().allows_host(&host));
    let response = if !allowed {
        text(StatusCode::FORBIDDEN, "MCP host is not allowed")
    } else if !origin_allowed(&request, authority) {
        text(StatusCode::FORBIDDEN, "MCP origin is not allowed")
    } else if *request.method() != Method::POST {
        text(StatusCode::METHOD_NOT_ALLOWED, "Use Streamable HTTP POST for MCP").with_header("allow", "POST")
    } else if content_length(&request).is_some_and(|length| length > crate::http::handlers::mcp::MAX_BODY) {
        let limit = crate::http::handlers::mcp::MAX_BODY;
        text(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("request body exceeds {limit} bytes"),
        )
    } else {
        next.run(request).await
    };

    if response.headers().contains_key("cache-control") {
        return response;
    }
    response.with_header("cache-control", "no-store")
}

/// A request's `Origin`, if it sent one, must be this exact HTTP(S) origin and nothing more.
fn origin_allowed(request: &Request, authority: &str) -> bool {
    let mut origins = request.headers().get_all("origin").iter();
    let Some(first) = origins.next() else { return true };
    if origins.next().is_some() {
        return false;
    }
    let Ok(origin) = first.to_str() else { return false };
    if origin.contains('#') {
        return false;
    }
    Url::parse(origin).is_ok_and(|url| {
        matches!(url.scheme.as_str(), "http" | "https")
            && url.host.eq_ignore_ascii_case(authority)
            && url.user.is_none()
            && url.path.is_empty()
            && url.raw_query.is_empty()
            && !url.force_query
            && url.fragment.is_empty()
    })
}

/// The host of a request's authority, lowercased, if the authority is well formed: a hostname or
/// IP address (IPv6 in brackets) with an optional port, and nothing else.
pub fn request_host(authority: &str) -> Option<String> {
    let url = Url::parse(&format!("http://{authority}")).ok()?;
    if url.host != authority || url.user.is_some() || !url.path.is_empty() || !url.raw_query.is_empty() {
        return None;
    }
    let (host, port) = split_host_port(&url.host);
    let host = host.to_lowercase();
    if !valid_host(&host) {
        return None;
    }
    match port {
        Some(port) => {
            let port: u32 = port.parse().ok()?;
            if !(1..=65535).contains(&port) {
                return None;
            }
        }
        None if authority.ends_with(':') => return None,
        None => {}
    }
    if host.contains(':') && !authority.starts_with('[') {
        return None;
    }
    Some(host)
}

fn split_host_port(host: &str) -> (&str, Option<&str>) {
    if let Some(rest) = host.strip_prefix('[') {
        let (address, after) = rest.split_once(']').unwrap_or((rest, ""));
        return (address, after.strip_prefix(':').filter(|port| !port.is_empty()));
    }
    match host.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') => (name, (!port.is_empty()).then_some(port)),
        _ => (host, None),
    }
}

/// An exact DNS name or IP address: never a URL, a wildcard or a port.
pub fn valid_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    })
}

/// A comma-separated list of exact hostnames or IP addresses.
pub fn parse_allowed_hosts(value: &str) -> Result<Vec<String>, String> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|part| {
            let host = part.trim().to_lowercase();
            let host = host
                .strip_prefix('[')
                .and_then(|h| h.strip_suffix(']'))
                .map_or(host.clone(), str::to_owned);
            if valid_host(&host) {
                Ok(host)
            } else {
                Err("MCP allowed hosts must contain exact hostnames or IP addresses".to_owned())
            }
        })
        .collect()
}
