//! The hex.pm API client (PK-01; ADR 0230, 0231).
//!
//! Every result is a [`Fetched`] carrying its [`Provenance`]: the source URL, the fetch
//! time and whether it came from the network, a revalidation or the cache (spec PK-01:
//! "metadata shows source and fetch time"). Responses are cached on disk; a fresh entry
//! answers without a request, a stale one is revalidated with `If-None-Match`, and when
//! the network fails or hex.pm rate-limits, a cached entry is returned marked stale.
//!
//! Blocking: call from a background thread. Public packages only; no credentials.

mod cache;
mod transport;
mod types;

use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use cache::{Cache, Entry, default_dir};
pub use transport::{
    HttpRequest, HttpResponse, MAX_BODY, RecordedTransport, Transport, USER_AGENT, UreqTransport,
};
pub use types::{
    Configs, Downloads, Package, PackageMeta, Release, ReleaseMeta, ReleaseRef, ReleaseRequirement,
    Retirement, SearchResults,
};

use crate::version::Version;

/// hex.pm's API root.
pub const DEFAULT_BASE_URL: &str = "https://hex.pm/api";

/// Packages per search page (hex.pm allows up to 100; 30 is ~0.3 MB, ADR 0231).
pub const PER_PAGE: u32 = 30;

/// How long entries answer without a request (ADR 0231).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freshness {
    /// Search pages.
    pub search: Duration,
    /// Package detail (releases, retirements, downloads).
    pub package: Duration,
    /// Release detail (immutable except retirement and docs).
    pub release: Duration,
}

impl Default for Freshness {
    fn default() -> Self {
        Self {
            search: Duration::from_secs(10 * 60),
            package: Duration::from_secs(10 * 60),
            release: Duration::from_secs(24 * 60 * 60),
        }
    }
}

/// Where a result came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Downloaded now.
    Network,
    /// The server said `304 Not Modified`; the cached body is current as of now.
    Revalidated,
    /// The cache answered without a request (within [`Freshness`]).
    Cache,
    /// The cache answered because the request failed; `reason` says why ("offline",
    /// "rate limited until 12:01").
    Stale {
        /// The failure.
        reason: String,
    },
}

/// Time spent producing a result, split for the `hex.search` budget (ADR 0235).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    /// Waiting for the network (request to last body byte).
    pub network: Duration,
    /// Everything else: cache lookup and store, JSON parse, ranking (IDE overhead).
    pub ide: Duration,
}

/// The provenance of a result (shown with it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provenance {
    /// The source URL.
    pub url: String,
    /// When the data was fetched from hex.pm (for cache answers, the original fetch or
    /// last revalidation).
    pub fetched_at: SystemTime,
    /// How this answer was produced.
    pub origin: Origin,
    /// Timing.
    pub timing: Timing,
}

impl Provenance {
    /// "hex.pm · fetched 12 s ago" style age, from `now`.
    pub fn age(&self, now: SystemTime) -> Duration {
        now.duration_since(self.fetched_at).unwrap_or_default()
    }
}

/// A value with its provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched<T> {
    /// The value.
    pub value: T,
    /// Where and when it came from.
    pub provenance: Provenance,
}

/// Why a request produced nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// The name or version is not valid (nothing was sent).
    InvalidName(String),
    /// hex.pm has no such package or release.
    NotFound {
        /// The URL.
        url: String,
    },
    /// Rate limited and nothing cached; retry after this many seconds.
    RateLimited {
        /// Seconds to wait.
        retry_after: u64,
    },
    /// Transport failure (offline, DNS, TLS, timeout) and nothing cached.
    Network {
        /// The URL.
        url: String,
        /// The error.
        message: String,
    },
    /// Unexpected status.
    Http {
        /// The URL.
        url: String,
        /// Status code.
        status: u16,
    },
    /// The body was not the expected JSON.
    Decode {
        /// The URL.
        url: String,
        /// The parser's message.
        message: String,
    },
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(n) => write!(f, "`{n}` is not a valid Hex package name or version"),
            Self::NotFound { .. } => f.write_str("not found on hex.pm"),
            Self::RateLimited { retry_after } => {
                write!(f, "hex.pm rate limit reached; try again in {retry_after} s")
            }
            Self::Network { message, .. } => write!(f, "could not reach hex.pm: {message}"),
            Self::Http { status, .. } => write!(f, "hex.pm answered HTTP {status}"),
            Self::Decode { message, .. } => write!(f, "unexpected answer from hex.pm: {message}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Sort order for search (hex.pm's `sort`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// Downloads in the last 90 days (default: the most useful order hex.pm offers).
    #[default]
    RecentDownloads,
    /// All-time downloads.
    TotalDownloads,
    /// Alphabetical.
    Name,
    /// Newest packages.
    InsertedAt,
    /// Recently updated.
    UpdatedAt,
}

