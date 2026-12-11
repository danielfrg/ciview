//! The configuration file (`ciview.toml`): the viewer's settings, the sources and the runner
//! scopes. Credentials stay references here; `resolve_token` reads them at startup, and no
//! error ever holds a value from the file or a token.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::{parse_duration, parse_runner_scope};
use crate::go;
use crate::url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub viewer: Viewer,
    #[serde(deserialize_with = "tables")]
    pub sources: Vec<Source>,
    #[serde(deserialize_with = "tables")]
    pub runners: Vec<RunnerScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Viewer {
    pub refresh_interval: String,
    pub discovery_interval: String,
    pub runner_interval: String,
    pub history_runs: i64,
    pub history_pages: i64,
    pub branch: String,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            refresh_interval: "60s".to_owned(),
            discovery_interval: "15m".to_owned(),
            runner_interval: "1m".to_owned(),
            history_runs: 30,
            history_pages: 5,
            branch: "default".to_owned(),
        }
    }
}

fn duration(text: &str) -> Option<Duration> {
    parse_duration(text)
        .and_then(|nanoseconds| u64::try_from(nanoseconds).ok())
        .map(Duration::from_nanos)
}

impl Viewer {
    pub fn refresh(&self) -> Duration {
        duration(&self.refresh_interval).unwrap_or_default()
    }

    pub fn discovery(&self) -> Duration {
        duration(&self.discovery_interval).unwrap_or_default()
    }

    /// A minute unless the interval is a positive duration.
    pub fn runner(&self) -> Duration {
        duration(&self.runner_interval)
            .filter(|interval| !interval.is_zero())
            .unwrap_or(Duration::from_secs(60))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Source {
    pub show_dependabot_updates: bool,
    pub existing_workflows_only: bool,
    pub name: String,
    pub provider: String,
    pub base_url: String,
    pub token_env: String,
    pub token_file: String,
    pub orgs: Vec<String>,
    pub users: Vec<String>,
    pub repos: Vec<String>,
}

/// One organization or repository whose self-hosted runners are read through a GitHub source.
/// A token reference here is used instead of the source's, so runners can be read with a
/// credential of their own.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunnerScope {
    pub source: String,
    pub scope: String,
    pub token_env: String,
    pub token_file: String,
}

/// A list of tables, or one table standing for a list of one.
fn tables<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Tables<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Tables<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a table or a list of tables")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, sequence: A) -> Result<Self::Value, A::Error> {
            Vec::deserialize(SeqAccessDeserializer::new(sequence))
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map)).map(|table| vec![table])
        }
    }

    deserializer.deserialize_any(Tables(PhantomData))
}

/// Why the configuration cannot be used, in words that are safe to log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

fn invalid<T>(message: impl Into<String>) -> Result<T, Invalid> {
    Err(Invalid(message.into()))
}

fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rfind('\n')
        .map_or(before.len(), |newline| before.len() - newline - 1)
        + 1;

    (line, column)
}

impl Config {
    pub fn load(path: &str) -> Result<Self, Invalid> {
        let path = if path.is_empty() { "ciview.toml" } else { path };
        let text = std::fs::read_to_string(path).map_err(|error| Invalid(format!("open configuration: {error}")))?;

        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let config: Self = toml::from_str(text).map_err(|error| {
            let Some(span) = error.span() else {
                return Invalid("invalid TOML configuration".to_owned());
            };
            let (line, column) = position(text, span.start);
            if error.message().starts_with("unknown field") {
                Invalid(format!("unknown configuration field at line {line}, column {column}"))
            } else {
                Invalid(format!("invalid TOML at line {line}, column {column}"))
            }
        })?;
        config.validate()?;

        Ok(config)
    }

    /// Checks every setting without reading a credential.
    pub fn validate(&self) -> Result<(), Invalid> {
        valid_interval("refresh_interval", &self.viewer.refresh_interval)?;
        valid_interval("discovery_interval", &self.viewer.discovery_interval)?;
        if !(1..=100).contains(&self.viewer.history_runs) {
            return invalid("history_runs must be from 1 to 100");
        }
        if !(1..=20).contains(&self.viewer.history_pages) {
            return invalid("history_pages must be from 1 to 20");
        }
        if !valid_branch(&self.viewer.branch) {
            return invalid("branch must be default, all, or a valid branch name");
        }
        if self.sources.is_empty() {
            return invalid("at least one source is required");
        }
        let mut seen = HashSet::new();
        for (index, source) in self.sources.iter().enumerate() {
            let label = format!("sources[{index}]");
            let name = source.name.trim();
            if name.is_empty() {
                return invalid(format!("{label}.name must not be blank"));
            }
            if !seen.insert(name.to_lowercase()) {
                return invalid(format!("duplicate source name {}", go::quote(name)));
            }
            if !matches!(source.provider.as_str(), "github" | "forgejo") {
                return invalid(format!("{label}.provider must be github or forgejo"));
            }
            if source.provider == "forgejo" && source.base_url.is_empty() {
                return invalid(format!("{label}.base_url is required for forgejo"));
            }
            if !source.base_url.is_empty() && !instance_url(&source.base_url) {
                return invalid(format!(
                    "{label}.base_url must be an HTTP(S) instance URL without credentials, query, or fragment"
                ));
            }
            if source.orgs.is_empty() && source.users.is_empty() && source.repos.is_empty() {
                return invalid(format!("{label} must select a user, organization, or repository"));
            }
            if !source.orgs.iter().all(|org| valid_part(org)) {
                return invalid(format!("{label}.orgs contains an invalid organization"));
            }
            if !source.users.iter().all(|user| valid_part(user)) {
                return invalid(format!("{label}.users contains an invalid user"));
            }
            for repo in &source.repos {
                let parts: Vec<&str> = repo.split('/').collect();
                if parts.len() != 2 || !valid_part(parts[0]) || !valid_part(parts[1]) {
                    return invalid(format!("{label}.repos must use owner/name syntax"));
                }
            }
            if !source.token_env.is_empty() && !source.token_file.is_empty() {
                return invalid(format!("{label} must use only one credential reference"));
            }
            if !source.token_env.is_empty() && !env_name(&source.token_env) {
                return invalid(format!("{label}.token_env must name an environment variable"));
            }
            if !source.token_file.is_empty() && source.token_file.trim().is_empty() {
                return invalid(format!("{label}.token_file must not be blank"));
            }
        }

        self.validate_runners()
    }

