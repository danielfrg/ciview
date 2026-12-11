use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use http::HeaderMap;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::ci::{Deadline, Failure, ProviderError, Repository, RepositoryKey, Time};
use crate::go;
use crate::url::{Url, Values, clean_path, encode_query, parse_query, path_unescape};

const MAX_RESPONSE_BYTES: usize = 16 << 20;
const MAX_CACHE_BYTES: usize = 8 << 20;
const MAX_CACHE_ENTRIES: usize = 128;
const MAX_REDIRECTS: usize = 10;

/// How requests leave the app.
#[derive(Debug, Clone)]
pub struct Http {
    /// The longest one request may take, body included.
    pub timeout: Duration,
    /// A proxy every request goes through; tests point it at a local server.
    pub proxy: Option<String>,
}

impl Default for Http {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(25),
            proxy: None,
        }
    }
}

pub fn error(kind: &str, message: &str) -> ProviderError {
    ProviderError::new(kind, message)
}

struct Cached {
    body: Vec<u8>,
    headers: HeaderMap,
    url: Url,
    etag: String,
    bytes: usize,
}

#[derive(Default)]
struct Cache {
    responses: HashMap<String, Cached>,
    bytes: usize,
}

/// A response's headers and the URL it finally came from.
pub struct Page {
    pub headers: HeaderMap,
    pub url: Url,
}

