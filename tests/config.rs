//! The configuration file and what stops the app from starting, on the documents the Go app
//! was recorded with. Go: `internal/config` and `cmd/ciview`.

mod common;

use std::collections::HashMap;

use app::ci::Config;
use app::dashboard::Dashboard;
use app::http::middleware::parse_allowed_hosts;
use app::providers::Http;
use common::fixture;
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The configuration as the Go app's own structure was written.
fn recorded(config: &Config) -> Value {
    let list = |items: &[String]| if items.is_empty() { Value::Null } else { json!(items) };
    json!({
        "Viewer": {
            "RefreshInterval": config.viewer.refresh_interval,
            "DiscoveryInterval": config.viewer.discovery_interval,
            "RunnerInterval": config.viewer.runner_interval,
            "HistoryRuns": config.viewer.history_runs,
            "HistoryPages": config.viewer.history_pages,
            "Branch": config.viewer.branch,
        },
        "Sources": config.sources.iter().map(|source| json!({
            "ShowDependabotUpdates": source.show_dependabot_updates,
            "ExistingWorkflowsOnly": source.existing_workflows_only,
            "Name": source.name,
            "Provider": source.provider,
            "BaseURL": source.base_url,
            "TokenEnv": source.token_env,
            "TokenFile": source.token_file,
            "Orgs": list(&source.orgs),
            "Users": list(&source.users),
            "Repos": list(&source.repos),
        })).collect::<Vec<_>>(),
        "Runners": if config.runners.is_empty() { Value::Null } else { json!(config.runners.iter().map(|runner| json!({
            "Source": runner.source,
            "Scope": runner.scope,
            "TokenEnv": runner.token_env,
            "TokenFile": runner.token_file,
        })).collect::<Vec<_>>()) },
    })
}

#[test]
fn documents_load_or_are_refused_as_the_go_app_did() {
    let cases = fixture("config.json");
    let cases = cases["load"].as_array().unwrap();
    assert!(cases.len() > 100);
    for case in cases {
        let name = text(&case["name"]);
        match Config::parse(text(&case["toml"])) {
            Ok(config) => {
                assert_eq!(text(&case["error"]), "", "{name}");
                assert_eq!(recorded(&config), case["config"], "{name}");
                let seconds = |name: &str| case[name].as_f64();
                assert_eq!(
                    Some(config.viewer.refresh().as_secs_f64()),
                    seconds("refresh_seconds"),
                    "{name}"
                );
                assert_eq!(
                    Some(config.viewer.discovery().as_secs_f64()),
                    seconds("discovery_seconds"),
                    "{name}"
                );
                assert_eq!(
                    Some(config.viewer.runner().as_secs_f64()),
                    seconds("runner_seconds"),
                    "{name}"
                );
            }
            Err(invalid) => assert_eq!(invalid.0, text(&case["error"]), "{name}"),
        }
    }
}

#[test]
fn a_file_that_cannot_be_opened_is_refused() {
    let invalid = Config::load("/nonexistent/ciview.toml").unwrap_err();
    assert!(invalid.0.starts_with("open configuration: "), "{invalid}");
}

/// What the app does before it listens: the allowed hosts, the file, each credential.
fn startup(case: &Value, directory: &std::path::Path) -> Result<(), String> {
    for (name, content) in case["files"].as_object().into_iter().flatten() {
        std::fs::write(directory.join(name), text(content)).unwrap();
    }
    let env: HashMap<String, String> = case["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), text(value).to_owned()))
        .collect();
    let document = text(&case["toml"]).replace("{dir}", &directory.to_string_lossy());

    parse_allowed_hosts(text(&case["allowed_hosts"]))?;
    let config = Config::parse(&document).map_err(|invalid| invalid.0)?;
    Dashboard::from_config(&config, &Http::default(), &|name| env.get(name).cloned())
        .map(|_| ())
        .map_err(|invalid| invalid.0)
}

#[test]
fn startup_fails_for_the_reasons_the_go_app_gave() {
    let cases = fixture("config.json");
    let cases = cases["startup"].as_array().unwrap();
    assert_eq!(cases.len(), 18);
    for (index, case) in cases.iter().enumerate() {
        let directory = std::env::temp_dir().join(format!("ciview-startup-{}-{index}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let error = startup(case, &directory).err().unwrap_or_default();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(error, text(&case["error"]), "{}", text(&case["name"]));
    }
}

#[test]
fn a_token_never_appears_in_a_refusal() {
    let document =
        "[[sources]]\nname = \"github\"\nprovider = \"github\"\nrepos = [\"acme/app\"]\ntoken = \"ghp_secret_value\"\n";
    let invalid = Config::parse(document).unwrap_err();
    assert!(!invalid.0.contains("ghp_secret_value"), "{invalid}");
    assert!(!invalid.0.contains("token"), "{invalid}");
}
