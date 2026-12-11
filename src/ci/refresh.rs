//! Background collection: discovers each source's repositories, reads their runs and publishes
//! one snapshot per repository. A source is read by one pass at a time; sources and
//! repositories publish independently of each other.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;

use super::{
    Coverage, Deadline, Discovery, Failure, Health, Inventory, InventoryReader, Issue, Memory, Provider, ProviderError,
    Repository, RepositoryKey, RepositorySnapshot, Run, Selection, SourceState, Time, kind_text, matches_branch_scope,
};

const REPOSITORY_CONCURRENCY: usize = 4;

/// What collection needs to know of the viewer's configuration.
#[derive(Debug, Clone)]
pub struct Settings {
    pub branch: String,
    pub history_runs: usize,
    pub history_pages: i64,
    pub refresh: Duration,
    pub discovery: Duration,
}

/// What collection needs to know of one configured source.
#[derive(Debug, Clone, Default)]
pub struct SourceSettings {
    pub name: String,
    pub provider: String,
    pub selection: Selection,
    pub existing_workflows_only: bool,
    pub show_dependabot_updates: bool,
}

#[derive(Default)]
struct State {
    repositories: BTreeMap<RepositoryKey, Repository>,
    discovery_issues: Vec<Issue>,
    repository_issues: BTreeMap<RepositoryKey, Vec<Issue>>,
    health: BTreeMap<RepositoryKey, String>,
    last_discovery: Option<Time>,
    discovery_attempted: bool,
    discovery_failed: bool,
    retry_at: Option<Time>,
}

struct Source {
    settings: SourceSettings,
    provider: Option<Arc<dyn Provider>>,
    gate: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

impl Source {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The deadline the provider asked the source to wait for, while it is still ahead.
    fn cooling_until(&self) -> Option<Time> {
        self.state().retry_at.filter(|retry| Time::now() < *retry)
    }

    fn cooling(&self) -> bool {
        self.cooling_until().is_some()
    }

    fn cooldown_error(&self) -> Option<Failure> {
        self.cooling_until().map(|retry| {
            Failure::Provider(ProviderError {
                kind: "rate_limit".to_owned(),
                message: String::new(),
                retry_at: Some(retry.0),
            })
        })
    }
}

pub struct Coordinator {
    settings: Settings,
    store: Arc<Memory>,
    sources: Vec<Source>,
    request_timeout: Duration,
}

fn seconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

impl Coordinator {
    /// A source whose provider could not be set up is given as `None` and reported unavailable.
    pub fn new(
        settings: Settings,
        sources: Vec<(SourceSettings, Option<Arc<dyn Provider>>)>,
        store: Arc<Memory>,
    ) -> Self {
        let sources = sources
            .into_iter()
            .map(|(settings, provider)| {
                let state = State {
                    discovery_issues: settings
                        .selection
                        .repos
                        .iter()
                        .map(|name| Issue::new(name, "loading", "Waiting for initial discovery"))
                        .collect(),
                    ..State::default()
                };
                Source {
                    settings,
                    provider,
                    gate: tokio::sync::Mutex::new(()),
                    state: Mutex::new(state),
                }
            })
            .collect();

        Self {
            settings,
            store,
            sources,
            request_timeout: Duration::from_secs(30),
        }
    }

    pub fn sources(&self) -> usize {
        self.sources.len()
    }

    /// Collects one source, then waits the refresh interval, forever.
    pub async fn run_source(&self, index: usize) {
        loop {
            self.refresh_source(&self.sources[index]).await;
            tokio::time::sleep(self.settings.refresh).await;
        }
    }

    /// One collection pass over every source. Provider failures are recorded in health.
    pub async fn refresh(&self) {
        futures_util::future::join_all(self.sources.iter().map(|source| self.refresh_source(source))).await;
    }

    fn deadline(&self) -> Deadline {
        Some(tokio::time::Instant::now() + self.request_timeout)
    }

