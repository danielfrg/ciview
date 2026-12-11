use laravel::prelude::*;

use crate::http::handlers::api::{overview, probes};

/// The JSON API and the probes: no session, and they answer on any host.
pub fn routes(route: &mut Router) {
    route.get("/healthz", probes::health);
    route.get("/readyz", probes::ready);
    route.get("/api/overview", overview::show);
}
