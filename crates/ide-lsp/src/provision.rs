//! Expert provisioning (spec §8.3): the pinned release, downloaded only with explicit
//! consent, verified by SHA-256 and cached per version; a user-provided binary wins over
//! everything; offline use needs a cached or user-provided binary.
//!
//! The pin is [`ide_mix::EXPERT`], the runtime copy of `capabilities/matrix.toml`'s
//! `[expert]` table (a unit test in ide-mix fails if the two drift; ADR 0050, ADR 0081).
//!
//! # Cache layout
//!
//! ```text
//! <cache root>/<version>/<asset file>       e.g. ~/.cache/iridis/expert/0.2.6/expert_linux_amd64
//! <cache root>/<version>/.<asset file>.<pid>.part   while downloading
//! ```
//!
//! `<cache root>` defaults to [`default_cache_root`]: `$XDG_CACHE_HOME/iridis/expert` or
//! `~/.cache/iridis/expert` on Linux, `~/Library/Caches/iridis/expert` on macOS,
//! `%LOCALAPPDATA%\iridis\expert` on Windows.
//!
//! **Invariant:** a file exists at the final path only after its SHA-256 matched the pin
//! (download to a `.part` file, verify while streaming, fsync, then rename). So
//! [`locate`] is a `stat`, not a re-hash; [`verify_file`] re-hashes on demand (doctor).
//!
//! Every function here is blocking. [`locate`] is cheap (one `stat` per candidate);
//! [`provision`] may download ~50 MB: call it off the UI thread (a [`crate::Session`] does
//! it on its own thread and reports progress as events).

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_mix::window::{ExpertAsset, ExpertPin};
use sha2::{Digest, Sha256};

/// Whether the user agreed to download Expert (spec §8.3: network use is explicit).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DownloadConsent {
    /// No download. Only a user-provided or already cached binary is used.
    #[default]
    NotGiven,
    /// The user agreed to download the pinned release.
    Given,
}

/// Where to look for Expert and whether a download is allowed.
#[derive(Clone, Debug)]
pub struct ProvisionOptions {
    /// Cache root; `None` means [`default_cache_root`].
    pub cache_root: Option<PathBuf>,
    /// The user's own Expert binary (a user setting, never read from the project). When
    /// set, it is used as is (no checksum: it is not the pinned release), and nothing is
    /// downloaded.
    pub user_binary: Option<PathBuf>,
    /// Download consent.
    pub consent: DownloadConsent,
    /// The release to use; default [`ide_mix::EXPERT`].
    pub pin: &'static ExpertPin,
    /// Platform key (`linux-x86_64`, ...); default [`ide_mix::window::current_platform`].
    pub platform: Option<&'static str>,
}

impl Default for ProvisionOptions {
    fn default() -> Self {
        Self {
            cache_root: None,
            user_binary: None,
            consent: DownloadConsent::NotGiven,
            pin: &ide_mix::EXPERT,
            platform: ide_mix::window::current_platform(),
        }
    }
}

impl ProvisionOptions {
    /// Default options with download consent given.
    pub fn with_consent() -> Self {
        Self {
            consent: DownloadConsent::Given,
            ..Self::default()
        }
    }

    /// The pinned asset for the platform.
    pub fn asset(&self) -> Result<&'static ExpertAsset, ProvisionError> {
        let platform = self
            .platform
            .ok_or_else(|| ProvisionError::UnsupportedPlatform(host_platform()))?;
        self.pin
            .asset(platform)
            .ok_or_else(|| ProvisionError::UnsupportedPlatform(platform.to_owned()))
    }

    /// The download URL of the pinned asset.
    pub fn url(&self) -> Result<String, ProvisionError> {
        Ok(format!("{}{}", self.pin.download_base, self.asset()?.file))
    }

    /// Where the pinned binary is (or would be) cached.
    pub fn cached_path(&self) -> Result<PathBuf, ProvisionError> {
        let root = match &self.cache_root {
            Some(r) => r.clone(),
            None => default_cache_root().ok_or(ProvisionError::NoCacheDir)?,
        };
        Ok(root.join(self.pin.version).join(self.asset()?.file))
    }
}