    fn defer_source(&self, source: &Source, failure: Option<&Failure>) {
        let Some(Failure::Provider(error)) = failure else {
            return;
        };
        let now = Time::now();
        let retry = match error.retry_at.map(Time) {
            Some(retry) if retry > now => retry,
            None if error.is_rate_limit() => now.plus_seconds(seconds(self.settings.refresh)),
            _ => return,
        };
        let mut state = source.state();
        if state.retry_at.is_none_or(|current| retry > current) {
            state.retry_at = Some(retry);
        }
    }

    async fn refresh_source(&self, source: &Source) {
        let _gate = source.gate.lock().await;
        if source.cooling() {
            return;
        }
        let discover = {
            let state = source.state();
            state.discovery_failed
                || state.last_discovery.is_none_or(|last| {
                    Time::now().millis_since(last)
                        >= i64::try_from(self.settings.discovery.as_millis()).unwrap_or(i64::MAX)
                })
        };
        let Some(provider) = &source.provider else {
            let mut state = source.state();
            state.discovery_attempted = true;
            state.discovery_failed = true;
            state.discovery_issues = vec![Issue::new("", "unavailable", "Source provider is unavailable")];
            return;
        };
        if discover {
            let (discovery, failure) = provider.discover(&source.settings.selection, self.deadline()).await;
            // A failed discovery can hold repositories verified before the failure. The
            // cooldown is set before they are reconciled or any runs are read.
            self.defer_source(source, failure.as_ref());
            self.reconcile_discovery(source, discovery, failure.as_ref());
            if source.cooling() {
                return;
            }
        }
        let repositories: Vec<Repository> = source.state().repositories.values().cloned().collect();
        futures_util::stream::iter(repositories)
            .for_each_concurrent(REPOSITORY_CONCURRENCY, |repository| async move {
                if !source.cooling() {
                    self.scan(source, provider.as_ref(), &repository, discover).await;
                }
            })
            .await;
    }

    #[allow(clippy::too_many_lines)]
    async fn scan(&self, source: &Source, provider: &dyn Provider, repository: &Repository, reconcile: bool) {
        let deadline = self.deadline();
        let expired = || deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline);
        let prior = self.store.read(&repository.key);
        let now = Time::now();
        let settings = &source.settings;

        // The branch's workflow files annotate historical rows. Only sources that ask for it
        // drop rows whose file is gone. A view of all branches has no single ref to read.
        let mut workflow_files: Option<HashSet<String>> = None;
        let mut catalog_files = Vec::new();
        let mut catalog_names = BTreeMap::new();
        let mut catalog_branch = String::new();
        let mut catalog_failure = None;
        if self.settings.branch != "all" {
            let branch = if self.settings.branch == "default" {
                repository.default_branch.as_str()
            } else {
                self.settings.branch.as_str()
            };
            if let Some(failure) = source.cooldown_error() {
                return self.fail(source, repository, prior, now, &failure);
            }
            match provider.workflow_catalog(repository, branch, deadline).await {
                Ok(catalog) => {
                    if let Some(error) = catalog.metadata_error {
                        self.defer_source(source, Some(&Failure::Provider(error)));
                    }
                    workflow_files = Some(catalog.files.iter().cloned().collect());
                    catalog_files = catalog.files;
                    catalog_names = catalog.names;
                    branch.clone_into(&mut catalog_branch);
                }
                Err(failure) => {
                    if settings.existing_workflows_only {
                        return self.fail(source, repository, prior, now, &failure);
                    }
                    self.defer_source(source, Some(&failure));
                    catalog_failure = Some(failure);
                }
            }
        }
        let visible = |run: &Run| {
            let generated = repository.provider == "github"
                && !settings.show_dependabot_updates
                && run.workflow_file.starts_with("dynamic/dependabot/");
            !generated
                && (!settings.existing_workflows_only
                    || workflow_files
                        .as_ref()
                        .is_none_or(|files| files.contains(&run.workflow_file)))
        };