impl Sort {
    fn param(self) -> &'static str {
        match self {
            Self::RecentDownloads => "recent_downloads",
            Self::TotalDownloads => "total_downloads",
            Self::Name => "name",
            Self::InsertedAt => "inserted_at",
            Self::UpdatedAt => "updated_at",
        }
    }
}

/// The client. `Send + Sync`: share one per IDE process.
pub struct HexClient {
    base: String,
    transport: Box<dyn Transport>,
    cache: Cache,
    freshness: Freshness,
    /// No request before this time (rate limit; UNIX ms).
    blocked_until: Mutex<u64>,
    clock: fn() -> SystemTime,
}

fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Percent-encodes a query parameter value (RFC 3986 unreserved characters pass).
fn encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                o.push(b as char)
            }
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

fn unix_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Orders `packages`: exact name match, then names starting with the query, then names
/// containing it, then the rest; stable, so hex.pm's order holds within each tier.
pub fn rank(query: &str, packages: &mut [Package]) {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() || q.contains(':') {
        return; // field syntax (`name:foo*`): keep hex.pm's order
    }
    let q_us = q.replace([' ', '-'], "_");
    packages.sort_by_cached_key(|p| {
        let n = p.name.as_str();
        if n == q || n == q_us {
            0u8
        } else if n.starts_with(&q) || n.starts_with(&q_us) {
            1
        } else if n.contains(&q) || n.contains(&q_us) {
            2
        } else {
            3
        }
    });
}

impl HexClient {
    /// The real client: hex.pm, ureq, the default cache directory.
    pub fn new() -> Self {
        Self::with(Box::new(UreqTransport::new()), Cache::new(default_dir()))
    }

    /// A client over any transport and cache (tests, a local fixture server).
    pub fn with(transport: Box<dyn Transport>, cache: Cache) -> Self {
        Self {
            base: DEFAULT_BASE_URL.to_owned(),
            transport,
            cache,
            freshness: Freshness::default(),
            blocked_until: Mutex::new(0),
            clock: SystemTime::now,
        }
    }

    /// Uses another API root (`http://127.0.0.1:4000/api` for a fixture server).
    pub fn base_url(mut self, base: impl Into<String>) -> Self {
        self.base = base.into().trim_end_matches('/').to_owned();
        self
    }

    /// Overrides the freshness windows.
    pub fn freshness(mut self, f: Freshness) -> Self {
        self.freshness = f;
        self
    }

    /// Injects the clock (tests).
    pub fn clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    /// The cache.
    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// The search URL for `query`, page `page` (1-based).
    pub fn search_url(&self, query: &str, page: u32, sort: Sort) -> String {
        format!(
            "{}/packages?search={}&sort={}&page={}&per_page={PER_PAGE}",
            self.base,
            encode(query.trim()),
            sort.param(),
            page.max(1)
        )
    }

    /// Searches packages by name and description (hex.pm's search syntax passes through).
    pub fn search(
        &self,
        query: &str,
        page: u32,
        sort: Sort,
    ) -> Result<Fetched<SearchResults>, ApiError> {
        let url = self.search_url(query, page, sort);
        let fetched = self.get_json::<Vec<Package>>(&url, self.freshness.search)?;
        let t = Instant::now();
        let mut packages = fetched.value;
        if sort == Sort::RecentDownloads || sort == Sort::TotalDownloads {
            rank(query, &mut packages);
        }
        let mut provenance = fetched.provenance;
        provenance.timing.ide += t.elapsed();
        Ok(Fetched {
            value: SearchResults {
                query: query.trim().to_owned(),
                page: page.max(1),
                may_have_more: packages.len() as u32 >= PER_PAGE,
                packages,
            },
            provenance,
        })
    }

    /// Package detail: releases, retirements, downloads, links, licences.
    pub fn package(&self, name: &str) -> Result<Fetched<Package>, ApiError> {
        if !valid_name(name) {
            return Err(ApiError::InvalidName(name.to_owned()));
        }
        let url = format!("{}/packages/{name}", self.base);
        self.get_json(&url, self.freshness.package)
    }

    /// One release: its docs URL, retirement, requirements, `meta.app`.
    pub fn release(&self, name: &str, version: &str) -> Result<Fetched<Release>, ApiError> {
        if !valid_name(name) || Version::parse(version).is_err() {
            return Err(ApiError::InvalidName(format!("{name} {version}")));
        }
        let url = format!("{}/packages/{name}/releases/{version}", self.base);
        self.get_json(&url, self.freshness.release)
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        fresh_for: Duration,
    ) -> Result<Fetched<T>, ApiError> {
        let (entry, origin, mut timing) = self.get_raw(url, fresh_for)?;
        let t = Instant::now();
        if entry.status == 404 {
            return Err(ApiError::NotFound {
                url: url.to_owned(),
            });
        }
        let value: T = serde_json::from_slice(&entry.body).map_err(|e| ApiError::Decode {
            url: url.to_owned(),
            message: e.to_string(),
        })?;
        timing.ide += t.elapsed();
        Ok(Fetched {
            value,
            provenance: Provenance {
                url: url.to_owned(),
                fetched_at: entry.fetched_at,
                origin,
                timing,
            },
        })
    }

