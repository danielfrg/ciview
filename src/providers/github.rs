//! The GitHub Actions REST API, normalized.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;

use super::rest::{Http, Transport, error, page_query, repo_path, safe_url, segment, stable_key};
use super::workflow_names::workflow_url;
use crate::ci::{
    Deadline, Discovery, Failure, Number, Pending, Provider, ProviderError, Repository, Run, RunPage, Runner,
    RunnerTarget, Selection, Time, WorkflowCatalog, lenient, timestamp,
};
use crate::url::Values;

const PAGE_SIZE: i64 = 100;
const MAX_JOB_PAGES: i64 = 5;
const MAX_RUNNER_PAGES: usize = 10;
const MAX_TIMINGS: usize = 2048;

#[derive(Clone, Copy)]
struct Timing {
    duration: i64,
    start: Time,
    end: Time,
}

pub struct Github {
    transport: Transport,
    timings: Mutex<HashMap<String, Timing>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Head {
    id: Number,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunResponse {
    id: Number,
    workflow_id: Number,
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    path: String,
    #[serde(deserialize_with = "lenient")]
    display_title: String,
    #[serde(deserialize_with = "lenient")]
    head_branch: String,
    head_repository: Option<Head>,
    #[serde(deserialize_with = "lenient")]
    event: String,
    #[serde(deserialize_with = "lenient")]
    html_url: String,
    #[serde(deserialize_with = "lenient")]
    run_attempt: i64,
    #[serde(deserialize_with = "lenient")]
    status: String,
    #[serde(deserialize_with = "lenient")]
    conclusion: String,
    #[serde(deserialize_with = "lenient")]
    created_at: String,
    #[serde(deserialize_with = "lenient")]
    run_started_at: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunsResponse {
    workflow_runs: Option<Vec<RunResponse>>,
    total_count: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Job {
    id: Number,
    #[serde(deserialize_with = "lenient")]
    status: String,
    #[serde(deserialize_with = "lenient")]
    conclusion: String,
    #[serde(deserialize_with = "lenient")]
    started_at: String,
    #[serde(deserialize_with = "lenient")]
    completed_at: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct JobsResponse {
    total_count: Option<i64>,
    jobs: Option<Vec<Job>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Label {
    #[serde(deserialize_with = "lenient")]
    name: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunnerResponse {
    id: Number,
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    os: String,
    #[serde(deserialize_with = "lenient")]
    status: String,
    #[serde(deserialize_with = "lenient")]
    busy: bool,
    #[serde(deserialize_with = "lenient")]
    version: String,
    #[serde(deserialize_with = "lenient")]
    labels: Vec<Label>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RunnersResponse {
    #[serde(deserialize_with = "lenient")]
    runners: Vec<RunnerResponse>,
}

/// A run's normalized state and whether it is final.
fn state(status: &str, conclusion: &str) -> (&'static str, bool) {
    if status == "completed" {
        let state = match conclusion {
            "success" => "success",
            "failure" | "timed_out" | "startup_failure" => "failure",
            "cancelled" => "canceled",
            "skipped" => "skipped",
            "neutral" => "neutral",
            "action_required" | "stale" => "attention",
            _ => "unknown",
        };
        return (state, true);
    }
    let state = match status {
        "queued" | "pending" | "requested" => "queued",
        "waiting" => "waiting",
        "in_progress" => "running",
        _ => "unknown",
    };

    (state, false)
}

fn normalize(repository: &Repository, found: RunResponse) -> Result<Run, ProviderError> {
    let Some(id) = found.id.identity() else {
        return Err(error("invalid_data", "Provider run identity was invalid"));
    };
    let mut workflow = found.workflow_id.0.clone();
    if workflow.is_empty() || workflow == "0" {
        workflow.clone_from(&found.path);
    }
    if workflow.is_empty() {
        return Err(error("invalid_data", "Provider workflow identity was unavailable"));
    }
    let name = [&found.name, &found.path, &workflow]
        .into_iter()
        .find(|name| !name.is_empty())
        .cloned()
        .unwrap_or_default();
    let (state, terminal) = state(&found.status, &found.conclusion);

    Ok(Run {
        id: id.to_owned(),
        workflow_id: workflow,
        workflow_name: name,
        workflow_url: workflow_url(&repository.url, "github", &found.path),
        workflow_file: found.path,
        title: found.display_title,
        branch: found.head_branch,
        head_repository_id: found
            .head_repository
            .and_then(|head| head.id.identity().map(str::to_owned))
            .unwrap_or_default(),
        event: found.event,
        url: safe_url(&found.html_url),
        attempt: found.run_attempt.max(1),
        state: state.to_owned(),
        terminal,
        raw_status: found.status,
        raw_conclusion: found.conclusion,
        created_at: timestamp(&found.created_at).unwrap_or_default(),
        started_at: timestamp(&found.run_started_at),
        finished_at: None,
        duration_ms: None,
        duration_kind: String::new(),
    })
}

fn normalize_runner(found: RunnerResponse) -> Result<Runner, ProviderError> {
    let id = found.id.0;
    if id.is_empty() || id == "0" || found.name.is_empty() || !matches!(found.status.as_str(), "online" | "offline") {
        return Err(error("invalid_data", "Provider runner identity was invalid"));
    }

    Ok(Runner {
        id,
        name: found.name,
        os: found.os,
        status: found.status,
        busy: found.busy,
        labels: found
            .labels
            .into_iter()
            .map(|label| label.name)
            .filter(|name| !name.is_empty())
            .collect(),
        version: found.version,
    })
}

fn timed(mut run: Run, timing: Timing) -> Run {
    run.duration_ms = Some(timing.duration);
    "job_span".clone_into(&mut run.duration_kind);
    run.started_at = Some(timing.start);
    run.finished_at = Some(timing.end);
    run
}

impl Github {
    pub fn new(source: &str, base: &str, token: &str, http: &Http) -> Result<Self, ProviderError> {
        let base = if base.is_empty() {
            "https://api.github.com"
        } else {
            base
        };

        Ok(Self {
            transport: Transport::new(source, "github", base, token, "Bearer", http)?,
            timings: Mutex::new(HashMap::new()),
        })
    }

    async fn runs(&self, repository: &Repository, page: i64, deadline: Deadline) -> Result<RunPage, Failure> {
        if page < 1 {
            return Err(error("invalid_data", "Provider page must be positive").into());
        }
        let path = repo_path(repository)?;
        let target = self
            .transport
            .endpoint(&format!("{path}/actions/runs"), &page_query("github", page, PAGE_SIZE))?;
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

    /// The span of the jobs of the run's own attempt. Timing that was worked out is kept per
    /// repository, run and attempt; a failed read keeps nothing and changes nothing.
    async fn timing(&self, repository: &Repository, original: &Run, deadline: Deadline) -> (Run, Option<Failure>) {
        let mut run = original.clone();
        run.duration_ms = None;
        run.duration_kind.clear();
        run.finished_at = None;
        if !run.terminal {
            return (run, None);
        }
        run.attempt = run.attempt.max(1);
        let attempt = run.attempt.to_string();
        let key = stable_key(&[&repository.key, &repository.owner, &repository.name, &run.id, &attempt]);
        let known = self
            .timings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .copied();
        if let Some(timing) = known {
            return (timed(run, timing), None);
        }
        let fail = |failure: Failure| (original.clone(), Some(failure));
        let path = match repo_path(repository).and_then(|path| segment(&run.id).map(|_| path)) {
            Ok(path) => path,
            Err(error) => return fail(error.into()),
        };
        let mut earliest: Option<Time> = None;
        let mut latest: Option<Time> = None;
        let mut seen = HashSet::new();
        let mut fetched = 0;
        let mut total = -1;
        for page in 1..=MAX_JOB_PAGES {
            let endpoint = format!("{path}/actions/runs/{}/attempts/{attempt}/jobs", run.id);
            let target = match self
                .transport
                .endpoint(&endpoint, &page_query("github", page, PAGE_SIZE))
            {
                Ok(target) => target,
                Err(error) => return fail(error.into()),
            };
            let (body, meta) = match self.transport.get::<JobsResponse>(&target, deadline).await {
                Ok(read) => read,
                Err(failure) => return fail(failure),
            };
            // Every page must carry the count: a short page alone does not prove that every
            // job that ran was returned.
            let (Some(count), Some(jobs)) = (body.total_count.filter(|count| *count >= 0), body.jobs) else {
                return (run, None);
            };
            if total >= 0 && total != count {
                return (run, None);
            }
            total = count;
            let returned = i64::try_from(jobs.len()).unwrap_or(i64::MAX);
            for job in jobs {
                let id = job.id.0;
                if id.is_empty() || !seen.insert(id) {
                    return (run, None);
                }
                fetched += 1;
                let (start, end) = (timestamp(&job.started_at), timestamp(&job.completed_at));
                if job.started_at.is_empty()
                    && job.completed_at.is_empty()
                    && matches!(job.conclusion.as_str(), "skipped" | "cancelled")
                {
                    continue;
                }
                let (Some(start), Some(end)) = (start, end) else {
                    return (run, None);
                };
                if end < start || job.status != "completed" {
                    return (run, None);
                }
                earliest = Some(earliest.map_or(start, |earliest| earliest.min(start)));
                latest = Some(latest.map_or(end, |latest| latest.max(end)));
            }
            match self.transport.has_next(&meta, page, PAGE_SIZE, returned, total) {
                Ok(true) => {}
                Ok(false) => {
                    let (Some(start), Some(end)) = (earliest, latest) else {
                        return (run, None);
                    };
                    if total != fetched {
                        return (run, None);
                    }
                    let timing = Timing {
                        duration: end.millis_since(start),
                        start,
                        end,
                    };
                    let mut timings = self.timings.lock().unwrap_or_else(PoisonError::into_inner);
                    if timings.len() >= MAX_TIMINGS {
                        timings.clear();
                    }
                    timings.insert(key, timing);
                    return (timed(run, timing), None);
                }
                Err(error) => return fail(error.into()),
            }
        }

        (run, None)
    }

    /// Every self-hosted runner of an organization or repository. A list that cannot be read
    /// to its end fails rather than passing for complete.
    async fn runners(&self, target: &RunnerTarget, deadline: Deadline) -> Result<Vec<Runner>, Failure> {
        let invalid = || error("invalid_data", "Invalid runner scope");
        let base = match (target.org.is_empty(), target.repo.is_empty()) {
            (false, true) => format!("/orgs/{}/actions/runners", segment(&target.org)?),
            (true, false) => {
                let (owner, name) = target.repo.split_once('/').ok_or_else(invalid)?;
                let path = repo_path(&Repository {
                    owner: owner.to_owned(),
                    name: name.to_owned(),
                    ..Repository::default()
                })?;
                format!("{path}/actions/runners")
            }
            _ => return Err(invalid().into()),
        };
        let query = Values::from([("per_page".to_owned(), vec!["100".to_owned()])]);
        let mut next = self.transport.endpoint(&base, &query)?;
        let mut runners = Vec::new();
        let mut pages = 0;
        while !next.is_empty() {
            if pages >= MAX_RUNNER_PAGES {
                return Err(error("invalid_data", "Provider runner list was incomplete").into());
            }
            pages += 1;
            let (body, page) = self.transport.get::<RunnersResponse>(&next, deadline).await?;
            for found in body.runners {
                runners.push(normalize_runner(found)?);
            }
            next = self.transport.next_link(&page)?;
        }
        runners.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));

        Ok(runners)
    }
}

impl Provider for Github {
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

    fn enrich_duration<'a>(
        &'a self,
        repository: &'a Repository,
        run: &'a Run,
        deadline: Deadline,
    ) -> Pending<'a, (Run, Option<Failure>)> {
        Box::pin(self.timing(repository, run, deadline))
    }

    fn list_runners<'a>(
        &'a self,
        target: &'a RunnerTarget,
        deadline: Deadline,
    ) -> Pending<'a, Result<Vec<Runner>, Failure>> {
        Box::pin(self.runners(target, deadline))
    }
}
