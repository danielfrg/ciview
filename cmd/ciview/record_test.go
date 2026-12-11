package main

// Temporary: records what this Go app does, as JSON under tests/fixtures/go, so its
// replacement can be checked against it. Run with:
//
//	CIVIEW_RECORD_DIR=$PWD/tests/fixtures/go go test ./cmd/ciview -run TestRecord -count=1

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"testing"
	"testing/fstest"
	"time"

	"github.com/danielfrg/ciview/internal/ci"
	"github.com/danielfrg/ciview/internal/config"
	"github.com/danielfrg/ciview/internal/httpapi"
	"github.com/danielfrg/ciview/internal/mcp"
	"github.com/danielfrg/ciview/internal/providers/forgejo"
	"github.com/danielfrg/ciview/internal/providers/github"
	"github.com/danielfrg/ciview/internal/providers/rest"
	"github.com/danielfrg/ciview/internal/refresh"
	"github.com/danielfrg/ciview/internal/snapshots"
)

func js(v any) string {
	b, err := json.Marshal(v)
	if err != nil {
		panic(err)
	}
	return string(b)
}

func raw(v any) json.RawMessage { return json.RawMessage(js(v)) }

func write(t *testing.T, name string, v any) {
	t.Helper()
	dir := os.Getenv("CIVIEW_RECORD_DIR")
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, name), append(b, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}

// A fake provider API, described as data so the same one can be served elsewhere.
type route struct {
	Host    string            `json:"host,omitempty"`
	Path    string            `json:"path"`
	Query   string            `json:"query,omitempty"`
	Token   string            `json:"token,omitempty"`
	Status  int               `json:"status"`
	Headers map[string]string `json:"headers,omitempty"`
	ETag    string            `json:"etag,omitempty"`
	Body    string            `json:"body"`
}

type request struct {
	Method        string `json:"method"`
	Host          string `json:"host"`
	Path          string `json:"path"`
	Query         string `json:"query"`
	Accept        string `json:"accept"`
	Authorization string `json:"authorization"`
	APIVersion    string `json:"api_version"`
	IfNoneMatch   string `json:"if_none_match"`
}

type upstream struct {
	mu       sync.Mutex
	routes   []route
	requests []request
	server   *httptest.Server
}

func newUpstream() *upstream {
	u := &upstream{}
	u.server = httptest.NewServer(http.HandlerFunc(u.serve))
	return u
}

func (u *upstream) serve(w http.ResponseWriter, r *http.Request) {
	u.mu.Lock()
	u.requests = append(u.requests, request{r.Method, r.Host, r.URL.Path, r.URL.RawQuery, r.Header.Get("Accept"), r.Header.Get("Authorization"), r.Header.Get("X-GitHub-Api-Version"), r.Header.Get("If-None-Match")})
	var found *route
	for i := range u.routes {
		candidate := u.routes[i]
		if candidate.Path == r.URL.Path && (candidate.Host == "" || candidate.Host == r.Host) && (candidate.Query == "" || candidate.Query == r.URL.RawQuery) {
			found = &candidate
			break
		}
	}
	u.mu.Unlock()
	w.Header().Set("Content-Type", "application/json")
	if found == nil {
		w.WriteHeader(404)
		_, _ = w.Write([]byte(`{"message":"Not Found"}`))
		return
	}
	if found.Token != "" && r.Header.Get("Authorization") != found.Token {
		w.WriteHeader(401)
		_, _ = w.Write([]byte(`{"message":"Bad credentials"}`))
		return
	}
	for name, value := range found.Headers {
		w.Header().Set(name, value)
	}
	if found.ETag != "" {
		w.Header().Set("ETag", found.ETag)
		if r.Header.Get("If-None-Match") == found.ETag {
			w.WriteHeader(304)
			return
		}
	}
	w.WriteHeader(found.Status)
	_, _ = w.Write([]byte(found.Body))
}

