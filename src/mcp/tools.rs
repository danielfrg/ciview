//! What an agent can read: workflows, their runs, the state of each source and the self-hosted
//! runners. Every tool reads the cached overview the page and the API read; none contacts a
//! provider, and lists are bounded.

use std::sync::LazyLock;

use serde::Serialize;
use serde_json::Value;

use crate::ci::{Coverage, Health, Issue, Overview, Repository, Run, Time, Workflow};
use crate::dashboard::Dashboard;
use crate::go;

const TOOLS: &str = include_str!("tools.json");

/// The tools as the Go app described them: names, descriptions, annotations and schemas.
static DEFINITIONS: LazyLock<Vec<Value>> =
    LazyLock::new(|| serde_json::from_str(TOOLS).expect("the tool definitions are JSON"));

/// The definitions as one line of JSON, with every key where the Go app wrote it.
static COMPACT: LazyLock<String> = LazyLock::new(|| {
    let mut out = String::with_capacity(TOOLS.len());
    let (mut quoted, mut escaped) = (false, false);
    for character in TOOLS.chars() {
        if quoted {
            out.push(character);
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
        } else if !character.is_whitespace() {
            quoted = character == '"';
            out.push(character);
        }
    }
    out
});

const UNAVAILABLE: &str = "Cached overview unavailable; try again";

pub fn definitions() -> &'static str {
    &COMPACT
}

pub fn input_schema(name: &str) -> Option<Value> {
    DEFINITIONS
        .iter()
        .find(|tool| tool["name"] == name)
        .map(|tool| tool["inputSchema"].clone())
}

fn text<'a>(arguments: &'a Value, name: &str) -> &'a str {
    arguments[name].as_str().unwrap_or_default()
}

// A whole number sent as `2.0` is still that number.
#[allow(clippy::cast_possible_truncation)]
fn integer(arguments: &Value, name: &str) -> Option<i64> {
    let value = &arguments[name];
    value.as_i64().or_else(|| {
        value
            .as_f64()
            .filter(|number| number.fract() == 0.0)
            .map(|number| number as i64)
    })
}

/// The slice of `total` results a call asked for, and where the next one starts.
fn bounds(arguments: &Value, total: usize) -> Result<(usize, usize, Option<usize>), String> {
    let limit = integer(arguments, "limit").unwrap_or(20);
    let offset = integer(arguments, "offset").unwrap_or(0);
    let (Ok(limit @ 1..=100), Ok(offset)) = (usize::try_from(limit), usize::try_from(offset)) else {
        return Err("limit must be 1 to 100 and offset must be nonnegative".to_owned());
    };
    let start = offset.min(total);
    let end = start + limit.min(total - start);

    Ok((start, end, (end < total).then_some(end)))
}

/// A workflow without its runs, and with its health message reduced to the state.
#[derive(Serialize)]
struct WorkflowView<'a> {
    key: &'a str,
    repository: &'a Repository,
    workflow_id: &'a str,
    workflow_url: &'a str,
    name: &'a str,
    branch_scope: &'a str,
    file_exists: Option<bool>,
    latest_run: &'a Option<Run>,
    last_completed_duration_ms: Option<i64>,
    duration_kind: &'a str,
    success_rate: Value,
    eligible_runs: i64,
    coverage: &'a Coverage,
    health: Health,
}

/// A repository's health as an agent sees it: the state, never the stored message.
fn health(workflow: &Workflow) -> Health {
    let mut health = workflow.health.clone();
    health.message = if health.state.is_empty() || health.state == "healthy" {
        String::new()
    } else {
        format!("Cached source status: {}", health.state)
    };
    health
}

fn view(workflow: &Workflow) -> WorkflowView<'_> {
    // The rate is written as the overview writes it.
    let rate = serde_json::to_value(workflow).map_or(Value::Null, |workflow| workflow["success_rate"].clone());

    WorkflowView {
        key: &workflow.key,
        repository: &workflow.repository,
        workflow_id: &workflow.workflow_id,
        workflow_url: &workflow.workflow_url,
        name: &workflow.name,
        branch_scope: &workflow.branch_scope,
        file_exists: workflow.file_exists,
        latest_run: &workflow.latest_run,
        last_completed_duration_ms: workflow.last_completed_duration_ms,
        duration_kind: &workflow.duration_kind,
        success_rate: rate,
        eligible_runs: workflow.eligible_runs,
        coverage: &workflow.coverage,
        health: health(workflow),
    }
}

