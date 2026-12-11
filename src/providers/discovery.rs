use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

use super::rest::{Transport, error, page_query, repo_path, safe_url, segment, stable_key};
use crate::ci::{Deadline, Discovery, Failure, Issue, Number, ProviderError, Repository, Selection, Time, lenient};
use crate::url::Values;

const MAX_PAGES: i64 = 100;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Owner {
    #[serde(deserialize_with = "lenient")]
    login: String,
    #[serde(deserialize_with = "lenient")]
    username: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Found {
    id: Number,
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    full_name: String,
    #[serde(deserialize_with = "lenient")]
    owner: Owner,
    #[serde(deserialize_with = "lenient")]
    default_branch: String,
    #[serde(deserialize_with = "lenient")]
    html_url: String,
    #[serde(deserialize_with = "lenient")]
    fork: bool,
    #[serde(deserialize_with = "lenient")]
    archived: bool,
}

/// A failure the provider asked the whole source to wait out.
fn cooldown(failure: &Failure) -> bool {
    match failure {
        Failure::Provider(error) => match error.retry_at {
            Some(retry) => Time(retry) > Time::now(),
            None => error.is_rate_limit(),
        },
        Failure::TimedOut => false,
    }
}

fn expired(deadline: Deadline) -> bool {
    deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
}

/// What a discovery has verified so far.
struct Collected {
    discovery: Discovery,
    seen: HashSet<String>,
}

impl Collected {
    fn issue(&mut self, selection: &str, failure: &Failure) {
        self.discovery.complete = false;
        let (kind, message) = match failure {
            Failure::Provider(error) => (error.kind.as_str(), error.message.as_str()),
            Failure::TimedOut => ("unavailable", "Provider discovery failed"),
        };
        self.discovery.issues.push(Issue::new(selection, kind, message));
    }

    fn report(&mut self, selections: &[String], failure: &Failure) {
        for selection in selections {
            self.issue(selection, failure);
        }
    }
}

/// One listing to read: whose it is, where, and how its repositories are attributed.
struct Listing<'a> {
    selections: &'a [String],
    endpoint: &'a str,
    query: &'a Values,
    selection_for: Option<&'a (dyn Fn(&Found) -> String + Sync)>,
}

impl Transport {
    fn repository(&self, found: &Found) -> Result<Repository, ProviderError> {
        let Some(id) = found.id.identity() else {
            return Err(error("invalid_data", "Provider repository identity was invalid"));
        };
        let owner = if found.owner.login.is_empty() {
            &found.owner.username
        } else {
            &found.owner.login
        };
        segment(owner)?;
        segment(&found.name)?;
        let full_name = if found.full_name.is_empty() {
            format!("{owner}/{}", found.name)
        } else {
            found.full_name.clone()
        };

        Ok(Repository {
            key: stable_key(&[&self.source, &self.provider, &self.base.to_string(), id]),
            source: self.source.clone(),
            provider: self.provider.clone(),
            id: id.to_owned(),
            owner: owner.clone(),
            name: found.name.clone(),
            full_name,
            default_branch: found.default_branch.clone(),
            url: safe_url(&found.html_url),
        })
    }

    fn add(&self, collected: &mut Collected, found: &Found, selection: &str) {
        if found.fork || found.archived {
            return;
        }
        match self.repository(found) {
            Ok(repository) => {
                if collected.seen.insert(repository.key.clone()) {
                    collected.discovery.repositories.push(repository);
                }
            }
            Err(error) => collected.issue(selection, &error.into()),
        }
    }

    /// One listing, page by page. Organizations, users and the authenticated account share
    /// it, so each keeps what was read before a failure. Only a failure the source must wait
    /// out is returned; any other is recorded as an issue of the selections.
    async fn list(
        &self,
        collected: &mut Collected,
        listing: Listing<'_>,
        size: i64,
        deadline: Deadline,
    ) -> Option<Failure> {
        let Listing {
            selections,
            endpoint,
            query,
            selection_for,
        } = listing;
        let page_target = |page: i64| {
            let mut values = page_query(&self.provider, page, size);
            values.extend(query.clone());
            self.endpoint(endpoint, &values)
        };
        let mut target = match page_target(1) {
            Ok(target) => target,
            Err(error) => {
                collected.report(selections, &error.into());
                return None;
            }
        };
        let mut visited = HashSet::new();
        for page in 1..=MAX_PAGES {
            if expired(deadline) {
                return Some(Failure::TimedOut);
            }
            if !visited.insert(target.clone()) {
                let repeated = error("invalid_data", "Provider pagination repeated a page");
                collected.report(selections, &repeated.into());
                return None;
            }
            let (items, meta) = match self.get::<Vec<Found>>(&target, deadline).await {
                Ok(read) => read,
                Err(failure) => {
                    collected.report(selections, &failure);
                    return cooldown(&failure).then_some(failure);
                }
            };
            for item in &items {
                let selection = selection_for.map_or_else(|| selections[0].clone(), |choose| choose(item));
                if !selection.is_empty() {
                    self.add(collected, item, &selection);
                }
            }
            let count = i64::try_from(items.len()).unwrap_or(i64::MAX);
            let next = match self.has_next(&meta, page, size, count, -1) {
                Ok(next) => next,
                Err(error) => {
                    collected.report(selections, &error.into());
                    return None;
                }
            };
            if !next {
                return None;
            }
            if page == MAX_PAGES {
                let limit = error("incomplete", "Repository discovery reached its page limit");
                collected.report(selections, &limit.into());
                return None;
            }
            let following = self.next_link(&meta).and_then(|link| {
                if link.is_empty() {
                    page_target(page + 1)
                } else {
                    Ok(link)
                }
            });
            target = match following {
                Ok(target) => target,
                Err(error) => {
                    collected.report(selections, &error.into());
                    return None;
                }
            };
        }

        None
    }

