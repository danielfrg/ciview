use laravel::prelude::*;

use super::{answer, problem};
use crate::dashboard::Dashboard;

/// The cached overview: workflows, sources and runners. Reading it collects nothing.
pub async fn show(dashboard: Inject<Dashboard>) -> Response {
    match dashboard.overview() {
        Some(overview) => answer(StatusCode::OK, "application/json", &overview),
        None => problem(StatusCode::SERVICE_UNAVAILABLE, "Cached overview unavailable"),
    }
}
