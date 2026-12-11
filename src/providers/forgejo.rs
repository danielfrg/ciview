//! The Forgejo (v15 and later) Actions REST API, normalized.

use serde::Deserialize;

use super::rest::{Http, Transport, error, page_query, repo_path, safe_url, segment};
use super::workflow_names::workflow_url;
use crate::ci::{
    Deadline, Discovery, Failure, Number, Pending, Provider, ProviderError, Repository, Run, RunPage, Runner,
    RunnerTarget, Selection, WorkflowCatalog, lenient, timestamp,
};
use crate::url::Values;

const PAGE_SIZE: i64 = 50;

pub struct Forgejo {
    transport: Transport,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunResponse {
    id: Number,
    #[serde(deserialize_with = "lenient")]
    workflow_id: String,
    #[serde(deserialize_with = "lenient")]
    title: String,
    #[serde(deserialize_with = "lenient")]
    prettyref: String,
    #[serde(deserialize_with = "lenient")]
    event: String,
    #[serde(deserialize_with = "lenient")]
    html_url: String,
    #[serde(deserialize_with = "lenient")]
    status: String,
    duration: Option<i64>,
    #[serde(deserialize_with = "lenient")]
    created: String,
    #[serde(deserialize_with = "lenient")]
    started: String,
    #[serde(deserialize_with = "lenient")]
    stopped: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunsResponse {
    workflow_runs: Option<Vec<RunResponse>>,
    total_count: Option<i64>,
}

/// A run's normalized state and whether it is final.
fn state(status: &str) -> (&'static str, bool) {
    match status {
        "waiting" => ("queued", false),
        "running" => ("running", false),
        "blocked" => ("waiting", false),
        "success" => ("success", true),
        "failure" => ("failure", true),
        "cancelled" => ("canceled", true),
        "skipped" => ("skipped", true),
        _ => ("unknown", false),
    }
}

fn normalize(repository: &Repository, found: RunResponse) -> Result<Run, ProviderError> {
    let Some(id) = found.id.identity() else {
        return Err(error("invalid_data", "Provider run identity was invalid"));
    };
    if found.workflow_id.is_empty() {
        return Err(error("invalid_data", "Provider workflow identity was unavailable"));
    }
    let (state, terminal) = state(&found.status);
    let mut run = Run {
        id: id.to_owned(),
        workflow_name: found.workflow_id.clone(),
        workflow_file: found.workflow_id.clone(),
        workflow_url: workflow_url(&repository.url, "forgejo", &found.workflow_id),
        workflow_id: found.workflow_id,
        title: found.title,
        branch: found
            .prettyref
            .strip_prefix("refs/heads/")
            .unwrap_or(&found.prettyref)
            .to_owned(),
        event: found.event,
        url: safe_url(&found.html_url),
        attempt: 1,
        state: state.to_owned(),
        terminal,
        raw_status: found.status,
        created_at: timestamp(&found.created).unwrap_or_default(),
        started_at: timestamp(&found.started),
        ..Run::default()
    };
    if terminal {
        run.finished_at = timestamp(&found.stopped);
        // Forgejo writes a duration as a count of nanoseconds. Zero means there is none.
        if let Some(nanoseconds) = found.duration.filter(|nanoseconds| *nanoseconds > 0) {
            run.duration_ms = Some(nanoseconds / 1_000_000);
            "execution".clone_into(&mut run.duration_kind);
        }
    }

    Ok(run)
}

impl Forgejo {
    pub fn new(source: &str, base: &str, token: &str, http: &Http) -> Result<Self, ProviderError> {
        // The root is checked before the API path is added, so a query or fragment cannot
        // hide the prefix or change where requests go.
        let root = Transport::new(source, "forgejo", base, token, "token", http)?;
        let api = format!("{}/api/v1", root.base.to_string().trim_end_matches('/'));

        Ok(Self {
            transport: Transport::new(source, "forgejo", &api, token, "token", http)?,
        })
    }

    async fn runs(&self, repository: &Repository, page: i64, deadline: Deadline) -> Result<RunPage, Failure> {
        if page < 1 {
            return Err(error("invalid_data", "Provider page must be positive").into());
        }
        let path = repo_path(repository)?;
        let target = self
            .transport
            .endpoint(&format!("{path}/actions/runs"), &page_query("forgejo", page, PAGE_SIZE))?;
        let (body, meta) = self.transport.get::<RunsResponse>(&target, deadline).await?;
        let Some(found) = body.workflow_runs else {
            return Err(error("invalid_data", "Provider run page was invalid").into());
        };
        let count = i64::try_from(found.len()).unwrap_or(i64::MAX);
        let runs = found
            .into_iter()
            .map(|run| normalize(repository, run))
            .collect::<Result<Vec<_>, _>>()?;
        let next = self
            .transport
            .has_next(&meta, page, PAGE_SIZE, count, body.total_count.unwrap_or(-1))?;

        Ok(RunPage { runs, next })
    }

    async fn run(&self, repository: &Repository, id: &str, deadline: Deadline) -> Result<Run, Failure> {
        let path = repo_path(repository)?;
        segment(id)?;
        let target = self
            .transport
            .endpoint(&format!("{path}/actions/runs/{id}"), &Values::new())?;
        let (found, _) = self.transport.get::<RunResponse>(&target, deadline).await?;

        Ok(normalize(repository, found)?)
    }
}

impl Provider for Forgejo {
    fn discover<'a>(
        &'a self,
        selection: &'a Selection,
        deadline: Deadline,
    ) -> Pending<'a, (Discovery, Option<Failure>)> {
        Box::pin(self.transport.discover(selection, PAGE_SIZE, deadline))
    }

    fn workflow_catalog<'a>(
        &'a self,
        repository: &'a Repository,
        branch: &'a str,
        deadline: Deadline,
    ) -> Pending<'a, Result<WorkflowCatalog, Failure>> {
        Box::pin(self.transport.workflow_catalog(repository, branch, deadline))
    }

    fn list_runs<'a>(
        &'a self,
        repository: &'a Repository,
        page: i64,
        deadline: Deadline,
    ) -> Pending<'a, Result<RunPage, Failure>> {
        Box::pin(self.runs(repository, page, deadline))
    }

    fn get_run<'a>(
        &'a self,
        repository: &'a Repository,
        id: &'a str,
        deadline: Deadline,
    ) -> Pending<'a, Result<Run, Failure>> {
        Box::pin(self.run(repository, id, deadline))
    }

    /// A Forgejo run already carries its duration.
    fn enrich_duration<'a>(
        &'a self,
        _: &'a Repository,
        run: &'a Run,
        _: Deadline,
    ) -> Pending<'a, (Run, Option<Failure>)> {
        Box::pin(async move { (run.clone(), None) })
    }

    /// Forgejo runners are not read.
    fn list_runners<'a>(&'a self, _: &'a RunnerTarget, _: Deadline) -> Pending<'a, Result<Vec<Runner>, Failure>> {
        Box::pin(async { Err(error("invalid_data", "Invalid runner scope").into()) })
    }
}
