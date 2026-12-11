//! The probes answer for the HTTP service alone, whatever the providers do, so an outage
//! upstream never takes the cached data away.

use laravel::prelude::*;
use serde::Serialize;

use super::answer;
use crate::http::text;

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

pub async fn health() -> Response {
    answer(StatusCode::OK, "application/json", &Health { status: "ok" })
}

pub async fn ready() -> Response {
    text(StatusCode::OK, "ok")
}
