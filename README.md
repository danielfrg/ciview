# CI View

A read-only GitHub Actions and Forgejo Actions viewer. Ready for self-hosting.

Browse workflows, recent runs, timing, and status across repositories,
accounts, and organizations in one place.

**Personal project**: This is completely vibe coded for my own personal use. I won't be accepting feature requests or PRs. You're welcome to fork it and make it your own.

![CI View](docs/screenshot.png)

## Installation

### Docker

Copy [ciview.example.toml](ciview.example.toml) to `ciview.toml`, edit your
sources, then run:

```zsh
docker run -d --name ciview \
  -p 127.0.0.1:8080:8080 \
  -v "${PWD}/ciview.toml:/app/ciview.toml:ro" \
  ghcr.io/danielfrg/ciview:latest
```

- Open [http://localhost:8080](http://localhost:8080)
- Pass referenced token environment variables with `-e`, or mount token files
  read-only at the paths in the configuration
- The container runs as UID/GID 65532

Published images support Linux AMD64 and ARM64. `latest` tracks `main`.

### Standalone

Build the frontend assets and the release binary with `just build` (see
[Development](#development)), then run it from the project directory:

```zsh
cp .env.example .env
cp ciview.example.toml ciview.toml
./target/release/ciview
```

Open [http://127.0.0.1:8000](http://127.0.0.1:8000).

## Usage

The Overview page (`/`) summarizes runner and workflow state: counts, active
alerts, what is running now and what is queued. `/workflows` is the full list
and `/runners` lists each self-hosted runner.

Search and filter by provider, source, repository, or latest status. Filters
survive reloads and browser navigation. Workflow titles open provider history;
run bars and status links open the exact run. Hover or focus a bar for details.
Refresh reloads the cached overview; the server schedules upstream collection.

When `[[runners]]` scopes are configured, a Runners panel lists each
self-hosted runner as online or offline, busy or idle, with labels, version and
when it was last read. See [Runners](#runners).

Provider failures retain useful rows and identify stale or incomplete data.
Source notices explain collection issues. CI View does not trigger or cancel
runs. The page reads the cached overview from `GET /api/overview`.

### Runners

Add one `[[runners]]` block per GitHub organization or repository whose
self-hosted runners you want to watch. Runners are read every
`viewer.runner_interval` (default `1m`), separately from workflow collection.

```toml
[[runners]]
source = "github"            # a configured GitHub source
scope = "org:example-org"    # or "repo:example-owner/example-repo"
# token_env = "CIVIEW_RUNNERS_TOKEN"   # optional; defaults to the source token
```

Listing runners needs more than Actions read access: a repository scope needs
repository Administration read (classic `repo`), and an organization scope needs
"Self-hosted runners: read" (classic `admin:org`). A fine-grained token covers
one owner, so use `token_env` or `token_file` per scope when scopes span owners.
A scope the token cannot read shows a notice and never an empty or offline list;
if a later read fails, the last runners stay visible marked stale. Forgejo
runners are not read.

### MCP

Agents can read cached CI state through the MCP endpoint at `/mcp`
(Streamable HTTP). Tools: `list_workflows`, `get_workflow`, `list_runs`,
`get_source_status`, and `list_runners`. All tools read cached state without triggering upstream
collection; no run triggering, cancellation, or logs are exposed. List tools
accept `limit` (default 20, maximum 100) and nonnegative `offset`.

MCP only accepts requests addressed to localhost. Behind a proxy or container
network, set `CIVIEW_MCP_ALLOWED_HOSTS` to a comma-separated list of exact
hostnames or IP addresses (no schemes, ports, or wildcards).

### Security

There is no authentication: anyone who can reach the service can see the
configured CI data, so run it on a trusted network or behind an authenticated
proxy. Credential references are resolved on the server; tokens never reach
the browser. The API sends no CORS headers, so pages of other sites cannot
read it.

## Configuration

Sources are configured in a TOML file:

```toml
# Public GitHub access works without credentials. Copy to ciview.toml to run.
[viewer]
refresh_interval = "10m"
discovery_interval = "10m"
history_runs = 30
history_pages = 5
branch = "default"

[[sources]]
name = "github"
provider = "github"
# Set true to hide workflows whose files no longer exist on the selected branch.
existing_workflows_only = false
# Generated Dependabot update and dependency-graph workflows are hidden by default.
show_dependabot_updates = false
repos = ["actions/checkout"]

# For private repositories or a higher GitHub API allowance, add one credential:
# token_env = "CIVIEW_GITHUB_TOKEN"
# token_file = "/run/secrets/github-token"
# orgs = ["example-org"]
# users = ["example-user"]
# repos = ["example-owner/example-private-repository"]

# Add named Forgejo instances as separate sources. base_url is the instance root.
# [[sources]]
# name = "forgejo"
# provider = "forgejo"
# base_url = "https://forgejo.example.net"
# token_env = "CIVIEW_FORGEJO_TOKEN"
# orgs = ["example-org"]
```

`branch = "default"` uses each repository's default branch; a named branch
such as `branch = "release"` uses that branch instead, and `branch = "all"`
keeps workflows across all branches.

Sources include historical workflows by default, even when their files have
been deleted; rows show a **Not on branch** badge when a successful check
confirms the file is absent from the selected branch. Set
`existing_workflows_only = true` on a source to hide them after the next
successful refresh (no effect with `branch = "all"`; stale rows remain if
branch contents cannot be read). GitHub-generated Dependabot update and
dependency-graph workflows (`dynamic/dependabot/` paths) are hidden by
default; set `show_dependabot_updates = true` on a source to include them.
Regular CI workflows triggered by Dependabot pull requests remain visible.

GitHub fine-grained tokens need Actions read access, plus Contents read
access to verify workflow files. Forgejo tokens need Repository, User, and
Organization read access. Forgejo rows use the selected branch's workflow
`name:` when available and fall back to the workflow filename.

| Variable                      | Default                                              |
| ----------------------------- | ---------------------------------------------------- |
| `CIVIEW_CONFIG`               | `ciview.toml`                                        |
| `CIVIEW_MCP_ALLOWED_HOSTS`    | unset (MCP allows localhost only)                    |
| `SERVER_HOST` / `SERVER_PORT` | `127.0.0.1` / `8000` (the image: `0.0.0.0` / `8080`) |
| `APP_KEY`                     | unset (a key is made at startup)                     |

The variables that `token_env` settings name are read from the environment.
An invalid configuration, a token reference that cannot be read, or allowed
hosts that are not exact names stop the app from starting.

Liveness is `/healthz`; readiness is `/readyz`. Both check the running HTTP
service without depending on provider availability, so upstream outages do
not remove access to cached data.

## Development

Requires Rust, Node 26, pnpm 10, and just.

The frontend uses `@ui-sdk/svelte` with the shared Cadence theme. `resources/js/design-system/`
is synced from the `design-system` repository and is never edited by hand.

Copy `.env.example` to `.env` (ignored by Git) and the example configuration to
`ciview.toml`. If another project uses the default port, or a source needs a
token, set them in `.env`:

```dotenv
SERVER_PORT=8081
CIVIEW_GITHUB_TOKEN=...
```

Start the app server and the Vite dev server together:

```shell
just install
cp .env.example .env
cp ciview.example.toml ciview.toml
just dev
```

Open [http://127.0.0.1:8000](http://127.0.0.1:8000). Both restart on changes.
Run `just check` before sending changes. See `AGENTS.md` for project structure
and conventions.

## Build

```zsh
just build
```

Build the container image and check it end to end against a fake provider API:

```zsh
just smoke
```