        let mut old: BTreeMap<String, Run> = BTreeMap::new();
        for run in prior.iter().flat_map(|prior| &prior.runs) {
            if visible(run) {
                old.insert(run.id.clone(), run.clone());
            }
        }
        let prior_succeeded = prior
            .as_ref()
            .is_some_and(|prior| prior.health.last_success_at.is_some());
        let prior_partial = prior.as_ref().is_some_and(|prior| prior.coverage.partial);

        let mut collected: HashMap<String, Run> = HashMap::new();
        let mut coverage = Coverage::default();
        for page in 1..=self.settings.history_pages {
            if expired() {
                return self.fail(source, repository, prior, now, &Failure::TimedOut);
            }
            if let Some(failure) = source.cooldown_error() {
                return self.fail(source, repository, prior, now, &failure);
            }
            let runs = match provider.list_runs(repository, page, deadline).await {
                Ok(runs) => runs,
                Err(failure) => return self.fail(source, repository, prior, now, &failure),
            };
            let mut bridge = false;
            for run in runs.runs {
                coverage.fetched_runs += 1;
                if coverage.oldest_fetched_at.is_none_or(|oldest| run.created_at < oldest) {
                    coverage.oldest_fetched_at = Some(run.created_at);
                }
                if !visible(&run) {
                    continue;
                }
                bridge |= old.contains_key(&run.id);
                merge_run(&mut collected, run, &old);
            }
            if !runs.next {
                break;
            }
            if page == self.settings.history_pages {
                coverage.partial = true;
                break;
            }
            // Between discoveries, a page that reaches known runs is enough.
            if !reconcile && prior_succeeded && bridge {
                coverage.partial = prior_partial;
                break;
            }
        }
        for (id, run) in &old {
            if collected.contains_key(id) {
                continue;
            }
            if run.terminal {
                collected.insert(id.clone(), run.clone());
                continue;
            }
            // A run that was unfinished and is no longer listed is asked for by itself.
            if expired() {
                return self.fail(source, repository, prior, now, &Failure::TimedOut);
            }
            if let Some(failure) = source.cooldown_error() {
                return self.fail(source, repository, prior, now, &failure);
            }
            match provider.get_run(repository, id, deadline).await {
                Ok(updated) => merge_run(&mut collected, updated, &old),
                Err(failure) => return self.fail(source, repository, prior, now, &failure),
            }
        }

        let mut runs: Vec<Run> = collected.into_values().collect();
        runs.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut retained = Vec::with_capacity(runs.len());
        for run in runs {
            if !matches_branch_scope(&self.settings.branch, repository, &run) {
                continue;
            }
            let count = counts.entry(run.workflow_id.clone()).or_default();
            *count += 1;
            if *count <= self.settings.history_runs || !run.terminal {
                retained.push(run);
            }
        }

        let mut health = Health {
            state: "healthy".to_owned(),
            message: String::new(),
            last_attempt_at: now,
            last_success_at: Some(now),
            retry_at: None,
        };
        let mut issues = Vec::new();
        if let Some(failure) = &catalog_failure {
            let (kind, message) = failure.safe();
            "partial".clone_into(&mut health.state);
            "Workflow file status unavailable".clone_into(&mut health.message);
            issues.push(Issue::new(
                &repository.full_name,
                &kind,
                &format!("Workflow file status unavailable: {message}"),
            ));
        }
        // Timing is read for the newest finished run of each workflow that lacks it.
        let mut enriched = HashSet::new();
        #[allow(clippy::needless_range_loop)]
        for index in 0..retained.len() {
            let run = &retained[index];
            if !run.terminal || !enriched.insert(run.workflow_id.clone()) {
                continue;
            }
            if run.duration_ms.is_some_and(|ms| ms >= 0) {
                continue;
            }
            let (timed, failure) = match source.cooldown_error() {
                Some(failure) => (run.clone(), Some(failure)),
                None => provider.enrich_duration(repository, run, deadline).await,
            };
            if let Some(failure) = failure {
                self.defer_source(source, Some(&failure));
                let (kind, message) = failure.safe();
                "partial".clone_into(&mut health.state);
                "Execution timing unavailable".clone_into(&mut health.message);
                issues.push(Issue::new(
                    &repository.full_name,
                    &kind,
                    &format!("Execution timing unavailable: {message}"),
                ));
                continue;
            }
            // Enrichment supplies timing only, never a run's identity or status.
            let run = &mut retained[index];
            run.duration_ms = timed.duration_ms;
            run.duration_kind = timed.duration_kind;
            run.started_at = timed.started_at;
            run.finished_at = timed.finished_at;
        }
        if retained.is_empty() {
            issues.push(Issue::new(
                &repository.full_name,
                "no_observed_runs",
                "No observed runs in the selected branch scope",
            ));
            if coverage.partial {
                issues.push(Issue::new(
                    &repository.full_name,
                    "limited_history",
                    "History scan reached its page limit",
                ));
            }
        }
        health.retry_at = source.cooling_until();