/// Where a binary came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinarySource {
    /// [`ProvisionOptions::user_binary`].
    User,
    /// The per-version cache (verified when it was downloaded).
    Cached,
    /// Downloaded and verified just now.
    Downloaded,
}

/// An Expert executable ready to spawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpertBinary {
    /// The executable.
    pub path: PathBuf,
    /// The pinned version, or `None` for a user-provided binary (unknown version).
    pub version: Option<&'static str>,
    /// Provenance.
    pub source: BinarySource,
}

/// Download progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Bytes received so far.
    pub received: u64,
    /// Total size, if the server sent it.
    pub total: Option<u64>,
}

/// Why no Expert binary is available. `Display` gives a user-facing message with the way
/// out (spec §9.2: every error offers recovery).
#[derive(Debug)]
pub enum ProvisionError {
    /// Nothing cached and no consent to download.
    ConsentRequired {
        /// Pinned version.
        version: &'static str,
        /// What would be downloaded.
        url: String,
    },
    /// The configured user binary does not exist or is not a file.
    UserBinaryMissing(PathBuf),
    /// Expert publishes no binary for this OS/architecture.
    UnsupportedPlatform(String),
    /// No OS cache directory could be determined (no `HOME`/`LOCALAPPDATA`).
    NoCacheDir,
    /// The download failed (offline, proxy, HTTP error).
    Network {
        /// URL tried.
        url: String,
        /// What went wrong.
        message: String,
    },
    /// The downloaded bytes do not match the pinned SHA-256. Nothing was installed.
    ChecksumMismatch {
        /// URL downloaded.
        url: String,
        /// Pinned digest.
        expected: String,
        /// Digest of what arrived.
        actual: String,
    },
    /// The download was cancelled by the caller.
    Cancelled,
    /// Writing the cache failed.
    Io {
        /// Path involved.
        path: PathBuf,
        /// The error.
        error: io::Error,
    },
}

impl fmt::Display for ProvisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConsentRequired { version, url } => write!(
                f,
                "Expert {version} is not installed. Iridis can download it from {url} \
                 (needs network), or you can point to your own Expert binary in settings."
            ),
            Self::UserBinaryMissing(p) => write!(
                f,
                "The configured Expert binary {} does not exist. Fix the path in settings or \
                 clear it to use the pinned release.",
                p.display()
            ),
            Self::UnsupportedPlatform(p) => write!(
                f,
                "Expert publishes no binary for {p}. Build Expert yourself and point to it \
                 in settings."
            ),
            Self::NoCacheDir => f.write_str(
                "No cache directory for Expert could be determined (HOME or LOCALAPPDATA is \
                 unset).",
            ),
            Self::Network { url, message } => write!(
                f,
                "Downloading Expert from {url} failed: {message}. Without a network \
                 connection, Expert needs a cached download or your own binary (settings)."
            ),
            Self::ChecksumMismatch {
                url,
                expected,
                actual,
            } => write!(
                f,
                "The Expert download from {url} is corrupt or was tampered with (SHA-256 \
                 {actual}, expected {expected}). Nothing was installed; try again."
            ),
            Self::Cancelled => f.write_str("The Expert download was cancelled."),
            Self::Io { path, error } => {
                write!(f, "Could not write {}: {error}", path.display())
            }
        }
    }
}

impl std::error::Error for ProvisionError {}

/// The default cache root for Expert binaries (see the module docs), or `None` if the
/// environment names no home or local app-data directory.
pub fn default_cache_root() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library").join("Caches")
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))?
    };
    Some(base.join("iridis").join("expert"))
}

