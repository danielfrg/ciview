package main

import (
	"fmt"
	"strings"

	"github.com/danielfrg/ciview/internal/ci"
)

func collectionCases() []collectionCase {
	app, solo, site := ghRepo(101, "acme", "app"), ghRepo(401, "solo", "site"), fjRepo(7, "org", "site")
	runsURL := "/repos/acme/app/actions/runs"
	ci1 := ghRun(1, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z")
	ci2 := ghRun(2, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "failure", "2026-10-14T12:10:00Z")
	ci3 := ghRun(3, 9, "CI", ".github/workflows/ci.yml", "main", "push", "in_progress", "", "2026-10-14T12:20:00Z")
	ci4 := ghRun(4, 9, "CI", ".github/workflows/ci.yml", "feature", "push", "completed", "success", "2026-10-14T12:30:00Z")
	dep := ghRun(5, 10, "Deploy", ".github/workflows/deploy.yml", "main", "workflow_dispatch", "completed", "success", "2026-10-14T12:05:00Z")
	bot := ghRun(6, 11, "Dependabot Updates", "dynamic/dependabot/dependabot-updates", "main", "dynamic", "completed", "success", "2026-10-14T12:06:00Z")
	old := ghRun(7, 12, "Old", ".github/workflows/old.yml", "main", "push", "completed", "success", "2026-10-14T11:00:00Z")
	fork := with(ghRun(8, 9, "CI", ".github/workflows/ci.yml", "main", "pull_request", "completed", "failure", "2026-10-14T12:40:00Z"), "head_repository", obj{"id": 999})
	jobs := func(run int, seconds int) route {
		return ok(fmt.Sprintf("/repos/acme/app/actions/runs/%d/attempts/1/jobs", run), "", jobsPage(1, job(run*10, "completed", "success", "2026-10-14T12:00:00Z", fmt.Sprintf("2026-10-14T12:00:%02dZ", seconds))))
	}
	contents := ok("/repos/acme/app/contents/.github/workflows", "", js([]obj{entry(".github/workflows", "ci.yml", "file"), entry(".github/workflows", "deploy.yml", "file")}))
	discovery := []route{
		ok("/orgs/acme/repos", "", js([]obj{app})),
		ok("/repos/solo/site", "", js(solo)),
		ok("/api/v1/orgs/org/repos", "", js([]obj{site})),
	}
	forge := []route{
		ok("/api/v1/repos/org/site/contents/.forgejo/workflows", "", js([]obj{entry(".forgejo/workflows", "docker.yml", "file")})),
		ok("/api/v1/repos/org/site/contents/.forgejo/workflows/docker.yml", "", file(".forgejo/workflows", "docker.yml", "name: Docker image\n")),
		ok("/api/v1/repos/org/site/actions/runs", "", runsPage(2,
			fjRun(2, "docker.yml", "refs/heads/main", "push", "running", 0, "2026-10-14T12:10:00Z", "2026-10-14T12:10:05Z", ""),
			fjRun(1, "docker.yml", "refs/heads/main", "push", "success", 90500000000, "2026-10-14T12:00:00Z", "2026-10-14T12:00:05Z", "2026-10-14T12:01:35.5Z"))),
	}
	runners := []route{
		{Path: "/orgs/acme/actions/runners", Token: "Bearer ghp_runners", Status: 200, Body: js(obj{"runners": []obj{runner(2, "beta", "Linux", "online", true, "self-hosted"), runner(1, "alpha", "Linux", "offline", false)}})},
		status("/repos/solo/site/actions/runners", 403, nil),
	}
	soloRoutes := []route{
		ok("/repos/solo/site/contents", "", "[]"),
		ok("/repos/solo/site/actions/runs", "", runsPage(0)),
	}
	join := func(groups ...[]route) []route {
		out := []route{}
		for _, group := range groups {
			out = append(out, group...)
		}
		return out
	}
	base := `
[viewer]
refresh_interval = "10m"
discovery_interval = "10m"
history_runs = %d
history_pages = %d
branch = %q

[[sources]]
name = "github"
provider = "github"
base_url = "http://github.example.test"
token_env = "CIVIEW_TEST_GITHUB_TOKEN"
%s
`
	env := map[string]string{"CIVIEW_TEST_GITHUB_TOKEN": " ghp_example\n", "CIVIEW_TEST_RUNNERS_TOKEN": "ghp_runners"}
	only := func(runs, pages int, branch, extra string) string {
		return fmt.Sprintf(base, runs, pages, branch, extra)
	}
	everything := func(code int, headers map[string]string) []route {
		out := []route{}
		for _, path := range []string{"/orgs/acme/repos", "/repos/solo/site", "/repos/acme/app", "/api/v1/orgs/org/repos", "/repos/acme/app/contents/.github/workflows", runsURL, "/repos/acme/app/actions/runs/3", "/repos/solo/site/contents/.github/workflows", "/repos/solo/site/contents", "/repos/solo/site/actions/runs", "/api/v1/repos/org/site/contents/.forgejo/workflows", "/api/v1/repos/org/site/actions/runs", "/api/v1/repos/org/site/actions/runs/2", "/orgs/acme/actions/runners", "/repos/solo/site/actions/runners"} {
			out = append(out, status(path, code, headers))
		}
		return out
	}
	return []collectionCase{
		{Name: "two sources with runners, through an update and an outage", Env: env, TOML: only(3, 2, "default", `orgs = ["acme"]
repos = ["solo/site"]

[[sources]]
name = "forge"
provider = "forgejo"
base_url = "http://forgejo.example.test"
orgs = ["org"]

[[runners]]
source = "github"
scope = "org:acme"
token_env = "CIVIEW_TEST_RUNNERS_TOKEN"

[[runners]]
source = "github"
scope = "repo:solo/site"
`), Steps: []collectionStep{
			{Name: "first collection", Routes: join(discovery, forge, runners, soloRoutes, []route{contents,
				{Path: runsURL, Query: "page=1&per_page=100", Token: "Bearer ghp_example", Status: 200, Headers: map[string]string{"Link": "<" + gh + runsURL + `?page=2&per_page=100>; rel="next"`}, Body: runsPage(7, ci4, ci3, ci2, bot, dep)},
				ok(runsURL, "page=2&per_page=100", runsPage(7, ci1, old)),
				jobs(2, 30), jobs(5, 45), jobs(7, 5),
			})},
			{Name: "a run finishes and a new one starts", Routes: join(discovery, forge, runners, soloRoutes, []route{contents,
				ok(runsURL, "page=1&per_page=100", runsPage(8, ghRun(9, 9, "CI", ".github/workflows/ci.yml", "main", "push", "queued", "", "2026-10-14T12:50:00Z"), ci4)),
				ok(runsURL+"/3", "", js(with(ci3, "status", "completed", "conclusion", "success", "run_attempt", 2))),
				ok("/repos/acme/app/actions/runs/3/attempts/2/jobs", "", jobsPage(1, job(31, "completed", "success", "2026-10-14T12:20:00Z", "2026-10-14T12:21:10Z"))),
				jobs(2, 30), jobs(5, 45), jobs(7, 5),
				ok("/api/v1/repos/org/site/actions/runs/2", "", js(fjRun(2, "docker.yml", "refs/heads/main", "push", "failure", 61000000000, "2026-10-14T12:10:00Z", "2026-10-14T12:10:05Z", "2026-10-14T12:11:06Z"))),
			})},
			{Name: "the providers fail", Routes: everything(500, nil)},
			{Name: "the providers answer again", Routes: join(discovery, forge, runners, soloRoutes, []route{contents,
				ok(runsURL, "", runsPage(2, ci4, ci3)),
				ok(runsURL+"/9", "", js(ghRun(9, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "cancelled", "2026-10-14T12:50:00Z"))),
				ok("/repos/acme/app/actions/runs/9/attempts/1/jobs", "", jobsPage(1, job(91, "completed", "cancelled", "", ""))),
			})},
		}},
		{Name: "a source that is refused from the start, then recovers", Env: env, TOML: only(30, 5, "default", `orgs = ["acme"]
repos = ["solo/site", "acme/app"]`), Steps: []collectionStep{
			{Name: "refused", Routes: everything(401, nil)},
			{Name: "accepted", Routes: join(discovery, soloRoutes, []route{ok("/repos/acme/app", "", js(app)), contents, ok(runsURL, "", runsPage(1, ci1)), jobs(1, 20)})},
		}},
		{Name: "discovery is rate limited until a far deadline", Env: env, TOML: only(30, 5, "default", `orgs = ["acme"]
repos = ["solo/site", "acme/app"]`), Steps: []collectionStep{
			{Name: "limited", Routes: []route{status("/orgs/acme/repos", 403, map[string]string{"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": farReset}), ok("/repos/solo/site", "", js(solo))}},
			{Name: "still cooling down", Routes: join(discovery, soloRoutes)},
		}},
		{Name: "runs are rate limited after discovery", Env: env, TOML: only(30, 5, "default", `repos = ["acme/app"]`), Steps: []collectionStep{
			{Name: "collected", Routes: []route{ok("/repos/acme/app", "", js(app)), contents, ok(runsURL, "", runsPage(1, ci1)), jobs(1, 20)}},
			{Name: "limited", Routes: []route{ok("/repos/acme/app", "", js(app)), contents, status(runsURL, 429, map[string]string{"Retry-After": "Thu, 01 Jan 2099 00:00:00 GMT"})}},
			{Name: "cooling down", Routes: []route{ok("/repos/acme/app", "", js(app)), contents, ok(runsURL, "", runsPage(1, ci1))}},
		}},
		{Name: "only workflows whose files exist, on a named branch", Env: env, TOML: only(30, 5, "main", `existing_workflows_only = true
repos = ["acme/app"]`), Steps: []collectionStep{
			{Name: "collected", Routes: []route{ok("/repos/acme/app", "", js(app)), ok("/repos/acme/app/contents/.github/workflows", "ref=main", js([]obj{entry(".github/workflows", "ci.yml", "file")})),
				ok(runsURL, "", runsPage(8, fork, ci4, ci3, ci2, bot, dep, ci1, old)), jobs(2, 30)}},
			{Name: "the file list cannot be read", Routes: []route{ok("/repos/acme/app", "", js(app)), status("/repos/acme/app/contents/.github/workflows", 403, nil), ok(runsURL, "", runsPage(8, fork, ci4, ci3, ci2, bot, dep, ci1, old))}},
		}},
		{Name: "generated dependabot workflows shown, file status unavailable, timing unavailable", Env: env, TOML: only(30, 5, "default", `show_dependabot_updates = true
repos = ["acme/app"]`), Steps: []collectionStep{
			{Name: "collected", Routes: []route{ok("/repos/acme/app", "", js(app)), status("/repos/acme/app/contents/.github/workflows", 500, nil),
				ok(runsURL, "", runsPage(8, fork, ci4, ci3, ci2, bot, dep, ci1, old)), status("/repos/acme/app/actions/runs/2/attempts/1/jobs", 403, nil), jobs(5, 45), jobs(6, 6),
				ok("/repos/acme/app/actions/runs/7/attempts/1/jobs", "", jobsPage(nil, job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z")))}},
		}},
		{Name: "all branches with a short history", Env: env, TOML: only(2, 1, "all", `repos = ["acme/app"]`), Steps: []collectionStep{
			{Name: "collected", Routes: []route{ok("/repos/acme/app", "", js(app)),
				{Path: runsURL, Status: 200, Headers: map[string]string{"Link": "<" + gh + runsURL + `?page=2&per_page=100>; rel="next"`}, Body: runsPage(50, fork, ci4, ci3, ci2, bot, dep, ci1, old)},
				jobs(4, 15), jobs(5, 45), jobs(7, 5), jobs(8, 8)}},
		}},
		{Name: "nothing observed on the branch within the page limit", Env: env, TOML: only(30, 1, "release", `repos = ["acme/app"]`), Steps: []collectionStep{
			{Name: "collected", Routes: []route{ok("/repos/acme/app", "", js(app)), ok("/repos/acme/app/contents/.github/workflows", "ref=release", "[]"),
				{Path: runsURL, Status: 200, Headers: map[string]string{"Link": "<" + gh + runsURL + `?page=2&per_page=100>; rel="next"`}, Body: runsPage(50, ci4, ci2)}}},
		}},
	}
}

func configCases() []configCase {
	source := "\n[[sources]]\nname = \"github\"\nprovider = \"github\"\nrepos = [\"acme/app\"]\n"
	viewer := func(line string) string { return "[viewer]\n" + line + "\n" + source }
	with := func(line string) string { return source + line + "\n" }
	cases := []configCase{
		{Name: "defaults", TOML: source},
		{Name: "everything set", TOML: `[viewer]
refresh_interval = "10m"
discovery_interval = "1h30m"
runner_interval = "45s"
history_runs = 100
history_pages = 20
branch = "release/1.x"

[[sources]]
name = "github"
provider = "github"
existing_workflows_only = true
show_dependabot_updates = true
token_env = "CIVIEW_GITHUB_TOKEN"
orgs = ["acme", "_under.score-d"]
users = ["sam"]
repos = ["acme/app"]

[[sources]]
name = "Forge"
provider = "forgejo"
base_url = "https://forgejo.example.net/sub"
token_file = "/run/secrets/forgejo-token"
orgs = ["org"]

[[runners]]
source = "github"
scope = "org:acme"
token_env = "CIVIEW_RUNNERS_TOKEN"

[[runners]]
source = "GITHUB"
scope = "repo:acme/app"
token_file = "/run/secrets/runners"
`},
		{Name: "runner interval ignored without runners", TOML: viewer(`runner_interval = "nonsense"`)},
		{Name: "runner interval checked with runners", TOML: viewer(`runner_interval = "1s"`) + "[[runners]]\nsource = \"github\"\nscope = \"org:acme\"\n"},
		{Name: "empty document", TOML: ""},
		{Name: "unknown top level field", TOML: "surprise = 1\n" + source},
		{Name: "unknown viewer field", TOML: viewer(`theme = "dark"`)},
		{Name: "unknown source field", TOML: with(`token = "ghp_secret_value"`)},
		{Name: "unknown runner field", TOML: source + "[[runners]]\nsource = \"github\"\nscope = \"org:acme\"\nlabels = [\"x\"]\n"},
		{Name: "syntax error", TOML: "[viewer\nbranch = \"main\"\n" + source},
		{Name: "wrong type", TOML: viewer(`history_runs = "many"`)},
		{Name: "wrong type for a list", TOML: with(`orgs = "acme"`)},
		{Name: "duplicate key", TOML: viewer("branch = \"a\"\nbranch = \"b\"")},
		{Name: "float for an integer", TOML: viewer(`history_runs = 3.5`)},
		{Name: "sources is a table", TOML: "[sources]\nname = \"github\"\n"},
	}
	for _, line := range []string{
		`refresh_interval = "4s"`, `refresh_interval = "5s"`, `refresh_interval = "24h"`, `refresh_interval = "24h1s"`, `refresh_interval = "soon"`, `refresh_interval = "90"`, `refresh_interval = ""`,
		`refresh_interval = "1h2m3.5s"`, `refresh_interval = "1500ms"`, `refresh_interval = "-10m"`, `refresh_interval = "1d"`, `refresh_interval = "0.5h"`, `refresh_interval = "10 m"`, `refresh_interval = "600000000us"`, `refresh_interval = "+10m"`, `refresh_interval = ".5m"`, `refresh_interval = "5.m"`, `refresh_interval = "1m 1s"`,
		`discovery_interval = "1s"`, `history_runs = 0`, `history_runs = 1`, `history_runs = 101`, `history_runs = -1`, `history_pages = 0`, `history_pages = 21`, `history_pages = 20`,
		`branch = ""`, `branch = "all"`, `branch = "main"`, `branch = " main"`, `branch = "-x"`, `branch = "/x"`, `branch = "x/"`, `branch = "x."`, `branch = "a..b"`, `branch = "a//b"`, `branch = "a@{b"`, `branch = "a\\b"`, `branch = "x.lock"`, `branch = "a/.b"`, `branch = "a.lock/b"`, `branch = "a b"`, `branch = "a~b"`, `branch = "a^b"`, `branch = "a:b"`, `branch = "a?b"`, `branch = "a*b"`, `branch = "a[b"`, `branch = "feature/é"`, `branch = "a\u007fb"`, `branch = "@"`, `branch = "a]b"`,
	} {
		cases = append(cases, configCase{Name: "viewer " + line, TOML: viewer(line)})
	}
	src := func(body string) string { return "[[sources]]\n" + body + "\n" }
	for _, body := range []string{
		``, `name = "  "` + "\nprovider = \"github\"\nrepos = [\"a/b\"]", `name = "x"`, `name = "x"` + "\nprovider = \"gitlab\"\nrepos = [\"a/b\"]", `name = "x"` + "\nprovider = \"forgejo\"\nrepos = [\"a/b\"]",
		"name = \"x\"\nprovider = \"github\"", "name = \"x\"\nprovider = \"github\"\norgs = [\"a/b\"]", "name = \"x\"\nprovider = \"github\"\norgs = [\"..\"]", "name = \"x\"\nprovider = \"github\"\norgs = [\"a..b\"]", "name = \"x\"\nprovider = \"github\"\norgs = [\"-a\"]",
		"name = \"x\"\nprovider = \"github\"\nusers = [\"a b\"]", "name = \"x\"\nprovider = \"github\"\nusers = [\"\"]", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a\"]", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b/c\"]", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/.\"]", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b.c_d-e\"]",
		"name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b\"]\ntoken_env = \"A\"\ntoken_file = \"/x\"", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b\"]\ntoken_env = \"1BAD\"", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b\"]\ntoken_env = \"has space\"", "name = \"x\"\nprovider = \"github\"\nrepos = [\"a/b\"]\ntoken_file = \"   \"",
	} {
		cases = append(cases, configCase{Name: "source " + strings.ReplaceAll(body, "\n", "; "), TOML: src(body)})
	}
	for _, base := range []string{"https://forgejo.example.net", "http://192.0.2.10:3000/", "https://forgejo.example.net/sub/path", "ftp://forgejo.example.net", "forgejo.example.net", "https://user:pw@forgejo.example.net", "https://forgejo.example.net?x=1", "https://forgejo.example.net#x", "https://", "mailto:x@example.net", "https://forgejo.example.net/a b", "://bad", "https://[2001:db8::1]:3000", "HTTPS://Forgejo.Example.net", "https://forgejo.example.net?", "https://forgejo.example.net/%zz"} {
		cases = append(cases, configCase{Name: "base url " + base, TOML: src(fmt.Sprintf("name = \"x\"\nprovider = \"forgejo\"\nbase_url = %q\norgs = [\"org\"]", base))})
	}
	cases = append(cases, configCase{Name: "duplicate source names", TOML: source + "[[sources]]\nname = \" GitHub \"\nprovider = \"github\"\nrepos = [\"a/b\"]\n"})
	cases = append(cases, configCase{Name: "no sources", TOML: "[viewer]\nbranch = \"main\"\n"})
	forge := source + "[[sources]]\nname = \"forge\"\nprovider = \"forgejo\"\nbase_url = \"https://forgejo.example.net\"\norgs = [\"org\"]\n"
	for _, body := range []string{
		"source = \"nope\"\nscope = \"org:acme\"", "source = \"forge\"\nscope = \"org:acme\"", "source = \"github\"\nscope = \"team:acme\"", "source = \"github\"\nscope = \"repo:acme\"", "scope = \"org:acme\"",
		"source = \"github\"\nscope = \"org:acme\"\ntoken_env = \"A\"\ntoken_file = \"/x\"", "source = \"github\"\nscope = \"org:acme\"\ntoken_env = \"bad-name\"", "source = \" GitHub \"\nscope = \"org:acme\"",
		"source = \"github\"\nscope = \"org:acme\"\n\n[[runners]]\nsource = \"GITHUB\"\nscope = \"ORG:acme\"", "source = \"github\"\nscope = \"org:acme\"\n\n[[runners]]\nsource = \"GitHub\"\nscope = \"org:ACME\"", "source = \"github\"\nscope = \"org:acme\"\n\n[[runners]]\nsource = \"github\"\nscope = \"repo:acme/app\"",
	} {
		cases = append(cases, configCase{Name: "runner " + strings.ReplaceAll(body, "\n", "; "), TOML: forge + "[[runners]]\n" + body + "\n"})
	}
	return cases
}

func startupCases() []startupCase {
	source := func(extra string) string {
		return "[[sources]]\nname = \"github\"\nprovider = \"github\"\nrepos = [\"acme/app\"]\n" + extra + "\n"
	}
	return []startupCase{
		{Name: "no credentials", TOML: source("")},
		{Name: "token from the environment", TOML: source(`token_env = "CIVIEW_TEST_TOKEN"`), Env: map[string]string{"CIVIEW_TEST_TOKEN": "ghp_example"}},
		{Name: "token variable unset", TOML: source(`token_env = "CIVIEW_TEST_UNSET_TOKEN"`)},
		{Name: "token variable blank", TOML: source(`token_env = "CIVIEW_TEST_TOKEN"`), Env: map[string]string{"CIVIEW_TEST_TOKEN": "  \n"}},
		{Name: "token from a file", TOML: source(`token_file = "{dir}/token"`), Files: map[string]string{"token": "ghp_example\n"}},
		{Name: "token file missing", TOML: source(`token_file = "{dir}/missing"`)},
		{Name: "token file empty", TOML: source(`token_file = "{dir}/token"`), Files: map[string]string{"token": " \n"}},
		{Name: "allowed hosts with a scheme", TOML: source(""), AllowedHosts: "https://ci.example.net"},
		{Name: "allowed hosts are checked before the configuration", TOML: "nonsense", AllowedHosts: "a,,b"},
		{Name: "allowed hosts", TOML: source(""), AllowedHosts: "ci.example.net, 192.0.2.10"},
		{Name: "invalid configuration", TOML: "[viewer]\nhistory_runs = 0\n" + source("")},
		{Name: "a base url the provider refuses", TOML: "[[sources]]\nname = \"github\"\nprovider = \"github\"\nbase_url = \"https://github.example.net/a/../b\"\nrepos = [\"acme/app\"]\n"},
		{Name: "a base url with an encoded slash", TOML: "[[sources]]\nname = \"forge\"\nprovider = \"forgejo\"\nbase_url = \"https://forgejo.example.net/a%2Fb\"\nrepos = [\"acme/app\"]\n"},
		{Name: "runner scope with the source token", TOML: source(`token_env = "CIVIEW_TEST_TOKEN"`) + "[[runners]]\nsource = \"github\"\nscope = \"org:acme\"\n", Env: map[string]string{"CIVIEW_TEST_TOKEN": "ghp_example"}},
		{Name: "runner scope token unset", TOML: source("") + "[[runners]]\nsource = \"github\"\nscope = \"org:acme\"\ntoken_env = \"CIVIEW_TEST_UNSET_TOKEN\"\n"},
		{Name: "runner scope token file missing", TOML: source("") + "[[runners]]\nsource = \"github\"\nscope = \"repo:acme/app\"\ntoken_file = \"{dir}/missing\"\n"},
		{Name: "runner scope token file", TOML: source("") + "[[runners]]\nsource = \"github\"\nscope = \"repo:acme/app\"\ntoken_file = \"{dir}/token\"\n", Files: map[string]string{"token": "ghp_runners"}},
		{Name: "runner source named in another case", TOML: source("") + "[[runners]]\nsource = \"GitHub\"\nscope = \"org:acme\"\n"},
	}
}

const (
	jsonType = "application/json"
	both     = "application/json, text/event-stream"
)

func rpc(name, body string) exchange {
	return exchange{Name: name, Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": both}, Body: body}
}

func tool(label, name, arguments string) exchange {
	body := fmt.Sprintf(`{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":%q,"arguments":%s}}`, name, arguments)
	return rpc("mcp "+name+" "+label, body)
}

func hosted(e exchange, host string) exchange {
	e.Host = host
	e.Name += " host " + host
	return e
}

func from(e exchange, origins ...string) exchange {
	e.Origins = origins
	e.Name += " origin " + strings.Join(origins, ",")
	return e
}

func plain(method, path string) exchange {
	return exchange{Name: method + " " + path, Method: method, Path: path}
}

func httpExchanges(overview ci.Overview) []exchange {
	key := func(name string) string {
		for _, w := range overview.Workflows {
			if w.Name == name {
				return w.Key
			}
		}
		panic("no workflow named " + name)
	}
	ping := `{"jsonrpc":"2.0","id":1,"method":"ping"}`
	out := []exchange{}
	for _, path := range []string{"/healthz", "/readyz", "/api/overview"} {
		for _, method := range []string{"GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS"} {
			out = append(out, plain(method, path))
		}
		out = append(out, hosted(plain("GET", path), "192.0.2.99:8080"), hosted(plain("GET", path), "evil.example.net"))
	}
	out = append(out, exchange{Name: "GET /api/overview from another origin", Method: "GET", Path: "/api/overview", Headers: map[string]string{"Origin": "https://evil.example.net", "Accept": "text/html"}})
	out = append(out, plain("GET", "/api/overview?x=1"), plain("GET", "/api/overview/"), plain("GET", "/healthz/"), plain("GET", "/readyz/"))
	for _, path := range []string{"/api", "/api/", "/api/unknown", "/api/docs", "/api/openapi.json", "/api/openapi.yaml", "/api/schemas/Overview.json", "/", "/workflows", "/runners", "/workflows/", "/index.html", "/assets/app.js", "/assets", "/assets/", "/missing", "/.hidden", "/assets/../index.html", "/mcp/", "/mcp/x"} {
		out = append(out, plain("GET", path))
	}
	for _, path := range []string{"/", "/workflows", "/missing", "/api/unknown", "/assets/app.js"} {
		out = append(out, plain("POST", path), plain("HEAD", path))
	}

	// The host and origin policy of MCP.
	for _, method := range []string{"GET", "HEAD", "PUT", "DELETE", "OPTIONS", "PATCH"} {
		out = append(out, plain(method, "/mcp"))
	}
	for _, host := range []string{"localhost", "localhost:8080", "LOCALHOST:9", "127.0.0.1:8080", "[::1]:8080", "[::1]", "::1", "ci.example.net", "CI.Example.Net:443", "192.0.2.10", "[2001:db8::1]:8080", "evil.example.net", "ci.example.net.evil.example", "sub.ci.example.net", "192.0.2.11", "ci.example.net:", "ci.example.net:99999", "ci.example.net:0", "ci.example.net:abc", "user@ci.example.net", "ci.example.net/x", "ci_example.net", "[2001:db8::2]"} {
		out = append(out, hosted(rpc("mcp ping", ping), host))
	}
	out = append(out, hosted(plain("GET", "/mcp"), "evil.example.net"))
	for _, origin := range []string{"http://localhost:8080", "https://localhost:8080", "HTTP://LOCALHOST:8080", "http://localhost", "http://localhost:8080/", "http://localhost:8080?", "http://localhost:8080#", "http://localhost:8080#x", "http://user@localhost:8080", "https://evil.example.net", "null", "", "localhost:8080", "ftp://localhost:8080", "http://localhost:8080/path", "http://localhost:8080?x=1", "//localhost:8080"} {
		out = append(out, from(rpc("mcp ping", ping), origin))
	}
	out = append(out, from(rpc("mcp ping", ping), "http://localhost:8080", "http://evil.example.net"))
	out = append(out, from(hosted(rpc("mcp ping", ping), "ci.example.net"), "https://ci.example.net"), from(hosted(rpc("mcp ping", ping), "ci.example.net"), "https://ci.example.net:443"))
	out = append(out, from(plain("GET", "/mcp"), "https://evil.example.net"))

	// What the endpoint accepts.
	out = append(out,
		exchange{Name: "mcp without accept", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType}, Body: ping},
		exchange{Name: "mcp accept json only", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": jsonType}, Body: ping},
		exchange{Name: "mcp accept event stream only", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": "text/event-stream"}, Body: ping},
		exchange{Name: "mcp accept anything", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": "*/*"}, Body: ping},
		exchange{Name: "mcp accept application wildcard", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": "application/*, text/*"}, Body: ping},
		exchange{Name: "mcp without content type", Method: "POST", Path: "/mcp", Headers: map[string]string{"Accept": both}, Body: ping},
		exchange{Name: "mcp text content type", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": "text/plain", "Accept": both}, Body: ping},
		exchange{Name: "mcp json with charset", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": "application/json; charset=utf-8", "Accept": both}, Body: ping},
		exchange{Name: "mcp with a session id", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": both, "Mcp-Session-Id": "abc"}, Body: ping},
		exchange{Name: "mcp with a protocol version header", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": both, "Mcp-Protocol-Version": "2025-06-18"}, Body: ping},
		exchange{Name: "mcp with an unknown protocol version header", Method: "POST", Path: "/mcp", Headers: map[string]string{"Content-Type": jsonType, "Accept": both, "Mcp-Protocol-Version": "1999-01-01"}, Body: ping},
		rpc("mcp empty body", ""),
		rpc("mcp malformed json", "{"),
		rpc("mcp not an object", `"ping"`),
		rpc("mcp empty batch", `[]`),
		rpc("mcp no method", `{"jsonrpc":"2.0","id":1}`),
		rpc("mcp wrong version", `{"jsonrpc":"1.0","id":1,"method":"ping"}`),
		rpc("mcp ping", ping),
		rpc("mcp ping string id", `{"jsonrpc":"2.0","id":"abc","method":"ping"}`),
		rpc("mcp ping null id", `{"jsonrpc":"2.0","id":null,"method":"ping"}`),
		rpc("mcp initialize", `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}`),
		rpc("mcp initialize old", `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}`),
		rpc("mcp initialize newest", `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}`),
		rpc("mcp initialize unknown version", `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}`),
		rpc("mcp initialize without params", `{"jsonrpc":"2.0","id":1,"method":"initialize"}`),
		rpc("mcp initialized notification", `{"jsonrpc":"2.0","method":"notifications/initialized"}`),
		rpc("mcp unknown notification", `{"jsonrpc":"2.0","method":"notifications/nope"}`),
		rpc("mcp tools/list", `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`),
		rpc("mcp tools/list with params", `{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}`),
		rpc("mcp tools/list with cursor", `{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":"x"}}`),
		rpc("mcp resources/list", `{"jsonrpc":"2.0","id":3,"method":"resources/list"}`),
		rpc("mcp resources/templates/list", `{"jsonrpc":"2.0","id":3,"method":"resources/templates/list"}`),
		rpc("mcp prompts/list", `{"jsonrpc":"2.0","id":3,"method":"prompts/list"}`),
		rpc("mcp logging/setLevel", `{"jsonrpc":"2.0","id":3,"method":"logging/setLevel","params":{"level":"info"}}`),
		rpc("mcp unknown method", `{"jsonrpc":"2.0","id":3,"method":"nope/nothing"}`),
		rpc("mcp batch", `[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_source_status","arguments":{"source":"github"}}}]`),
		rpc("mcp batch of notifications", `[{"jsonrpc":"2.0","method":"notifications/initialized"}]`),
		rpc("mcp tools/call unknown tool", `{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"restart","arguments":{}}}`),
		rpc("mcp tools/call without a name", `{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"arguments":{}}}`),
		rpc("mcp tools/call without params", `{"jsonrpc":"2.0","id":7,"method":"tools/call"}`),
		rpc("mcp tools/call without arguments", `{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"list_workflows"}}`),
		rpc("mcp tools/call required argument without arguments", `{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_workflow"}}`),
	)
	build, deploy, docker := key("Build"), key("Deploy"), key("Docker <image> & push")
	q := func(s string) string { return fmt.Sprintf("%q", s) }
	out = append(out,
		tool("everything", "list_workflows", `{}`),
		tool("null arguments", "list_workflows", `null`),
		tool("text arguments", "list_workflows", `"x"`),
		tool("list arguments", "list_workflows", `[1]`),
		tool("first five", "list_workflows", `{"limit":5}`),
		tool("next five", "list_workflows", `{"limit":5,"offset":5}`),
		tool("most", "list_workflows", `{"limit":100}`),
		tool("past the end", "list_workflows", `{"offset":1000}`),
		tool("limit zero", "list_workflows", `{"limit":0}`),
		tool("limit too large", "list_workflows", `{"limit":101}`),
		tool("negative offset", "list_workflows", `{"offset":-1}`),
		tool("limit as text", "list_workflows", `{"limit":"5"}`),
		tool("limit as a whole float", "list_workflows", `{"limit":2.0}`),
		tool("limit as a fraction", "list_workflows", `{"limit":2.5}`),
		tool("limit null", "list_workflows", `{"limit":null}`),
		tool("offset as text", "list_workflows", `{"offset":"1"}`),
		tool("unknown argument", "list_workflows", `{"nope":1,"also":2}`),
		tool("query words", "list_workflows", `{"query":"  JOB acme/tools  "}`),
		tool("query branch", "list_workflows", `{"query":"trunk 0"}`),
		tool("query nothing", "list_workflows", `{"query":"zzz"}`),
		tool("query as a number", "list_workflows", `{"query":5}`),
		tool("provider", "list_workflows", `{"provider":"forgejo"}`),
		tool("provider case", "list_workflows", `{"provider":"Forgejo"}`),
		tool("source", "list_workflows", `{"source":"github","limit":2}`),
		tool("repository name", "list_workflows", `{"repository":"acme/app"}`),
		tool("repository key", "list_workflows", `{"repository":"0c33"}`),
		tool("status failure", "list_workflows", `{"status":"failure"}`),
		tool("status running", "list_workflows", `{"status":"running"}`),
		tool("status nothing", "list_workflows", `{"status":"nope"}`),
		tool("combined", "list_workflows", `{"source":"github","provider":"github","repository":"acme/tools","status":"success","query":"job","limit":2,"offset":1}`),
		tool("build", "get_workflow", `{"workflow_key":`+q(build)+`}`),
		tool("deploy", "get_workflow", `{"workflow_key":`+q(deploy)+`}`),
		tool("docker", "get_workflow", `{"workflow_key":`+q(docker)+`}`),
		tool("partial", "get_workflow", `{"workflow_key":`+q(key("Job 03"))+`}`),
		tool("unknown", "get_workflow", `{"workflow_key":"nope"}`),
		tool("missing", "get_workflow", `{}`),
		tool("number", "get_workflow", `{"workflow_key":5}`),
		tool("extra", "get_workflow", `{"workflow_key":`+q(build)+`,"limit":1}`),
		tool("build", "list_runs", `{"workflow_key":`+q(build)+`}`),
		tool("build page", "list_runs", `{"workflow_key":`+q(build)+`,"limit":2,"offset":1}`),
		tool("build last page", "list_runs", `{"workflow_key":`+q(build)+`,"limit":2,"offset":2}`),
		tool("docker", "list_runs", `{"workflow_key":`+q(docker)+`}`),
		tool("partial", "list_runs", `{"workflow_key":`+q(key("Job 03"))+`}`),
		tool("unknown", "list_runs", `{"workflow_key":"nope"}`),
		tool("unknown with a bad limit", "list_runs", `{"workflow_key":"nope","limit":0}`),
		tool("missing", "list_runs", `{"limit":1}`),
		tool("everything", "get_source_status", `{}`),
		tool("github", "get_source_status", `{"source":"github"}`),
		tool("forge", "get_source_status", `{"source":"forge"}`),
		tool("unknown", "get_source_status", `{"source":"nope"}`),
		tool("page", "get_source_status", `{"limit":1,"offset":1}`),
		tool("bad limit", "get_source_status", `{"limit":1000}`),
		tool("everything", "list_runners", `{}`),
		tool("scope", "list_runners", `{"scope":"org:acme"}`),
		tool("stale scope", "list_runners", `{"scope":"repo:acme/app"}`),
		tool("empty scope", "list_runners", `{"scope":"org:empty"}`),
		tool("unknown scope", "list_runners", `{"scope":"org:nope"}`),
		tool("online", "list_runners", `{"status":"online"}`),
		tool("offline", "list_runners", `{"status":"offline","scope":"org:acme"}`),
		tool("bad status", "list_runners", `{"status":"busy"}`),
		tool("bad status and limit", "list_runners", `{"status":"busy","limit":0}`),
		tool("page", "list_runners", `{"limit":2,"offset":1}`),
		tool("last page", "list_runners", `{"limit":2,"offset":2}`),
	)
	return out
}

func unavailableExchanges() []exchange {
	out := []exchange{plain("GET", "/api/overview"), plain("HEAD", "/api/overview"), plain("GET", "/healthz"), plain("GET", "/readyz"), plain("GET", "/"), plain("GET", "/workflows"), plain("GET", "/missing"),
		hosted(rpc("mcp ping", `{"jsonrpc":"2.0","id":1,"method":"ping"}`), "ci.example.net"),
		rpc("mcp tools/list", `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`),
	}
	for _, name := range []string{"list_workflows", "get_source_status", "list_runners"} {
		out = append(out, tool("everything", name, `{}`), tool("bad limit", name, `{"limit":0}`))
	}
	out = append(out, tool("any", "get_workflow", `{"workflow_key":"x"}`), tool("any", "list_runs", `{"workflow_key":"x"}`), tool("bad status", "list_runners", `{"status":"busy"}`))
	return out
}

func emptyExchanges() []exchange {
	out := []exchange{plain("GET", "/api/overview")}
	for _, name := range []string{"list_workflows", "get_source_status", "list_runners"} {
		out = append(out, tool("everything", name, `{}`))
	}
	out = append(out, tool("any", "get_workflow", `{"workflow_key":"x"}`), tool("unknown source", "get_source_status", `{"source":"x"}`), tool("unknown scope", "list_runners", `{"scope":"x"}`))
	return out
}