        let state = health.state.clone();
        self.store.write(RepositorySnapshot {
            repository: repository.clone(),
            runs: retained,
            coverage,
            health,
            workflow_names: catalog_names,
            workflow_files: catalog_files,
            workflow_files_branch: catalog_branch,
        });
        let mut shared = source.state();
        shared.health.insert(repository.key.clone(), state);
        shared.repository_issues.insert(repository.key.clone(), issues);
    }

    /// Publishes a failed read: the runs read before stay, marked stale.
    fn fail(
        &self,
        source: &Source,
        repository: &Repository,
        prior: Option<RepositorySnapshot>,
        now: Time,
        failure: &Failure,
    ) {
        self.defer_source(source, Some(failure));
        let (kind, message) = failure.safe();
        let mut snapshot = prior.unwrap_or_default();
        snapshot.repository = repository.clone();
        let state = if snapshot.health.last_success_at.is_some() {
            "stale"
        } else {
            "unavailable"
        };
        state.clone_into(&mut snapshot.health.state);
        message.clone_into(&mut snapshot.health.message);
        snapshot.health.last_attempt_at = now;
        if let Some(retry) = source.state().retry_at {
            snapshot.health.retry_at = Some(retry);
        }
        self.store.write(snapshot);
        let mut shared = source.state();
        shared.health.insert(repository.key.clone(), state.to_owned());
        shared.repository_issues.insert(
            repository.key.clone(),
            vec![Issue::new(&repository.full_name, &kind, message)],
        );
    }

    /// Publishes what discovery verified, even when it was partial. Only a complete discovery
    /// without an error may remove repositories that were active before.
    fn reconcile_discovery(&self, source: &Source, mut discovery: Discovery, failure: Option<&Failure>) {
        let mut issues = std::mem::take(&mut discovery.issues);
        for issue in &mut issues {
            if !matches!(issue.kind.as_str(), "loading" | "no_observed_runs" | "limited_history") {
                kind_text(&issue.kind).clone_into(&mut issue.message);
            }
        }
        if let Some(failure) = failure {
            discovery.complete = false;
            let (kind, text) = failure.safe();
            let mut message = text.to_owned();
            if let Some(retry) = source.cooling_until() {
                message.push_str("; retry after ");
                message.push_str(&retry.to_seconds_text());
            }
            issues.push(Issue::new("", &kind, &message));
        }
        if !discovery.complete && issues.is_empty() {
            issues.push(Issue::new(
                "",
                "partial",
                "Repository discovery is incomplete; retaining previously observed repositories",
            ));
        }
        let mut repositories: BTreeMap<RepositoryKey, Repository> = BTreeMap::new();
        for repository in discovery.repositories {
            if self.store.read(&repository.key).is_none() {
                self.store.write(RepositorySnapshot {
                    repository: repository.clone(),
                    health: Health {
                        state: "loading".to_owned(),
                        retry_at: source.cooling_until(),
                        ..Health::default()
                    },
                    ..RepositorySnapshot::default()
                });
            }
            repositories.insert(repository.key.clone(), repository);
        }

        let cooling = source.cooling();
        let mut state = source.state();
        if !discovery.complete {
            for (key, repository) in &state.repositories {
                repositories.entry(key.clone()).or_insert_with(|| repository.clone());
            }
        }
        if cooling {
            // Selections after an early return for a cooldown were not verified. They keep
            // their names rather than disappearing.
            for selection in &source.settings.selection.repos {
                let wanted = selection.to_lowercase();
                let covered = repositories.values().any(|r| r.full_name.to_lowercase() == wanted)
                    || issues.iter().any(|issue| issue.repository.to_lowercase() == wanted);
                if !covered {
                    issues.push(Issue::new(
                        selection,
                        "loading",
                        "Repository discovery deferred until source retry",
                    ));
                }
            }
        }
        state.discovery_issues = issues;
        state.discovery_attempted = true;
        state.discovery_failed = failure.is_some();
        if failure.is_none() {
            state.last_discovery = Some(Time::now());
        }
        for (key, repository) in &repositories {
            if !state.health.contains_key(key) {
                state.health.insert(key.clone(), "loading".to_owned());
                state.repository_issues.insert(
                    key.clone(),
                    vec![Issue::new(
                        &repository.full_name,
                        "loading",
                        "Waiting for initial run scan",
                    )],
                );
            }
        }
        state.health.retain(|key, _| repositories.contains_key(key));
        state.repository_issues.retain(|key, _| repositories.contains_key(key));
        state.repositories = repositories;
    }
}