/// The binary to use without touching the network: the user's, else the cached pinned
/// release, else `Ok(None)`. One `stat` per candidate.
pub fn locate(opts: &ProvisionOptions) -> Result<Option<ExpertBinary>, ProvisionError> {
    if let Some(p) = &opts.user_binary {
        return if p.is_file() {
            Ok(Some(ExpertBinary {
                path: p.clone(),
                version: None,
                source: BinarySource::User,
            }))
        } else {
            Err(ProvisionError::UserBinaryMissing(p.clone()))
        };
    }
    let path = opts.cached_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(ExpertBinary {
        path,
        version: Some(opts.pin.version),
        source: BinarySource::Cached,
    }))
}

/// [`locate`], then, if nothing is found and consent is given, download and verify the
/// pinned release. `progress` is called as bytes arrive; returning `false` cancels.
///
/// Blocking (network): call it off the UI thread.
pub fn provision(
    opts: &ProvisionOptions,
    progress: &mut dyn FnMut(DownloadProgress) -> bool,
) -> Result<ExpertBinary, ProvisionError> {
    if let Some(b) = locate(opts)? {
        return Ok(b);
    }
    let url = opts.url()?;
    if opts.consent != DownloadConsent::Given {
        return Err(ProvisionError::ConsentRequired {
            version: opts.pin.version,
            url,
        });
    }
    let asset = opts.asset()?;
    let dest = opts.cached_path()?;
    let (reader, total) = http_get(&url)?;
    install_verified(reader, total, asset.sha256, &dest, &url, progress)?;
    Ok(ExpertBinary {
        path: dest,
        version: Some(opts.pin.version),
        source: BinarySource::Downloaded,
    })
}

/// At most this many old version folders go per [`clean_old_versions`] call.
const MAX_CLEAN: usize = 8;

/// A `.part` file older than this is an abandoned download.
const STALE_PART: Duration = Duration::from_secs(24 * 3600);

/// What [`clean_old_versions`] removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanReport {
    /// Folders and files removed.
    pub removed: Vec<PathBuf>,
    /// Their size in bytes.
    pub bytes: u64,
    /// Version folders left because they hold something Iridis did not put there.
    pub kept: Vec<PathBuf>,
}

/// Removes what Iridis cached for Expert versions it no longer uses (EXP-08, ADR 1126): the
/// `<cache root>/<version>/` folders of every version but the pin, and downloads abandoned
/// for a day in the pin's folder. Bounded: at most [`MAX_CLEAN`] folders a call, only
/// folders named like a version holding nothing but Expert's files (anything else is left
/// and reported), never following a link. Expert's own unpacked releases are not touched:
/// Burrito removes older versions of them itself. Blocking (a directory listing); call it
/// off the UI thread.
pub fn clean_old_versions(opts: &ProvisionOptions) -> CleanReport {
    let mut report = CleanReport::default();
    let Some(root) = opts.cache_root.clone().or_else(default_cache_root) else {
        return report;
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return report;
    };
    let mut old: Vec<PathBuf> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir || !looks_like_version(name) {
            continue;
        }
        if name == opts.pin.version {
            clean_parts(&e.path(), &mut report);
        } else {
            old.push(e.path());
        }
    }
    old.sort();
    for dir in old.into_iter().take(MAX_CLEAN) {
        match only_expert_files(&dir) {
            Some(bytes) => {
                if fs::remove_dir_all(&dir).is_ok() {
                    report.bytes += bytes;
                    report.removed.push(dir);
                }
            }
            None => report.kept.push(dir),
        }
    }
    report
}

/// `0.2.6`, `0.3.0-rc.1`: a digit first, then digits, letters, `.`, `-`, `+`.
fn looks_like_version(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The total size if `dir` holds only regular files named like Expert's assets or their
/// partial downloads (`expert*`, `.expert*.part`), else `None`.
fn only_expert_files(dir: &Path) -> Option<u64> {
    let mut bytes = 0;
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let name = e.file_name();
        let name = name.to_str()?;
        let m = fs::symlink_metadata(e.path()).ok()?;
        let ours =
            name.starts_with("expert") || (name.starts_with(".expert") && name.ends_with(".part"));
        if !m.is_file() || !ours {
            return None;
        }
        bytes += m.len();
    }
    Some(bytes)
}

