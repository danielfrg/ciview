pub mod errors;
pub mod handlers;
pub mod middleware;

use laravel::prelude::*;

/// Go's `http.Error`: plain text and a newline.
pub fn text(status: StatusCode, message: &str) -> Response {
    format!("{message}\n")
        .with_status(status)
        .with_header("content-type", "text/plain; charset=utf-8")
}

/// The answer for a path the app does not serve: not found to a read, and any other method
/// refused, since nothing but a page or the API was ever served.
pub fn not_served(method: &laravel::http::Method) -> Response {
    if *method == laravel::http::Method::GET || *method == laravel::http::Method::HEAD {
        text(StatusCode::NOT_FOUND, "404 page not found")
    } else {
        text(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed").with_header("allow", "GET, HEAD")
    }
}