impl InventoryReader for Coordinator {
    fn inventory(&self) -> Inventory {
        let sources = self
            .sources
            .iter()
            .map(|source| {
                let state = source.state();
                let mut issues = state.discovery_issues.clone();
                let mut view = SourceState {
                    name: source.settings.name.clone(),
                    provider: source.settings.provider.clone(),
                    state: "healthy".to_owned(),
                    repositories: state.repositories.keys().cloned().collect(),
                    issues: Vec::new(),
                    last_discovery_at: state.last_discovery,
                };
                if !state.discovery_attempted {
                    "loading".clone_into(&mut view.state);
                } else if !state.discovery_issues.is_empty() {
                    "partial".clone_into(&mut view.state);
                }
                for key in &view.repositories {
                    issues.extend(state.repository_issues.get(key).cloned().unwrap_or_default());
                }
                let total = state.repositories.len();
                let count = |wanted: &str| {
                    state
                        .repositories
                        .keys()
                        .filter(|key| state.health.get(*key).is_some_and(|health| health == wanted))
                        .count()
                };
                if total > 0 {
                    let (unavailable, stale, loading, partial) =
                        (count("unavailable"), count("stale"), count("loading"), count("partial"));
                    if unavailable == total {
                        "unavailable".clone_into(&mut view.state);
                    } else if stale == total {
                        "stale".clone_into(&mut view.state);
                    } else if loading == total && state.discovery_issues.is_empty() {
                        "loading".clone_into(&mut view.state);
                    } else if stale + unavailable + partial + loading > 0 {
                        "partial".clone_into(&mut view.state);
                    }
                } else if state.discovery_attempted && !state.discovery_issues.is_empty() {
                    "unavailable".clone_into(&mut view.state);
                }
                view.issues = issues;
                view
            })
            .collect();

        Inventory { sources }
    }
}

/// Keeps the newest attempt of a run, and the timing already known for the same attempt.
fn merge_run(values: &mut HashMap<String, Run>, mut run: Run, old: &BTreeMap<String, Run>) {
    if let Some(previous) = old.get(&run.id) {
        if previous.attempt > run.attempt {
            run = previous.clone();
        } else if previous.attempt == run.attempt
            && run.terminal
            && previous.terminal
            && run.duration_ms.is_none()
            && previous.duration_ms.is_some_and(|ms| ms >= 0)
        {
            run.duration_ms = previous.duration_ms;
            run.duration_kind.clone_from(&previous.duration_kind);
            run.started_at = previous.started_at;
            run.finished_at = previous.finished_at;
        }
    }
    if values
        .get(&run.id)
        .is_none_or(|existing| run.attempt >= existing.attempt)
    {
        values.insert(run.id.clone(), run);
    }
}