/// Removes partial downloads in `dir` older than [`STALE_PART`].
fn clean_parts(dir: &Path, report: &mut CleanReport) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let is_part = e
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with('.') && n.ends_with(".part"));
        let Ok(m) = fs::symlink_metadata(&p) else {
            continue;
        };
        let old = m
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= STALE_PART);
        if is_part && m.is_file() && old && fs::remove_file(&p).is_ok() {
            report.bytes += m.len();
            report.removed.push(p);
        }
    }
}

/// Re-hashes `path` and compares with `sha256` (lowercase hex). For the doctor; normal
/// startup relies on the cache invariant instead.
pub fn verify_file(path: &Path, sha256: &str) -> io::Result<bool> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()) == sha256)
}

/// Streams `reader` into a temporary file next to `dest`, hashing as it goes; installs it
/// at `dest` (executable) only if the digest equals `sha256`.
pub(crate) fn install_verified(
    mut reader: impl Read,
    total: Option<u64>,
    sha256: &str,
    dest: &Path,
    url: &str,
    progress: &mut dyn FnMut(DownloadProgress) -> bool,
) -> Result<(), ProvisionError> {
    let dir = dest.parent().expect("cache path has a parent");
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |error| ProvisionError::Io { path, error }
    };
    fs::create_dir_all(dir).map_err(io_err(dir))?;
    let name = dest.file_name().expect("asset file name").to_string_lossy();
    let part = dir.join(format!(".{name}.{}.part", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&part).map_err(io_err(&part))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut received = 0u64;
        if !progress(DownloadProgress { received, total }) {
            return Err(ProvisionError::Cancelled);
        }
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(ProvisionError::Network {
                        url: url.to_owned(),
                        message: e.to_string(),
                    });
                }
            };
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(io_err(&part))?;
            received += n as u64;
            if !progress(DownloadProgress { received, total }) {
                return Err(ProvisionError::Cancelled);
            }
        }
        let actual = hex(&hasher.finalize());
        if actual != sha256 {
            return Err(ProvisionError::ChecksumMismatch {
                url: url.to_owned(),
                expected: sha256.to_owned(),
                actual,
            });
        }
        make_executable(&file).map_err(io_err(&part))?;
        file.sync_all().map_err(io_err(&part))?;
        drop(file);
        match fs::rename(&part, dest) {
            Ok(()) => Ok(()),
            // Another IDE instance installed it first (and Windows refuses to replace a
            // running executable): its copy passed the same check.
            Err(_) if dest.is_file() => Ok(()),
            Err(e) => Err(ProvisionError::Io {
                path: dest.to_path_buf(),
                error: e,
            }),
        }
    })();
    if result.is_err() || part.exists() {
        let _ = fs::remove_file(&part);
    }
    result
}

