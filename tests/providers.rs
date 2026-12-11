//! The provider clients against a fake API: every call the Go clients were recorded making,
//! what they returned, and the requests they sent. Go: `internal/providers`.

mod common;

use std::sync::Arc;

use app::ci::{Failure, Provider, Repository, Run, RunnerTarget, Selection};
use app::providers::forgejo::Forgejo;
use app::providers::github::Github;
use app::providers::{Http, workflow_title};
use common::{Upstream, assert_same, failure, fixture, unreachable};
use serde_json::{Value, json};

fn provider(case: &Value, http: &Http) -> Result<Arc<dyn Provider>, Failure> {
    let text = |name: &str| case[name].as_str().unwrap();
    Ok(if text("provider") == "github" {
        Arc::new(Github::new("source", text("base"), text("token"), http)?)
    } else {
        Arc::new(Forgejo::new("source", text("base"), text("token"), http)?)
    })
}

/// Runs one recorded call: what it returned (when it returns anything on failure) and how it
/// failed.
async fn run(provider: &dyn Provider, call: &Value) -> (Option<Value>, Option<Failure>) {
    let repository = || serde_json::from_value::<Repository>(call["repository"].clone()).unwrap();
    let text = |name: &str| call[name].as_str().unwrap_or_default();
    let split = |result: Result<Value, Failure>| match result {
        Ok(value) => (Some(value), None),
        Err(failure) => (None, Some(failure)),
    };
    match text("op") {
        "discover" => {
            let selection: Selection = serde_json::from_value(call["selection"].clone()).unwrap();
            let (discovery, failure) = provider.discover(&selection, None).await;
            (Some(json!(discovery)), failure)
        }
        "list_runs" => split(
            provider
                .list_runs(&repository(), call["page"].as_i64().unwrap_or(0), None)
                .await
                .map(|page| json!(page)),
        ),
        "get_run" => split(
            provider
                .get_run(&repository(), text("id"), None)
                .await
                .map(|run| json!(run)),
        ),
        "enrich" => {
            let original: Run = serde_json::from_value(call["run"].clone()).unwrap();
            let (run, failure) = provider.enrich_duration(&repository(), &original, None).await;
            (Some(json!(run)), failure)
        }
        "workflow_files" => split(
            provider
                .workflow_catalog(&repository(), text("branch"), None)
                .await
                .map(|catalog| json!(catalog.files)),
        ),
        "workflow_catalog" => split(
            provider
                .workflow_catalog(&repository(), text("branch"), None)
                .await
                .map(|catalog| {
                    json!({
                        "files": catalog.files,
                        "names": catalog.names,
                        "metadata_error": failure(catalog.metadata_error.map(Failure::Provider).as_ref()),
                    })
                }),
        ),
        "list_runners" => {
            let target = RunnerTarget {
                org: call["target"]["org"].as_str().unwrap().to_owned(),
                repo: call["target"]["repo"].as_str().unwrap().to_owned(),
            };
            split(provider.list_runners(&target, None).await.map(|runners| json!(runners)))
        }
        other => panic!("unknown call {other}"),
    }
}

#[tokio::test]
async fn the_clients_answer_and_ask_as_the_go_clients_did() {
    let cases = fixture("providers.json");
    let mut calls = 0;
    let mut requests = 0;
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let upstream = Upstream::start().await;
        upstream.set(&case["routes"]);
        let http = if case["down"] == json!(true) {
            unreachable().await
        } else {
            upstream.http()
        };
        let provider = match provider(case, &http) {
            Ok(provider) => {
                assert_eq!(case["created"], Value::Null, "{name}");
                provider
            }
            Err(refused) => {
                assert_same(&failure(Some(&refused)), &case["created"], name);
                continue;
            }
        };
        // The Go client could list a Forgejo branch's files without their titles. Nothing in the
        // app asked it to, and this client has no such call.
        let mut skipped = false;
        for (index, call) in case["calls"].as_array().unwrap().iter().enumerate() {
            let what = format!("{name} #{index} {}", call["op"]);
            if call["op"] == "workflow_files" && case["provider"] == "forgejo" {
                skipped = true;
                continue;
            }
            let (result, failed) = run(provider.as_ref(), call).await;
            assert_same(&failure(failed.as_ref()), &call["error"], &what);
            if let Some(result) = result {
                assert_same(&result, &call["result"], &what);
            }
            calls += 1;
        }
        let sent = upstream.take();
        let expected = case["requests"].as_array().unwrap();
        let expected = if skipped {
            &expected[..sent.len()]
        } else {
            &expected[..]
        };
        assert_same(&json!(sent), &json!(expected), name);
        requests += sent.len();
    }
    assert_eq!((calls, requests), (100, 145));
}

#[test]
fn a_workflow_title_is_a_plain_string_name() {
    for (definition, title) in [
        ("name: CI\non: push\n", "CI"),
        ("on: push\nname: '  Spaced  '\n", "Spaced"),
        ("name: 2026-10-14\n", ""),
        ("name: 0x1F\n", ""),
        ("name: ~\n", ""),
        ("name: yes\n", "yes"),
        ("name: !!str 42\n", "42"),
        ("name: [a, b]\n", ""),
        ("? [a]\n: b\nname: CI\n", ""),
        ("", ""),
        ("# only a comment\n", ""),
        ("name: CI\n...\n---\nname: Other\n", ""),
        ("name: |\n  Block\n", "Block"),
        ("name: CI\n  bad indent: [\n", ""),
    ] {
        assert_eq!(workflow_title(definition.as_bytes()), title, "{definition:?}");
    }
    assert_eq!(workflow_title(&[0xff, 0xfe]), "");
}
