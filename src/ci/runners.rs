use super::RunnerTarget;

fn valid_part(part: &str) -> bool {
    let mut bytes = part.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric() || first == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !part.contains("..")
}

/// A runner scope: `org:<name>` or `repo:<owner>/<name>`.
pub fn parse_runner_scope(raw: &str) -> Option<RunnerTarget> {
    let (kind, value) = raw.split_once(':')?;
    match kind {
        "org" if valid_part(value) => Some(RunnerTarget {
            org: value.to_owned(),
            repo: String::new(),
        }),
        "repo" => {
            let (owner, name) = value.split_once('/')?;
            (valid_part(owner) && valid_part(name)).then(|| RunnerTarget {
                org: String::new(),
                repo: value.to_owned(),
            })
        }
        _ => None,
    }
}
