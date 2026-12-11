package main

import (
	"encoding/base64"
	"fmt"
	"strings"
	"time"

	"github.com/danielfrg/ciview/internal/ci"
	"github.com/danielfrg/ciview/internal/providers/rest"
)

const (
	gh = "http://github.example.test"
	fj = "http://forgejo.example.test"
)

type obj = map[string]any

func with(m obj, pairs ...any) obj {
	out := obj{}
	for k, v := range m {
		out[k] = v
	}
	for i := 0; i+1 < len(pairs); i += 2 {
		if pairs[i+1] == nil {
			delete(out, pairs[i].(string))
		} else {
			out[pairs[i].(string)] = pairs[i+1]
		}
	}
	return out
}

func ghRepo(id int, owner, name string) obj {
	return obj{"id": id, "name": name, "full_name": owner + "/" + name, "owner": obj{"login": owner}, "default_branch": "main", "html_url": "https://github.example.test/" + owner + "/" + name, "fork": false, "archived": false}
}

func fjRepo(id int, owner, name string) obj {
	return obj{"id": id, "name": name, "full_name": owner + "/" + name, "owner": obj{"login": owner, "username": owner}, "default_branch": "main", "html_url": fj + "/" + owner + "/" + name, "fork": false, "archived": false}
}

func ghRun(id, workflow int, name, file, branch, event, status, conclusion, created string) obj {
	return obj{"id": id, "workflow_id": workflow, "name": name, "path": file, "display_title": "Change " + fmt.Sprint(id), "head_branch": branch, "head_repository": obj{"id": 101}, "event": event, "html_url": fmt.Sprintf("https://github.example.test/acme/app/actions/runs/%d", id), "run_attempt": 1, "status": status, "conclusion": conclusion, "created_at": created, "run_started_at": created}
}

func fjRun(id int, workflow, ref, event, status string, duration int64, created, started, stopped string) obj {
	return obj{"id": id, "workflow_id": workflow, "title": "Change " + fmt.Sprint(id), "prettyref": ref, "event": event, "html_url": fmt.Sprintf("%s/org/site/actions/runs/%d", fj, id), "status": status, "duration": duration, "created": created, "started": started, "stopped": stopped}
}

func runsPage(total any, runs ...obj) string {
	if runs == nil {
		runs = []obj{}
	}
	m := obj{"workflow_runs": runs}
	if total != nil {
		m["total_count"] = total
	}
	return js(m)
}

func job(id int, status, conclusion, started, completed string) obj {
	return obj{"id": id, "status": status, "conclusion": conclusion, "started_at": started, "completed_at": completed}
}

func jobsPage(total any, jobs ...obj) string {
	m := obj{"jobs": jobs}
	if total != nil {
		m["total_count"] = total
	}
	return js(m)
}

func entry(dir, name, kind string) obj {
	return obj{"name": name, "path": dir + "/" + name, "type": kind}
}

func file(dir, name, content string) string {
	return js(obj{"type": "file", "path": dir + "/" + name, "encoding": "base64", "content": base64.StdEncoding.EncodeToString([]byte(content))})
}

func runner(id int, name, os, status string, busy bool, labels ...string) obj {
	list := []obj{}
	for _, label := range labels {
		list = append(list, obj{"name": label})
	}
	return obj{"id": id, "name": name, "os": os, "status": status, "busy": busy, "version": "2.330.0", "labels": list}
}

func ghRepository(id, owner, name string) ci.Repository {
	return ci.Repository{Key: rest.StableKey("source", "github", gh, id), Source: "source", Provider: "github", ID: id, Owner: owner, Name: name, FullName: owner + "/" + name, DefaultBranch: "main", URL: "https://github.example.test/" + owner + "/" + name}
}

func fjRepository(id, owner, name string) ci.Repository {
	return ci.Repository{Key: rest.StableKey("source", "forgejo", fj+"/api/v1", id), Source: "source", Provider: "forgejo", ID: id, Owner: owner, Name: name, FullName: owner + "/" + name, DefaultBranch: "main", URL: fj + "/" + owner + "/" + name}
}

func ok(path, query, body string) route { return route{Path: path, Query: query, Status: 200, Body: body} }

func status(path string, code int, headers map[string]string) route {
	return route{Path: path, Status: code, Headers: headers, Body: `{"message":"token=private-secret upstream detail"}`}
}

const farReset = "4070908800" // 2099-01-01T00:00:00Z