impl Page {
    pub fn header(&self, name: &str) -> &str {
        header(&self.headers, name)
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// Why a redirect was not followed.
#[derive(Debug)]
struct Refused(ProviderError);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for Refused {}

/// Credential-safe GET requests to one provider instance: every URL stays under the base, and
/// the token is only ever sent there.
pub struct Transport {
    pub base: Url,
    pub source: String,
    pub provider: String,
    client: reqwest::Client,
    token: String,
    auth_scheme: &'static str,
    page_sizes: Mutex<HashMap<String, i64>>,
    cache: Mutex<Cache>,
}

/// Whether a URL is inside a base: same scheme and host, no credentials or fragment, and a
/// clean path under the base's.
fn inside(base: &Url, url: &Url) -> bool {
    if !url.scheme.eq_ignore_ascii_case(&base.scheme)
        || !url.host.eq_ignore_ascii_case(&base.host)
        || url.user.is_some()
        || !url.fragment.is_empty()
    {
        return false;
    }
    // Encoded separators and traversal are refused before the prefix is compared.
    let Ok(decoded) = path_unescape(&url.escaped_path()) else {
        return false;
    };
    if decoded.contains('\\') || clean_path(&decoded) != decoded {
        return false;
    }

    base.path.is_empty() || decoded == base.path || decoded.starts_with(&format!("{}/", base.path))
}

impl Transport {
    pub fn new(
        source: &str,
        provider: &str,
        base: &str,
        token: &str,
        auth_scheme: &'static str,
        http: &Http,
    ) -> Result<Self, ProviderError> {
        let invalid = || error("configuration", "Invalid provider base URL");
        let mut base = Url::parse(base).map_err(|_| invalid())?;
        let unclean = clean_path(&base.path) != base.path.strip_suffix('/').unwrap_or(&base.path)
            && !base.path.is_empty()
            && base.path != "/";
        if base.host.is_empty()
            || !matches!(base.scheme.as_str(), "http" | "https")
            || base.user.is_some()
            || !base.raw_query.is_empty()
            || !base.fragment.is_empty()
            || !base.raw_path.is_empty()
            || unclean
        {
            return Err(invalid());
        }
        if let Some(trimmed) = base.path.strip_suffix('/') {
            base.path = trimmed.to_owned();
        }
        if source.trim().is_empty() {
            return Err(error("configuration", "Provider source name is required"));
        }

        let within = base.clone();
        let redirects = reqwest::redirect::Policy::custom(move |attempt| {
            if !Url::parse(attempt.url().as_str()).is_ok_and(|url| inside(&within, &url)) {
                return attempt.error(Refused(error("unsafe_url", "Provider redirect was rejected")));
            }
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error(Refused(error("unavailable", "Too many provider redirects")));
            }
            attempt.follow()
        });
        let mut builder = reqwest::Client::builder()
            // GitHub answers 403 to a request without a User-Agent.
            .user_agent(concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION")))
            .timeout(http.timeout)
            .redirect(redirects);
        if let Some(proxy) = &http.proxy {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(|_| invalid())?);
        }
        let client = builder.build().map_err(|_| invalid())?;

        Ok(Self {
            base,
            source: source.to_owned(),
            provider: provider.to_owned(),
            client,
            token: token.to_owned(),
            auth_scheme,
            page_sizes: Mutex::new(HashMap::new()),
            cache: Mutex::new(Cache::default()),
        })
    }

    pub fn has_token(&self) -> bool {
        !self.token.is_empty()
    }

    fn safe(&self, url: &Url) -> bool {
        inside(&self.base, url)
    }

    /// The URL of a resource path under the base, with a query.
    pub fn endpoint(&self, path: &str, query: &Values) -> Result<String, ProviderError> {
        if !path.starts_with('/') || path.contains('\\') || clean_path(path) != path {
            return Err(error("invalid_data", "Invalid provider resource path"));
        }
        let mut url = self.base.clone();
        url.path = format!("{}{path}", self.base.path);
        url.raw_path.clear();
        url.raw_query = encode_query(query);
        if !self.safe(&url) {
            return Err(error("unsafe_url", "Provider request URL was rejected"));
        }

        Ok(url.to_string())
    }

    /// Reads a URL inside the base as JSON. An unchanged response is answered from the cache
    /// with a conditional request.
    pub async fn get<T: DeserializeOwned>(&self, target: &str, deadline: Deadline) -> Result<(T, Page), Failure> {
        let url = Url::parse(target)
            .ok()
            .filter(|url| self.safe(url))
            .ok_or_else(|| error("unsafe_url", "Provider request URL was rejected"))?;
        let key = url.to_string();
        let mut request = self.client.get(&key);
        request = if self.provider == "github" {
            request
                .header("accept", "application/vnd.github+json")
                .header("x-github-api-version", "2026-03-10")
        } else {
            request.header("accept", "application/json")
        };
        if !self.token.is_empty() {
            request = request.header("authorization", format!("{} {}", self.auth_scheme, self.token));
        }
        let etag = self.cached(&key, |cached| cached.etag.clone());
        if let Some(etag) = &etag {
            request = request.header("if-none-match", etag);
        }

        let exchange = async {
            let response = request.send().await.map_err(|failure| refusal(&failure))?;
            let status = response.status();
            let headers = response.headers().clone();
            let landed = response.url().as_str().to_owned();
            if status == reqwest::StatusCode::NOT_MODIFIED {
                return Ok((status, headers, landed, Vec::new()));
            }
            if !status.is_success() {
                return Err(status_error(status.as_u16(), &headers));
            }
            let unreadable = || error("invalid_data", "Provider response could not be read");
            let mut body = Vec::new();
            let mut response = response;
            while let Some(chunk) = response.chunk().await.map_err(|_| unreadable())? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_RESPONSE_BYTES {
                    return Err(unreadable());
                }
            }
            Ok((status, headers, landed, body))
        };
        let (status, headers, landed, body) = match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, exchange)
                .await
                .map_err(|_| Failure::TimedOut)??,
            None => exchange.await?,
        };

        let (body, page) = if status == reqwest::StatusCode::NOT_MODIFIED {
            let uncached = || error("invalid_data", "Provider returned an uncached conditional response");
            if etag.is_none() {
                return Err(uncached().into());
            }
            self.cached(&key, |cached| {
                let mut merged = cached.headers.clone();
                for name in headers.keys() {
                    merged.remove(name);
                }
                for (name, value) in &headers {
                    merged.append(name, value.clone());
                }
                (
                    cached.body.clone(),
                    Page {
                        headers: merged,
                        url: cached.url.clone(),
                    },
                )
            })
            .ok_or_else(uncached)?
        } else {
            // A redirect that was followed changes where relative links start from.
            let url = if landed == key {
                url
            } else {
                Url::parse(&landed).unwrap_or(url)
            };
            (body, Page { headers, url })
        };

        let invalid = || error("invalid_data", "Provider response was invalid");
        if String::from_utf8_lossy(&body).trim() == "null" {
            return Err(invalid().into());
        }
        let value: T = serde_json::from_slice(&body).map_err(|_| invalid())?;
        self.next_link(&page)?;
        if status == reqwest::StatusCode::OK {
            self.remember(key, body, &page);
        }

        Ok((value, page))
    }

    fn cached<T>(&self, key: &str, read: impl FnOnce(&Cached) -> T) -> Option<T> {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .responses
            .get(key)
            .map(read)
    }

    /// Only successful, validated responses are kept, and only those with an entity tag.
    fn remember(&self, key: String, body: Vec<u8>, page: &Page) {
        let etag = page.header("etag").to_owned();
        let headers: usize = page
            .headers
            .iter()
            .map(|(name, value)| name.as_str().len() + value.len())
            .sum();
        let cost = key.len() + body.len() + page.url.to_string().len() + headers;
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(prior) = cache.responses.remove(&key) {
            cache.bytes -= prior.bytes;
        }
        if etag.is_empty() || cost > MAX_CACHE_BYTES {
            return;
        }
        if cache.responses.len() >= MAX_CACHE_ENTRIES || cache.bytes + cost > MAX_CACHE_BYTES {
            cache.responses.clear();
            cache.bytes = 0;
        }
        cache.responses.insert(
            key,
            Cached {
                body,
                headers: page.headers.clone(),
                url: page.url.clone(),
                etag,
                bytes: cost,
            },
        );
        cache.bytes += cost;
    }

    /// The URL of the next page a `Link` header names, or nothing. A link that leaves the
    /// base is an error, never followed.
    pub fn next_link(&self, page: &Page) -> Result<String, ProviderError> {
        for part in page.header("link").split(',') {
            let pieces: Vec<&str> = part.split(';').collect();
            if pieces.len() < 2 {
                continue;
            }
            let next = pieces[1..].iter().any(|attribute| {
                attribute
                    .trim()
                    .strip_prefix("rel=")
                    .is_some_and(|rel| rel.trim_matches('"').split_whitespace().any(|rel| rel == "next"))
            });
            if !next {
                continue;
            }
            let target = pieces[0].trim();
            let Some(target) = target.strip_prefix('<').and_then(|target| target.strip_suffix('>')) else {
                return Err(error("invalid_data", "Provider pagination was invalid"));
            };
            let rejected = || error("unsafe_url", "Provider pagination URL was rejected");
            let reference = Url::parse(target).map_err(|_| rejected())?;
            let url = page.url.resolve_reference(&reference);
            if !self.safe(&url) {
                return Err(rejected());
            }
            return Ok(url.to_string());
        }

        Ok(String::new())
    }

    /// Whether another page follows. `Link` decides when the provider sends it. A numbered API
    /// may cap the size asked for: a first page that is not the last reveals the size in effect,
    /// which later pages are counted with.
    pub fn has_next(&self, page: &Page, number: i64, size: i64, count: i64, total: i64) -> Result<bool, ProviderError> {
        let total = page
            .header("x-total-count")
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0)
            .unwrap_or(total);
        let mut effective = size;
        let mut known = number == 1;
        let key = {
            let mut url = page.url.clone();
            let (mut query, _) = parse_query(&url.raw_query);
            query.remove("page");
            url.raw_query = encode_query(&query);
            url.to_string()
        };
        {
            let mut sizes = self.page_sizes.lock().unwrap_or_else(PoisonError::into_inner);
            if number == 1 {
                if count > 0 && count < size && total > count {
                    effective = count;
                }
                if sizes.len() >= 2048 {
                    sizes.clear();
                }
                sizes.insert(key, effective);
            } else if let Some(cached) = sizes.get(&key) {
                effective = *cached;
                known = true;
            }
        }
        if !self.next_link(page)?.is_empty() {
            return Ok(true);
        }
        if !page.header("link").is_empty() {
            return Ok(false);
        }
        if total >= 0 {
            if !known {
                // Without a first page the offset is not known. Going on is safer than
                // claiming the history is complete.
                return Ok(count > 0 && count < total);
            }
            let offset = (number - 1) * effective;
            if count == 0 && offset < total {
                return Err(error("invalid_data", "Provider page was incomplete"));
            }
            return Ok(offset + count < total);
        }

        Ok(count >= effective)
    }
}

