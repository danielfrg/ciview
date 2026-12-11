#!/usr/bin/env bash
# Runs the image the way it is deployed (read-only root, no volume, non-root) and checks it end
# to end: first with the bundled example configuration and providers that cannot be reached,
# then with a configuration of two sources and runner scopes against a fake provider API that
# records what the app asks it.
set -euo pipefail
image_ref=${1:?usage: container-smoke.sh IMAGE}
here=$(cd "$(dirname "$0")/.." && pwd)
smoke_dir=$(mktemp -d)
smoke_suffix=$(basename "$smoke_dir" | tr -cd '[:alnum:]' | tr '[:upper:]' '[:lower:]')
server_name="ciview-smoke-$smoke_suffix"
provider_name="ciview-smoke-$smoke_suffix-provider"
network_name="ciview-smoke-$smoke_suffix-net"
# A documentation network (RFC 5737), so the fake provider has a fixed address.
provider_address=192.0.2.10
cleanup() {
  docker rm -f "$server_name" "$provider_name" >/dev/null 2>&1 || true
  docker network rm "$network_name" >/dev/null 2>&1 || true
  rm -rf "$smoke_dir"
}
trap cleanup EXIT

[[ $(docker image inspect "$image_ref" --format '{{.Config.User}}') == 65532:65532 ]]

start_server() {
  local listen_port
  listen_port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
  base="http://127.0.0.1:$listen_port"
  docker run -d --name "$server_name" --read-only -p "127.0.0.1:$listen_port:8080" \
    -e "CIVIEW_MCP_ALLOWED_HOSTS=ci.example.net" "$@" "$image_ref" >/dev/null
  for _ in {1..100}; do
    if curl --fail --silent "$base/readyz" >/dev/null; then return; fi
    sleep .2
  done
  docker logs "$server_name"
  return 1
}
status() {
  curl --silent -o /dev/null -w '%{http_code}' "$@"
}
mcp() {
  curl --fail --silent -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
    -d "$1" "$base/mcp"
}
tool() {
  mcp "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}"
}
# Waits until the overview satisfies a Python expression over `overview`.
overview_until() {
  for _ in {1..150}; do
    if curl --fail --silent "$base/api/overview" | python3 -c "
import json,sys
overview=json.load(sys.stdin)
sys.exit(0 if ($1) else 1)"; then return; fi
    sleep .2
  done
  curl --silent "$base/api/overview"
  docker logs "$server_name"
  return 1
}

# The bundled example configuration, with providers that cannot be reached: the app starts,
# serves its page and reports its source as unavailable.
start_server -e HTTPS_PROXY=http://127.0.0.1:9 -e HTTP_PROXY=http://127.0.0.1:9
[[ $(curl --fail --silent "$base/healthz") == '{"status":"ok"}' ]]
[[ $(curl --fail --silent "$base/readyz") == ok ]]
for page in / /workflows /runners; do
  curl --fail --silent "$base$page" > "$smoke_dir/index.html"
  python3 - "$smoke_dir/index.html" > "$smoke_dir/asset" <<'PY'
import re,sys
text=open(sys.argv[1]).read()
asset=re.search(r'src="(/build/assets/[^"]+\.js)"',text)
assert asset, 'built frontend asset missing'
assert '<title data-inertia="title">CI View</title>' in text, 'the page is not titled'
print(asset.group(1))
PY
done
curl --fail --silent "$base$(cat "$smoke_dir/asset")" >/dev/null
overview_until 'overview["sources"][0]["state"]=="unavailable"'
curl --fail --silent "$base/api/overview" | python3 -c '
import json,sys
overview=json.load(sys.stdin)
assert overview["workflows"]==[] and overview["runners"]==[], overview
source=overview["sources"][0]
assert (source["name"],source["state"])==("github","unavailable"), source
assert [issue["kind"] for issue in source["issues"]]==["unavailable"], source'
[[ $(status "$base/api/docs") == 404 ]]
[[ $(status "$base/api/openapi.json") == 404 ]]
[[ $(status -X POST "$base/api/overview") == 405 ]]
# The probes, the page and the API answer on any host, as a probe by pod address needs.
[[ $(status -H 'Host: 192.0.2.99:8080' "$base/readyz") == 200 ]]
[[ $(status -H 'Host: 192.0.2.99:8080' "$base/healthz") == 200 ]]
[[ $(status -H 'Host: 192.0.2.99:8080' "$base/") == 200 ]]
[[ $(status -H 'Host: 192.0.2.99:8080' "$base/api/overview") == 200 ]]
# No other site is told it may read the API.
curl --silent -D "$smoke_dir/headers" -o /dev/null -H 'Origin: https://evil.example.net' "$base/api/overview"
if grep -qi '^access-control' "$smoke_dir/headers"; then echo 'The API sent CORS headers.'; exit 1; fi
# MCP only answers localhost and the allowed hosts, and never a page of another site.
ping='{"jsonrpc":"2.0","id":1,"method":"ping"}'
accept='Accept: application/json, text/event-stream'
[[ $(status -H 'Host: evil.example.net' -H 'Content-Type: application/json' -H "$accept" -d "$ping" "$base/mcp") == 403 ]]
[[ $(status -H 'Host: ci.example.net' -H 'Content-Type: application/json' -H "$accept" -d "$ping" "$base/mcp") == 200 ]]
[[ $(status -H 'Origin: https://evil.example.net' -H 'Content-Type: application/json' -H "$accept" -d "$ping" "$base/mcp") == 403 ]]
[[ $(status "$base/mcp") == 405 ]]
mcp '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | python3 -c '
import json,sys
names=[tool["name"] for tool in json.load(sys.stdin)["result"]["tools"]]
assert names==["get_source_status","get_workflow","list_runners","list_runs","list_workflows"], names'

