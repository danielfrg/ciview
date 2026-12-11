//! The rules the recordings do not reach. Go: `internal/mcp/http_test.go`
//! (`TestHTTPPolicy`, `TestPolicyMethodsAndBodyLimit`, `TestMalformedAuthoritiesAndOrigins`)
//! and `cmd/ciview` (`TestConfiguredCredentialsFailStartupSafely`).

mod common;

use app::config::ciview::Settings;
use app::http::middleware::request_host;
use common::dashboard;
use laravel::testing::prelude::*;

#[test]
fn localhost_is_always_an_allowed_host() {
    let settings = Settings {
        config: String::new(),
        mcp_allowed_hosts: "ci.example.net, [2001:db8::1]".to_owned(),
    };

    for host in [
        "localhost",
        "LOCALHOST",
        "127.0.0.1",
        "::1",
        "[::1]",
        "ci.example.net",
        "2001:db8::1",
    ] {
        assert!(settings.allows_host(host), "{host}");
    }
    for host in ["example.net", "evil.ci.example.net", ""] {
        assert!(!settings.allows_host(host), "{host}");
    }
}

#[test]
fn an_authority_is_a_host_and_an_optional_port() {
    for (authority, host) in [
        ("ci.example.net", Some("ci.example.net")),
        ("CI.Example.Net:443", Some("ci.example.net")),
        ("[2001:db8::1]:8080", Some("2001:db8::1")),
        ("ci.example.net/x", None),
        ("user@ci.example.net", None),
        ("ci.example.net:", None),
        ("ci.example.net:99999", None),
        ("::1", None),
    ] {
        assert_eq!(request_host(authority).as_deref(), host, "{authority}");
    }
}

#[laravel::test]
async fn an_mcp_request_over_a_megabyte_is_refused(app: Application) {
    app.swap(dashboard("overview.json"));

    app.post("/mcp")
        .header("host", "localhost")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(" ".repeat((1 << 20) + 1))
        .await
        .assert_status(413)
        .assert_header("cache-control", "no-store")
        .assert_see("request body exceeds 1048576 bytes");
}

#[laravel::test(app = misconfigured)]
#[should_panic]
async fn hosts_that_are_not_exact_names_stop_the_app_from_starting(app: Application) {
    app.get("/healthz").await.assert_ok();
}

fn misconfigured() -> Application {
    app::testing::configure()
        .with_env("CIVIEW_MCP_ALLOWED_HOSTS", "https://ci.example.net")
        .create()
}

#[laravel::test(app = unconfigured)]
#[should_panic]
async fn a_configuration_that_cannot_be_read_stops_the_app_from_starting(app: Application) {
    app.get("/healthz").await.assert_ok();
}

fn unconfigured() -> Application {
    app::testing::configure()
        .with_env("CIVIEW_CONFIG", "/nonexistent/ciview.toml")
        .create()
}
