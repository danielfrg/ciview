//! The app's one service: the cached overview that the page, the API and MCP read, and the
//! background collection that fills it.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::ci::config::{Config, Invalid, resolve_token};
use crate::ci::{
    Collector, Coordinator, Memory, Overview, OverviewReader, Provider, Scope, Selection, Settings, SourceSettings,
    Viewer, parse_runner_scope,
};
use crate::providers::Http;
use crate::providers::forgejo::Forgejo;
use crate::providers::github::Github;

struct Collection {
    coordinator: Arc<Coordinator>,
    collector: Option<Arc<Collector>>,
    started: AtomicBool,
}

pub struct Dashboard {
    reader: Arc<dyn OverviewReader>,
    collection: Option<Collection>,
}

fn unconfigured<T>(what: &str) -> Result<T, Invalid> {
    Err(Invalid(format!("Unable to configure {what}")))
}

impl Dashboard {
    /// A dashboard over an overview produced elsewhere; nothing is collected.
    pub fn reading(reader: Arc<dyn OverviewReader>) -> Self {
        Self {
            reader,
            collection: None,
        }
    }

    /// The dashboard a configuration describes. `env` reads the variables token references
    /// name. Nothing is requested from a provider until collection starts.
    pub fn from_config(config: &Config, http: &Http, env: &dyn Fn(&str) -> Option<String>) -> Result<Self, Invalid> {
        let mut providers: HashMap<&str, Arc<dyn Provider>> = HashMap::new();
        let mut github: HashMap<&str, Arc<Github>> = HashMap::new();
        let mut sources = Vec::with_capacity(config.sources.len());
        for source in &config.sources {
            let token = resolve_token(&source.name, &source.token_env, &source.token_file, env)?;
            let provider: Arc<dyn Provider> = if source.provider == "github" {
                let Ok(client) = Github::new(&source.name, &source.base_url, &token, http) else {
                    return unconfigured("source provider");
                };
                let client = Arc::new(client);
                github.insert(&source.name, client.clone());
                client
            } else {
                let Ok(client) = Forgejo::new(&source.name, &source.base_url, &token, http) else {
                    return unconfigured("source provider");
                };
                Arc::new(client)
            };
            providers.insert(&source.name, provider);
        }
        for source in &config.sources {
            sources.push((
                SourceSettings {
                    name: source.name.clone(),
                    provider: source.provider.clone(),
                    selection: Selection {
                        orgs: source.orgs.clone(),
                        users: source.users.clone(),
                        repos: source.repos.clone(),
                    },
                    existing_workflows_only: source.existing_workflows_only,
                    show_dependabot_updates: source.show_dependabot_updates,
                },
                providers.get(source.name.as_str()).cloned(),
            ));
        }

        let viewer = &config.viewer;
        let store = Arc::new(Memory::new());
        let settings = Settings {
            branch: viewer.branch.clone(),
            history_runs: usize::try_from(viewer.history_runs).unwrap_or_default(),
            history_pages: viewer.history_pages,
            refresh: viewer.refresh(),
            discovery: viewer.discovery(),
        };
        let coordinator = Arc::new(Coordinator::new(settings.clone(), sources, store.clone()));
        let mut overview = Viewer::new(
            store,
            coordinator.clone(),
            settings.history_runs,
            &settings.branch,
            i64::try_from(settings.refresh.as_secs()).unwrap_or(i64::MAX),
        );
        let collector = runner_collector(config, &github, http, env)?.map(Arc::new);
        if let Some(collector) = &collector {
            overview = overview.with_runners(collector.clone());
        }

        Ok(Self {
            reader: Arc::new(overview),
            collection: Some(Collection {
                coordinator,
                collector,
                started: AtomicBool::new(false),
            }),
        })
    }

    /// The cached overview, or nothing when it cannot be read.
    pub fn overview(&self) -> Option<Overview> {
        self.reader.overview()
    }

    /// One collection pass over every source and runner scope.
    pub async fn refresh(&self) {
        if let Some(collection) = &self.collection {
            collection.coordinator.refresh().await;
            if let Some(collector) = &collection.collector {
                collector.refresh().await;
            }
        }
    }

    /// Starts collecting in the background: each source and the runners on their own interval.
    /// Calling it again does nothing.
    pub fn start(&self) {
        let Some(collection) = &self.collection else { return };
        if collection.started.swap(true, Ordering::SeqCst) {
            return;
        }
        for index in 0..collection.coordinator.sources() {
            let coordinator = collection.coordinator.clone();
            tokio::spawn(async move { coordinator.run_source(index).await });
        }
        if let Some(collector) = collection.collector.clone() {
            tokio::spawn(async move { collector.run().await });
        }
    }
}

/// The runner collector, or nothing when no runner scopes are configured. A scope with its
/// own token reference gets a client of its own; the others use their source's.
fn runner_collector(
    config: &Config,
    github: &HashMap<&str, Arc<Github>>,
    http: &Http,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Collector>, Invalid> {
    if config.runners.is_empty() {
        return Ok(None);
    }
    let mut scopes = Vec::with_capacity(config.runners.len());
    for runner in &config.runners {
        let Some(target) = parse_runner_scope(&runner.scope) else {
            return unconfigured("runner scope");
        };
        let provider: Arc<dyn Provider> = if runner.token_env.is_empty() && runner.token_file.is_empty() {
            match github.get(runner.source.as_str()) {
                Some(provider) => provider.clone(),
                None => return unconfigured("runner scope"),
            }
        } else {
            let token = resolve_token(&runner.scope, &runner.token_env, &runner.token_file, env)?;
            let source = config.sources.iter().rev().find(|source| source.name == runner.source);
            let (name, base) = source.map_or(("", ""), |source| (source.name.as_str(), source.base_url.as_str()));
            match Github::new(name, base, &token, http) {
                Ok(provider) => Arc::new(provider),
                Err(_) => return unconfigured("runner scope"),
            }
        };
        scopes.push(Scope {
            source: runner.source.clone(),
            scope: runner.scope.clone(),
            target,
            provider,
        });
    }

    Ok(Some(Collector::new(scopes, config.viewer.runner())))
}