# Stopping is graceful.
docker stop --time 30 "$server_name" >/dev/null
[[ $(docker inspect "$server_name" --format '{{.State.ExitCode}}') == 0 ]]
docker rm "$server_name" >/dev/null

# Two sources and two runner scopes, with one token from the environment and one from a file,
# against a fake provider API reached as a proxy.
python3 - "$here/tests/fixtures/go/collection.json" > "$smoke_dir/ciview.toml" <<'PY'
import json,sys
document=json.load(open(sys.argv[1]))[0]["toml"]
print(document.replace('token_env = "CIVIEW_TEST_RUNNERS_TOKEN"', 'token_file = "/run/secrets/runners-token"'))
PY
printf 'ghp_runners\n' > "$smoke_dir/runners-token"
: > "$smoke_dir/requests.log"
chmod 755 "$smoke_dir"
chmod 644 "$smoke_dir/ciview.toml" "$smoke_dir/runners-token"
chmod a+rw "$smoke_dir/requests.log"

docker network create --subnet 192.0.2.0/24 "$network_name" >/dev/null
docker run -d --name "$provider_name" --network "$network_name" --ip "$provider_address" \
  -v "$here/scripts/fake-provider.py:/fake-provider.py:ro" -v "$here/tests/fixtures/go:/fixtures:ro" -v "$smoke_dir:/smoke" \
  python:3.14-alpine python /fake-provider.py /fixtures/collection.json 0 0 8081 /smoke/requests.log >/dev/null
# The fake provider must answer before the app's first collection: a source that fails
# discovery waits its discovery interval before trying again.
for _ in {1..150}; do
  if docker exec "$provider_name" python -c 'import socket;socket.create_connection(("127.0.0.1",8081),1)' 2>/dev/null; then break; fi
  sleep .2
done
start_server --network "$network_name" \
  -v "$smoke_dir/ciview.toml:/app/ciview.toml:ro" -v "$smoke_dir/runners-token:/run/secrets/runners-token:ro" \
  -e "HTTP_PROXY=http://$provider_address:8081" -e CIVIEW_TEST_GITHUB_TOKEN=ghp_example
overview_until 'len(overview["workflows"])==4 and all(scope["state"]!="loading" for scope in overview["runners"])'

curl --fail --silent "$base/api/overview" | python3 -c '
import json,sys
overview=json.load(sys.stdin)
assert [(s["name"],s["state"]) for s in overview["sources"]]==[("github","healthy"),("forge","healthy")], overview["sources"]
names=[(w["repository"]["full_name"],w["name"],w["latest_run"]["state"]) for w in overview["workflows"]]
assert names==[("org/site","Docker image","running"),("acme/app","CI","running"),("acme/app","Deploy","success"),("acme/app","Old","success")], names
ci=overview["workflows"][1]
assert ci["file_exists"] is True and ci["eligible_runs"]==2 and ci["success_rate"]==0.5, ci
assert overview["workflows"][3]["file_exists"] is False, overview["workflows"][3]
scopes=[(s["scope"],s["state"],s["kind"],[r["name"] for r in s["runners"]]) for s in overview["runners"]]
assert scopes==[("org:acme","healthy","",["alpha","beta"]),("repo:solo/site","unavailable","permission",[])], scopes'
# MCP reads the same cached overview as the API.
tool list_workflows '{"status":"running"}' | python3 -c '
import json,sys
result=json.load(sys.stdin)["result"]["structuredContent"]
assert sorted(w["name"] for w in result["workflows"])==["CI","Docker image"], result'
tool list_runners '{"status":"online"}' | python3 -c '
import json,sys
result=json.load(sys.stdin)["result"]["structuredContent"]
assert [r["name"] for r in result["runners"]]==["beta"], result'

# What the app asked the providers for: reads only, of these two instances, with a credential
# where one is configured. No token is ever logged.
python3 - "$smoke_dir/requests.log" <<'PY'
import json,sys
requests=[json.loads(line) for line in open(sys.argv[1])]
assert requests and all(request["method"]=="GET" for request in requests), requests[:3]
paths={(request["host"].split(".")[0], request["path"]) for request in requests}
expected={
    ("github","/orgs/acme/repos"), ("github","/repos/solo/site"),
    ("github","/repos/acme/app/contents/.github/workflows"), ("github","/repos/acme/app/actions/runs"),
    ("github","/repos/acme/app/actions/runs/2/attempts/1/jobs"), ("github","/repos/acme/app/actions/runs/5/attempts/1/jobs"),
    ("github","/repos/acme/app/actions/runs/7/attempts/1/jobs"),
    ("github","/repos/solo/site/contents/.github/workflows"), ("github","/repos/solo/site/contents"), ("github","/repos/solo/site/actions/runs"),
    ("github","/orgs/acme/actions/runners"), ("github","/repos/solo/site/actions/runners"),
    ("forgejo","/api/v1/orgs/org/repos"), ("forgejo","/api/v1/repos/org/site/contents/.forgejo/workflows"),
    ("forgejo","/api/v1/repos/org/site/contents/.forgejo/workflows/docker.yml"), ("forgejo","/api/v1/repos/org/site/actions/runs"),
}
assert paths==expected, sorted(paths ^ expected)
assert {request["host"] for request in requests}=={"github.example.test","forgejo.example.test"}, requests[:3]
assert all(request["authorized"]==(request["host"]=="github.example.test") for request in requests), requests
PY
if docker logs "$server_name" 2>&1 | grep -q 'ghp_'; then echo 'A token was logged.'; exit 1; fi

printf 'Container verified: nonroot, read-only filesystem, page and assets, probes, host rules, MCP, and two sources with runners collected from a fake provider API.\n'
