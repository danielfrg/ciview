//! Whole collection passes against a fake provider API: discovery, runs, timing, workflow
//! files and runners, through updates, outages and rate limits, compared with what the Go app
//! published and asked for. Go: `internal/refresh`, `internal/runners` and `cmd/ciview`.

mod common;

use std::collections::HashMap;

use app::ci::Config;
use app::dashboard::Dashboard;
use common::{Upstream, assert_same, fixture, without_clock};
use serde_json::{Value, json};

fn sorted(mut requests: Vec<Value>) -> Value {
    requests.sort_by_key(Value::to_string);
    json!(requests)
}

#[tokio::test]
async fn collection_publishes_and_asks_as_the_go_app_did() {
    let cases = fixture("collection.json");
    let (mut steps, mut requests) = (0, 0);
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let upstream = Upstream::start().await;
        let env: HashMap<String, String> = case["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
            .collect();
        let config = Config::parse(case["toml"].as_str().unwrap()).unwrap();
        let dashboard = Dashboard::from_config(&config, &upstream.http(), &|name| env.get(name).cloned()).unwrap();

        for step in case["steps"].as_array().unwrap() {
            let what = format!("{name}: {}", step["name"].as_str().unwrap());
            upstream.set(&step["routes"]);
            dashboard.refresh().await;

            let sent = upstream.take();
            requests += sent.len();
            assert_same(
                &sorted(sent),
                &sorted(step["requests"].as_array().unwrap().clone()),
                &what,
            );
            let overview = dashboard.overview().unwrap();
            assert_same(
                &without_clock(&json!(overview)),
                &without_clock(&step["overview"]),
                &what,
            );
            steps += 1;
        }
    }
    assert_eq!((steps, requests), (16, 76));
}