func (u *upstream) set(routes []route) {
	u.mu.Lock()
	u.routes = routes
	u.mu.Unlock()
}

func (u *upstream) take() []request {
	u.mu.Lock()
	defer u.mu.Unlock()
	out := u.requests
	u.requests = nil
	if out == nil {
		out = []request{}
	}
	return out
}

// Every request goes to the fake API as to a proxy, so base URLs stay the same on every run.
func (u *upstream) client(down bool) *http.Client {
	target, _ := url.Parse(u.server.URL)
	if down {
		listener, _ := net.Listen("tcp", "127.0.0.1:0")
		target, _ = url.Parse("http://" + listener.Addr().String())
		listener.Close()
	}
	return &http.Client{Timeout: 10 * time.Second, Transport: &http.Transport{Proxy: http.ProxyURL(target)}}
}

type failure struct {
	Kind    string `json:"kind"`
	Message string `json:"message"`
	Retry   bool   `json:"retry"`
}

func failed(err error) *failure {
	if err == nil {
		return nil
	}
	var pe *ci.ProviderError
	if errors.As(err, &pe) {
		return &failure{pe.Kind, pe.Message, pe.RetryAt != nil}
	}
	return &failure{"", err.Error(), false}
}

type target struct {
	Org  string `json:"org"`
	Repo string `json:"repo"`
}

type call struct {
	Op         string          `json:"op"`
	Selection  *ci.Selection   `json:"selection,omitempty"`
	Repository *ci.Repository  `json:"repository,omitempty"`
	Page       int             `json:"page,omitempty"`
	ID         string          `json:"id,omitempty"`
	Branch     string          `json:"branch,omitempty"`
	Run        *ci.Run         `json:"run,omitempty"`
	Target     *target         `json:"target,omitempty"`
	Result     json.RawMessage `json:"result"`
	Error      *failure        `json:"error"`
}

type providerCase struct {
	Name     string    `json:"name"`
	Provider string    `json:"provider"`
	Base     string    `json:"base"`
	Token    string    `json:"token"`
	Down     bool      `json:"down"`
	Routes   []route   `json:"routes"`
	Created  *failure  `json:"created"`
	Calls    []call    `json:"calls"`
	Requests []request `json:"requests"`
}

func TestRecordProviders(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	cases := providerCases()
	for i := range cases {
		c := &cases[i]
		u := newUpstream()
		u.set(c.Routes)
		client := u.client(c.Down)
		var provider ci.Provider
		var err error
		if c.Provider == "github" {
			var p *github.Client
			if p, err = github.New("source", c.Base, c.Token, client); err == nil {
				provider = p
			}
		} else {
			var p *forgejo.Client
			if p, err = forgejo.New("source", c.Base, c.Token, client); err == nil {
				provider = p
			}
		}
		c.Created = failed(err)
		if err != nil {
			c.Calls, c.Requests = []call{}, []request{}
			u.server.Close()
			continue
		}
		ctx := context.Background()
		for j := range c.Calls {
			k := &c.Calls[j]
			var out any
			var err error
			switch k.Op {
			case "discover":
				out, err = provider.Discover(ctx, *k.Selection)
			case "list_runs":
				out, err = provider.ListRuns(ctx, *k.Repository, k.Page)
			case "get_run":
				out, err = provider.GetRun(ctx, *k.Repository, k.ID)
			case "enrich":
				out, err = provider.EnrichDuration(ctx, *k.Repository, *k.Run)
			case "workflow_files":
				var files []string
				files, err = provider.ListWorkflowFiles(ctx, *k.Repository, k.Branch)
				out = files
			case "workflow_catalog":
				catalog, e := provider.(ci.WorkflowCatalogProvider).ListWorkflowCatalog(ctx, *k.Repository, k.Branch)
				err = e
				out = map[string]any{"files": catalog.Files, "names": catalog.Names, "metadata_error": failed(catalog.MetadataError)}
			case "list_runners":
				out, err = provider.(ci.RunnerProvider).ListRunners(ctx, ci.RunnerTarget{Org: k.Target.Org, Repo: k.Target.Repo})
			default:
				t.Fatalf("unknown op %q", k.Op)
			}
			k.Result, k.Error = raw(out), failed(err)
		}
		c.Requests = u.take()
		u.server.Close()
	}
	write(t, "providers.json", cases)
}

