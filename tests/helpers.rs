//! The small rules, on the inputs the Go app was recorded with. Go: `internal/providers/rest`,
//! `internal/ci` and `internal/mcp`.

mod common;

use app::ci::{Repository, Run, Time, kind_text, matches_branch_scope, parse_runner_scope, timestamp};
use app::http::middleware::parse_allowed_hosts;
use app::providers::rest::{self, Page, Transport};
use app::providers::{Http, workflow_url};
use app::url::{Url, parse_query};
use common::fixture;
use http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

fn cases(name: &str) -> Vec<(Value, Value)> {
    fixture("helpers.json")[name]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| (case["in"].clone(), case["out"].clone()))
        .collect()
}

fn headers(pairs: &Value) -> HeaderMap {
    pairs
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value.as_str().unwrap()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn provider_links_are_kept_only_when_safe() {
    for (input, expected) in cases("safe_url") {
        assert_eq!(json!(rest::safe_url(input.as_str().unwrap())), expected, "{input}");
    }
}

#[test]
fn workflow_history_urls() {
    for (input, expected) in cases("workflow_url") {
        let part = |index: usize| input[index].as_str().unwrap();
        assert_eq!(json!(workflow_url(part(0), part(1), part(2))), expected, "{input}");
    }
}

#[test]
fn resource_names_are_single_segments() {
    for (input, expected) in cases("segment") {
        assert_eq!(
            json!(rest::segment(input.as_str().unwrap()).is_ok()),
            expected,
            "{input}"
        );
    }
}

#[test]
fn provider_timestamps() {
    for (input, expected) in cases("timestamp") {
        assert_eq!(json!(timestamp(input.as_str().unwrap())), expected, "{input}");
    }
}

#[test]
fn stable_keys() {
    for (input, expected) in cases("stable_key") {
        let parts: Vec<&str> = input
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part.as_str().unwrap())
            .collect();
        assert_eq!(json!(rest::stable_key(&parts)), expected, "{input}");
    }
}

#[test]
fn retry_deadlines_from_rate_limit_headers() {
    let now: Time = serde_json::from_value(json!("2026-11-20T12:00:00Z")).unwrap();
    for (input, expected) in cases("retry_at") {
        assert_eq!(json!(rest::retry_at(&headers(&input), now)), expected, "{input}");
    }
}

#[test]
fn runner_scopes() {
    for (input, expected) in cases("runner_scope") {
        let parsed = parse_runner_scope(input.as_str().unwrap());
        let (org, repo) = parsed
            .clone()
            .map(|target| (target.org, target.repo))
            .unwrap_or_default();
        assert_eq!(
            json!({ "ok": parsed.is_some(), "org": org, "repo": repo }),
            expected,
            "{input}"
        );
    }
}

#[test]
fn allowed_hosts_are_exact_names_or_addresses() {
    for (input, expected) in cases("allowed_hosts") {
        let parsed = parse_allowed_hosts(input.as_str().unwrap());
        assert_eq!(json!(parsed.is_ok()), expected["ok"], "{input}");
        if let Ok(hosts) = parsed {
            let expected: Vec<String> = serde_json::from_value(expected["hosts"].clone()).unwrap_or_default();
            assert_eq!(hosts, expected, "{input}");
        }
    }
}

#[test]
fn provider_failures_have_fixed_text() {
    for (input, expected) in cases("provider_error") {
        assert_eq!(json!(kind_text(input.as_str().unwrap())), expected, "{input}");
    }
}

#[test]
fn runs_belong_to_a_branch_scope() {
    for (input, expected) in cases("branch_scope") {
        let repository: Repository = serde_json::from_value(input["repository"].clone()).unwrap();
        let run: Run = serde_json::from_value(input["run"].clone()).unwrap();
        let scope = input["scope"].as_str().unwrap();
        assert_eq!(
            json!(matches_branch_scope(scope, &repository, &run)),
            expected,
            "{input}"
        );
    }
}

fn failure(result: &Result<String, app::ci::ProviderError>) -> Value {
    match result {
        Ok(url) => json!({ "url": url, "error": null }),
        Err(error) => json!({
            "url": "",
            "error": { "kind": error.kind, "message": error.message, "retry": error.retry_at.is_some() },
        }),
    }
}

#[test]
fn requests_and_pagination_stay_inside_the_base() {
    for (input, expected) in cases("transport") {
        let base = input.as_str().unwrap();
        let transport = Transport::new("source", "github", base, "", "Bearer", &Http::default());
        assert_eq!(json!(transport.is_ok()), expected["ok"], "{base}");
        let Ok(transport) = transport else {
            let error = transport.err().unwrap();
            assert_eq!(json!(error.kind), expected["error"]["kind"], "{base}");
            assert_eq!(json!(error.message), expected["error"]["message"], "{base}");
            continue;
        };
        assert_eq!(json!(transport.base.to_string()), expected["base"], "{base}");
        let mut checked = 0;
        for (name, expected) in expected.as_object().unwrap() {
            if let Some(endpoint) = name.strip_prefix("endpoint ") {
                let (path, query) = endpoint.split_once('?').unwrap();
                let (query, _) = parse_query(query);
                assert_eq!(&failure(&transport.endpoint(path, &query)), expected, "{base}: {name}");
                checked += 1;
            } else if let Some(link) = name.strip_prefix("next ") {
                let mut headers = HeaderMap::new();
                headers.insert("link", HeaderValue::from_str(link).unwrap());
                let page = Page {
                    headers,
                    url: Url::parse(&format!("{}/orgs/acme/repos?page=1", transport.base)).unwrap(),
                };
                assert_eq!(&failure(&transport.next_link(&page)), expected, "{base}: {name}");
                checked += 1;
            }
        }
        assert_eq!(checked, 20, "{base}");
    }
}
