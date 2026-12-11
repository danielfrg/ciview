use std::time::Duration;

use base64::Engine;
use serde::Deserialize;

use super::rest::{Transport, error, repo_path, segment};
use super::workflow_names::workflow_title;
use crate::ci::{Deadline, Failure, Repository, WorkflowCatalog, lenient};
use crate::url::Values;

/// Reading titles is optional: it never takes the time the runs need.
const TITLES_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TITLES: usize = 100;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    #[serde(deserialize_with = "lenient")]
    name: String,
    #[serde(deserialize_with = "lenient")]
    path: String,
    #[serde(rename = "type", deserialize_with = "lenient")]
    kind: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Content {
    #[serde(rename = "type", deserialize_with = "lenient")]
    kind: String,
    #[serde(deserialize_with = "lenient")]
    path: String,
    #[serde(deserialize_with = "lenient")]
    encoding: String,
    #[serde(deserialize_with = "lenient")]
    content: String,
}

impl Transport {
    /// The workflow files of a branch and the directory they are in. This reads the branch
    /// itself, not the Actions registry, which keeps deleted workflows. GitHub identifies a
    /// workflow by its path; Forgejo by its file name.
    async fn workflow_files(
        &self,
        repository: &Repository,
        branch: &str,
        deadline: Deadline,
    ) -> Result<(Vec<String>, &'static str), Failure> {
        if branch.trim().is_empty() {
            return Err(error("invalid_data", "Repository branch was unavailable").into());
        }
        let path = repo_path(repository)?;
        let directories: &[&'static str] = if self.provider == "forgejo" {
            &[".forgejo/workflows", ".gitea/workflows", ".github/workflows"]
        } else {
            &[".github/workflows"]
        };
        let query = Values::from([("ref".to_owned(), vec![branch.to_owned()])]);
        for directory in directories {
            let target = self.endpoint(&format!("{path}/contents/{directory}"), &query)?;
            let entries = match self.get::<Vec<Entry>>(&target, deadline).await {
                Ok((entries, _)) => entries,
                Err(Failure::Provider(error)) if error.kind == "not_found" => continue,
                Err(failure) => return Err(failure),
            };
            // GitHub lists at most 1,000 entries of a directory. A list that may be cut short
            // is never proof that a workflow was removed.
            if self.provider == "github" && entries.len() >= 1000 {
                return Err(error("invalid_data", "Provider workflow directory was incomplete").into());
            }
            let mut files = Vec::with_capacity(entries.len());
            for entry in entries {
                if entry.kind != "file" || !(entry.name.ends_with(".yml") || entry.name.ends_with(".yaml")) {
                    continue;
                }
                if segment(&entry.name).is_err() || entry.path != format!("{directory}/{}", entry.name) {
                    return Err(error("invalid_data", "Provider workflow file was invalid").into());
                }
                files.push(if self.provider == "forgejo" {
                    entry.name
                } else {
                    entry.path
                });
            }
            return Ok((files, directory));
        }
        // No directory can also mean no such branch, or access that was revoked. The branch's
        // root must be readable before "no workflows" is published.
        let target = self.endpoint(&format!("{path}/contents"), &query)?;
        self.get::<Vec<Entry>>(&target, deadline).await?;

        Ok((Vec::new(), ""))
    }

    /// The workflow files of a branch and, on Forgejo, the titles their definitions give.
    /// A definition that cannot be read never changes which files exist.
    pub async fn workflow_catalog(
        &self,
        repository: &Repository,
        branch: &str,
        deadline: Deadline,
    ) -> Result<WorkflowCatalog, Failure> {
        let (files, directory) = self.workflow_files(repository, branch, deadline).await?;
        let mut catalog = WorkflowCatalog {
            files,
            ..WorkflowCatalog::default()
        };
        if directory.is_empty() || self.provider != "forgejo" {
            return Ok(catalog);
        }
        let titles_by = tokio::time::Instant::now() + TITLES_TIMEOUT;
        let titles_by = deadline.map_or(titles_by, |deadline| deadline.min(titles_by));
        let path = repo_path(repository)?;
        let query = Values::from([("ref".to_owned(), vec![branch.to_owned()])]);
        for file in catalog.files.iter().take(MAX_TITLES) {
            if tokio::time::Instant::now() >= titles_by {
                break;
            }
            let location = format!("{directory}/{file}");
            let Ok(target) = self.endpoint(&format!("{path}/contents/{location}"), &query) else {
                continue;
            };
            let body = match self.get::<Content>(&target, Some(titles_by)).await {
                Ok((body, _)) => body,
                Err(Failure::Provider(error))
                    if matches!(error.kind.as_str(), "rate_limit" | "authentication" | "permission") =>
                {
                    catalog.metadata_error = Some(error);
                    break;
                }
                Err(_) => continue,
            };
            if body.kind != "file" || body.path != location || body.encoding != "base64" || body.content.len() > 90_000
            {
                continue;
            }
            let encoded: String = body.content.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
            let Ok(data) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                continue;
            };
            if data.len() > 65_536 {
                continue;
            }
            let title = workflow_title(&data);
            if !title.is_empty() {
                catalog.names.insert(file.clone(), title);
            }
        }

        Ok(catalog)
    }
}