/// What a failed request is reported as: the reason a redirect was refused, or unavailable.
fn refusal(failure: &reqwest::Error) -> ProviderError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(failure);
    while let Some(current) = source {
        if let Some(Refused(refused)) = current.downcast_ref::<Refused>() {
            return refused.clone();
        }
        source = current.source();
    }

    error("unavailable", "Provider request failed")
}

fn status_error(status: u16, headers: &HeaderMap) -> ProviderError {
    let (mut kind, mut message) = match status {
        401 => ("authentication", "Provider authentication failed"),
        403 => ("permission", "Provider access was denied"),
        404 => ("not_found", "Repository or Actions resource is unavailable"),
        429 => ("rate_limit", "Provider rate limit reached"),
        _ => ("unavailable", "Provider is unavailable"),
    };
    let retry = retry_at(headers, Time::now());
    if status == 403 && (retry.is_some() || header(headers, "x-ratelimit-remaining") == "0") {
        (kind, message) = ("rate_limit", "Provider rate limit reached");
    }

    ProviderError {
        kind: kind.to_owned(),
        message: message.to_owned(),
        retry_at: retry.map(|retry| retry.0),
    }
}

/// When a provider's rate limit headers say to come back, never earlier than now.
pub fn retry_at(headers: &HeaderMap, now: Time) -> Option<Time> {
    let mut retry: Option<Time> = None;
    let raw = header(headers, "retry-after");
    if !raw.is_empty() {
        if let Some(seconds) = raw.parse::<i32>().ok().filter(|seconds| *seconds >= 0) {
            retry = Some(now.plus_seconds(i64::from(seconds)));
        } else if let Ok(date) = httpdate::parse_http_date(raw)
            && let Ok(date) = laravel::time::Timestamp::try_from(date)
        {
            retry = Some(Time(date));
        }
    }
    if header(headers, "x-ratelimit-remaining") == "0"
        && let Ok(epoch) = header(headers, "x-ratelimit-reset").parse::<i64>()
        && let Ok(reset) = laravel::time::Timestamp::from_second(epoch)
        && retry.is_none_or(|retry| Time(reset) > retry)
    {
        retry = Some(Time(reset));
    }

    retry.map(|retry| retry.max(now))
}

