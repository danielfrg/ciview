use std::collections::HashSet;

use saphyr_parser::{Event, Parser, ScalarStyle};

/// What a node of a workflow definition is, as far as a title needs to know.
enum Node {
    /// A scalar's text, and whether YAML reads it as a string.
    Scalar(String, bool),
    Other,
}

/// The `name:` of a workflow definition: a single YAML document whose root is a mapping with
/// plain keys, none repeated, and a string name. Anything else has no title.
pub fn workflow_title(data: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(data) else {
        return String::new();
    };
    let Ok(events) = Parser::new_from_str(text)
        .map(|event| event.map(|(event, _)| event))
        .collect::<Result<Vec<_>, _>>()
    else {
        return String::new();
    };
    if events
        .iter()
        .filter(|event| matches!(event, Event::DocumentStart(_)))
        .count()
        != 1
    {
        return String::new();
    }
    let Some(start) = events.iter().position(|event| matches!(event, Event::DocumentStart(_))) else {
        return String::new();
    };
    if !matches!(events.get(start + 1), Some(Event::MappingStart(..))) {
        return String::new();
    }

    let mut index = start + 2;
    let mut title = String::new();
    let mut seen = HashSet::new();
    while !matches!(events.get(index), Some(Event::MappingEnd) | None) {
        let Node::Scalar(key, _) = node(&events, &mut index) else {
            return String::new();
        };
        let value = node(&events, &mut index);
        if !seen.insert(key.clone()) {
            return String::new();
        }
        if key == "name" {
            let Node::Scalar(value, true) = value else {
                return String::new();
            };
            value.trim().clone_into(&mut title);
        }
    }
    if title.len() > 256 || title.contains(['\r', '\n', '\0']) {
        return String::new();
    }

    title
}

/// Reads the node at `index` and moves past it, whatever it holds.
fn node(events: &[Event<'_>], index: &mut usize) -> Node {
    let Some(event) = events.get(*index) else {
        return Node::Other;
    };
    *index += 1;
    match event {
        Event::Scalar(value, style, _, tag) => {
            let string = match tag {
                Some(tag) => tag.is_yaml_core_schema() && tag.suffix == "str",
                None => *style != ScalarStyle::Plain || plain_string(value),
            };
            Node::Scalar(value.to_string(), string)
        }
        Event::SequenceStart(..) | Event::MappingStart(..) => {
            let mut depth = 1;
            while depth > 0 {
                match events.get(*index) {
                    Some(Event::SequenceStart(..) | Event::MappingStart(..)) => depth += 1,
                    Some(Event::SequenceEnd | Event::MappingEnd) => depth -= 1,
                    Some(_) => {}
                    None => break,
                }
                *index += 1;
            }
            Node::Other
        }
        _ => Node::Other,
    }
}

/// Whether a plain scalar is a string rather than a null, boolean, number or timestamp.
fn plain_string(value: &str) -> bool {
    if matches!(
        value,
        "" | "~"
            | "null"
            | "Null"
            | "NULL"
            | "true"
            | "True"
            | "TRUE"
            | "false"
            | "False"
            | "FALSE"
            | ".nan"
            | ".NaN"
            | ".NAN"
            | ".inf"
            | ".Inf"
            | ".INF"
            | "+.inf"
            | "+.Inf"
            | "+.INF"
            | "-.inf"
            | "-.Inf"
            | "-.INF"
            | "<<"
    ) {
        return false;
    }

    !(number(value) || timestamp(value))
}

fn number(value: &str) -> bool {
    let plain = value.replace('_', "");
    let unsigned = plain.strip_prefix(['-', '+']).unwrap_or(&plain);
    let digits = |text: &str, radix: u32| !text.is_empty() && text.chars().all(|c| c.is_digit(radix));
    let lower = unsigned.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        return digits(hex, 16);
    }
    if let Some(octal) = lower.strip_prefix("0o") {
        return digits(octal, 8);
    }
    if let Some(binary) = lower.strip_prefix("0b") {
        return digits(binary, 2);
    }
    // A decimal with an optional fraction and exponent.
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    if let Some(exponent) = exponent
        && !digits(exponent.strip_prefix(['-', '+']).unwrap_or(exponent), 10)
    {
        return false;
    }
    match mantissa.split_once('.') {
        Some(("", fraction)) => digits(fraction, 10),
        Some((whole, fraction)) => digits(whole, 10) && (fraction.is_empty() || digits(fraction, 10)),
        None => digits(mantissa, 10),
    }
}

