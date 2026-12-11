use laravel::Application;
use laravel::foundation::ApplicationBuilder;

/// Create a fresh application for tests, reading `.env.testing` or `.env` with the overrides below.
pub fn create() -> Application {
    configure().create()
}

/// Tests never read the settings of `.env` or reach a provider: every variable the app reads
/// is set here, the configuration file is a fixture, nothing is collected outside the server,
/// and tests swap in a dashboard over a recorded overview.
pub fn configure() -> ApplicationBuilder {
    crate::configure().for_testing(env!("CARGO_MANIFEST_DIR")).with_envs([
        ("APP_ENV", "testing"),
        ("APP_DEBUG", "true"),
        ("APP_NAME", "CI View"),
        ("CACHE_STORE", "memory"),
        (
            "CIVIEW_CONFIG",
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ciview.toml"),
        ),
        ("CIVIEW_MCP_ALLOWED_HOSTS", "ci.example.net,192.0.2.10,2001:db8::1"),
        ("INERTIA_SSR", "false"),
        ("OTEL_SDK_DISABLED", "true"),
        ("QUEUE_CONNECTION", "sync"),
        ("SESSION_DRIVER", "memory"),
    ])
}
