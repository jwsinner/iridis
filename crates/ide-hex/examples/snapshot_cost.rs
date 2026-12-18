//! Cost of the C-13 snapshot (`DepTransaction::begin`: read `mix.exs` and `mix.lock`, list
//! `deps/` and `_build/*/lib/`) and of C-08's `warm::deps_check` (is `deps.get` needed?) on
//! a real project, for docs/perf/c-08-c-13.md.
//!
//! ```sh
//! cargo run --release -p ide-hex --example snapshot_cost -- <mix project> [iterations]
//! ```

use std::path::PathBuf;
use std::time::Instant;

use ide_hex::fetch::DepTransaction;
use ide_mix::project::files;

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("project dir"));
    let n: usize = args.next().map_or(200, |a| a.parse().unwrap());
    let model = files::detect(&root);
    let mix_exs = root.join("mix.exs");
    let mut us: Vec<f64> = Vec::with_capacity(n);
    for _ in 0..n {
        let t = Instant::now();
        let tx = DepTransaction::begin(&model, &mix_exs).unwrap();
        us.push(t.elapsed().as_secs_f64() * 1e6);
        std::hint::black_box(tx);
    }
    us.sort_by(f64::total_cmp);
    let mut dc: Vec<f64> = Vec::with_capacity(n);
    let mut answer = None;
    for _ in 0..n {
        let t = Instant::now();
        answer = ide_mix::warm::deps_check(&model);
        dc.push(t.elapsed().as_secs_f64() * 1e6);
    }
    dc.sort_by(f64::total_cmp);
    println!(
        "deps_check: {answer:?}: p50 {:.0} µs, p95 {:.0} µs over {n}",
        dc[n / 2],
        dc[n * 95 / 100]
    );
    let lock = std::fs::metadata(root.join("mix.lock")).map_or(0, |m| m.len());
    let deps = std::fs::read_dir(root.join("deps")).map_or(0, |d| d.count());
    println!(
        "snapshot of {} (mix.lock {lock} B, {deps} deps): p50 {:.0} µs, p95 {:.0} µs, max {:.0} µs over {n}",
        root.display(),
        us[n / 2],
        us[n * 95 / 100],
        us[n - 1]
    );
}