    /// The cached or fetched entry for `url`.
    fn get_raw(&self, url: &str, fresh_for: Duration) -> Result<(Entry, Origin, Timing), ApiError> {
        let t0 = Instant::now();
        let now = (self.clock)();
        let cached = self.cache.get(url);
        if let Some(e) = &cached
            && now
                .duration_since(e.fetched_at)
                .is_ok_and(|age| age < fresh_for)
        {
            let timing = Timing {
                network: Duration::ZERO,
                ide: t0.elapsed(),
            };
            return Ok((e.clone(), Origin::Cache, timing));
        }
        let stale = |reason: String, err: ApiError, t0: Instant| match &cached {
            Some(e) => Ok((
                e.clone(),
                Origin::Stale { reason },
                Timing {
                    network: Duration::ZERO,
                    ide: t0.elapsed(),
                },
            )),
            None => Err(err),
        };
        let blocked = *self.blocked_until.lock().unwrap_or_else(|e| e.into_inner());
        if blocked > unix_ms(now) {
            let secs = (blocked - unix_ms(now)).div_ceil(1000);
            return stale(
                format!("rate limited for {secs} s"),
                ApiError::RateLimited { retry_after: secs },
                t0,
            );
        }
        let req = HttpRequest {
            url: url.to_owned(),
            if_none_match: cached.as_ref().and_then(|e| e.etag.clone()),
        };
        let ide_before = t0.elapsed();
        let tn = Instant::now();
        let result = self.transport.get(&req);
        let network = tn.elapsed();
        let t1 = Instant::now();
        let finish = |entry: Entry, origin: Origin| {
            let timing = Timing {
                network,
                ide: ide_before + t1.elapsed(),
            };
            Ok((entry, origin, timing))
        };
        let resp = match result {
            Ok(r) => r,
            Err(message) => {
                return stale(
                    "offline or hex.pm unreachable".to_owned(),
                    ApiError::Network {
                        url: url.to_owned(),
                        message,
                    },
                    t0,
                );
            }
        };
        if resp.ratelimit_remaining == Some(0)
            && let Some(reset) = resp.ratelimit_reset
        {
            *self.blocked_until.lock().unwrap_or_else(|e| e.into_inner()) = reset * 1000;
        }
        match resp.status {
            304 => match self.cache.touch(url, now) {
                Some(e) => finish(e, Origin::Revalidated),
                None => Err(ApiError::Http {
                    url: url.to_owned(),
                    status: 304,
                }),
            },
            200 | 404 => {
                let e = Entry {
                    url: url.to_owned(),
                    etag: resp.etag,
                    fetched_at: now,
                    status: resp.status,
                    body: std::sync::Arc::new(resp.body),
                };
                self.cache.put(e.clone());
                finish(e, Origin::Network)
            }
            429 => {
                let secs = resp.retry_after.unwrap_or(60);
                *self.blocked_until.lock().unwrap_or_else(|e| e.into_inner()) =
                    unix_ms(now) + secs * 1000;
                stale(
                    format!("rate limited for {secs} s"),
                    ApiError::RateLimited { retry_after: secs },
                    t0,
                )
            }
            status => stale(
                format!("hex.pm answered HTTP {status}"),
                ApiError::Http {
                    url: url.to_owned(),
                    status,
                },
                t0,
            ),
        }
    }
}

impl Default for HexClient {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_encoded_and_names_checked() {
        let c = HexClient::with(Box::new(RecordedTransport::new()), Cache::new(None));
        assert_eq!(
            c.search_url(" http client ", 1, Sort::RecentDownloads),
            "https://hex.pm/api/packages?search=http%20client&sort=recent_downloads&page=1&per_page=30"
        );
        assert!(matches!(c.package("../x"), Err(ApiError::InvalidName(_))));
        assert!(matches!(c.package("Jason"), Err(ApiError::InvalidName(_))));
        assert!(matches!(
            c.release("jason", "1.4"),
            Err(ApiError::InvalidName(_))
        ));
    }

    #[test]
    fn ranking_tiers() {
        let mk = |n: &str| Package {
            name: n.to_owned(),
            ..Package::default()
        };
        let mut ps = vec![
            mk("poison"),
            mk("jason_native"),
            mk("json"),
            mk("jason"),
            mk("ex_jason"),
        ];
        rank("jason", &mut ps);
        let n: Vec<&str> = ps.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(n, ["jason", "jason_native", "ex_jason", "poison", "json"]);
    }
}
