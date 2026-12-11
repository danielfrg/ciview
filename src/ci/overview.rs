use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::{
    InventoryReader, Issue, Memory, Overview, OverviewReader, RepositorySnapshot, Run, RunnerReader, Time, Workflow,
    matches_branch_scope,
};

/// The cached view: the active inventory joined with the stored snapshots. Reading it never
/// contacts a provider.
pub struct Viewer {
    store: Arc<Memory>,
    inventory: Arc<dyn InventoryReader>,
    runners: Option<Arc<dyn RunnerReader>>,
    history_runs: usize,
    branch: String,
    poll_interval_seconds: i64,
}

impl Viewer {
    pub fn new(
        store: Arc<Memory>,
        inventory: Arc<dyn InventoryReader>,
        history_runs: usize,
        branch: &str,
        poll_interval_seconds: i64,
    ) -> Self {
        Self {
            store,
            inventory,
            runners: None,
            history_runs,
            branch: branch.to_owned(),
            poll_interval_seconds,
        }
    }

    #[must_use]
    pub fn with_runners(mut self, runners: Arc<dyn RunnerReader>) -> Self {
        self.runners = Some(runners);
        self
    }

    pub fn read(&self) -> Overview {
        let inventory = self.inventory.inventory();
        let mut overview = Overview {
            workflows: Vec::new(),
            sources: Vec::with_capacity(inventory.sources.len()),
            runners: self
                .runners
                .as_ref()
                .map(|runners| runners.runners())
                .unwrap_or_default(),
            generated_at: Time::now(),
            poll_interval_seconds: self.poll_interval_seconds,
        };
        let mut seen = HashSet::new();
        for source in inventory.sources {
            let mut state = source;
            for key in state.repositories.clone() {
                if !seen.insert(key.clone()) {
                    continue;
                }
                match self.store.read(&key) {
                    Some(snapshot) => overview.workflows.extend(self.workflows(&snapshot)),
                    None => state
                        .issues
                        .push(Issue::new(&key, "loading", "Waiting for initial scan")),
                }
            }
            overview.sources.push(state);
        }
        overview.workflows.sort_by(|a, b| {
            (&a.repository.source, &a.repository.full_name, &a.name, &a.key).cmp(&(
                &b.repository.source,
                &b.repository.full_name,
                &b.name,
                &b.key,
            ))
        });

        overview
    }

    fn workflows(&self, snapshot: &RepositorySnapshot) -> Vec<Workflow> {
        let repository = &snapshot.repository;
        let branch_scope = if self.branch == "default" {
            repository.default_branch.as_str()
        } else {
            self.branch.as_str()
        };
        let catalog_applies = snapshot.workflow_files_branch == branch_scope && branch_scope != "all";

        let mut groups: BTreeMap<&str, Vec<&Run>> = BTreeMap::new();
        for run in &snapshot.runs {
            if matches_branch_scope(&self.branch, repository, run) {
                groups.entry(run.workflow_id.as_str()).or_default().push(run);
            }
        }

        let mut rows = Vec::with_capacity(groups.len());
        for (workflow_id, runs) in groups {
            // A rerun replaces the previous attempt of the same provider run.
            let mut latest_by_id: BTreeMap<&str, &Run> = BTreeMap::new();
            for run in runs {
                let newer = latest_by_id.get(run.id.as_str()).is_none_or(|prior| {
                    run.attempt > prior.attempt || (run.attempt == prior.attempt && run.created_at > prior.created_at)
                });
                if newer {
                    latest_by_id.insert(run.id.as_str(), run);
                }
            }
            let mut sample: Vec<Run> = latest_by_id.into_values().cloned().collect();
            sample.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
            if self.history_runs > 0 && sample.len() > self.history_runs {
                sample.drain(..sample.len() - self.history_runs);
            }
            let Some(latest) = sample.last().cloned() else { continue };

            let mut name = latest.workflow_name.clone();
            if repository.provider == "forgejo"
                && catalog_applies
                && let Some(title) = snapshot
                    .workflow_names
                    .get(workflow_id)
                    .filter(|title| !title.is_empty())
            {
                name.clone_from(title);
            }
            if name.is_empty() {
                workflow_id.clone_into(&mut name);
            }

            let mut row = Workflow {
                key: stable_key(&repository.key, workflow_id),
                repository: repository.clone(),
                workflow_id: workflow_id.to_owned(),
                workflow_url: latest.workflow_url.clone(),
                name,
                branch_scope: branch_scope.to_owned(),
                coverage: snapshot.coverage.clone(),
                health: snapshot.health.clone(),
                ..Workflow::default()
            };
            if catalog_applies && !latest.workflow_file.is_empty() && !latest.workflow_file.starts_with("dynamic/") {
                row.file_exists = Some(snapshot.workflow_files.contains(&latest.workflow_file));
            }

            let (mut success, mut eligible) = (0_i64, 0_i64);
            let mut completed = false;
            for run in sample.iter().rev() {
                if row.workflow_url.is_empty() {
                    row.workflow_url.clone_from(&run.workflow_url);
                }
                if run.terminal && !completed {
                    completed = true;
                    row.last_completed_duration_ms = run.duration_ms;
                    row.duration_kind.clone_from(&run.duration_kind);
                }
                if run.terminal && run.state == "success" {
                    success += 1;
                    eligible += 1;
                }
                if run.terminal && run.state == "failure" {
                    eligible += 1;
                }
            }
            row.eligible_runs = eligible;
            if eligible > 0 {
                #[allow(clippy::cast_precision_loss)]
                let rate = success as f64 / eligible as f64;
                row.success_rate = Some(rate);
            }
            row.latest_run = Some(latest);
            row.runs = sample;
            rows.push(row);
        }

        rows
    }
}

impl OverviewReader for Viewer {
    fn overview(&self) -> Option<Overview> {
        Some(self.read())
    }
}

/// A workflow's identity across repositories and sources: both parts, each with its length.
pub fn stable_key(repository: &str, workflow_id: &str) -> String {
    format!("{}:{repository}{}:{workflow_id}", repository.len(), workflow_id.len())
}