    /// Every verified repository of a selection, even when a later page or selection failed.
    /// An incomplete discovery tells the caller to keep the repositories it knew. A failure
    /// the source must wait out stops discovery and is returned beside what was verified.
    pub async fn discover(&self, selection: &Selection, size: i64, deadline: Deadline) -> (Discovery, Option<Failure>) {
        let mut collected = Collected {
            discovery: Discovery {
                complete: true,
                ..Discovery::default()
            },
            seen: HashSet::new(),
        };
        let none = Values::new();
        for org in &selection.orgs {
            if let Err(error) = segment(org) {
                collected.issue(org, &error.into());
                continue;
            }
            let listing = Listing {
                selections: std::slice::from_ref(org),
                endpoint: &format!("/orgs/{org}/repos"),
                query: &none,
                selection_for: None,
            };
            let stop = self.list(&mut collected, listing, size, deadline).await;
            if stop.is_some() {
                return (collected.discovery, stop);
            }
        }
        let mut users: BTreeMap<String, String> = BTreeMap::new();
        let mut selected_users = Vec::new();
        for user in &selection.users {
            if let Err(error) = segment(user) {
                collected.issue(user, &error.into());
                continue;
            }
            if users.contains_key(&user.to_lowercase()) {
                continue;
            }
            users.insert(user.to_lowercase(), user.clone());
            selected_users.push(user.clone());
            // Forgejo lists the private repositories the account can see here. GitHub only
            // lists public ones on this route.
            let listing = Listing {
                selections: std::slice::from_ref(user),
                endpoint: &format!("/users/{user}/repos"),
                query: &none,
                selection_for: None,
            };
            let stop = self.list(&mut collected, listing, size, deadline).await;
            if stop.is_some() {
                return (collected.discovery, stop);
            }
        }
        if self.provider == "github" && self.has_token() && !selected_users.is_empty() {
            // The private repositories the token can see that a selected user owns. A
            // repository of anyone else never enters this source.
            let query = Values::from([
                ("visibility".to_owned(), vec!["all".to_owned()]),
                ("affiliation".to_owned(), vec!["owner,collaborator".to_owned()]),
            ]);
            let owner = |found: &Found| {
                users
                    .get(&found.owner.login.to_lowercase())
                    .cloned()
                    .unwrap_or_default()
            };
            let listing = Listing {
                selections: &selected_users,
                endpoint: "/user/repos",
                query: &query,
                selection_for: Some(&owner),
            };
            let stop = self.list(&mut collected, listing, size, deadline).await;
            if stop.is_some() {
                return (collected.discovery, stop);
            }
        }
        for selection in &selection.repos {
            if expired(deadline) {
                return (collected.discovery, Some(Failure::TimedOut));
            }
            let parts: Vec<&str> = selection.split('/').collect();
            let target = if parts.len() == 2 {
                repo_path(&Repository {
                    owner: parts[0].to_owned(),
                    name: parts[1].to_owned(),
                    ..Repository::default()
                })
                .and_then(|endpoint| self.endpoint(&endpoint, &none))
            } else {
                Err(error("invalid_data", "Repository selection must use owner/name"))
            };
            let target = match target {
                Ok(target) => target,
                Err(error) => {
                    collected.issue(selection, &error.into());
                    continue;
                }
            };
            match self.get::<Found>(&target, deadline).await {
                Ok((found, _)) => self.add(&mut collected, &found, selection),
                Err(failure) => {
                    collected.issue(selection, &failure);
                    if cooldown(&failure) {
                        return (collected.discovery, Some(failure));
                    }
                }
            }
        }
        collected.discovery.repositories.sort_by(|a, b| a.key.cmp(&b.key));

        (collected.discovery, None)
    }
}
