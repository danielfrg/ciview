use laravel::prelude::*;

use crate::http::handlers::dashboard;

/// The dashboard's three views are the same page.
pub fn routes(route: &mut Router) {
    route.get("/", dashboard::show);
    route.get("/workflows", dashboard::show);
    route.get("/runners", dashboard::show);
}
