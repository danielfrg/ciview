use laravel::crypt::Encrypter;
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::{HandleCors, TrustHosts};
use laravel::prelude::*;
use laravel::{Application, inertia};

use crate::ci::Config;
use crate::config::ciview::Settings;
use crate::dashboard::Dashboard;
use crate::http::middleware::{HandleInertiaRequests, parse_allowed_hosts, response_headers, sorted_allow};
use crate::providers::Http;
use crate::{http, routes};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_services(|app| {
            app.singleton(async |app| {
                let settings = app.config().section::<Settings>();
                // The reasons never hold a value from the file or a token, so they can be shown.
                let config = Config::load(&settings.config).map_err(|invalid| laravel::Error::msg(invalid.0))?;
                Dashboard::from_config(&config, &Http::default(), &|name| std::env::var(name).ok())
                    .map_err(|invalid| laravel::Error::msg(invalid.0))
            });
        })
        .with_config(|config, _| {
            // The framework's own name is its default; this app has one.
            if config.app.name == "Laravel" {
                "CI View".clone_into(&mut config.app.name);
            }
            // The session holds nothing. Without `APP_KEY` the cookies are encrypted with a key
            // that lasts as long as the process, which is all they need.
            if config.app.key.as_deref().is_none_or(|key| key.trim().is_empty()) {
                config.app.key = Some(Encrypter::generate_key(config.app.cipher));
            }
        })
        // Hosts that are not exact names, a configuration that cannot be used or a credential
        // that cannot be read stop the app from starting. A provider that does not answer does
        // not: its sources are then reported as unavailable.
        .booted(async |app| {
            let settings = app.config().section::<Settings>();
            parse_allowed_hosts(&settings.mcp_allowed_hosts).map_err(laravel::Error::msg)?;
            app.resolve::<Dashboard>().await?;

            Ok(())
        })
        // Collection only runs in the server: commands and tests read what is cached.
        .with_ticks(|ticks, _| {
            ticks
                .every(1.hours(), collect)
                .name("collect")
                .immediately()
                .when(|host| host.is_server());
        })
        .with_errors(|errors, _| {
            errors.respond(http::errors::respond);
        })
        .with_routing(|routing, _| {
            routing
                .web(routes::web::routes)
                .routes(routes::api::routes)
                .routes(routes::mcp::routes);
        })
        .with_middleware(|middleware, _| {
            // The app keeps its own host rules: the page, the read-only API and the probes
            // answer on any host, as a probe by address needs; MCP checks its own.
            middleware.remove::<TrustHosts>();
            // There is no authentication, so no other site is told it may read the API.
            middleware.remove::<HandleCors>();
            middleware.append(sorted_allow);
            middleware.append(response_headers);

            middleware.web(|web| {
                web.append(inertia::middleware(HandleInertiaRequests));
            });
        })
}

/// Starts the background collection once the server runs; later ticks find it started.
async fn collect(dashboard: Inject<Dashboard>) {
    dashboard.start();
}

pub fn create() -> Application {
    configure().create()
}