    fn validate_runners(&self) -> Result<(), Invalid> {
        if self.runners.is_empty() {
            return Ok(());
        }
        valid_interval("runner_interval", &self.viewer.runner_interval)?;
        let providers: HashMap<String, &str> = self
            .sources
            .iter()
            .map(|source| (source.name.trim().to_lowercase(), source.provider.as_str()))
            .collect();
        let mut seen = HashSet::new();
        for (index, runner) in self.runners.iter().enumerate() {
            let label = format!("runners[{index}]");
            match providers.get(&runner.source.trim().to_lowercase()) {
                None => return invalid(format!("{label}.source must name a configured source")),
                Some(provider) if *provider != "github" => {
                    return invalid(format!("{label}.source must be a github source"));
                }
                Some(_) => {}
            }
            if parse_runner_scope(&runner.scope).is_none() {
                return invalid(format!("{label}.scope must be org:<name> or repo:<owner>/<name>"));
            }
            let key = format!("{}|{}", runner.source.to_lowercase(), runner.scope.to_lowercase());
            if !seen.insert(key) {
                return invalid(format!("duplicate runner scope {}", go::quote(&runner.scope)));
            }
            if !runner.token_env.is_empty() && !runner.token_file.is_empty() {
                return invalid(format!("{label} must use only one credential reference"));
            }
            if !runner.token_env.is_empty() && !env_name(&runner.token_env) {
                return invalid(format!("{label}.token_env must name an environment variable"));
            }
        }

        Ok(())
    }
}

fn valid_interval(name: &str, raw: &str) -> Result<(), Invalid> {
    const SECOND: i64 = 1_000_000_000;
    match parse_duration(raw) {
        Some(nanoseconds) if (5 * SECOND..=24 * 3600 * SECOND).contains(&nanoseconds) => Ok(()),
        _ => invalid(format!("{name} must be a duration from 5s to 24h")),
    }
}

/// An owner, organization or repository name.
fn valid_part(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric() || first == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !raw.contains("..")
}

fn env_name(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn instance_url(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        matches!(url.scheme.as_str(), "http" | "https")
            && !url.hostname().is_empty()
            && url.user.is_none()
            && url.raw_query.is_empty()
            && url.fragment.is_empty()
            && url.opaque.is_empty()
    })
}

/// `default`, `all`, or a name Git accepts for a branch.
fn valid_branch(raw: &str) -> bool {
    if matches!(raw, "default" | "all") {
        return true;
    }
    if raw.is_empty()
        || raw.trim() != raw
        || raw.starts_with(['-', '/'])
        || raw.ends_with(['/', '.'])
        || raw.contains("..")
        || raw.contains("//")
        || raw.contains("@{")
        || raw.contains('\\')
        || raw.ends_with(".lock")
    {
        return false;
    }
    if raw
        .split('/')
        .any(|component| component.starts_with('.') || component.ends_with(".lock"))
    {
        return false;
    }

    !raw.chars().any(|c| c <= ' ' || c == '\u{7f}' || "~^:?*[".contains(c))
}

/// The token a reference names, read on the server only. `name` is whose token it is; the
/// error says what is wrong with the reference and never what it holds.
pub fn resolve_token(
    name: &str,
    token_env: &str,
    token_file: &str,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, Invalid> {
    let source = go::quote(name);
    if !token_env.is_empty() && !token_file.is_empty() {
        return invalid(format!("source {source} has multiple credential references"));
    }
    if !token_env.is_empty() {
        if !env_name(token_env) {
            return invalid(format!("source {source} has an invalid token_env"));
        }
        let value = env(token_env).unwrap_or_default();
        let value = value.trim();
        if value.is_empty() {
            return invalid(format!(
                "source {source} token environment variable is missing or empty"
            ));
        }
        return Ok(value.to_owned());
    }
    if !token_file.is_empty() {
        let Ok(contents) = std::fs::read(token_file) else {
            return invalid(format!("source {source} token file is unreadable"));
        };
        let contents = String::from_utf8_lossy(&contents);
        let value = contents.trim();
        if value.is_empty() {
            return invalid(format!("source {source} token file is empty"));
        }
        return Ok(value.to_owned());
    }

    Ok(String::new())
}
