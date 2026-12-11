//! The normalized model: what a provider's repositories, runs and runners become, and the
//! overview the page, the API and MCP all read. Field order and names are the JSON contract.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;

use laravel::time::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::time::{Time, lenient};

pub type RepositoryKey = String;

/// A boxed future, so the traits below can be used as trait objects.
pub type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Repository {
    pub key: RepositoryKey,
    pub source: String,
    pub provider: String,
    pub id: String,
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub default_branch: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub workflow_file: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub workflow_url: String,
    pub title: String,
    pub branch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head_repository_id: String,
    pub event: String,
    pub url: String,
    pub attempt: i64,
    pub state: String,
    pub terminal: bool,
    pub raw_status: String,
    pub raw_conclusion: String,
    pub created_at: Time,
    pub started_at: Option<Time>,
    pub finished_at: Option<Time>,
    pub duration_ms: Option<i64>,
    pub duration_kind: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Coverage {
    pub partial: bool,
    pub fetched_runs: i64,
    pub oldest_fetched_at: Option<Time>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Health {
    pub state: String,
    pub message: String,
    pub last_attempt_at: Time,
    pub last_success_at: Option<Time>,
    pub retry_at: Option<Time>,
}

/// One repository's cached runs. The workflow catalog is kept beside them and never serialized
/// to a client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RepositorySnapshot {
    pub repository: Repository,
    #[serde(deserialize_with = "lenient")]
    pub runs: Vec<Run>,
    pub coverage: Coverage,
    pub health: Health,
    #[serde(deserialize_with = "lenient")]
    pub workflow_names: BTreeMap<String, String>,
    #[serde(deserialize_with = "lenient")]
    pub workflow_files: Vec<String>,
    pub workflow_files_branch: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Issue {
    pub repository: String,
    pub kind: String,
    pub message: String,
}

impl Issue {
    pub fn new(repository: &str, kind: &str, message: &str) -> Self {
        Self {
            repository: repository.to_owned(),
            kind: kind.to_owned(),
            message: message.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceState {
    pub name: String,
    pub provider: String,
    pub state: String,
    #[serde(deserialize_with = "lenient")]
    pub repositories: Vec<RepositoryKey>,
    #[serde(deserialize_with = "lenient")]
    pub issues: Vec<Issue>,
    pub last_discovery_at: Option<Time>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Inventory {
    #[serde(deserialize_with = "lenient")]
    pub sources: Vec<SourceState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    #[serde(deserialize_with = "lenient")]
    pub orgs: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub users: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub repos: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Discovery {
    #[serde(deserialize_with = "lenient")]
    pub repositories: Vec<Repository>,
    #[serde(deserialize_with = "lenient")]
    pub issues: Vec<Issue>,
    pub complete: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunPage {
    #[serde(deserialize_with = "lenient")]
    pub runs: Vec<Run>,
    pub next: bool,
}

/// The workflow files of one branch, with display titles where the provider needs them read
/// from the files. A failure to read titles never invalidates the files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkflowCatalog {
    pub files: Vec<String>,
    pub names: BTreeMap<String, String>,
    pub metadata_error: Option<ProviderError>,
}

/// One self-hosted runner as the provider reports it. `status` is the provider's own value
/// (`online` or `offline`); `version` is empty when the provider did not report one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Runner {
    pub id: String,
    pub name: String,
    pub os: String,
    pub status: String,
    pub busy: bool,
    #[serde(deserialize_with = "lenient")]
    pub labels: Vec<String>,
    pub version: String,
}

/// The cached runners of one organization or repository. `state` is loading, healthy, stale
/// (the last read failed, rows retained) or unavailable (no read succeeded yet). `kind` and
/// `message` describe the last failure and never hold provider text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunnerScope {
    pub scope: String,
    pub source: String,
    pub state: String,
    pub kind: String,
    pub message: String,
    pub as_of: Option<Time>,
    pub last_attempt_at: Option<Time>,
    #[serde(deserialize_with = "lenient")]
    pub runners: Vec<Runner>,
}

/// A parsed runner scope: exactly one of the two is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunnerTarget {
    pub org: String,
    pub repo: String,
}

/// Go writes a whole float without a fraction (`1`, not `1.0`).
#[allow(clippy::cast_possible_truncation, clippy::float_cmp)]
fn rate<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) if value.fract() == 0.0 => serializer.serialize_i64(*value as i64),
        Some(value) => serializer.serialize_f64(*value),
        None => serializer.serialize_none(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workflow {
    pub file_exists: Option<bool>,
    pub key: String,
    pub repository: Repository,
    pub workflow_id: String,
    pub workflow_url: String,
    pub name: String,
    pub branch_scope: String,
    #[serde(deserialize_with = "lenient")]
    pub runs: Vec<Run>,
    pub latest_run: Option<Run>,
    pub last_completed_duration_ms: Option<i64>,
    pub duration_kind: String,
    #[serde(serialize_with = "rate")]
    pub success_rate: Option<f64>,
    pub eligible_runs: i64,
    pub coverage: Coverage,
    pub health: Health,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overview {
    #[serde(deserialize_with = "lenient")]
    pub workflows: Vec<Workflow>,
    #[serde(deserialize_with = "lenient")]
    pub sources: Vec<SourceState>,
    #[serde(deserialize_with = "lenient")]
    pub runners: Vec<RunnerScope>,
    pub generated_at: Time,
    pub poll_interval_seconds: i64,
}

/// Why a provider request failed: a kind the app acts on, a fixed message, and when the
/// provider said to come back. It never carries what the provider answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub kind: String,
    pub message: String,
    pub retry_at: Option<Timestamp>,
}

impl ProviderError {
    pub fn new(kind: &str, message: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            message: message.to_owned(),
            retry_at: None,
        }
    }

    pub fn is_rate_limit(&self) -> bool {
        matches!(self.kind.as_str(), "rate_limit" | "rate_limited")
    }

    /// The text shown for this kind of failure, whatever the message was.
    pub fn text(&self) -> &'static str {
        kind_text(&self.kind)
    }
}

/// The fixed text of a kind of provider failure.
pub fn kind_text(kind: &str) -> &'static str {
    match kind {
        "authentication" | "auth" | "unauthorized" => "provider authentication failed",
        "permission" | "forbidden" => "provider permission denied",
        "not_found" | "missing" => "provider repository or run not found",
        "rate_limit" | "rate_limited" => "provider rate limit reached",
        "unavailable" | "upstream" => "provider unavailable",
        _ => "provider request failed",
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text())
    }
}