#[cfg(unix)]
fn make_executable(f: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    f.set_permissions(fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &fs::File) -> io::Result<()> {
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

fn host_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Largest body accepted (the v0.2.6 binaries are 45–60 MB).
const MAX_BODY: u64 = 512 * 1024 * 1024;

/// GET `url`, following redirects (GitHub release assets redirect to a CDN). Honors the
/// `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` environment.
fn http_get(url: &str) -> Result<(impl Read + use<>, Option<u64>), ProvisionError> {
    let net = |message: String| ProvisionError::Network {
        url: url.to_owned(),
        message,
    };
    let config = ureq::Agent::config_builder()
        .timeout_resolve(Some(Duration::from_secs(15)))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // An idle connection, not a slow one, is an error.
        .timeout_per_read(Some(Duration::from_secs(60)))
        .max_redirects(10)
        .user_agent(concat!("iridis-ide-lsp/", env!("CARGO_PKG_VERSION")))
        .tls_config(tls_config());
    let agent = config.build().new_agent();
    let resp = agent.get(url).call().map_err(|e| net(e.to_string()))?;
    let body = resp.into_body();
    let total = body.content_length();
    Ok((body.into_with_config().limit(MAX_BODY).reader(), total))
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
    // rustls 0.23.48 deprecates ring's provider for lacking post-quantum key exchange. The
    // download is a public file whose integrity comes from the pinned SHA-256, not from TLS
    // confidentiality, so that does not matter here; aws-lc-rs would need cmake (ADR 0081).
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    // The OS trust store (/etc/ssl/certs or what SSL_CERT_FILE/SSL_CERT_DIR name), so
    // enterprise roots work. Unreadable entries are skipped; no roots at all fails the
    // handshake with a clear error.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ide-lsp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sha(data: &[u8]) -> String {
        hex(&Sha256::digest(data))
    }

    #[test]
    fn installs_only_verified_bytes() {
        let d = tmp("install");
        let dest = d.join("0.0.0").join("expert");
        let data = vec![7u8; 600_000];
        let mut seen = Vec::new();
        install_verified(
            &data[..],
            Some(600_000),
            &sha(&data),
            &dest,
            "u",
            &mut |p| {
                seen.push(p.received);
                true
            },
        )
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert_eq!(seen.first(), Some(&0));
        assert_eq!(seen.last(), Some(&600_000));
        assert!(verify_file(&dest, &sha(&data)).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&dest).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }

        // Wrong digest: error, nothing installed, no leftover part file.
        let dest2 = d.join("0.0.0").join("other");
        let err =
            install_verified(&data[..], None, &sha(b"x"), &dest2, "u", &mut |_| true).unwrap_err();
        assert!(
            matches!(err, ProvisionError::ChecksumMismatch { .. }),
            "{err}"
        );
        assert!(!dest2.exists());
        let leftovers: Vec<_> = fs::read_dir(d.join("0.0.0"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty());

        // Cancel.
        let err = install_verified(&data[..], None, &sha(&data), &dest2, "u", &mut |p| {
            p.received < 100
        })
        .unwrap_err();
        assert!(matches!(err, ProvisionError::Cancelled));
        assert!(!dest2.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn locate_and_consent() {
        let d = tmp("locate");
        let opts = ProvisionOptions {
            cache_root: Some(d.clone()),
            ..ProvisionOptions::default()
        };
        if opts.platform.is_none() {
            return; // host Expert doesn't ship for
        }
        assert_eq!(locate(&opts).unwrap(), None);
        // No consent: no network, a clear error naming the URL.
        let err = provision(&opts, &mut |_| true).unwrap_err();
        let ProvisionError::ConsentRequired { url, .. } = &err else {
            panic!("{err}")
        };
        assert!(url.starts_with("https://github.com/expert-lsp/expert/releases/download/"));
        assert!(err.to_string().contains("your own Expert binary"));

        // A cached file is found without hashing or network.
        let cached = opts.cached_path().unwrap();
        assert!(cached.starts_with(d.join(ide_mix::EXPERT.version)));
        fs::create_dir_all(cached.parent().unwrap()).unwrap();
        fs::write(&cached, b"stub").unwrap();
        let b = locate(&opts).unwrap().unwrap();
        assert_eq!(b.source, BinarySource::Cached);
        assert_eq!(b.version, Some(ide_mix::EXPERT.version));

        // The user binary wins; a missing one is an error, not a fallback.
        let user = d.join("my-expert");
        let o2 = ProvisionOptions {
            user_binary: Some(user.clone()),
            ..opts.clone()
        };
        assert!(matches!(
            locate(&o2),
            Err(ProvisionError::UserBinaryMissing(_))
        ));
        fs::write(&user, b"x").unwrap();
        let b = locate(&o2).unwrap().unwrap();
        assert_eq!((b.source, b.path), (BinarySource::User, user));
        let _ = fs::remove_dir_all(&d);
    }

    /// EXP-08: an Expert bump leaves the old version's download (about 50 MB a version)
    /// behind forever. Old version folders go, the pin's stays, abandoned downloads go,
    /// and anything Iridis did not put there is left alone.
    #[test]
    fn old_versions_are_cleaned_and_the_pin_kept() {
        let d = tmp("clean");
        let opts = ProvisionOptions {
            cache_root: Some(d.clone()),
            ..ProvisionOptions::default()
        };
        let pin = ide_mix::EXPERT.version;
        let write = |rel: &str, n: usize| {
            let p = d.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, vec![1u8; n]).unwrap();
            p
        };
        let current = write(&format!("{pin}/expert_linux_amd64"), 10);
        let fresh_part = write(&format!("{pin}/.expert_linux_amd64.77.part"), 3);
        let stale_part = write(&format!("{pin}/.expert_linux_amd64.66.part"), 4);
        fs::File::options()
            .write(true)
            .open(&stale_part)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
            .unwrap();
        write("0.2.4/expert_linux_amd64", 100);
        write("0.2.5/expert_darwin_arm64", 200);
        write("0.2.5/.expert_darwin_arm64.12.part", 5);
        write("0.1.0/expert_linux_amd64", 1);
        write("0.1.0/notes.txt", 1);
        write("iridis-inetrc", 1);
        write("not-a-version/expert", 1);

        let r = clean_old_versions(&opts);
        assert!(current.exists() && fresh_part.exists());
        assert!(!stale_part.exists());
        assert!(!d.join("0.2.4").exists() && !d.join("0.2.5").exists());
        assert!(
            d.join("0.1.0/notes.txt").exists(),
            "a folder with other files stays"
        );
        assert_eq!(r.kept, [d.join("0.1.0")]);
        assert!(d.join("iridis-inetrc").exists() && d.join("not-a-version/expert").exists());
        assert_eq!(r.bytes, 4 + 100 + 200 + 5);
        assert_eq!(r.removed.len(), 3);
        // Nothing left to do: a second call removes nothing.
        assert!(clean_old_versions(&opts).removed.is_empty());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unsupported_platform() {
        let opts = ProvisionOptions {
            platform: Some("windows-aarch64"),
            ..ProvisionOptions::default()
        };
        assert!(matches!(
            opts.url(),
            Err(ProvisionError::UnsupportedPlatform(_))
        ));
    }

    /// Downloads the real pinned asset for this platform (network). Run with
    /// `IRIDIS_EXPERT_DOWNLOAD_TEST=1 cargo test -p ide-lsp -- --ignored download`.
    #[test]
    #[ignore = "network: set IRIDIS_EXPERT_DOWNLOAD_TEST=1"]
    fn download_pinned_release() {
        if std::env::var_os("IRIDIS_EXPERT_DOWNLOAD_TEST").is_none() {
            return;
        }
        let d = tmp("download");
        let opts = ProvisionOptions {
            cache_root: Some(d.clone()),
            ..ProvisionOptions::with_consent()
        };
        let mut last = None;
        let b = provision(&opts, &mut |p| {
            last = Some(p);
            true
        })
        .unwrap();
        assert_eq!(b.source, BinarySource::Downloaded);
        let asset = opts.asset().unwrap();
        assert!(verify_file(&b.path, asset.sha256).unwrap());
        let last = last.unwrap();
        assert_eq!(Some(last.received), last.total);
        // Second call: cached, no network.
        let again = provision(
            &ProvisionOptions {
                consent: DownloadConsent::NotGiven,
                ..opts
            },
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(again.source, BinarySource::Cached);
        let _ = fs::remove_dir_all(&d);
    }
}
