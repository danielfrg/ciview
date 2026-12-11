use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{Failure, Provider, RunnerReader, RunnerScope, RunnerTarget, Time};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// One organization or repository whose runners are read through a provider.
pub struct Scope {
    pub source: String,
    pub scope: String,
    pub target: RunnerTarget,
    pub provider: Arc<dyn Provider>,
}

struct Cached {
    value: RunnerScope,
    retry_at: Option<Time>,
}

struct ScopeState {
    scope: Scope,
    cached: Mutex<Cached>,
}

/// Reads each scope's runners on its own and serves cached copies. A read never contacts a
/// provider.
pub struct Collector {
    scopes: Vec<ScopeState>,
    interval: Duration,
}

impl Collector {
    pub fn new(scopes: Vec<Scope>, interval: Duration) -> Self {
        let scopes = scopes
            .into_iter()
            .map(|scope| ScopeState {
                cached: Mutex::new(Cached {
                    value: RunnerScope {
                        scope: scope.scope.clone(),
                        source: scope.source.clone(),
                        state: "loading".to_owned(),
                        ..RunnerScope::default()
                    },
                    retry_at: None,
                }),
                scope,
            })
            .collect();

        Self { scopes, interval }
    }

    /// Reads every scope, then waits the interval, forever.
    pub async fn run(&self) {
        loop {
            self.refresh().await;
            tokio::time::sleep(self.interval).await;
        }
    }

    /// Reads every scope once, all at the same time. A failure is recorded on its scope: the
    /// runners read before stay visible as stale.
    pub async fn refresh(&self) {
        futures_util::future::join_all(self.scopes.iter().map(Self::read)).await;
    }

    async fn read(state: &ScopeState) {
        let cooling = {
            let cached = state.cached.lock().unwrap_or_else(PoisonError::into_inner);
            cached.retry_at.is_some_and(|retry| Time::now() < retry)
        };
        if cooling {
            return;
        }
        let deadline = Some(tokio::time::Instant::now() + REQUEST_TIMEOUT);
        let result = state.scope.provider.list_runners(&state.scope.target, deadline).await;
        let now = Time::now();
        let mut cached = state.cached.lock().unwrap_or_else(PoisonError::into_inner);
        cached.value.last_attempt_at = Some(now);
        cached.retry_at = None;
        match result {
            Ok(runners) => {
                "healthy".clone_into(&mut cached.value.state);
                cached.value.kind.clear();
                cached.value.message.clear();
                cached.value.as_of = Some(now);
                cached.value.runners = runners;
            }
            Err(failure) => {
                let kind = match &failure {
                    Failure::Provider(error) => {
                        cached.retry_at = error.retry_at.map(Time);
                        error.kind.as_str()
                    }
                    Failure::TimedOut => "unavailable",
                };
                let (kind, message) = describe(kind);
                kind.clone_into(&mut cached.value.kind);
                message.clone_into(&mut cached.value.message);
                let state = if cached.value.as_of.is_some() {
                    "stale"
                } else {
                    "unavailable"
                };
                state.clone_into(&mut cached.value.state);
            }
        }
    }
}

/// A provider failure as fixed text that says nothing of the provider's answer.
fn describe(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "authentication" | "auth" | "unauthorized" => ("authentication", "The token was rejected"),
        "permission" | "forbidden" => ("permission", "The token cannot list runners for this scope"),
        "rate_limit" | "rate_limited" => ("rate_limit", "Provider rate limit reached"),
        "not_found" | "missing" => ("not_found", "Runner scope was not found or is not visible to the token"),
        _ => ("unavailable", "Runners could not be read"),
    }
}

impl RunnerReader for Collector {
    /// The scopes, ordered by scope and then source.
    fn runners(&self) -> Vec<RunnerScope> {
        let mut scopes: Vec<RunnerScope> = self
            .scopes
            .iter()
            .map(|state| {
                state
                    .cached
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .value
                    .clone()
            })
            .collect();
        scopes.sort_by(|a, b| (&a.scope, &a.source).cmp(&(&b.scope, &b.source)));

        scopes
    }
}
