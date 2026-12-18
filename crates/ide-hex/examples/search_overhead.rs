//! `hex.search` IDE overhead (ADR 0235): the time a search adds above the network, on the
//! recorded 30-package "http client" page (or any page given as an argument).
//!
//! Usage: `cargo run --release -p ide-hex --example search_overhead [-- page.json]`
//!
//! Three paths, 300 runs each: a network answer (parse, rank, cache write to disk), a
//! fresh in-memory cache hit, and a disk cache hit in a new client (cold memory).

// HOT-OK: measurement tool output.
#![allow(clippy::disallowed_macros)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use ide_hex::api::{Cache, HexClient, HttpResponse, RecordedTransport, Sort};

const RUNS: usize = 300;

fn pct(mut v: Vec<Duration>, p: f64) -> Duration {
    v.sort();
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn report(name: &str, v: Vec<Duration>) {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!(
        "{name:<28} p50 {:>7.3} ms   p95 {:>7.3} ms   max {:>7.3} ms",
        ms(pct(v.clone(), 0.5)),
        ms(pct(v.clone(), 0.95)),
        ms(pct(v, 1.0))
    );
}

fn main() {
    let page: PathBuf = std::env::args().nth(1).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/hex/search-http-client.json"),
        PathBuf::from,
    );
    let body = std::fs::read(&page).expect("read page");
    let probe = HexClient::with(Box::new(RecordedTransport::new()), Cache::new(None));
    let url = probe.search_url("http client", 1, Sort::RecentDownloads);
    let transport = || {
        let mut t = RecordedTransport::new();
        t.insert(
            url.clone(),
            HttpResponse {
                status: 200,
                body: body.clone(),
                etag: Some("x".into()),
                ..HttpResponse::default()
            },
        );
        t
    };
    let dir = std::env::temp_dir().join(format!("ide-hex-overhead-{}", std::process::id()));
    let mut network = Vec::new();
    let mut mem = Vec::new();
    let mut disk = Vec::new();
    let mut n = 0;
    for i in 0..RUNS {
        let d = dir.join(i.to_string());
        let c = HexClient::with(Box::new(transport()), Cache::new(Some(d.clone())));
        let r = c.search("http client", 1, Sort::RecentDownloads).unwrap();
        n = r.value.packages.len();
        network.push(r.provenance.timing.ide);
        let r = c.search("http client", 1, Sort::RecentDownloads).unwrap();
        mem.push(r.provenance.timing.ide);
        let c2 = HexClient::with(Box::new(transport()), Cache::new(Some(d)));
        let r = c2.search("http client", 1, Sort::RecentDownloads).unwrap();
        disk.push(r.provenance.timing.ide);
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "page: {} ({} bytes, {n} packages)",
        page.display(),
        body.len()
    );
    report("network answer (ide part)", network);
    report("memory cache hit", mem);
    report("disk cache hit", disk);

    // The planner on the largest package fixture, for reference (ADR 0232).
    let mix = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/packages/declared/mix.exs"),
    )
    .expect("fixture");
    let req = ide_hex::AddRequest::new("mint", "~> 1.7");
    let mut plan = Vec::new();
    for _ in 0..RUNS {
        let t = std::time::Instant::now();
        let _ = ide_hex::plan_add(&mix, &req).unwrap();
        plan.push(t.elapsed());
    }
    report("plan_add (declared fixture)", plan);
}
