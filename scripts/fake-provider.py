#!/usr/bin/env python3
"""A fake GitHub and Forgejo API for the container smoke test and for local checks.

It answers as an HTTP proxy, so the app reaches it with HTTP_PROXY set and its sources keep the
base URLs of the recorded fixtures. The routes are those of one step of one case of
tests/fixtures/go/collection.json; every request is appended to a log, one JSON object a line.

    fake-provider.py COLLECTION_JSON CASE STEP PORT [LOG]

STEP is a number, or a file holding one that is read again for every request, so the provider's
state can change while the app runs.
"""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlsplit

collection, case, step, port = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
log = sys.argv[5] if len(sys.argv) > 5 else None
with open(collection, encoding="utf-8") as source:
    steps = json.load(source)[case]["steps"]


def current_routes():
    if step.isdigit():
        return steps[int(step)]["routes"]
    with open(step, encoding="utf-8") as source:
        return steps[int(source.read().strip())]["routes"]


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, status, headers, body):
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_GET(self):
        target = urlsplit(self.path)
        host = target.netloc or self.headers.get("Host", "")
        path, query = unquote(target.path), target.query
        authorization = self.headers.get("Authorization", "")
        if log:
            entry = {
                "method": self.command,
                "host": host,
                "path": path,
                "query": query,
                "accept": self.headers.get("Accept", ""),
                # Whether a credential was sent, never the credential.
                "authorized": bool(authorization),
                "agent": self.headers.get("User-Agent", ""),
            }
            with open(log, "a", encoding="utf-8") as out:
                out.write(json.dumps(entry) + "\n")
        for route in current_routes():
            if (
                route["path"] == path
                and route.get("host", host) == host
                and route.get("query", query) == query
            ):
                break
        else:
            return self.answer(404, {}, '{"message":"Not Found"}')
        if route.get("token") and authorization != route["token"]:
            return self.answer(401, {}, '{"message":"Bad credentials"}')
        headers = dict(route.get("headers") or {})
        if route.get("etag"):
            headers["ETag"] = route["etag"]
            if self.headers.get("If-None-Match") == route["etag"]:
                return self.answer(304, headers, "")
        self.answer(route["status"], headers, route.get("body", ""))

    do_HEAD = do_GET


ThreadingHTTPServer(("0.0.0.0", port), Handler).serve_forever()