/// One path segment of a provider resource: a name, never a path.
pub fn segment(value: &str) -> Result<&str, ProviderError> {
    if value.is_empty() || value == "." || value == ".." || value.contains(['/', '\\', '?', '#', '%', '\0', '\r', '\n'])
    {
        return Err(error("invalid_data", "Invalid provider resource identity"));
    }

    Ok(value)
}

pub fn repo_path(repository: &Repository) -> Result<String, ProviderError> {
    Ok(format!(
        "/repos/{}/{}",
        segment(&repository.owner)?,
        segment(&repository.name)?
    ))
}

/// A provider's link, if it is an HTTP(S) URL without credentials; otherwise empty.
pub fn safe_url(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) if !url.host.is_empty() && url.user.is_none() && matches!(url.scheme.as_str(), "http" | "https") => {
            url.to_string()
        }
        _ => String::new(),
    }
}

/// An identity that tells sources and instances apart: a digest of its parts.
pub fn stable_key(parts: &[&str]) -> RepositoryKey {
    let digest = Sha256::digest(go::json(&parts).as_bytes());

    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The query of a numbered page, in the provider's own words.
pub fn page_query(provider: &str, page: i64, size: i64) -> Values {
    let size_key = if provider == "forgejo" { "limit" } else { "per_page" };

    Values::from([
        ("page".to_owned(), vec![page.to_string()]),
        (size_key.to_owned(), vec![size.to_string()]),
    ])
}