impl std::error::Error for ProviderError {}

/// A provider call that did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Provider(ProviderError),
    /// The time allowed for the whole pass ran out.
    TimedOut,
}

impl Failure {
    pub fn provider(&self) -> Option<&ProviderError> {
        match self {
            Self::Provider(error) => Some(error),
            Self::TimedOut => None,
        }
    }

    /// The kind and text to show for this failure.
    pub fn safe(&self) -> (String, &'static str) {
        match self {
            Self::TimedOut => ("unavailable".to_owned(), "Provider request timed out"),
            Self::Provider(error) => (error.kind.clone(), error.text()),
        }
    }
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

/// When a provider call must be done by.
pub type Deadline = Option<tokio::time::Instant>;

/// What the app reads from a CI provider. Every call is bounded by a deadline.
pub trait Provider: Send + Sync {
    /// Every verified repository of a selection, even when a later page or selection failed.
    fn discover<'a>(
        &'a self,
        selection: &'a Selection,
        deadline: Deadline,
    ) -> Pending<'a, (Discovery, Option<Failure>)>;

    /// The workflow files of a branch, and their titles where runs do not carry them.
    fn workflow_catalog<'a>(
        &'a self,
        repository: &'a Repository,
        branch: &'a str,
        deadline: Deadline,
    ) -> Pending<'a, Result<WorkflowCatalog, Failure>>;

    fn list_runs<'a>(
        &'a self,
        repository: &'a Repository,
        page: i64,
        deadline: Deadline,
    ) -> Pending<'a, Result<RunPage, Failure>>;

    fn get_run<'a>(
        &'a self,
        repository: &'a Repository,
        id: &'a str,
        deadline: Deadline,
    ) -> Pending<'a, Result<Run, Failure>>;

    /// The run with its timing filled in when the provider can tell; on failure, the run as
    /// it was given.
    fn enrich_duration<'a>(
        &'a self,
        repository: &'a Repository,
        run: &'a Run,
        deadline: Deadline,
    ) -> Pending<'a, (Run, Option<Failure>)>;

    /// The self-hosted runners of a scope. Providers that have none to list refuse.
    fn list_runners<'a>(
        &'a self,
        target: &'a RunnerTarget,
        deadline: Deadline,
    ) -> Pending<'a, Result<Vec<Runner>, Failure>>;
}

/// The repositories being watched, by source, without contacting a provider.
pub trait InventoryReader: Send + Sync {
    fn inventory(&self) -> Inventory;
}

/// The cached runners, without contacting a provider.
pub trait RunnerReader: Send + Sync {
    fn runners(&self) -> Vec<RunnerScope>;
}

/// The cached overview, however it is produced.
pub trait OverviewReader: Send + Sync {
    /// `None` when the overview cannot be read; the reason is never shown.
    fn overview(&self) -> Option<Overview>;
}

/// A JSON number or numeric string kept as written, as Go's `json.Number` keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Number(pub String);

impl Number {
    /// The number as a positive integer identity, or nothing.
    pub fn identity(&self) -> Option<&str> {
        self.0.parse::<u64>().ok().filter(|n| *n > 0).map(|_| self.0.as_str())
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match Option::<serde_json::Value>::deserialize(deserializer)? {
            None | Some(serde_json::Value::Null) => Ok(Self(String::new())),
            Some(serde_json::Value::Number(number)) => Ok(Self(number.to_string())),
            Some(serde_json::Value::String(text)) if text.parse::<serde_json::Number>().is_ok() => Ok(Self(text)),
            Some(_) => Err(D::Error::custom("invalid number literal")),
        }
    }
}