type snap struct {
	Repository          ci.Repository     `json:"repository"`
	Runs                []ci.Run          `json:"runs"`
	Coverage            ci.Coverage       `json:"coverage"`
	Health              ci.Health         `json:"health"`
	WorkflowNames       map[string]string `json:"workflow_names"`
	WorkflowFiles       []string          `json:"workflow_files"`
	WorkflowFilesBranch string            `json:"workflow_files_branch"`
}

func snapOf(v ci.RepositorySnapshot) snap {
	runs := v.Runs
	if runs == nil {
		runs = []ci.Run{}
	}
	return snap{v.Repository, runs, v.Coverage, v.Health, v.WorkflowNames, v.WorkflowFiles, v.WorkflowFilesBranch}
}

func (s snap) snapshot() ci.RepositorySnapshot {
	return ci.RepositorySnapshot{Repository: s.Repository, Runs: s.Runs, Coverage: s.Coverage, Health: s.Health, WorkflowNames: s.WorkflowNames, WorkflowFiles: s.WorkflowFiles, WorkflowFilesBranch: s.WorkflowFilesBranch}
}

type fixedInventory struct{ value ci.Inventory }

func (f fixedInventory) Inventory(context.Context) (ci.Inventory, error) { return f.value, nil }

type fixedRunners struct{ value []ci.RunnerScope }

func (f fixedRunners) Runners(context.Context) ([]ci.RunnerScope, error) { return f.value, nil }

type overviewCase struct {
	Name           string           `json:"name"`
	HistoryRuns    int              `json:"history_runs"`
	Branch         string           `json:"branch"`
	RefreshSeconds int              `json:"refresh_seconds"`
	Inventory      ci.Inventory     `json:"inventory"`
	Snapshots      []snap           `json:"snapshots"`
	Runners        []ci.RunnerScope `json:"runners"`
	HasRunners     bool             `json:"has_runners"`
	Overview       ci.Overview      `json:"overview"`
}

func (c *overviewCase) build(t *testing.T) ci.Overview {
	t.Helper()
	ctx := context.Background()
	store := snapshots.NewMemory()
	for _, s := range c.Snapshots {
		if err := store.Write(ctx, s.snapshot()); err != nil {
			t.Fatal(err)
		}
	}
	service := ci.NewOverview(store, fixedInventory{c.Inventory}, c.HistoryRuns, c.Branch, time.Duration(c.RefreshSeconds)*time.Second)
	if c.HasRunners {
		service.WithRunners(fixedRunners{c.Runners})
	}
	out, err := service.Overview(ctx)
	if err != nil {
		t.Fatal(err)
	}
	out.GeneratedAt = time.Date(2026, 11, 20, 12, 0, 0, 0, time.UTC)
	return out
}

func TestRecordOverviews(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	cases := overviewCases()
	for i := range cases {
		cases[i].Overview = cases[i].build(t)
	}
	write(t, "overviews.json", cases)
}

type collectionStep struct {
	Name      string           `json:"name"`
	Down      bool             `json:"down"`
	Routes    []route          `json:"routes"`
	Requests  []request        `json:"requests"`
	Inventory ci.Inventory     `json:"inventory"`
	Snapshots []snap           `json:"snapshots"`
	Runners   []ci.RunnerScope `json:"runners"`
	Overview  ci.Overview      `json:"overview"`
}

type collectionCase struct {
	Name  string            `json:"name"`
	TOML  string            `json:"toml"`
	Env   map[string]string `json:"env"`
	Steps []collectionStep  `json:"steps"`
}