#[derive(Serialize)]
struct Workflows<'a> {
    generated_at: Time,
    poll_interval_seconds: i64,
    workflows: Vec<WorkflowView<'a>>,
    total: usize,
    next_offset: Option<usize>,
}

#[derive(Serialize)]
struct OneWorkflow<'a> {
    generated_at: Time,
    poll_interval_seconds: i64,
    workflow: WorkflowView<'a>,
}

#[derive(Serialize)]
struct Runs<'a> {
    generated_at: Time,
    poll_interval_seconds: i64,
    workflow_key: &'a str,
    runs: &'a [&'a Run],
    coverage: &'a Coverage,
    health: Health,
    total: usize,
    next_offset: Option<usize>,
}

#[derive(Serialize)]
struct SourceView<'a> {
    name: &'a str,
    provider: &'a str,
    state: &'a str,
    repository_count: usize,
    issues: Vec<Issue>,
    issues_truncated: bool,
    last_discovery_at: Option<Time>,
}

#[derive(Serialize)]
struct Sources<'a> {
    generated_at: Time,
    poll_interval_seconds: i64,
    sources: Vec<SourceView<'a>>,
    total: usize,
    next_offset: Option<usize>,
}

#[derive(Serialize)]
struct RunnerRow<'a> {
    id: &'a str,
    name: &'a str,
    os: &'a str,
    status: &'a str,
    busy: bool,
    labels: &'a [String],
    version: &'a str,
    scope: &'a str,
    scope_state: &'a str,
    as_of: Option<Time>,
}

#[derive(Serialize)]
struct ScopeStatus<'a> {
    scope: &'a str,
    source: &'a str,
    state: &'a str,
    kind: &'a str,
    message: &'a str,
    as_of: Option<Time>,
    runner_count: usize,
}

#[derive(Serialize)]
struct Runners<'a> {
    generated_at: Time,
    poll_interval_seconds: i64,
    runners: &'a [RunnerRow<'a>],
    scopes: Vec<ScopeStatus<'a>>,
    total: usize,
    next_offset: Option<usize>,
}

/// A tool's output, with its keys in order as the Go app's were.
fn output(value: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value)
        .map(go::sorted)
        .map_err(|_| UNAVAILABLE.to_owned())
}

fn find<'a>(overview: &'a Overview, key: &str) -> Result<&'a Workflow, String> {
    overview
        .workflows
        .iter()
        .find(|workflow| workflow.key == key)
        .ok_or_else(|| "Workflow not found".to_owned())
}