fn timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 5 || !bytes[..4].iter().all(u8::is_ascii_digit) || bytes[4] != b'-' {
        return false;
    }
    let short = |text: &str| (1..=2).contains(&text.len()) && text.bytes().all(|c| c.is_ascii_digit());
    let (date, time) = match value.find(['T', 't', ' ']) {
        Some(at) => (&value[..at], Some((&value[at..=at], &value[at + 1..]))),
        None => (value, None),
    };
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 || !short(parts[1]) || !short(parts[2]) {
        return false;
    }
    let Some((separator, time)) = time else { return true };
    let zone_at = time.find(['Z', '+', '-']);
    let (clock, zone) = match zone_at {
        Some(at) => (&time[..at], &time[at..]),
        None => (time, ""),
    };
    let (clock, fraction) = clock
        .split_once('.')
        .map_or((clock, None), |(clock, f)| (clock, Some(f)));
    let fields: Vec<&str> = clock.split(':').collect();
    if fields.len() != 3 || !fields.iter().all(|field| short(field)) {
        return false;
    }
    if fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|c| c.is_ascii_digit())) {
        return false;
    }
    if separator == " " {
        return zone.is_empty();
    }

    zone == "Z" || {
        let zone = zone.as_bytes();
        zone.len() == 6 && zone[3] == b':' && zone[1..3].iter().chain(&zone[4..6]).all(u8::is_ascii_digit)
    }
}

/// The URL of a workflow's history on its provider, from the repository's own URL and a
/// verified workflow file. An identity that is not known stays without a link.
pub fn workflow_url(repository_url: &str, provider: &str, workflow_file: &str) -> String {
    use crate::url::{Url, Values, clean_path, encode_query};

    let filename = match provider {
        "github" => match workflow_file.strip_prefix(".github/workflows/") {
            Some(filename) => filename,
            None => return String::new(),
        },
        "forgejo" => workflow_file,
        _ => return String::new(),
    };
    if filename.is_empty()
        || filename.contains(['/', '\\'])
        || filename.chars().any(char::is_control)
        || !(filename.ends_with(".yml") || filename.ends_with(".yaml"))
    {
        return String::new();
    }
    let Ok(mut url) = Url::parse(repository_url) else {
        return String::new();
    };
    if url.host.is_empty() || url.user.is_some() || !matches!(url.scheme.as_str(), "http" | "https") {
        return String::new();
    }
    let repository_path = url.path.strip_suffix('/').unwrap_or(&url.path).to_owned();
    let escaped = url.escaped_path().to_lowercase();
    if repository_path.is_empty()
        || url.path.contains('\\')
        || url.path.chars().any(char::is_control)
        || clean_path(&repository_path) != repository_path
        || escaped.contains("%2f")
        || escaped.contains("%5c")
    {
        return String::new();
    }
    url.raw_path.clear();
    url.raw_query.clear();
    url.fragment.clear();
    url.raw_fragment.clear();
    url.force_query = false;
    if provider == "github" {
        url.path = format!("{repository_path}/actions/workflows/{filename}");
    } else {
        url.path = format!("{repository_path}/actions");
        url.raw_query = encode_query(&Values::from([("workflow".to_owned(), vec![filename.to_owned()])]));
    }

    url.to_string()
}
