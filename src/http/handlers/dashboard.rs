use laravel::inertia::{self, Page};

/// The dashboard. Its three views are one page that reads the cached overview through the
/// JSON API, which it polls.
pub async fn show() -> Page {
    inertia::render("Dashboard/Show", ())
}
