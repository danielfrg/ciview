use super::{Repository, Run};

/// Whether a run belongs to a branch scope. Branch names are local to their repository: `all`
/// takes every run; a named scope needs known local provenance for GitHub pull request events,
/// whose head branch may belong to a fork.
pub fn matches_branch_scope(scope: &str, repository: &Repository, run: &Run) -> bool {
    if scope == "all" {
        return true;
    }
    let scope = if scope == "default" {
        repository.default_branch.as_str()
    } else {
        scope
    };
    if run.branch != scope {
        return false;
    }
    let both_known = !run.head_repository_id.is_empty() && !repository.id.is_empty();
    if both_known && run.head_repository_id != repository.id {
        return false;
    }
    if repository.provider == "github"
        && matches!(
            run.event.as_str(),
            "pull_request" | "pull_request_target" | "pull_request_review" | "pull_request_review_comment"
        )
    {
        return both_known;
    }

    true
}