// The wiring of run(), with a client that reaches the fake API.
func wire(t *testing.T, document string, env map[string]string, client *http.Client) (config.Config, *refresh.Coordinator, *snapshots.Memory, *ci.OverviewService, func(context.Context)) {
	t.Helper()
	for name, value := range env {
		t.Setenv(name, value)
	}
	path := filepath.Join(t.TempDir(), "ciview.toml")
	if err := os.WriteFile(path, []byte(document), 0o600); err != nil {
		t.Fatal(err)
	}
	cfg, err := config.Load(path)
	if err != nil {
		t.Fatal(err)
	}
	providers := map[string]ci.Provider{}
	for _, source := range cfg.Sources {
		token, err := config.ResolveToken(source)
		if err != nil {
			t.Fatal(err)
		}
		switch source.Provider {
		case "github":
			providers[source.Name], err = github.New(source.Name, source.BaseURL, token, client)
		case "forgejo":
			providers[source.Name], err = forgejo.New(source.Name, source.BaseURL, token, client)
		}
		if err != nil {
			t.Fatal(err)
		}
	}
	store := snapshots.NewMemory()
	coordinator := refresh.New(cfg, providers, store)
	overview := ci.NewOverview(store, coordinator, cfg.Viewer.HistoryRuns, cfg.Viewer.Branch, cfg.Viewer.RefreshDuration())
	collector, err := runnerCollector(cfg, providers, client)
	if err != nil {
		t.Fatal(err)
	}
	refreshRunners := func(context.Context) {}
	if collector != nil {
		overview.WithRunners(collector)
		refreshRunners = collector.Refresh
	}
	return cfg, coordinator, store, overview, refreshRunners
}

func TestRecordCollection(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	cases := collectionCases()
	for i := range cases {
		c := &cases[i]
		t.Run(c.Name, func(t *testing.T) {
			u := newUpstream()
			defer u.server.Close()
			// One transport for the whole case, as in the app; an outage is every route failing.
			_, coordinator, store, overview, refreshRunners := wire(t, c.TOML, c.Env, u.client(false))
			ctx := context.Background()
			for j := range c.Steps {
				step := &c.Steps[j]
				u.set(step.Routes)
				if err := coordinator.Refresh(ctx); err != nil {
					t.Fatal(err)
				}
				refreshRunners(ctx)
				step.Requests = u.take()
				sort.SliceStable(step.Requests, func(a, b int) bool { return js(step.Requests[a]) < js(step.Requests[b]) })
				var err error
				if step.Inventory, err = coordinator.Inventory(ctx); err != nil {
					t.Fatal(err)
				}
				listed, err := store.List(ctx)
				if err != nil {
					t.Fatal(err)
				}
				step.Snapshots = []snap{}
				for _, v := range listed {
					step.Snapshots = append(step.Snapshots, snapOf(v))
				}
				if step.Overview, err = overview.Overview(ctx); err != nil {
					t.Fatal(err)
				}
				step.Runners = step.Overview.Runners
			}
		})
	}
	write(t, "collection.json", cases)
}

type configCase struct {
	Name   string         `json:"name"`
	TOML   string         `json:"toml"`
	Config *config.Config `json:"config"`
	Error  string         `json:"error"`
	// The intervals as the app uses them, in seconds.
	Refresh   float64 `json:"refresh_seconds"`
	Discovery float64 `json:"discovery_seconds"`
	Runner    float64 `json:"runner_seconds"`
}

type startupCase struct {
	Name         string            `json:"name"`
	TOML         string            `json:"toml"`
	Env          map[string]string `json:"env"`
	Files        map[string]string `json:"files"`
	AllowedHosts string            `json:"allowed_hosts"`
	Error        string            `json:"error"`
}

