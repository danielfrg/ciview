//! The JSON API the page reads, and the probes. Answers and errors keep the shapes of the Go
//! app's: the model as JSON written the way Go writes it, and problem JSON with a `detail`.

pub mod overview;
pub mod probes;

use laravel::prelude::*;
use serde::Serialize;

use crate::go;

/// JSON as Go's encoder writes it: the same escaping, and a final newline.
pub fn answer(status: StatusCode, content_type: &'static str, body: &impl Serialize) -> Response {
    format!("{}\n", go::json(body))
        .with_status(status)
        .with_header("content-type", content_type)
}

/// An error as problem JSON.
pub fn problem(status: StatusCode, detail: &str) -> Response {
    #[derive(Serialize)]
    struct Problem<'a> {
        title: &'a str,
        status: u16,
        detail: &'a str,
    }

    answer(
        status,
        "application/problem+json",
        &Problem {
            title: status.canonical_reason().unwrap_or_default(),
            status: status.as_u16(),
            detail,
        },
    )
}
