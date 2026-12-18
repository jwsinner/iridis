//! C-11: search, package and release metadata with provenance, cache freshness,
//! revalidation, offline and rate-limit behaviour, on recorded hex.pm responses
//! (`tests/data/hex`). `live_search` runs against hex.pm (`-- --ignored`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ide_hex::api::{
    ApiError, Cache, HexClient, HttpRequest, HttpResponse, Origin, RecordedTransport, Sort,
    Transport, USER_AGENT, UreqTransport,
};
use ide_hex::docs::{hexdocs_url, release_docs_url};

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hex")
}

fn tmp(tag: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("hex-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// A clock tests move by hand (UNIX seconds).
static NOW: AtomicU64 = AtomicU64::new(1_797_580_000);
fn clock() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(NOW.load(Ordering::SeqCst))
}
/// A second clock for the rate-limit test (tests run in parallel).
static NOW_RL: AtomicU64 = AtomicU64::new(1_797_580_000);
fn clock_rl() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(NOW_RL.load(Ordering::SeqCst))
}

/// Shares a recorded transport with the test.
struct Shared(Arc<RecordedTransport>);
impl Transport for Shared {
    fn get(&self, req: &HttpRequest) -> Result<HttpResponse, String> {
        self.0.get(req)
    }
}

#[test]
fn search_ranks_exact_names_first_and_keeps_provenance() {
    let t = Arc::new(RecordedTransport::from_dir(&data()).unwrap());
    let c = HexClient::with(Box::new(Shared(t.clone())), Cache::new(None));
    let r = c.search("jason", 1, Sort::RecentDownloads).unwrap();
    assert_eq!(r.value.packages[0].name, "jason");
    assert!(
        r.value
            .packages
            .iter()
            .take(3)
            .all(|p| p.name.contains("jason")),
        "{:?}",
        r.value.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
    assert_eq!(r.provenance.origin, Origin::Network);
    assert!(
        r.provenance
            .url
            .starts_with("https://hex.pm/api/packages?search=jason")
    );
    let r = c.search("http client", 1, Sort::RecentDownloads).unwrap();
    assert_eq!(r.value.packages.len(), 30);
    assert!(r.value.may_have_more);
    let mint = &r.value.packages[0];
    assert_eq!(mint.name, "mint");
    assert_eq!(mint.meta.licenses, ["Apache-2.0"]);
    assert!(
        mint.meta
            .description
            .as_deref()
            .unwrap()
            .contains("HTTP client")
    );
    assert!(mint.downloads.recent.is_some());
    assert!(mint.meta.links.contains_key("GitHub"));
}

#[test]
fn package_release_and_docs_urls() {
    let c = HexClient::with(
        Box::new(RecordedTransport::from_dir(&data()).unwrap()),
        Cache::new(None),
    );
    let plug = c.package("plug").unwrap().value;
    assert!(plug.releases.len() > 100);
    let r = &plug.retirements["1.13.0"];
    assert_eq!(r.reason, "invalid");
    let rel = c.release("plug", "1.20.6").unwrap().value;
    // Our construction matches hex.pm's version-specific docs URL.
    assert_eq!(
        rel.docs_html_url.as_deref(),
        Some(hexdocs_url("plug", Some("1.20.6")).as_str())
    );
    assert_eq!(release_docs_url(&plug, "1.20.6"), rel.docs_html_url);
    let ex_doc = c.release("ex_doc", "0.40.5").unwrap().value;
    assert_eq!(
        ex_doc.docs_html_url.as_deref(),
        Some("https://ex-doc.hexdocs.pm/0.40.5/")
    );
    assert_eq!(
        hexdocs_url("ex_doc", Some("0.40.5")),
        "https://ex-doc.hexdocs.pm/0.40.5/"
    );
    // A missing package is an error, not invented metadata.
    assert!(matches!(
        c.package("iridis_fixture_no_such_package"),
        Err(ApiError::NotFound { .. })
    ));
}

#[test]
fn cache_freshness_revalidation_and_offline() {
    let dir = tmp("cache");
    let t = Arc::new(RecordedTransport::from_dir(&data()).unwrap());
    let c =
        HexClient::with(Box::new(Shared(t.clone())), Cache::new(Some(dir.clone()))).clock(clock);
    let first = c.package("jason").unwrap();
    assert_eq!(first.provenance.origin, Origin::Network);
    assert_eq!(first.provenance.fetched_at, clock());
    // Within freshness: no request.
    NOW.fetch_add(60, Ordering::SeqCst);
    let again = c.package("jason").unwrap();
    assert_eq!(again.provenance.origin, Origin::Cache);
    assert_eq!(again.provenance.fetched_at, first.provenance.fetched_at);
    assert_eq!(t.requests().len(), 1);
    // Past freshness: If-None-Match, 304, fetch time moves.
    NOW.fetch_add(3600, Ordering::SeqCst);
    let reval = c.package("jason").unwrap();
    assert_eq!(reval.provenance.origin, Origin::Revalidated);
    assert_eq!(reval.provenance.fetched_at, clock());
    assert!(t.requests().last().unwrap().if_none_match.is_some());
    assert_eq!(reval.value, first.value);
    // Offline: the stale entry, labelled, with its fetch time.
    NOW.fetch_add(3600, Ordering::SeqCst);
    t.set_offline(true);
    let off = c.package("jason").unwrap();
    assert!(matches!(off.provenance.origin, Origin::Stale { .. }));
    assert!(off.provenance.age(clock()) >= Duration::from_secs(3600));
    // Nothing cached and offline: a network error.
    assert!(matches!(c.package("plug"), Err(ApiError::Network { .. })));
    // A new client on the same directory reads the disk cache.
    let c2 =
        HexClient::with(Box::new(Shared(t.clone())), Cache::new(Some(dir.clone()))).clock(clock);
    assert!(matches!(
        c2.package("jason").unwrap().provenance.origin,
        Origin::Stale { .. }
    ));
    t.set_offline(false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rate_limit_is_respected() {
    struct Limited(AtomicU64);
    impl Transport for Limited {
        fn get(&self, _: &HttpRequest) -> Result<HttpResponse, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(HttpResponse {
                status: 429,
                retry_after: Some(30),
                ..HttpResponse::default()
            })
        }
    }
    let lim = Arc::new(Limited(AtomicU64::new(0)));
    struct S(Arc<Limited>);
    impl Transport for S {
        fn get(&self, r: &HttpRequest) -> Result<HttpResponse, String> {
            self.0.get(r)
        }
    }
    let c = HexClient::with(Box::new(S(lim.clone())), Cache::new(None)).clock(clock_rl);
    assert!(matches!(
        c.package("jason"),
        Err(ApiError::RateLimited { retry_after: 30 })
    ));
    // Blocked: no further request until the window passes.
    assert!(matches!(
        c.package("plug"),
        Err(ApiError::RateLimited { .. })
    ));
    assert_eq!(lim.0.load(Ordering::SeqCst), 1);
    NOW_RL.fetch_add(31, Ordering::SeqCst);
    let _ = c.package("plug");
    assert_eq!(lim.0.load(Ordering::SeqCst), 2);
}

#[test]
fn user_agent_is_generic() {
    assert!(USER_AGENT.starts_with("iridis/"));
    assert!(!USER_AGENT.contains(' '));
}

#[test]
#[ignore = "network: hex.pm live"]
fn live_search() {
    let c = HexClient::with(Box::new(UreqTransport::new()), Cache::new(None));
    let r = c.search("http client", 1, Sort::RecentDownloads).unwrap();
    eprintln!(
        "{} packages, network {:?}, ide {:?}",
        r.value.packages.len(),
        r.provenance.timing.network,
        r.provenance.timing.ide
    );
    assert!(!r.value.packages.is_empty());
    let j = c.package("jason").unwrap();
    assert_eq!(j.value.name, "jason");
}
