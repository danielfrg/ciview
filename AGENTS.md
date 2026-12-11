# Agent Instructions

CI View is a self-hosted, read-only viewer for GitHub Actions and Forgejo
Actions. A full-stack Laravel for Rust application serves a JSON API, an MCP endpoint and an
Inertia + Svelte 5 + TypeScript page over cached provider data. It keeps nothing of its own:
no database, no volume; the cache is in memory and filled again after a restart.

Read `PRODUCT.md` for user intent and `DESIGN.md` before changing the frontend.

The `README.md` and `justfile` own setup and usage.
They are written for humans: avoid big restructures, but update them when changes are user facing.

## Project Layout

- `src/app.rs`: application configuration (`Application::configure()`): the dashboard as a service, the startup checks, the tick that starts collection in the server, error shapes, routing and middleware.
- `src/config/ciview.rs`: the app's own settings (`CIVIEW_CONFIG`, `CIVIEW_MCP_ALLOWED_HOSTS`). The listen address is the framework's `SERVER_HOST` and `SERVER_PORT`.
- `src/dashboard.rs`: the one service. It builds the providers, the collection and the cached overview from the configuration file, and starts the background collection.
- `src/ci/`: free of the framework's HTTP layer. `types.rs` is the normalized model and the `Provider` trait; `config.rs` reads and checks `ciview.toml` and resolves token references; `refresh.rs` discovers repositories and collects runs per source; `collector.rs` reads runners; `store.rs` keeps one snapshot per repository; `overview.rs` computes the overview everything reads; `branch.rs`, `runners.rs`, `duration.rs` and `time.rs` hold the small rules.
- `src/providers/`: every request the app makes to GitHub or Forgejo, and nothing else does. `rest.rs` is the credential-safe transport (base URL containment, redirects, conditional requests, pagination, rate-limit headers); `discovery.rs`, `workflow_files.rs` and `workflow_names.rs` are shared; `github.rs` and `forgejo.rs` normalize each API.
- `src/url.rs` and `src/go.rs`: the parts of Go's `net/url`, `path` and text formatting the URL rules and the recorded answers were written against.
- `src/routes/`: `web.rs` (the page's three views), `api.rs` (the probes and `/api/overview`, no session) and `mcp.rs` (`/mcp`).
- `src/http/handlers/`: `dashboard.rs` renders the page; `api/` is the JSON API and the probes; `mcp.rs` answers MCP messages.
- `src/http/middleware/`: `protect_mcp` (the MCP host and origin policy), `response_headers` and `sorted_allow`. `src/http/errors.rs` keeps the error shapes the Go app gave.
- `src/mcp/`: the MCP endpoint. `mod.rs` answers JSON-RPC messages (stateless, one answer per POST), `tools.rs` runs the tools, `tools.json` holds their names, descriptions and schemas, `schema.rs` checks arguments against them.
- `resources/js/pages/`: `Dashboard/Show.svelte` and `Error.svelte`. `resources/js/components/` and `resources/js/lib/` hold the dashboard itself, which reads `/api/overview` and polls it.
- `tests/fixtures/go/`: what the Go app this one replaced was configured with, what a fake provider API answered it, and what it then said: configuration documents and startup errors, the small rules, both provider clients, whole collection passes, overviews, and every HTTP and MCP exchange. `tests/config.rs`, `tests/helpers.rs`, `tests/providers.rs`, `tests/collection.rs`, `tests/overview.rs` and `tests/exchanges.rs` compare this app with those files; keep them passing rather than editing the files.
- `tests/pages.rs`, `tests/policy.rs`: the page, the probes and the host rules. Tests never reach a provider or read the settings of `.env` (`src/testing.rs`); the provider clients are tested against a local fake API (`tests/common`).

## Behavior Invariants

- Keep the viewer read-only: no run triggering, cancellation, or logs. Every provider request is a GET; `tests/providers.rs`, `tests/collection.rs` and the container smoke test list the requests the app may make.
- Preserve exact terminal outcomes, missing timing, stale rows, and URL filters.
- Never expose credentials or raw provider errors; credential references resolve on the server and tokens never reach the browser, a log, an error or a response. A provider's answer never becomes an error message: failures are a kind and a fixed text.
- Requests never leave a source's base URL: links, redirects and pagination that point elsewhere are refused, never followed.
- Validate original provider links; keep metrics and collection on the server.
- The page, the API and the MCP tools read the same cached overview. Reading never triggers upstream collection; only the server collects, in the background, and commands and tests do not.
- The JSON API and MCP answer as the Go app did: same routes, fields, statuses, headers and messages. The generated API documentation (`/api/docs`, `/api/openapi.*`, `/api/schemas/*`) is gone, and the draft MCP protocol version `2026-07-28` is refused as unsupported.
- Health probes (`/healthz`, `/readyz`) report the HTTP service independently of provider availability.
- The app keeps its own host rules instead of the framework's trusted hosts: the page, the API and the probes answer on any host (a probe arrives by pod address); MCP only answers localhost and `CIVIEW_MCP_ALLOWED_HOSTS` and refuses a foreign `Origin`. No CORS headers are sent: there is no authentication, so no other site is told it may read the API.
- A configuration that cannot be used, a credential that cannot be read, or allowed hosts that are not exact names stop the app from starting. A provider that does not answer does not: its sources are reported as unavailable or stale.
- `APP_KEY` is optional: the session holds nothing, so without it the app encrypts its cookies with a key made at startup.

## Commands

Run the `just` recipes from the repo root:

- `just install`: install the frontend dependencies.
- `just dev`: the app server and the Vite dev server, restarting on changes (`pnpm dev`).
- `just check`: `cargo fmt --check`, clippy, the Rust tests, `pnpm check` (format, lint), `pnpm types:check` and the frontend unit tests.
- `just build`: build the frontend assets and the release binary.
- `just image` / `just smoke`: build the container image and run `scripts/container-smoke.sh` against it: once with providers that cannot be reached, and once collecting two sources and runners from a fake provider API (`scripts/fake-provider.py`).
- Run one Rust test file with `cargo test --test exchanges`; app commands with `laravel <command>` (for example `laravel route:list`), or `cargo run -- <command>` without the `laravel` CLI.
- The app uses pnpm; where the bundled skills or framework docs say `npm run <script>`, use `pnpm <script>`.

## Conventions

- Check the installed framework docs first. Never guess Laravel for Rust APIs from Laravel PHP or other Rust frameworks: use the `writing-laravel-rust-apps` skill to locate and read the exact Markdown docs for the installed `laravel-rust` version.
- Check sibling files before adding new code and match the application's existing patterns.
- Keep handlers lean and resource-oriented (`index`, `show`, `store`), one module per resource.
- Write expressive, direct, idiomatic Rust. Use comments sparingly: only for a non-obvious *why*.
- Keep tests focused on app behavior, and run them against the fake provider API of `tests/common`; never against a real provider.

## Frontend Conventions

`DESIGN.md` owns the theme, typography, layout, and interaction rules; read it before changing the frontend.

`resources/js/design-system/` is synced from the `design-system` repo with `pnpm sync ciview`
there. Never edit it by hand; change it in `design-system` and re-sync.

`resources/js/app.ts` imports the synced design-system CSS first, then `palette.css` if any (none
here), then `app.css` last, so app rules win ties with the theme; prefer tokens and class
selectors over `!important`. `app.css` keeps `@layer ui-sdk;` as its first statement.

The dashboard is one Inertia page for its three views (`/`, `/workflows`, `/runners`). It gets no
CI data as props: it reads `/api/overview` with `fetch` and polls it. Moving between views and
changing filters are client-side Inertia visits (`router.push` and `router.replace`), so the URL
and the browser's history stay Inertia's; never call `history.pushState` directly.

## Skills

Load the relevant skill under `.agents/skills/` when working on these areas:

- `writing-laravel-rust-apps`: locating version-matched framework docs, application structure, resource handlers and Rust style.
- `testing-laravel-rust-apps`: writing feature tests and swapping services.
- `inertia-frontend`: Inertia v3 pages, shared props and Vite Plus assets (this app uses Svelte).
- `upgrading-laravel-rust`: upgrading `laravel-rust` and applying the changes from its bundled `docs/upgrade.md`.
