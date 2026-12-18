//! Payload-encoding benchmark for ADR 0100: ETF decoded in Rust vs JSON.
//!
//! Needs `erl` and `erlc` (OTP 27+) on `PATH`:
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! cargo run --release -p ide-runtime --example payload_bench
//! ```
//!
//! The Erlang side (`helper/bench/iridis_helper_bench.erl`) bounds a representative state
//! snapshot and builds a 2,000-row PROCESSES response, encodes both as ETF and as
//! type-tagged JSON, prints helper-side times and sizes, and writes the payloads. This side
//! decodes them: ETF into a `TermTree` (and typed `ProcessList`), JSON into
//! `serde_json::Value` (a lower bound for JSON: mapping a `Value` to typed rows or a term
//! tree would come on top).

#![allow(clippy::disallowed_macros, missing_docs)] // HOT-OK: benchmark tool, not a hot path

use std::hint::black_box;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use ide_runtime::helper::{ProcessList, TermTree};

fn time<T>(n: u32, mut f: impl FnMut() -> T) -> f64 {
    black_box(f());
    let t = Instant::now();
    for _ in 0..n {
        black_box(f());
    }
    t.elapsed().as_secs_f64() * 1e6 / n as f64
}

fn main() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::env::temp_dir().join(format!("iridis-payload-bench-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let st = Command::new("erlc")
        .arg("-o")
        .arg(&out)
        .arg(repo.join("helper/bench/iridis_helper_bench.erl"))
        .status()
        .expect("erlc on PATH");
    assert!(st.success());
    let o = Command::new("erl")
        .args(["-noshell", "-pa"])
        .arg(repo.join("helper/ebin"))
        .arg("-pa")
        .arg(&out)
        .args(["-s", "iridis_helper_bench", "main"])
        .arg(&out)
        .output()
        .expect("erl on PATH");
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    println!("helper side (OTP {}):\n{text}", otp_release());
    for name in ["state", "procs"] {
        let etf = std::fs::read(out.join(format!("{name}.etf"))).unwrap();
        let json = std::fs::read(out.join(format!("{name}.json"))).unwrap();
        let n = 200;
        let etf_tree = time(n, || TermTree::decode(&etf).unwrap());
        let json_value = time(n, || {
            serde_json::from_slice::<serde_json::Value>(&json).unwrap()
        });
        let nodes = TermTree::decode(&etf).unwrap().node_count();
        print!(
            "{name}: host decode ETF->TermTree {etf_tree:.1} us ({nodes} nodes), \
             JSON->serde_json::Value {json_value:.1} us"
        );
        if name == "procs" {
            let typed = time(n, || ProcessList::decode(&etf).unwrap());
            let rows = ProcessList::decode(&etf).unwrap().rows.len();
            print!(", ETF->ProcessList {typed:.1} us ({rows} rows)");
        }
        println!();
    }
    let _ = std::fs::remove_dir_all(&out);
}

fn otp_release() -> String {
    Command::new("erl")
        .args([
            "-noshell",
            "-eval",
            "io:put_chars(erlang:system_info(otp_release)), halt().",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}
