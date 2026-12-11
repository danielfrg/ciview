//! The page and the probes.

mod common;

use common::{dashboard, unavailable};
use laravel::testing::prelude::*;

#[laravel::test]
async fn the_three_views_are_one_page_that_reads_the_api(app: Application) {
    for path in ["/", "/workflows", "/runners"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_header("x-content-type-options", "nosniff")
            .assert_see("CI View</title>")
            .assert_inertia()
            .component("Dashboard/Show");
    }
}

#[laravel::test]
async fn the_page_carries_no_ci_data(app: Application) {
    app.swap(dashboard("overview.json"));

    app.get("/").await.assert_ok().assert_dont_see("acme");
}

#[laravel::test]
async fn the_page_and_the_api_answer_on_any_host(app: Application) {
    app.swap(dashboard("overview.json"));

    // The app keeps its own host rules: only MCP checks the host.
    for path in ["/", "/workflows", "/api/overview"] {
        app.get(path).header("host", "192.0.2.10:8080").await.assert_ok();
    }
}

#[laravel::test]
async fn no_other_site_is_told_it_may_read_the_api(app: Application) {
    app.swap(dashboard("overview.json"));

    let response = app
        .get("/api/overview")
        .header("origin", "https://evil.example.net")
        .await;
    response.assert_ok();
    assert_eq!(response.header("access-control-allow-origin"), None);
    assert_eq!(response.header("vary"), None);
}

#[laravel::test]
async fn the_probes_answer_whatever_the_overview_does(app: Application) {
    app.swap(unavailable());

    let health = app.get("/healthz").header("host", "192.0.2.10:8080").await;
    health.assert_ok().assert_header("cache-control", "no-store");
    assert_eq!(health.text(), "{\"status\":\"ok\"}\n");

    let ready = app.get("/readyz").header("host", "192.0.2.10:8080").await;
    ready.assert_ok().assert_header("cache-control", "no-store");
    assert_eq!(ready.text(), "ok\n");
}

#[laravel::test]
async fn paths_that_are_gone_or_never_were_are_not_found(app: Application) {
    for path in [
        "/api/docs",
        "/api/openapi.json",
        "/api/openapi.yaml",
        "/api/schemas/Overview.json",
        "/assets/app.js",
        "/index.html",
        "/.env",
        "/workflows/",
    ] {
        let response = app.get(path).await;
        response.assert_not_found();
        assert_eq!(response.text(), "404 page not found\n", "{path}");
    }
}

#[laravel::test(app = unnamed)]
async fn the_page_is_titled_when_no_name_is_configured(app: Application) {
    app.get("/")
        .await
        .assert_ok()
        .assert_see(">CI View</title>")
        .assert_dont_see("Laravel");
}

/// The app as it runs without `APP_NAME`, where the framework falls back to its own name.
fn unnamed() -> Application {
    app::testing::configure().with_env("APP_NAME", "Laravel").create()
}
