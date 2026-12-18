//! HTTP transport: ureq on each OS's TLS stack (ADR 0230, same split as ADR 0081), and a
//! recorded transport for tests and offline demos.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// User-Agent for every request: generic, product and version only (hex.pm requires a
/// name and version; nothing about the user or machine is sent).
pub const USER_AGENT: &str = concat!("iridis/", env!("CARGO_PKG_VERSION"));

/// Largest response body accepted (a 100-package search page is ~0.8 MB).
pub const MAX_BODY: u64 = 16 * 1024 * 1024;

/// A GET request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// Absolute URL.
    pub url: String,
    /// `If-None-Match` value (a cached ETag).
    pub if_none_match: Option<String>,
}

/// A response, any status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Body (empty for 304).
    pub body: Vec<u8>,
    /// `ETag`.
    pub etag: Option<String>,
    /// `Retry-After` in seconds (429).
    pub retry_after: Option<u64>,
    /// `X-RateLimit-Remaining`.
    pub ratelimit_remaining: Option<u32>,
    /// `X-RateLimit-Reset` (UNIX seconds).
    pub ratelimit_reset: Option<u64>,
}

/// Sends GET requests. Implementations are blocking; call off the UI thread.
pub trait Transport: Send + Sync {
    /// Performs `req`. `Err` is a transport failure (DNS, TLS, timeout, offline) as text.
    fn get(&self, req: &HttpRequest) -> Result<HttpResponse, String>;
}

/// The real transport: one ureq agent (connection reuse), `HTTPS_PROXY`/`NO_PROXY` honored.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    /// An agent with the IDE's timeouts: resolve 10 s, connect 10 s, first byte 15 s,
    /// idle read 15 s; statuses are returned, not turned into errors.
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(15)))
            .timeout_per_read(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .max_redirects(5)
            .user_agent(USER_AGENT)
            .accept("application/json")
            .tls_config(tls_config());
        Self {
            agent: config.build().new_agent(),
        }
    }
}

impl Transport for UreqTransport {
    fn get(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
        let mut r = self.agent.get(&req.url);
        if let Some(e) = &req.if_none_match {
            r = r.header("If-None-Match", e);
        }
        let resp = r.call().map_err(|e| e.to_string())?;
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let status = resp.status().as_u16();
        let etag = header("etag");
        let retry_after = header("retry-after").and_then(|v| v.trim().parse().ok());
        let ratelimit_remaining =
            header("x-ratelimit-remaining").and_then(|v| v.trim().parse().ok());
        let ratelimit_reset = header("x-ratelimit-reset").and_then(|v| v.trim().parse().ok());
        let body = if status == 304 {
            Vec::new()
        } else {
            resp.into_body()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
                .map_err(|e| e.to_string())?
        };
        Ok(HttpResponse {
            status,
            body,
            etag,
            retry_after,
            ratelimit_remaining,
            ratelimit_reset,
        })
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn tls_config() -> ureq::tls::TlsConfig {
    use std::sync::Arc;
    use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};
    // As ide-lsp (ADR 0081): ring's provider is deprecated for lacking post-quantum key
    // exchange; the payload is public metadata, and aws-lc-rs would need cmake.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let roots: Vec<Certificate<'static>> = rustls_native_certs::load_native_certs()
        .certs
        .iter()
        .map(|c| Certificate::from_der(c.as_ref()).to_owned())
        .collect();
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .root_certs(RootCerts::Specific(Arc::new(roots)))
        .build()
}

/// Responses recorded once from hex.pm (`crates/ide-hex/tests/data/hex/`), served by URL.
/// A URL with no recording fails like a network error ("offline"). Requests are logged.
#[derive(Default)]
pub struct RecordedTransport {
    responses: BTreeMap<String, HttpResponse>,
    log: Mutex<Vec<HttpRequest>>,
    offline: std::sync::atomic::AtomicBool,
}

impl RecordedTransport {
    /// An empty transport (every request fails).
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a response for `url`.
    pub fn insert(&mut self, url: impl Into<String>, resp: HttpResponse) {
        self.responses.insert(url.into(), resp);
    }

    /// Loads `index.json` in `dir`: `[{"url", "status", "file", "etag"}]`.
    pub fn from_dir(dir: &Path) -> std::io::Result<Self> {
        #[derive(serde::Deserialize)]
        struct Item {
            url: String,
            status: u16,
            file: Option<String>,
            etag: Option<String>,
        }
        let index = std::fs::read(dir.join("index.json"))?;
        let items: Vec<Item> = serde_json::from_slice(&index)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let mut t = Self::new();
        for it in items {
            let body = match &it.file {
                Some(f) => std::fs::read(dir.join(f))?,
                None => Vec::new(),
            };
            t.insert(
                it.url,
                HttpResponse {
                    status: it.status,
                    body,
                    etag: it.etag,
                    ..HttpResponse::default()
                },
            );
        }
        Ok(t)
    }

    /// Makes every request fail (network down) until called with `false`.
    pub fn set_offline(&self, offline: bool) {
        self.offline
            .store(offline, std::sync::atomic::Ordering::Relaxed);
    }

    /// Requests seen so far.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Transport for RecordedTransport {
    fn get(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req.clone());
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("network unreachable (recorded transport offline)".to_owned());
        }
        let resp = self
            .responses
            .get(&req.url)
            .cloned()
            .ok_or_else(|| format!("no recording for {}", req.url))?;
        if resp.etag.is_some() && req.if_none_match == resp.etag {
            return Ok(HttpResponse {
                status: 304,
                body: Vec::new(),
                ..resp
            });
        }
        Ok(resp)
    }
}