/// Runs a tool whose arguments already passed its input schema.
pub fn call(dashboard: &Dashboard, name: &str, arguments: &Value) -> Result<Value, String> {
    let read = || dashboard.overview().ok_or_else(|| UNAVAILABLE.to_owned());
    match name {
        "list_workflows" => {
            bounds(arguments, 0)?;
            let overview = read()?;
            let query = text(arguments, "query").to_lowercase();
            let (provider, source, repository, status) = (
                text(arguments, "provider"),
                text(arguments, "source"),
                text(arguments, "repository"),
                text(arguments, "status"),
            );
            let mut found: Vec<&Workflow> = overview
                .workflows
                .iter()
                .filter(|workflow| {
                    let repo = &workflow.repository;
                    (provider.is_empty() || repo.provider == provider)
                        && (source.is_empty() || repo.source == source)
                        && (repository.is_empty() || repository == repo.key || repository == repo.full_name)
                        && (status.is_empty() || workflow.latest_run.as_ref().is_some_and(|run| run.state == status))
                })
                .filter(|workflow| {
                    let repo = &workflow.repository;
                    let haystack = [
                        workflow.name.as_str(),
                        &workflow.workflow_id,
                        &repo.full_name,
                        &repo.source,
                        &repo.provider,
                        &workflow.branch_scope,
                    ]
                    .join(" ")
                    .to_lowercase();
                    query.split_whitespace().all(|word| haystack.contains(word))
                })
                .collect();
            found.sort_by(|a, b| a.key.cmp(&b.key));
            let (start, end, next_offset) = bounds(arguments, found.len())?;
            output(&Workflows {
                generated_at: overview.generated_at,
                poll_interval_seconds: overview.poll_interval_seconds,
                workflows: found[start..end].iter().map(|workflow| view(workflow)).collect(),
                total: found.len(),
                next_offset,
            })
        }
        "get_workflow" => {
            let overview = read()?;
            let workflow = find(&overview, text(arguments, "workflow_key"))?;
            output(&OneWorkflow {
                generated_at: overview.generated_at,
                poll_interval_seconds: overview.poll_interval_seconds,
                workflow: view(workflow),
            })
        }
        "list_runs" => {
            bounds(arguments, 0)?;
            let overview = read()?;
            let workflow = find(&overview, text(arguments, "workflow_key"))?;
            let mut runs: Vec<&Run> = workflow.runs.iter().collect();
            runs.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| b.attempt.cmp(&a.attempt))
            });
            let (start, end, next_offset) = bounds(arguments, runs.len())?;
            output(&Runs {
                generated_at: overview.generated_at,
                poll_interval_seconds: overview.poll_interval_seconds,
                workflow_key: &workflow.key,
                runs: &runs[start..end],
                coverage: &workflow.coverage,
                health: health(workflow),
                total: runs.len(),
                next_offset,
            })
        }
        "get_source_status" => {
            bounds(arguments, 0)?;
            let overview = read()?;
            let wanted = text(arguments, "source");
            let mut found: Vec<_> = overview
                .sources
                .iter()
                .filter(|source| wanted.is_empty() || source.name == wanted)
                .collect();
            if !wanted.is_empty() && found.is_empty() {
                return Err("Source not found".to_owned());
            }
            found.sort_by(|a, b| a.name.cmp(&b.name));
            let (start, end, next_offset) = bounds(arguments, found.len())?;
            output(&Sources {
                generated_at: overview.generated_at,
                poll_interval_seconds: overview.poll_interval_seconds,
                sources: found[start..end]
                    .iter()
                    .map(|source| SourceView {
                        name: &source.name,
                        provider: &source.provider,
                        state: &source.state,
                        repository_count: source.repositories.len(),
                        issues: source
                            .issues
                            .iter()
                            .take(20)
                            .map(|issue| Issue::new(&issue.repository, &issue.kind, "Source discovery issue"))
                            .collect(),
                        issues_truncated: source.issues.len() > 20,
                        last_discovery_at: source.last_discovery_at,
                    })
                    .collect(),
                total: found.len(),
                next_offset,
            })
        }
        "list_runners" => {
            bounds(arguments, 0)?;
            let status = text(arguments, "status");
            if !matches!(status, "" | "online" | "offline") {
                return Err("status must be online or offline".to_owned());
            }
            let overview = read()?;
            let wanted = text(arguments, "scope");
            let mut scopes: Vec<_> = overview
                .runners
                .iter()
                .filter(|scope| wanted.is_empty() || scope.scope == wanted)
                .collect();
            if !wanted.is_empty() && scopes.is_empty() {
                return Err("Runner scope not found".to_owned());
            }
            scopes.sort_by(|a, b| a.scope.cmp(&b.scope));
            let mut rows: Vec<RunnerRow<'_>> = scopes
                .iter()
                .flat_map(|scope| {
                    scope
                        .runners
                        .iter()
                        .filter(|runner| status.is_empty() || runner.status == status)
                        .map(|runner| RunnerRow {
                            id: &runner.id,
                            name: &runner.name,
                            os: &runner.os,
                            status: &runner.status,
                            busy: runner.busy,
                            labels: &runner.labels,
                            version: &runner.version,
                            scope: &scope.scope,
                            scope_state: &scope.state,
                            as_of: scope.as_of,
                        })
                })
                .collect();
            rows.sort_by(|a, b| (a.scope, a.name).cmp(&(b.scope, b.name)));
            let (start, end, next_offset) = bounds(arguments, rows.len())?;
            output(&Runners {
                generated_at: overview.generated_at,
                poll_interval_seconds: overview.poll_interval_seconds,
                runners: &rows[start..end],
                scopes: scopes
                    .iter()
                    .map(|scope| ScopeStatus {
                        scope: &scope.scope,
                        source: &scope.source,
                        state: &scope.state,
                        kind: &scope.kind,
                        message: &scope.message,
                        as_of: scope.as_of,
                        runner_count: scope.runners.len(),
                    })
                    .collect(),
                total: rows.len(),
                next_offset,
            })
        }
        _ => Err(UNAVAILABLE.to_owned()),
    }
}