// run() up to the point where it would listen.
func startup(t *testing.T, c startupCase) error {
	dir := t.TempDir()
	for name, value := range c.Env {
		t.Setenv(name, value)
	}
	for name, content := range c.Files {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	path := filepath.Join(dir, "ciview.toml")
	if err := os.WriteFile(path, []byte(strings.ReplaceAll(c.TOML, "{dir}", dir)), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := mcp.ParseAllowedHosts(c.AllowedHosts); err != nil {
		return err
	}
	cfg, err := config.Load(path)
	if err != nil {
		return err
	}
	providers := map[string]ci.Provider{}
	client := &http.Client{Timeout: time.Second}
	for _, source := range cfg.Sources {
		token, err := config.ResolveToken(source)
		if err != nil {
			return err
		}
		switch source.Provider {
		case "github":
			providers[source.Name], err = github.New(source.Name, source.BaseURL, token, client)
		case "forgejo":
			providers[source.Name], err = forgejo.New(source.Name, source.BaseURL, token, client)
		}
		if err != nil {
			return errors.New("Unable to configure source provider")
		}
	}
	_, err = runnerCollector(cfg, providers, client)
	return err
}

func TestRecordConfig(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	cases := configCases()
	for i := range cases {
		c := &cases[i]
		path := filepath.Join(t.TempDir(), "ciview.toml")
		if err := os.WriteFile(path, []byte(c.TOML), 0o600); err != nil {
			t.Fatal(err)
		}
		cfg, err := config.Load(path)
		if err != nil {
			c.Error = err.Error()
			continue
		}
		c.Config = &cfg
		c.Refresh, c.Discovery, c.Runner = cfg.Viewer.RefreshDuration().Seconds(), cfg.Viewer.DiscoveryDuration().Seconds(), cfg.Viewer.RunnerDuration().Seconds()
	}
	starts := startupCases()
	for i := range starts {
		c := &starts[i]
		t.Run(c.Name, func(t *testing.T) {
			if err := startup(t, *c); err != nil {
				c.Error = strings.ReplaceAll(err.Error(), t.TempDir(), "{dir}")
			}
		})
	}
	_, missing := config.Load(filepath.Join(t.TempDir(), "missing.toml"))
	write(t, "config.json", map[string]any{"load": cases, "startup": starts, "missing_file_prefix": strings.SplitN(missing.Error(), ":", 2)[0]})
}

func TestRecordHelpers(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	type pair struct {
		In  any `json:"in"`
		Out any `json:"out"`
	}
	out := map[string][]pair{}
	for _, v := range []string{"https://github.com/acme/app/actions/runs/1", "http://forgejo.example.test/a b", "ftp://example.com/x", "https://user:pw@example.com/x", "//example.com/x", "", "not a url", "https://example.com", "HTTPS://Example.com/Path?q=1#frag", "https://example.com/%zz", "javascript:alert(1)", "https://example.com/a%2Fb", "https://example.com/é"} {
		out["safe_url"] = append(out["safe_url"], pair{v, rest.SafeURL(v)})
	}
	for _, v := range [][3]string{
		{"https://github.com/acme/app", "github", ".github/workflows/ci.yml"},
		{"https://github.com/acme/app/", "github", ".github/workflows/release build.yaml"},
		{"https://github.com/acme/app", "github", "ci.yml"},
		{"https://github.com/acme/app", "github", ".github/workflows/nested/ci.yml"},
		{"https://github.com/acme/app", "github", ".github/workflows/ci.txt"},
		{"https://github.com/acme/app", "github", "dynamic/dependabot/dependabot-updates"},
		{"https://github.com/acme/app?tab=1#x", "github", ".github/workflows/ci.yml"},
		{"https://user@github.com/acme/app", "github", ".github/workflows/ci.yml"},
		{"https://github.com", "github", ".github/workflows/ci.yml"},
		{"https://github.com/acme/../app", "github", ".github/workflows/ci.yml"},
		{"https://github.com/acme%2Fapp", "github", ".github/workflows/ci.yml"},
		{"ftp://github.com/acme/app", "github", ".github/workflows/ci.yml"},
		{"http://forgejo.example.test/org/site", "forgejo", "docker.yml"},
		{"http://forgejo.example.test/sub/org/site/", "forgejo", "build & test.yaml"},
		{"http://forgejo.example.test/org/site", "forgejo", "dir/docker.yml"},
		{"http://forgejo.example.test/org/site", "forgejo", ""},
		{"http://forgejo.example.test/org/site", "gitlab", "docker.yml"},
		{"", "forgejo", "docker.yml"},
	} {
		out["workflow_url"] = append(out["workflow_url"], pair{v, rest.WorkflowURL(v[0], v[1], v[2])})
	}
	for _, v := range []string{"acme", "", ".", "..", "a/b", "a\\b", "a?b", "a#b", "a%b", "a b", "a\nb", "...", "é"} {
		_, err := rest.Segment(v)
		out["segment"] = append(out["segment"], pair{v, err == nil})
	}
	for _, v := range []string{"2026-10-14T12:00:00Z", "2026-10-14T12:00:00.123456789Z", "2026-10-14T14:00:00+02:00", "2026-10-14T12:00:00.5-07:00", "", "0001-01-01T00:00:00Z", "1970-01-01T00:00:00Z", "1970-01-01T00:00:01Z", "2026-10-14", "2026-10-14 12:00:00", "2026-10-14T12:00:00", "not a time", "2026-10-14T12:00:00.1200Z"} {
		out["timestamp"] = append(out["timestamp"], pair{v, rest.Timestamp(v)})
	}
	for _, v := range [][]string{{"source", "github", "https://api.github.com", "12"}, {"a", "b"}, {}, {"", ""}, {"quote\"d", "é", "<&>"}} {
		out["stable_key"] = append(out["stable_key"], pair{v, rest.StableKey(v...)})
	}
	now := time.Date(2026, 11, 20, 12, 0, 0, 0, time.UTC)
	for _, v := range []map[string]string{
		{}, {"Retry-After": "30"}, {"Retry-After": "0"}, {"Retry-After": "-5"}, {"Retry-After": "soon"},
		{"Retry-After": "Fri, 20 Nov 2026 12:10:00 GMT"}, {"Retry-After": "Fri, 20 Nov 2026 11:00:00 GMT"},
		{"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "1795176600"}, {"X-RateLimit-Remaining": "5", "X-RateLimit-Reset": "1795176600"},
		{"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "x"}, {"X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "1000"},
		{"Retry-After": "30", "X-RateLimit-Remaining": "0", "X-RateLimit-Reset": "1795176600"},
		{"Retry-After": "99999999999"}, {"Retry-After": "Friday, 20-Nov-26 12:10:00 GMT"}, {"Retry-After": "Fri Nov 20 12:10:00 2026"},
	} {
		h := http.Header{}
		for name, value := range v {
			h.Set(name, value)
		}
		out["retry_at"] = append(out["retry_at"], pair{v, rest.RetryAt(h, now)})
	}
	for _, v := range []string{"org:acme", "repo:acme/app", "org:", "org:a/b", "repo:onlyowner", "repo:a/b/c", "repo:../x", "team:x", "acme", "org:a..b", "org:-a", "repo:a/.b", "org:_a.b-c", "ORG:acme", "repo:a/b:c"} {
		parsed, err := ci.ParseRunnerScope(v)
		out["runner_scope"] = append(out["runner_scope"], pair{v, map[string]any{"ok": err == nil, "org": parsed.Org, "repo": parsed.Repo}})
	}
	for _, v := range []string{"", "  ", "example.net", "example.net, [::1]", "Example.NET,192.0.2.10", "https://example.net", "*.example.net", "bad:8080", "a,,b", "[2001:db8::1]", "2001:db8::1", "-bad.example", "a..b", "exa_mple.net", "example.net:", "localhost"} {
		hosts, err := mcp.ParseAllowedHosts(v)
		out["allowed_hosts"] = append(out["allowed_hosts"], pair{v, map[string]any{"ok": err == nil, "hosts": hosts}})
	}
	for _, v := range []string{"authentication", "auth", "unauthorized", "permission", "forbidden", "not_found", "missing", "rate_limit", "rate_limited", "unavailable", "upstream", "invalid_data", "unsafe_url", "configuration", "incomplete", ""} {
		out["provider_error"] = append(out["provider_error"], pair{v, (&ci.ProviderError{Kind: v, Message: "secret"}).Error()})
	}
	type scopeIn struct {
		Scope      string        `json:"scope"`
		Repository ci.Repository `json:"repository"`
		Run        ci.Run        `json:"run"`
	}
	for _, scope := range []string{"all", "default", "main", "release"} {
		for _, repo := range []ci.Repository{{Provider: "github", ID: "42", DefaultBranch: "main"}, {Provider: "github", DefaultBranch: "main"}, {Provider: "forgejo", ID: "42", DefaultBranch: "main"}} {
			for _, run := range []ci.Run{{Branch: "main", Event: "push"}, {Branch: "release", Event: "push"}, {Branch: "main", Event: "pull_request"}, {Branch: "main", Event: "pull_request", HeadRepositoryID: "42"}, {Branch: "main", Event: "pull_request_target", HeadRepositoryID: "99"}, {Branch: "main", Event: "push", HeadRepositoryID: "99"}, {Branch: "main", Event: "pull_request_review"}, {Branch: "main", Event: "pull_request_review_comment", HeadRepositoryID: "42"}, {Branch: "main"}} {
				out["branch_scope"] = append(out["branch_scope"], pair{scopeIn{scope, repo, run}, ci.MatchesBranchScope(scope, repo, run)})
			}
		}
	}
	for _, v := range []string{"http://github.example.test", "http://github.example.test/", "https://github.example.test/api/v3", "https://github.example.test/api/v3/", "ftp://github.example.test", "http://user@github.example.test", "http://github.example.test?x=1", "http://github.example.test#x", "http://github.example.test/a/../b", "http://github.example.test/a%2Fb", "github.example.test", "", "http://github.example.test//", "http://GitHub.Example.test:8080/x"} {
		transport, err := rest.New("source", "github", v, "", "Bearer", nil)
		result := map[string]any{"ok": err == nil}
		if err == nil {
			result["base"] = transport.Base.String()
			for _, p := range [][2]string{{"/repos/acme/app", ""}, {"/repos/acme/app/actions/runs", "page=2&per_page=100"}, {"/a b/c", "ref=feature/x y&z=é"}, {"repos", ""}, {"/a/../b", ""}, {"/a\\b", ""}, {"/a//b", ""}, {"/a/", ""}, {"/a%2Fb", ""}, {"/contents/.github/workflows", "ref=main"}} {
				q, _ := url.ParseQuery(p[1])
				endpoint, err := transport.Endpoint(p[0], q)
				result["endpoint "+p[0]+"?"+p[1]] = map[string]any{"url": endpoint, "error": failed(err)}
			}
			page, _ := url.Parse(transport.Base.String() + "/orgs/acme/repos?page=1")
			for _, link := range []string{"", `<` + transport.Base.String() + `/orgs/acme/repos?page=2>; rel="next"`, `</orgs/acme/repos?page=2>; rel="next", </x>; rel="last"`, `<?page=3>; rel="prev next"`, `<http://other.example.test/x>; rel="next"`, `http://x; rel="next"`, `<` + transport.Base.String() + `/x>; rel="last"`, `<` + transport.Base.String() + `/../x>; rel=next`, `<%zz>; rel="next"`, `<` + transport.Base.String() + `/x#frag>; rel="next"`} {
				h := http.Header{}
				h.Set("Link", link)
				next, err := transport.NextLink(rest.Page{Header: h, URL: page})
				result["next "+link] = map[string]any{"url": next, "error": failed(err)}
			}
		} else {
			result["error"] = failed(err)
		}
		out["transport"] = append(out["transport"], pair{v, result})
	}
	write(t, "helpers.json", out)
}

type exchange struct {
	Name            string            `json:"name"`
	Method          string            `json:"method"`
	Path            string            `json:"path"`
	Host            string            `json:"host"`
	Headers         map[string]string `json:"headers"`
	Origins         []string          `json:"origins,omitempty"`
	Body            string            `json:"body"`
	Status          int               `json:"status"`
	ResponseHeaders map[string]string `json:"response_headers"`
	ResponseBody    string            `json:"response_body"`
}

type failingReader struct{}

func (failingReader) Overview(context.Context) (ci.Overview, error) {
	return ci.Overview{}, errors.New("Authorization: Bearer secret-token upstream failure")
}

type fixedReader struct{ value ci.Overview }

func (f fixedReader) Overview(context.Context) (ci.Overview, error) { return f.value, nil }

func play(handler http.Handler, exchanges []exchange) []exchange {
	for i := range exchanges {
		e := &exchanges[i]
		if e.Host == "" {
			e.Host = "localhost:8080"
		}
		if e.Headers == nil {
			e.Headers = map[string]string{}
		}
		r := httptest.NewRequest(e.Method, "http://localhost"+e.Path, strings.NewReader(e.Body))
		r.Host = e.Host
		for name, value := range e.Headers {
			r.Header.Set(name, value)
		}
		for _, origin := range e.Origins {
			r.Header.Add("Origin", origin)
		}
		w := httptest.NewRecorder()
		handler.ServeHTTP(w, r)
		e.Status = w.Code
		e.ResponseHeaders = map[string]string{}
		for name, values := range w.Header() {
			e.ResponseHeaders[strings.ToLower(name)] = strings.Join(values, ", ")
		}
		e.ResponseBody = w.Body.String()
	}
	return exchanges
}

func TestRecordExchanges(t *testing.T) {
	if os.Getenv("CIVIEW_RECORD_DIR") == "" {
		t.Skip("CIVIEW_RECORD_DIR is not set")
	}
	assets := fstest.MapFS{"index.html": {Data: []byte("<!doctype html><title>CI View</title>")}, "assets/app.js": {Data: []byte("console.log(1)")}, ".hidden": {Data: []byte("x")}}
	c := exchangeOverview()
	overview := c.build(t)
	write(t, "overview.json", overview)

	handler := httpapi.NewHandler(assets, fixedReader{overview}, "ci.example.net", "192.0.2.10", "2001:db8::1")
	exchanges := play(handler, httpExchanges(overview))
	write(t, "exchanges.json", exchanges)
	for _, e := range exchanges {
		if e.Name == "mcp tools/list" {
			var answer struct {
				Result struct {
					Tools json.RawMessage `json:"tools"`
				} `json:"result"`
			}
			if err := json.Unmarshal([]byte(e.ResponseBody), &answer); err != nil {
				t.Fatal(err)
			}
			var tools any
			if err := json.Unmarshal(answer.Result.Tools, &tools); err != nil {
				t.Fatal(err)
			}
			dir := os.Getenv("CIVIEW_RECORD_DIR")
			var pretty strings.Builder
			encoder := json.NewEncoder(&pretty)
			encoder.SetIndent("", "  ")
			encoder.SetEscapeHTML(false)
			if err := encoder.Encode(answer.Result.Tools); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(dir, "tools.json"), []byte(pretty.String()), 0o644); err != nil {
				t.Fatal(err)
			}
		}
	}

	write(t, "exchanges-unavailable.json", play(httpapi.NewHandler(fstest.MapFS{}, failingReader{}), unavailableExchanges()))

	empty := overviewCase{HistoryRuns: 30, Branch: "default", RefreshSeconds: 600}
	write(t, "overview-empty.json", empty.build(t))
	write(t, "exchanges-empty.json", play(httpapi.NewHandler(assets, fixedReader{empty.build(t)}), emptyExchanges()))
}
