//! The overview computed from stored snapshots, on the states the Go app was recorded with.
//! Go: `internal/ci` (`overview.go`).

mod common;

use std::sync::Arc;

use app::ci::{
    Inventory, InventoryReader, Memory, OverviewReader, RepositorySnapshot, RunnerReader, RunnerScope, Viewer,
};
use common::{assert_same, fixture, without_clock};
use serde_json::json;

struct Fixed<T>(T);

impl InventoryReader for Fixed<Inventory> {
    fn inventory(&self) -> Inventory {
        self.0.clone()
    }
}

impl RunnerReader for Fixed<Vec<RunnerScope>> {
    fn runners(&self) -> Vec<RunnerScope> {
        self.0.clone()
    }
}

#[test]
fn overviews_are_computed_as_the_go_app_did() {
    let cases = fixture("overviews.json");
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 20);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let store = Arc::new(Memory::new());
        for snapshot in case["snapshots"].as_array().into_iter().flatten() {
            store.write(serde_json::from_value::<RepositorySnapshot>(snapshot.clone()).unwrap());
        }
        let inventory: Inventory = serde_json::from_value(case["inventory"].clone()).unwrap();
        let mut viewer = Viewer::new(
            store,
            Arc::new(Fixed(inventory)),
            usize::try_from(case["history_runs"].as_u64().unwrap()).unwrap(),
            case["branch"].as_str().unwrap(),
            case["refresh_seconds"].as_i64().unwrap(),
        );
        if case["has_runners"] == json!(true) {
            let runners: Vec<RunnerScope> = serde_json::from_value(case["runners"].clone()).unwrap_or_default();
            viewer = viewer.with_runners(Arc::new(Fixed(runners)));
        }

        let overview = viewer.overview().unwrap();
        assert_same(
            &without_clock(&json!(overview)),
            &without_clock(&case["overview"]),
            name,
        );
    }
}