func providerCases() []providerCase {
	app := ghRepository("101", "acme", "app")
	site := fjRepository("7", "org", "site")
	sel := func(orgs, users, repos []string) *ci.Selection { return &ci.Selection{Orgs: orgs, Users: users, Repos: repos} }
	link := func(target string) map[string]string {
		return map[string]string{"Link": "<" + target + `>; rel="next"`}
	}
	terminal := func(id string, attempt int) *ci.Run {
		return &ci.Run{ID: id, WorkflowID: "9", Attempt: attempt, State: "success", Terminal: true}
	}
	ms := int64(5)
	return []providerCase{
		{Name: "github discovery joins organizations, users and repositories", Provider: "github", Base: gh, Token: "ghp_example", Routes: []route{
			{Path: "/orgs/acme/repos", Query: "page=1&per_page=100", Status: 200, Headers: link(gh + "/orgs/acme/repos?page=2&per_page=100"), Body: js([]obj{ghRepo(101, "acme", "app"), with(ghRepo(102, "acme", "fork"), "fork", true)})},
			ok("/orgs/acme/repos", "page=2&per_page=100", js([]obj{ghRepo(103, "acme", "tools"), with(ghRepo(104, "acme", "old"), "archived", true)})),
			ok("/users/sam/repos", "", js([]obj{ghRepo(201, "sam", "dotfiles")})),
			ok("/user/repos", "affiliation=owner%2Ccollaborator&page=1&per_page=100&visibility=all", js([]obj{ghRepo(201, "sam", "dotfiles"), ghRepo(202, "Sam", "private"), ghRepo(301, "other", "shared")})),
			ok("/repos/acme/app", "", js(ghRepo(101, "acme", "app"))),
			ok("/repos/solo/site", "", js(with(ghRepo(401, "solo", "site"), "full_name", nil, "html_url", "javascript:alert(1)"))),
			status("/repos/acme/secret", 403, nil),
			ok("/repos/acme/zero", "", js(with(ghRepo(0, "acme", "zero")))),
			ok("/repos/acme/odd", "", js(with(ghRepo(501, "acme", "odd"), "owner", obj{"login": "ac/me"}))),
		}, Calls: []call{
			{Op: "discover", Selection: sel([]string{"acme"}, []string{"sam", "SAM"}, []string{"acme/app", "solo/site", "acme/missing", "acme/secret", "acme/zero", "acme/odd", "a/b/c", "bad%name/x"})},
			{Op: "discover", Selection: sel([]string{"bad/org", "nobody"}, []string{"bad?user"}, nil)},
		}},
		{Name: "github discovery without a token reads public repositories only", Provider: "github", Base: gh, Routes: []route{
			ok("/users/sam/repos", "", js([]obj{ghRepo(201, "sam", "dotfiles")})),
			ok("/user/repos", "", js([]obj{ghRepo(202, "sam", "private")})),
		}, Calls: []call{{Op: "discover", Selection: sel(nil, []string{"sam"}, nil)}}},
		{Name: "github discovery stops at a rate limit and keeps what it verified", Provider: "github", Base: gh, Token: "ghp_example", Routes: []route{
			ok("/orgs/first/repos", "", js([]obj{ghRepo(101, "first", "app")})),
			status("/orgs/second/repos", 403, map[string]string{"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": farReset}),
			ok("/orgs/third/repos", "", js([]obj{ghRepo(103, "third", "app")})),
		}, Calls: []call{
			{Op: "discover", Selection: sel([]string{"first", "second", "third"}, nil, []string{"acme/app"})},
		}},
		{Name: "github discovery reports a repeated page and an unsafe next link", Provider: "github", Base: gh, Routes: []route{
			{Path: "/orgs/loop/repos", Status: 200, Headers: link(gh + "/orgs/loop/repos?page=1&per_page=100"), Body: js([]obj{ghRepo(101, "loop", "app")})},
			{Path: "/orgs/away/repos", Status: 200, Headers: link("http://other.example.test/orgs/away/repos?page=2"), Body: js([]obj{ghRepo(102, "away", "app")})},
			ok("/orgs/text/repos", "", "not json"),
			ok("/orgs/null/repos", "", "null"),
			status("/orgs/down/repos", 500, nil),
			status("/orgs/auth/repos", 401, nil),
			status("/orgs/slow/repos", 429, map[string]string{"Retry-After": "0"}),
		}, Calls: []call{
			{Op: "discover", Selection: sel([]string{"loop", "away", "text", "null", "down", "auth", "slow"}, nil, nil)},
		}},
		{Name: "github runs are normalized", Provider: "github", Base: gh, Token: "ghp_example", Routes: []route{
			{Path: "/repos/acme/app/actions/runs", Query: "page=1&per_page=100", Token: "Bearer ghp_example", Status: 200, Headers: link(gh + "/repos/acme/app/actions/runs?page=2&per_page=100"), Body: runsPage(14,
				ghRun(1, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z"),
				ghRun(2, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "failure", "2026-10-14T12:01:00Z"),
				ghRun(3, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "timed_out", "2026-10-14T12:02:00Z"),
				ghRun(4, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "startup_failure", "2026-10-14T12:03:00Z"),
				ghRun(5, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "cancelled", "2026-10-14T12:04:00Z"),
				ghRun(6, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "skipped", "2026-10-14T12:05:00Z"),
				ghRun(7, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "neutral", "2026-10-14T12:06:00Z"),
				ghRun(8, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "action_required", "2026-10-14T12:07:00Z"),
				ghRun(9, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "stale", "2026-10-14T12:08:00Z"),
				ghRun(10, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "mystery", "2026-10-14T12:09:00Z"),
				with(ghRun(11, 9, "CI", ".github/workflows/ci.yml", "feature/x", "pull_request", "queued", "", "2026-10-14T12:10:00Z"), "head_repository", obj{"id": 999}, "conclusion", nil),
				with(ghRun(12, 9, "CI", ".github/workflows/ci.yml", "main", "push", "in_progress", "", "2026-10-14T12:11:00.5Z"), "run_attempt", 3, "head_repository", nil),
			)},
			ok("/repos/acme/app/actions/runs", "page=2&per_page=100", runsPage(14,
				with(ghRun(13, 0, "", "dynamic/dependabot/dependabot-updates", "main", "dynamic", "waiting", "", "not a time"), "run_attempt", 0, "html_url", "ftp://example.com/x", "head_repository", obj{"id": 0}, "run_started_at", ""),
				with(ghRun(9007199254740993, 9007199254740995, "Big", ".github/workflows/big.yaml", "main", "schedule", "requested", "", "2026-10-14T12:13:00+02:00"), "display_title", "<b>& "),
				with(ghRun(15, 0, "", "", "main", "push", "pending", "", "2026-10-14T12:14:00Z"), "workflow_id", nil, "path", ".github/workflows/only-path.yml"),
			)),
			ok("/repos/acme/app/actions/runs", "page=3&per_page=100", `{"workflow_runs":null,"total_count":3}`),
			ok("/repos/acme/app/actions/runs", "page=4&per_page=100", runsPage(nil, with(ghRun(0, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z")))),
			ok("/repos/acme/app/actions/runs", "page=5&per_page=100", runsPage(nil, with(ghRun(20, 0, "", "", "main", "push", "completed", "success", "2026-10-14T12:00:00Z"), "workflow_id", nil))),
			ok("/repos/acme/app/actions/runs", "page=6&per_page=100", "null"),
			ok("/repos/acme/app/actions/runs", "page=7&per_page=100", "{"),
			ok("/repos/acme/app/actions/runs", "page=8&per_page=100", runsPage(nil)),
			ok("/repos/acme/app/actions/runs", "page=9&per_page=100", runsPage(500, ghRun(30, 9, "CI", ".github/workflows/ci.yml", "main", "push", "unknown_status", "", "2026-10-14T12:00:00Z"))),
			ok("/repos/acme/app/actions/runs/1", "", js(ghRun(1, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z"))),
			status("/repos/acme/app/actions/runs/401", 401, nil),
			status("/repos/acme/app/actions/runs/403", 403, nil),
			status("/repos/acme/app/actions/runs/429", 429, map[string]string{"Retry-After": "120"}),
			status("/repos/acme/app/actions/runs/500", 500, nil),
			status("/repos/acme/app/actions/runs/502", 502, map[string]string{"Retry-After": "Thu, 01 Jan 2099 00:00:00 GMT"}),
			status("/repos/acme/app/actions/runs/limited", 403, map[string]string{"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": farReset}),
			status("/repos/acme/app/actions/runs/secondary", 403, map[string]string{"Retry-After": "60"}),
			{Path: "/repos/acme/app/actions/runs/moved", Status: 302, Headers: map[string]string{"Location": gh + "/repos/acme/app/actions/runs/1"}},
			{Path: "/repos/acme/app/actions/runs/away", Status: 302, Headers: map[string]string{"Location": "http://other.example.test/repos/acme/app/actions/runs/1"}},
			{Host: "other.example.test", Path: "/repos/acme/app/actions/runs/1", Status: 200, Body: js(ghRun(666, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z"))},
		}, Calls: []call{
			{Op: "list_runs", Repository: &app, Page: 1}, {Op: "list_runs", Repository: &app, Page: 2}, {Op: "list_runs", Repository: &app, Page: 3},
			{Op: "list_runs", Repository: &app, Page: 4}, {Op: "list_runs", Repository: &app, Page: 5}, {Op: "list_runs", Repository: &app, Page: 6},
			{Op: "list_runs", Repository: &app, Page: 7}, {Op: "list_runs", Repository: &app, Page: 8}, {Op: "list_runs", Repository: &app, Page: 9},
			{Op: "list_runs", Repository: &app, Page: 0}, {Op: "list_runs", Repository: &app, Page: 10},
			{Op: "list_runs", Repository: &ci.Repository{Owner: "ac/me", Name: "app"}, Page: 1},
			{Op: "get_run", Repository: &app, ID: "1"}, {Op: "get_run", Repository: &app, ID: "401"}, {Op: "get_run", Repository: &app, ID: "403"},
			{Op: "get_run", Repository: &app, ID: "429"}, {Op: "get_run", Repository: &app, ID: "500"}, {Op: "get_run", Repository: &app, ID: "502"},
			{Op: "get_run", Repository: &app, ID: "limited"}, {Op: "get_run", Repository: &app, ID: "secondary"}, {Op: "get_run", Repository: &app, ID: "404"},
			{Op: "get_run", Repository: &app, ID: "moved"}, {Op: "get_run", Repository: &app, ID: "away"},
			{Op: "get_run", Repository: &app, ID: "../x"}, {Op: "get_run", Repository: &app, ID: ""},
		}},
		{Name: "github timing spans the jobs of one attempt", Provider: "github", Base: gh, Routes: []route{
			{Path: "/repos/acme/app/actions/runs/1/attempts/1/jobs", Query: "page=1&per_page=100", Status: 200, Headers: link(gh + "/repos/acme/app/actions/runs/1/attempts/1/jobs?page=2&per_page=100"), Body: jobsPage(3, job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z"), job(2, "completed", "skipped", "", ""))},
			ok("/repos/acme/app/actions/runs/1/attempts/1/jobs", "page=2&per_page=100", jobsPage(3, job(3, "completed", "failure", "2026-10-14T12:00:05.250Z", "2026-10-14T12:03:00.750Z"))),
			ok("/repos/acme/app/actions/runs/1/attempts/2/jobs", "", jobsPage(1, job(9, "completed", "success", "2026-10-14T13:00:00Z", "2026-10-14T13:00:30Z"))),
			ok("/repos/acme/app/actions/runs/2/attempts/1/jobs", "", jobsPage(nil, job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z"))),
			ok("/repos/acme/app/actions/runs/3/attempts/1/jobs", "", jobsPage(1, job(1, "in_progress", "", "2026-10-14T12:00:10Z", ""))),
			ok("/repos/acme/app/actions/runs/4/attempts/1/jobs", "", jobsPage(2, job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z"))),
			ok("/repos/acme/app/actions/runs/5/attempts/1/jobs", "", jobsPage(2, job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z"), job(1, "completed", "success", "2026-10-14T12:00:10Z", "2026-10-14T12:01:00Z"))),
			ok("/repos/acme/app/actions/runs/6/attempts/1/jobs", "", jobsPage(1, job(1, "completed", "cancelled", "", ""))),
			ok("/repos/acme/app/actions/runs/7/attempts/1/jobs", "", jobsPage(1, job(1, "completed", "success", "2026-10-14T12:01:00Z", "2026-10-14T12:00:00Z"))),
			ok("/repos/acme/app/actions/runs/8/attempts/1/jobs", "", `{"total_count":0,"jobs":null}`),
			ok("/repos/acme/app/actions/runs/10/attempts/1/jobs", "", jobsPage(0)),
			status("/repos/acme/app/actions/runs/9/attempts/1/jobs", 500, nil),
		}, Calls: []call{
			{Op: "enrich", Repository: &app, Run: terminal("1", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("1", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("1", 2)},
			{Op: "enrich", Repository: &app, Run: terminal("1", 0)},
			{Op: "enrich", Repository: &app, Run: terminal("2", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("3", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("4", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("5", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("6", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("7", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("8", 1)},
			{Op: "enrich", Repository: &app, Run: terminal("10", 1)},
			{Op: "enrich", Repository: &app, Run: &ci.Run{ID: "9", WorkflowID: "9", Attempt: 1, State: "failure", Terminal: true, DurationMS: &ms, DurationKind: "old"}},
			{Op: "enrich", Repository: &app, Run: &ci.Run{ID: "11", WorkflowID: "9", Attempt: 1, State: "running", DurationMS: &ms, DurationKind: "old"}},
			{Op: "enrich", Repository: &app, Run: terminal("a/b", 1)},
		}},
		{Name: "github workflow files come from the branch", Provider: "github", Base: gh, Routes: []route{
			ok("/repos/acme/app/contents/.github/workflows", "ref=main", js([]obj{entry(".github/workflows", "ci.yml", "file"), entry(".github/workflows", "release.yaml", "file"), entry(".github/workflows", "README.md", "file"), entry(".github/workflows", "scripts", "dir")})),
			ok("/repos/acme/app/contents", "ref=empty", js([]obj{entry("", "README.md", "file")})),
			ok("/repos/acme/app/contents/.github/workflows", "ref=moved", js([]obj{{"name": "ci.yml", "path": "elsewhere/ci.yml", "type": "file"}})),
			ok("/repos/acme/app/contents/.github/workflows", "ref=single", js(entry(".github/workflows", "ci.yml", "file"))),
			ok("/repos/acme/app/contents/.github/workflows", "ref=null", "null"),
			ok("/repos/acme/app/contents/.github/workflows", "ref=feature%2Fx+y", js([]obj{entry(".github/workflows", "ci.yml", "file")})),
			ok("/repos/acme/app/contents", "ref=rootnull", "null"),
			{Path: "/repos/acme/app/contents/.github/workflows", Query: "ref=denied", Status: 403, Body: "{}"},
		}, Calls: []call{
			{Op: "workflow_files", Repository: &app, Branch: "main"},
			{Op: "workflow_files", Repository: &app, Branch: "empty"},
			{Op: "workflow_files", Repository: &app, Branch: "gone"},
			{Op: "workflow_files", Repository: &app, Branch: "moved"},
			{Op: "workflow_files", Repository: &app, Branch: "single"},
			{Op: "workflow_files", Repository: &app, Branch: "null"},
			{Op: "workflow_files", Repository: &app, Branch: "feature/x y"},
			{Op: "workflow_files", Repository: &app, Branch: "rootnull"},
			{Op: "workflow_files", Repository: &app, Branch: "denied"},
			{Op: "workflow_files", Repository: &app, Branch: "  "},
		}},
		{Name: "github runners are listed by scope", Provider: "github", Base: gh, Token: "ghp_runners", Routes: []route{
			{Path: "/orgs/acme/actions/runners", Query: "per_page=100", Status: 200, Headers: link(gh + "/orgs/acme/actions/runners?per_page=100&page=2"), Body: js(obj{"total_count": 3, "runners": []obj{runner(2, "zeta", "Linux", "online", true, "self-hosted", "linux", ""), runner(1, "alpha", "macOS", "offline", false)}})},
			ok("/orgs/acme/actions/runners", "per_page=100&page=2", js(obj{"total_count": 3, "runners": []obj{with(runner(3, "alpha", "Linux", "online", false, "gpu"), "version", nil)}})),
			ok("/repos/acme/app/actions/runners", "", js(obj{"total_count": 0, "runners": []obj{}})),
			ok("/orgs/odd/actions/runners", "", js(obj{"runners": []obj{runner(4, "odd", "Linux", "busy", false)}})),
			ok("/orgs/unnamed/actions/runners", "", js(obj{"runners": []obj{runner(5, "", "Linux", "online", false)}})),
			ok("/orgs/zero/actions/runners", "", js(obj{"runners": []obj{runner(0, "zero", "Linux", "online", false)}})),
			ok("/orgs/bare/actions/runners", "", `{}`),
			{Path: "/orgs/loop/actions/runners", Status: 200, Headers: link(gh + "/orgs/loop/actions/runners?per_page=100"), Body: js(obj{"runners": []obj{runner(6, "loop", "Linux", "online", false)}})},
			status("/orgs/denied/actions/runners", 403, nil),
			status("/orgs/auth/actions/runners", 401, nil),
			status("/orgs/limited/actions/runners", 429, map[string]string{"Retry-After": "120"}),
			status("/orgs/broken/actions/runners", 500, nil),
		}, Calls: []call{
			{Op: "list_runners", Target: &target{Org: "acme"}}, {Op: "list_runners", Target: &target{Repo: "acme/app"}},
			{Op: "list_runners", Target: &target{Org: "odd"}}, {Op: "list_runners", Target: &target{Org: "unnamed"}}, {Op: "list_runners", Target: &target{Org: "zero"}},
			{Op: "list_runners", Target: &target{Org: "bare"}}, {Op: "list_runners", Target: &target{Org: "loop"}},
			{Op: "list_runners", Target: &target{Org: "denied"}}, {Op: "list_runners", Target: &target{Org: "auth"}}, {Op: "list_runners", Target: &target{Org: "limited"}},
			{Op: "list_runners", Target: &target{Org: "broken"}}, {Op: "list_runners", Target: &target{Org: "missing"}},
			{Op: "list_runners", Target: &target{}}, {Op: "list_runners", Target: &target{Org: "a", Repo: "b/c"}}, {Op: "list_runners", Target: &target{Repo: "noslash"}}, {Op: "list_runners", Target: &target{Org: "a/b"}},
		}},
		{Name: "github conditional requests reuse an unchanged page", Provider: "github", Base: gh, Routes: []route{
			{Path: "/repos/acme/app/actions/runs", Status: 200, ETag: `W/"abc"`, Body: runsPage(1, ghRun(1, 9, "CI", ".github/workflows/ci.yml", "main", "push", "completed", "success", "2026-10-14T12:00:00Z"))},
			{Path: "/repos/acme/app/actions/runs/1", Status: 304},
		}, Calls: []call{
			{Op: "list_runs", Repository: &app, Page: 1}, {Op: "list_runs", Repository: &app, Page: 1}, {Op: "get_run", Repository: &app, ID: "1"},
		}},
		{Name: "github under a path prefix stays inside it", Provider: "github", Base: gh + "/api/v3/", Token: "ghp_example", Routes: []route{
			{Path: "/api/v3/orgs/acme/repos", Status: 200, Headers: link(gh + "/orgs/acme/repos?page=2"), Body: js([]obj{ghRepo(101, "acme", "app")})},
			{Path: "/api/v3/orgs/near/repos", Status: 200, Headers: link(gh + "/api/v3x/orgs/near/repos?page=2"), Body: js([]obj{ghRepo(102, "near", "app")})},
			{Path: "/api/v3/orgs/rel/repos", Query: "page=1&per_page=100", Status: 200, Headers: map[string]string{"Link": `<?page=2&per_page=100>; rel="next"`}, Body: js([]obj{ghRepo(103, "rel", "app")})},
			ok("/api/v3/orgs/rel/repos", "page=2&per_page=100", js([]obj{ghRepo(104, "rel", "tools")})),
			{Path: "/api/v3/repos/acme/app/actions/runs/out", Status: 302, Headers: map[string]string{"Location": gh + "/elsewhere"}},
		}, Calls: []call{
			{Op: "discover", Selection: sel([]string{"acme", "near", "rel"}, nil, nil)},
			{Op: "get_run", Repository: &app, ID: "out"},
		}},
		{Name: "github that cannot be reached is unavailable", Provider: "github", Base: gh, Token: "ghp_example", Down: true, Calls: []call{
			{Op: "discover", Selection: sel([]string{"acme"}, nil, []string{"acme/app"})},
			{Op: "list_runs", Repository: &app, Page: 1}, {Op: "get_run", Repository: &app, ID: "1"}, {Op: "enrich", Repository: &app, Run: terminal("1", 1)},
			{Op: "workflow_files", Repository: &app, Branch: "main"}, {Op: "list_runners", Target: &target{Org: "acme"}},
		}},
		{Name: "a base URL that is not an instance root is refused", Provider: "github", Base: gh + "?token=x"},
		{Name: "a forgejo base URL with a fragment is refused", Provider: "forgejo", Base: fj + "/#x"},
		{Name: "forgejo discovery pages by the instance's size", Provider: "forgejo", Base: fj, Token: "fj_example", Routes: []route{
			{Path: "/api/v1/orgs/org/repos", Query: "limit=50&page=1", Token: "token fj_example", Status: 200, Headers: map[string]string{"X-Total-Count": "5"}, Body: js([]obj{fjRepo(7, "org", "site"), fjRepo(8, "org", "docs")})},
			{Path: "/api/v1/orgs/org/repos", Query: "limit=50&page=2", Status: 200, Headers: map[string]string{"X-Total-Count": "5"}, Body: js([]obj{fjRepo(9, "org", "infra"), with(fjRepo(10, "org", "mirror"), "fork", true)})},
			{Path: "/api/v1/orgs/org/repos", Query: "limit=50&page=3", Status: 200, Headers: map[string]string{"X-Total-Count": "5"}, Body: js([]obj{fjRepo(11, "org", "tools")})},
			ok("/api/v1/users/sam/repos", "", js([]obj{with(fjRepo(21, "sam", "notes"), "owner", obj{"username": "sam"}), fjRepo(7, "org", "site")})),
			ok("/api/v1/user/repos", "", js([]obj{fjRepo(99, "sam", "never")})),
			ok("/api/v1/repos/org/site", "", js(fjRepo(7, "org", "site"))),
			{Path: "/api/v1/orgs/short/repos", Query: "limit=50&page=1", Status: 200, Headers: map[string]string{"X-Total-Count": "3"}, Body: js([]obj{fjRepo(31, "short", "a")})},
			{Path: "/api/v1/orgs/short/repos", Query: "limit=50&page=2", Status: 200, Headers: map[string]string{"X-Total-Count": "3"}, Body: "[]"},
		}, Calls: []call{
			{Op: "discover", Selection: sel([]string{"org"}, []string{"sam"}, []string{"org/site", "org/gone"})},
			{Op: "discover", Selection: sel([]string{"short"}, nil, nil)},
		}},
		{Name: "forgejo runs are normalized", Provider: "forgejo", Base: fj + "/", Token: "fj_example", Routes: []route{
			{Path: "/api/v1/repos/org/site/actions/runs", Query: "limit=50&page=1", Status: 200, Body: runsPage(9,
				fjRun(1, "docker.yml", "refs/heads/main", "push", "success", 90500000000, "2026-10-14T12:00:00Z", "2026-10-14T12:00:05Z", "2026-10-14T12:01:35.5Z"),
				fjRun(2, "docker.yml", "refs/heads/main", "push", "failure", 0, "2026-10-14T12:01:00Z", "2026-10-14T12:01:05Z", "2026-10-14T12:02:00Z"),
				fjRun(3, "docker.yml", "refs/pull/5/head", "pull_request", "cancelled", 1999999, "2026-10-14T12:02:00Z", "", ""),
				fjRun(4, "docker.yml", "v1.0", "push", "skipped", -5, "2026-10-14T12:03:00Z", "0001-01-01T00:00:00Z", "1970-01-01T00:00:00Z"),
			)},
			ok("/api/v1/repos/org/site/actions/runs", "limit=50&page=2", runsPage(9,
				fjRun(5, "lint.yaml", "refs/heads/main", "schedule", "waiting", 0, "2026-10-14T12:04:00Z", "", ""),
				fjRun(6, "lint.yaml", "refs/heads/main", "push", "running", 5000000000, "2026-10-14T12:05:00Z", "2026-10-14T12:05:01Z", "2026-10-14T12:06:00Z"),
				fjRun(7, "lint.yaml", "refs/heads/main", "push", "blocked", 0, "2026-10-14T12:06:00Z", "", ""),
				fjRun(8, "lint.yaml", "refs/heads/main", "push", "unknown", 0, "2026-10-14T12:07:00Z", "", ""),
			)),
			ok("/api/v1/repos/org/site/actions/runs", "limit=50&page=3", runsPage(9, with(fjRun(9, "lint.yaml", "refs/heads/main", "push", "novel", 0, "2026-10-14T12:08:00Z", "", ""), "duration", nil))),
			ok("/api/v1/repos/org/site/actions/runs", "limit=50&page=4", runsPage(nil, fjRun(10, "", "refs/heads/main", "push", "success", 0, "2026-10-14T12:08:00Z", "", ""))),
			ok("/api/v1/repos/org/site/actions/runs", "limit=50&page=5", `{"workflow_runs":null}`),
			ok("/api/v1/repos/org/site/actions/runs/1", "", js(fjRun(1, "docker.yml", "refs/heads/main", "push", "success", 90500000000, "2026-10-14T12:00:00Z", "2026-10-14T12:00:05Z", "2026-10-14T12:01:35.5Z"))),
			status("/api/v1/repos/org/site/actions/runs/2", 500, nil),
		}, Calls: []call{
			{Op: "list_runs", Repository: &site, Page: 1}, {Op: "list_runs", Repository: &site, Page: 2}, {Op: "list_runs", Repository: &site, Page: 3},
			{Op: "list_runs", Repository: &site, Page: 4}, {Op: "list_runs", Repository: &site, Page: 5}, {Op: "list_runs", Repository: &site, Page: 6}, {Op: "list_runs", Repository: &site, Page: -1},
			{Op: "get_run", Repository: &site, ID: "1"}, {Op: "get_run", Repository: &site, ID: "2"}, {Op: "get_run", Repository: &site, ID: "3"},
			{Op: "enrich", Repository: &site, Run: terminal("1", 1)},
		}},
		{Name: "forgejo workflow titles are optional", Provider: "forgejo", Base: fj, Token: "fj_example", Routes: []route{
			ok("/api/v1/repos/org/site/contents/.gitea/workflows", "ref=main", js([]obj{entry(".gitea/workflows", "docker.yml", "file"), entry(".gitea/workflows", "number.yml", "file"), entry(".gitea/workflows", "twice.yml", "file"), entry(".gitea/workflows", "two.yml", "file"), entry(".gitea/workflows", "long.yml", "file"), entry(".gitea/workflows", "plain.yaml", "file"), entry(".gitea/workflows", "list.yml", "file"), entry(".gitea/workflows", "raw.yml", "file"), entry(".gitea/workflows", "gone.yml", "file"), entry(".gitea/workflows", "padded.yml", "file"), entry(".gitea/workflows", "notes.txt", "file"), entry(".gitea/workflows", "lines.yml", "file"), entry(".gitea/workflows", "quoted.yml", "file"), entry(".gitea/workflows", "anchor.yml", "file")})),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/docker.yml", "", file(".gitea/workflows", "docker.yml", "name: Docker image\non: [push]\njobs: {}\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/number.yml", "", file(".gitea/workflows", "number.yml", "name: 42\non: push\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/twice.yml", "", file(".gitea/workflows", "twice.yml", "name: One\nname: Two\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/two.yml", "", file(".gitea/workflows", "two.yml", "name: First\n---\nname: Second\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/long.yml", "", file(".gitea/workflows", "long.yml", "name: "+strings.Repeat("x", 257)+"\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/plain.yaml", "", file(".gitea/workflows", "plain.yaml", "on: push\njobs: {}\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/list.yml", "", file(".gitea/workflows", "list.yml", "- name: Listed\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/raw.yml", "", js(obj{"type": "file", "path": ".gitea/workflows/raw.yml", "encoding": "utf-8", "content": "name: Raw\n"})),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/padded.yml", "", file(".gitea/workflows", "padded.yml", "name: \"  Padded title  \"\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/lines.yml", "", file(".gitea/workflows", "lines.yml", "name: \"two\\nlines\"\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/quoted.yml", "", file(".gitea/workflows", "quoted.yml", "'on': push\nname: 'true'\n")),
			ok("/api/v1/repos/org/site/contents/.gitea/workflows/anchor.yml", "", file(".gitea/workflows", "anchor.yml", "name: &title Anchored\nother: *title\n")),
			ok("/api/v1/repos/org/site/contents/.forgejo/workflows", "ref=release", js([]obj{entry(".forgejo/workflows", "a.yml", "file"), entry(".forgejo/workflows", "b.yml", "file"), entry(".forgejo/workflows", "c.yml", "file")})),
			ok("/api/v1/repos/org/site/contents/.forgejo/workflows/a.yml", "", file(".forgejo/workflows", "a.yml", "name: A\n")),
			status("/api/v1/repos/org/site/contents/.forgejo/workflows/b.yml", 429, nil),
			ok("/api/v1/repos/org/site/contents/.forgejo/workflows/c.yml", "", file(".forgejo/workflows", "c.yml", "name: C\n")),
			ok("/api/v1/repos/org/site/contents", "ref=bare", "[]"),
			ok("/api/v1/repos/org/site/contents/.github/workflows", "ref=legacy", js([]obj{entry(".github/workflows", "ci.yml", "file")})),
			ok("/api/v1/repos/org/site/contents/.github/workflows/ci.yml", "", file(".github/workflows", "ci.yml", "name: Legacy\n")),
		}, Calls: []call{
			{Op: "workflow_catalog", Repository: &site, Branch: "main"},
			{Op: "workflow_catalog", Repository: &site, Branch: "release"},
			{Op: "workflow_catalog", Repository: &site, Branch: "bare"},
			{Op: "workflow_catalog", Repository: &site, Branch: "legacy"},
			{Op: "workflow_catalog", Repository: &site, Branch: "gone"},
			{Op: "workflow_files", Repository: &site, Branch: "main"},
		}},
	}
}

func at(minutes int) time.Time {
	return time.Date(2026, 10, 14, 12, 0, 0, 0, time.UTC).Add(time.Duration(minutes) * time.Minute)
}

func ptr[T any](v T) *T { return &v }

func overviewCases() []overviewCase {
	app := ci.Repository{Key: "github/12", Source: "github", Provider: "github", ID: "12", Owner: "acme", Name: "app", FullName: "acme/app", DefaultBranch: "main", URL: "https://github.example.test/acme/app"}
	forge := ci.Repository{Key: "forge/repo", Source: "forge", Provider: "forgejo", ID: "3", Owner: "org", Name: "site", FullName: "org/site", DefaultBranch: "main"}
	sample := []ci.Run{
		{ID: "1", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(60), State: "success", Terminal: true, DurationMS: ptr(int64(9100)), DurationKind: "execution"},
		{ID: "2", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(120), State: "canceled", Terminal: true},
		{ID: "3", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(180), State: "failure", Terminal: true},
		{ID: "4", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(240), State: "running"},
		{ID: "5", WorkflowID: "wf", WorkflowName: "checks", Branch: "feature", CreatedAt: at(300), State: "success", Terminal: true},
		{ID: "6", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(360), State: "success", Terminal: true},
		{ID: "6", WorkflowID: "wf", WorkflowName: "checks", Branch: "main", CreatedAt: at(360), Attempt: 2, State: "running"},
	}
	pulls := func(branch string) []ci.Run {
		return []ci.Run{
			{ID: "push", WorkflowID: "checks", Branch: branch, Event: "push", CreatedAt: at(0), Terminal: true, State: "success", DurationMS: ptr(int64(500)), DurationKind: "job_span"},
			{ID: "local-pr", WorkflowID: "checks", Branch: branch, HeadRepositoryID: "12", Event: "pull_request", CreatedAt: at(1), Terminal: true, State: "success", DurationMS: ptr(int64(1000)), DurationKind: "job_span"},
			{ID: "fork-pr", WorkflowID: "checks", Branch: branch, HeadRepositoryID: "99", Event: "pull_request", URL: "https://github.example.test/acme/app/actions/runs/3", CreatedAt: at(2), Terminal: true, State: "failure", DurationMS: ptr(int64(9000)), DurationKind: "job_span"},
			{ID: "unknown-pr", WorkflowID: "checks", Branch: branch, Event: "pull_request", CreatedAt: at(3), Terminal: true, State: "attention"},
		}
	}
	urls := []ci.Run{
		{ID: "old", WorkflowID: "checks", WorkflowURL: "https://github.example.test/acme/app/actions/workflows/old.yml", CreatedAt: at(0)},
		{ID: "known", WorkflowID: "checks", WorkflowURL: "https://github.example.test/acme/app/actions/workflows/check.yml", CreatedAt: at(1)},
		{ID: "latest", WorkflowID: "checks", URL: "https://github.example.test/acme/app/actions/runs/9", CreatedAt: at(2)},
		{ID: "other", WorkflowID: "other", WorkflowName: "Zeta", WorkflowURL: "https://github.example.test/acme/app/actions/workflows/other.yml", CreatedAt: at(3)},
		{ID: "unknown", WorkflowID: "unknown", URL: "https://github.example.test/acme/app/actions/runs/10", CreatedAt: at(4)},
		{ID: "b", WorkflowID: "ties", CreatedAt: at(5), Terminal: true, State: "skipped"},
		{ID: "a", WorkflowID: "ties", CreatedAt: at(5), Terminal: true, State: "neutral", StartedAt: ptr(time.Date(2026, 10, 14, 14, 5, 0, 0, time.FixedZone("", 7200))), FinishedAt: ptr(at(6))},
	}
	files := func(file string) []ci.Run {
		return []ci.Run{{ID: "1", WorkflowID: "test", WorkflowFile: file, Branch: "main", State: "success", Terminal: true}}
	}
	forgeRuns := []ci.Run{}
	for i, name := range []string{"docker.yml", "other.yml", "removed.yml"} {
		forgeRuns = append(forgeRuns, ci.Run{ID: fmt.Sprint(i + 1), WorkflowID: name, WorkflowFile: name, WorkflowName: name, Branch: "main", State: "success", Terminal: true, URL: "http://forgejo.example.test/org/site/actions/runs/1"})
	}
	forgeSnap := snap{Repository: forge, Runs: forgeRuns, WorkflowFilesBranch: "main", WorkflowFiles: []string{"docker.yml", "other.yml"}, WorkflowNames: map[string]string{"docker.yml": "Docker", "other.yml": "Docker"}}
	one := func(keys ...ci.RepositoryKey) ci.Inventory {
		return ci.Inventory{Sources: []ci.SourceState{{Name: "github", Provider: "github", State: "healthy", Repositories: keys}}}
	}
	healthy := ci.Health{State: "healthy", LastAttemptAt: at(400), LastSuccessAt: ptr(at(400))}
	asOf := at(500)
	cases := []overviewCase{
		{Name: "active inventory and honest sample metrics", HistoryRuns: 5, Branch: "default", RefreshSeconds: 60,
			Inventory: ci.Inventory{Sources: []ci.SourceState{{Name: "github", Provider: "github", State: "partial", Repositories: []ci.RepositoryKey{"github/12", "loading", "github/12"}, Issues: []ci.Issue{{Repository: "acme/private", Kind: "unavailable", Message: "Permission denied"}}, LastDiscoveryAt: ptr(time.Date(2026, 10, 14, 14, 0, 0, 0, time.FixedZone("", 7200)))}}},
			Snapshots: []snap{{Repository: app, Runs: sample, Coverage: ci.Coverage{Partial: true, FetchedRuns: 7, OldestFetchedAt: ptr(at(60))}, Health: ci.Health{State: "stale", Message: "provider unavailable", LastAttemptAt: at(400), LastSuccessAt: ptr(at(300)), RetryAt: ptr(at(460))}}, {Repository: ci.Repository{Key: "removed", Source: "github"}, Runs: []ci.Run{{WorkflowID: "old", ID: "old"}}}}},
		{Name: "same repository name in two sources", HistoryRuns: 30, Branch: "all", RefreshSeconds: 90,
			Inventory: ci.Inventory{Sources: []ci.SourceState{{Name: "b", Repositories: []ci.RepositoryKey{"source-b/repo"}}, {Name: "a", Repositories: []ci.RepositoryKey{"source-a/repo"}}}},
			Snapshots: []snap{
				{Repository: ci.Repository{Key: "source-a/repo", Source: "a", FullName: "same/app", DefaultBranch: "main"}, Runs: []ci.Run{{ID: "1", WorkflowID: "wf", WorkflowName: "build", Branch: "main", CreatedAt: at(0), State: "skipped", Terminal: true}}},
				{Repository: ci.Repository{Key: "source-b/repo", Source: "b", FullName: "same/app", DefaultBranch: "main"}, Runs: []ci.Run{{ID: "1", WorkflowID: "wf", WorkflowName: "build", Branch: "main", CreatedAt: at(0), State: "skipped", Terminal: true}}},
			}},
		{Name: "workflow url uses the newest known in its group", HistoryRuns: 3, Branch: "all", RefreshSeconds: 60, Inventory: one("github/12"), Snapshots: []snap{{Repository: app, Runs: urls, Health: healthy}}},
		{Name: "no history limit", HistoryRuns: 0, Branch: "all", RefreshSeconds: 1, Inventory: one("github/12"), Snapshots: []snap{{Repository: app, Runs: sample, Health: healthy}}},
		{Name: "forgejo titles on the default branch", HistoryRuns: 30, Branch: "default", RefreshSeconds: 60, Inventory: ci.Inventory{Sources: []ci.SourceState{{Name: "forge", Provider: "forgejo", Repositories: []ci.RepositoryKey{"forge/repo"}}}}, Snapshots: []snap{forgeSnap}},
		{Name: "forgejo titles on another branch", HistoryRuns: 30, Branch: "release", RefreshSeconds: 60, Inventory: ci.Inventory{Sources: []ci.SourceState{{Name: "forge", Provider: "forgejo", Repositories: []ci.RepositoryKey{"forge/repo"}}}}, Snapshots: []snap{forgeSnap}},
		{Name: "forgejo titles on all branches", HistoryRuns: 30, Branch: "all", RefreshSeconds: 60, Inventory: ci.Inventory{Sources: []ci.SourceState{{Name: "forge", Provider: "forgejo", Repositories: []ci.RepositoryKey{"forge/repo"}}}}, Snapshots: []snap{forgeSnap}},
		{Name: "runners and no sources", HistoryRuns: 30, Branch: "default", RefreshSeconds: 600, HasRunners: true, Runners: []ci.RunnerScope{{Scope: "org:acme", Source: "github", State: "healthy", AsOf: &asOf, LastAttemptAt: &asOf, Runners: []ci.Runner{{ID: "7", Name: "r1", Status: "online", Busy: true}}}, {Scope: "repo:acme/app", Source: "github", State: "loading"}}},
		{Name: "a runner reader with nothing configured", HistoryRuns: 30, Branch: "default", RefreshSeconds: 600, HasRunners: true},
		{Name: "nothing at all", HistoryRuns: 30, Branch: "default", RefreshSeconds: 600},
	}
	for _, scope := range []string{"default", "release", "all"} {
		branch := "main"
		if scope == "release" {
			branch = "release"
		}
		cases = append(cases, overviewCase{Name: "pull request provenance in scope " + scope, HistoryRuns: 10, Branch: scope, RefreshSeconds: 60, Inventory: one("github/12"), Snapshots: []snap{{Repository: app, Runs: pulls(branch), Health: healthy}}})
	}
	for _, tc := range []struct{ name, scope, catalog, file string }{
		{"present", "default", "main", ".github/workflows/test.yml"}, {"removed", "default", "main", ".github/workflows/check.yml"},
		{"unchecked", "default", "", ".github/workflows/check.yml"}, {"another branch", "release", "main", ".github/workflows/check.yml"},
		{"all branches", "all", "main", ".github/workflows/check.yml"}, {"generated", "default", "main", "dynamic/dependabot/dependabot-updates"}, {"missing identity", "default", "main", ""},
	} {
		runs := files(tc.file)
		if tc.scope == "release" {
			runs[0].Branch = "release"
		}
		cases = append(cases, overviewCase{Name: "workflow file " + tc.name, HistoryRuns: 30, Branch: tc.scope, RefreshSeconds: 60, Inventory: one("github/12"), Snapshots: []snap{{Repository: app, Runs: runs, WorkflowFiles: []string{".github/workflows/test.yml"}, WorkflowFilesBranch: tc.catalog, Health: healthy}}})
	}
	return cases
}

// The state behind the recorded HTTP and MCP exchanges: two sources, enough workflows to page
// through, a source with more issues than a tool reports, and runner scopes in every state.
func exchangeOverview() overviewCase {
	app := ci.Repository{Key: "0a11", Source: "github", Provider: "github", ID: "101", Owner: "acme", Name: "app", FullName: "acme/app", DefaultBranch: "main", URL: "https://github.example.test/acme/app"}
	tools := ci.Repository{Key: "0b22", Source: "github", Provider: "github", ID: "103", Owner: "acme", Name: "tools", FullName: "acme/tools", DefaultBranch: "trunk", URL: "https://github.example.test/acme/tools"}
	site := ci.Repository{Key: "0c33", Source: "forge", Provider: "forgejo", ID: "7", Owner: "org", Name: "site", FullName: "org/site", DefaultBranch: "main", URL: "http://forgejo.example.test/org/site"}
	run := func(id int, workflow, name, file, branch, state string, terminal bool, minute int, ms *int64) ci.Run {
		r := ci.Run{ID: fmt.Sprint(id), WorkflowID: workflow, WorkflowName: name, WorkflowFile: file, WorkflowURL: "https://github.example.test/acme/app/actions/workflows/" + strings.TrimPrefix(file, ".github/workflows/"), Title: fmt.Sprintf("Change <%d> & more", id), Branch: branch, HeadRepositoryID: "101", Event: "push", URL: fmt.Sprintf("https://github.example.test/acme/app/actions/runs/%d", id), Attempt: 1, State: state, Terminal: terminal, RawStatus: "completed", RawConclusion: state, CreatedAt: at(minute), StartedAt: ptr(at(minute))}
		if ms != nil {
			r.DurationMS, r.DurationKind, r.FinishedAt = ms, "job_span", ptr(at(minute).Add(time.Duration(*ms)*time.Millisecond))
		}
		if !terminal {
			r.RawStatus, r.RawConclusion = "in_progress", ""
		}
		return r
	}
	appRuns := []ci.Run{
		run(1, "9", "Build", ".github/workflows/build.yml", "main", "success", true, 0, ptr(int64(61500))),
		run(2, "9", "Build", ".github/workflows/build.yml", "main", "failure", true, 10, ptr(int64(30000))),
		run(3, "9", "Build", ".github/workflows/build.yml", "main", "canceled", true, 20, nil),
		run(4, "9", "Build", ".github/workflows/build.yml", "main", "success", true, 30, ptr(int64(59000))),
		run(4, "9", "Build", ".github/workflows/build.yml", "main", "failure", true, 30, ptr(int64(1))),
		run(5, "10", "Deploy", ".github/workflows/deploy.yml", "main", "success", true, 5, ptr(int64(120000))),
		run(6, "10", "Deploy", ".github/workflows/deploy.yml", "main", "running", false, 40, nil),
		run(7, "11", "", ".github/workflows/lint.yml", "main", "queued", false, 41, nil),
	}
	appRuns[4].Attempt = 2
	toolRuns := []ci.Run{}
	for i := 1; i <= 22; i++ {
		state := []string{"success", "failure", "skipped", "neutral", "attention", "unknown"}[i%6]
		r := run(100+i, fmt.Sprintf("job-%02d", i), fmt.Sprintf("Job %02d", i), fmt.Sprintf(".github/workflows/job-%02d.yml", i), "trunk", state, true, i, ptr(int64(i*1000)))
		r.HeadRepositoryID, r.URL = "103", fmt.Sprintf("https://github.example.test/acme/tools/actions/runs/%d", 100+i)
		toolRuns = append(toolRuns, r)
	}
	siteRuns := []ci.Run{
		{ID: "1", WorkflowID: "docker.yml", WorkflowName: "docker.yml", WorkflowFile: "docker.yml", WorkflowURL: "http://forgejo.example.test/org/site/actions?workflow=docker.yml", Title: "Publish", Branch: "main", Event: "push", URL: "http://forgejo.example.test/org/site/actions/runs/1", Attempt: 1, State: "failure", Terminal: true, RawStatus: "failure", CreatedAt: at(3), StartedAt: ptr(at(3)), FinishedAt: ptr(at(5)), DurationMS: ptr(int64(90500)), DurationKind: "execution"},
		{ID: "2", WorkflowID: "gone.yml", WorkflowName: "gone.yml", WorkflowFile: "gone.yml", Title: "Old", Branch: "main", Event: "schedule", Attempt: 1, State: "success", Terminal: true, RawStatus: "success", CreatedAt: at(1)},
	}
	issues := []ci.Issue{}
	for i := 1; i <= 25; i++ {
		issues = append(issues, ci.Issue{Repository: fmt.Sprintf("org/repo-%02d", i), Kind: "permission", Message: "provider permission denied"})
	}
	asOf, earlier := at(500), at(440)
	return overviewCase{Name: "exchanges", HistoryRuns: 30, Branch: "default", RefreshSeconds: 600, HasRunners: true,
		Inventory: ci.Inventory{Sources: []ci.SourceState{
			{Name: "github", Provider: "github", State: "healthy", Repositories: []ci.RepositoryKey{"0a11", "0b22"}, Issues: []ci.Issue{}, LastDiscoveryAt: ptr(at(480))},
			{Name: "forge", Provider: "forgejo", State: "partial", Repositories: []ci.RepositoryKey{"0c33", "0d44"}, Issues: issues, LastDiscoveryAt: ptr(at(470))},
			{Name: "empty", Provider: "github", State: "loading", Repositories: []ci.RepositoryKey{}, Issues: []ci.Issue{{Repository: "acme/later", Kind: "loading", Message: "Waiting for initial discovery"}}},
		}},
		Snapshots: []snap{
			{Repository: app, Runs: appRuns, Coverage: ci.Coverage{FetchedRuns: 8, OldestFetchedAt: ptr(at(0))}, Health: ci.Health{State: "healthy", LastAttemptAt: at(490), LastSuccessAt: ptr(at(490))}, WorkflowFiles: []string{".github/workflows/build.yml", ".github/workflows/deploy.yml"}, WorkflowFilesBranch: "main"},
			{Repository: tools, Runs: toolRuns, Coverage: ci.Coverage{Partial: true, FetchedRuns: 500, OldestFetchedAt: ptr(at(1))}, Health: ci.Health{State: "partial", Message: "Execution timing unavailable", LastAttemptAt: at(490), LastSuccessAt: ptr(at(490))}},
			{Repository: site, Runs: siteRuns, Coverage: ci.Coverage{FetchedRuns: 2, OldestFetchedAt: ptr(at(1))}, Health: ci.Health{State: "stale", Message: "provider unavailable", LastAttemptAt: at(495), LastSuccessAt: ptr(at(300)), RetryAt: ptr(at(600))}, WorkflowFiles: []string{"docker.yml"}, WorkflowFilesBranch: "main", WorkflowNames: map[string]string{"docker.yml": "Docker <image> & push"}},
		},
		Runners: []ci.RunnerScope{
			{Scope: "org:acme", Source: "github", State: "healthy", AsOf: &asOf, LastAttemptAt: &asOf, Runners: []ci.Runner{
				{ID: "1", Name: "alpha", OS: "Linux", Status: "online", Busy: true, Labels: []string{"self-hosted", "linux", "x64"}, Version: "2.330.0"},
				{ID: "2", Name: "beta", OS: "Linux", Status: "online", Labels: []string{"self-hosted", "gpu"}, Version: "2.330.0"},
				{ID: "3", Name: "gamma", OS: "macOS", Status: "offline", Version: ""},
			}},
			{Scope: "org:empty", Source: "github", State: "unavailable", Kind: "permission", Message: "The token cannot list runners for this scope", LastAttemptAt: &asOf},
			{Scope: "org:later", Source: "github", State: "loading"},
			{Scope: "repo:acme/app", Source: "github", State: "stale", Kind: "rate_limit", Message: "Provider rate limit reached", AsOf: &earlier, LastAttemptAt: &asOf, Runners: []ci.Runner{
				{ID: "9", Name: "alpha", OS: "Linux", Status: "offline", Labels: []string{"self-hosted"}, Version: "2.329.0"},
			}},
		},
	}
}
