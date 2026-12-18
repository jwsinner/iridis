//! Downloads, behind a trait so the installer can be tested with a fake (ADR 0380).
//!
//! [`HttpFetcher`] uses ureq on each OS's TLS stack, exactly as Expert's download does
//! (ADR 0081): native-tls (SChannel, Security.framework) on Windows and macOS; rustls with
//! ring and the OS trust store on Linux. It sends a generic `User-Agent` and nothing about
//! the user; it honours `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`.

use std::fmt;
use std::io::Read;
use std::time::Duration;

/// A response body.
pub struct Body {
    /// The bytes.
    pub reader: Box<dyn Read + Send>,
    /// `Content-Length`, if sent.
    pub len: Option<u64>,
}

/// Why a fetch failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchError {
    /// URL tried.
    pub url: String,
    /// What went wrong (HTTP status, DNS, TLS, timeout).
    pub message: String,
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.url, self.message)
    }
}

impl std::error::Error for FetchError {}

/// Something that can GET a URL.
pub trait Fetcher: Send + Sync {
    /// Starts a GET; redirects are followed.
    fn open(&self, url: &str) -> Result<Body, FetchError>;
}

/// Reads a small text resource (a checksum list), at most `max` bytes.
pub fn get_text(f: &dyn Fetcher, url: &str, max: u64) -> Result<String, FetchError> {
    let body = f.open(url)?;
    let mut buf = Vec::new();
    body.reader
        .take(max)
        .read_to_end(&mut buf)
        .map_err(|e| FetchError {
            url: url.to_owned(),
            message: e.to_string(),
        })?;
    String::from_utf8(buf).map_err(|_| FetchError {
        url: url.to_owned(),
        message: "not UTF-8 text".to_owned(),
    })
}

/// Largest archive accepted (the Windows OTP zip is 187 MB).
pub const MAX_BODY: u64 = 1024 * 1024 * 1024;

/// The real HTTP client.
pub struct HttpFetcher {
    agent: ureq::Agent,
}

impl Default for HttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpFetcher {
    /// Timeouts as for Expert (ADR 0081): resolve 15 s, connect 20 s, first byte 30 s, idle
    /// read 60 s, no total limit.
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_resolve(Some(Duration::from_secs(15)))
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .max_redirects(10)
            .user_agent(concat!("iridis-toolchain/", env!("CARGO_PKG_VERSION")))
            .tls_config(tls_config());
        Self {
            agent: config.build().new_agent(),
        }
    }
}

impl Fetcher for HttpFetcher {
    fn open(&self, url: &str) -> Result<Body, FetchError> {
        let resp = self.agent.get(url).call().map_err(|e| FetchError {
            url: url.to_owned(),
            message: e.to_string(),
        })?;
        let body = resp.into_body();
        let len = body.content_length();
        Ok(Body {
            reader: Box::new(body.into_with_config().limit(MAX_BODY).reader()),
            len,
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
    // As in ide-lsp (ADR 0081): ring's provider is deprecated for lacking post-quantum key
    // exchange; integrity here comes from SHA-256, not TLS confidentiality.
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

/// A fetcher serving fixed bytes per URL (tests, and the GUI's demo mode).
#[derive(Default)]
pub struct FakeFetcher {
    /// `(url, bytes)`; unknown URLs fail with 404.
    pub files: Vec<(String, Vec<u8>)>,
    /// URLs requested, in order.
    pub log: std::sync::Mutex<Vec<String>>,
}

impl FakeFetcher {
    /// Adds a URL.
    pub fn with(mut self, url: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.files.push((url.into(), bytes.into()));
        self
    }

    /// URLs requested so far.
    pub fn requested(&self) -> Vec<String> {
        self.log.lock().map(|l| l.clone()).unwrap_or_default()
    }
}

impl Fetcher for FakeFetcher {
    fn open(&self, url: &str) -> Result<Body, FetchError> {
        if let Ok(mut l) = self.log.lock() {
            l.push(url.to_owned());
        }
        let bytes = self
            .files
            .iter()
            .find(|(u, _)| u == url)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| FetchError {
                url: url.to_owned(),
                message: "http status: 404".to_owned(),
            })?;
        Ok(Body {
            len: Some(bytes.len() as u64),
            reader: Box::new(std::io::Cursor::new(bytes)),
        })
    }
}
