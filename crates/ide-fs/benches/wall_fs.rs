//! Wall clock for budget `fs.walk` (docs/perf/b-03-walk.md; criterion, authoritative only on
//! the reserved-core runner, perf/machines.md): the walk against its floor on the
//! Phoenix (≈10k entries) and large umbrella (≈100k entries) fixtures, ripgrep's `ignore`
//! walker as a comparator, an incremental refresh of one directory, and the session read
//! that happens before the first frame.

#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/fixture.rs"]
mod fixture;
mod floor;

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use ide_fs::session::{Session, SessionDoc, SessionStore};
use ide_fs::{DirtyDir, Refresh, WalkOptions, walk};

fn bench(c: &mut Criterion) {
    let dir = fixture::fixture_dir();
    let fixtures = [
        ("phoenix_10k", fixture::phoenix(&dir, 660)),
        ("umbrella_100k", fixture::umbrella(&dir, 10, 660)),
    ];
    let opts = WalkOptions::default();
    for (name, root) in &fixtures {
        let tree = walk(root, &opts).unwrap();
        let mut g = c.benchmark_group(*name);
        g.measurement_time(Duration::from_secs(5));
        g.bench_function("floor", |b| b.iter(|| black_box(floor::floor(&tree))));
        g.bench_function("walk", |b| b.iter(|| walk(black_box(root), &opts).unwrap()));
        g.bench_function("ignore_crate_1_thread", |b| {
            b.iter(|| {
                ignore::WalkBuilder::new(root)
                    .hidden(false)
                    .require_git(false)
                    .threads(1)
                    .build()
                    .filter(|e| e.is_ok())
                    .count()
            })
        });
        // One file created in a controllers directory: refresh that directory.
        let ctl = tree
            .find(&root.join("lib/app_web/controllers"))
            .or_else(|| tree.find(&root.join("apps/app_00/lib/app_00_web/controllers")))
            .unwrap();
        let dirty = [DirtyDir {
            dir: tree.entries()[ctl as usize].id,
            mode: Refresh::Shallow,
        }];
        g.bench_function("refresh_one_dir", |b| {
            b.iter(|| tree.refresh(black_box(&dirty)).unwrap())
        });
        g.finish();
    }

    let sdir = dir.join("sessions-bench");
    let store = SessionStore::new(&sdir);
    let root = dir.join("phoenix-660");
    let mut s = Session::new(&root);
    for i in 0..50 {
        s.documents.push(SessionDoc {
            path: root.join(format!("lib/app/ctx_{:02}/res_{i:04}.ex", i % 40)),
            view: "{\"cursor\":[120,4],\"scroll\":2400.5,\"selections\":[[1,2,3,4]]}".into(),
            stamp: None,
        });
    }
    s.active = Some(7);
    s.layout = "x".repeat(2000);
    store.save(&s).unwrap();
    c.bench_function("session_load_50_docs", |b| {
        b.iter(|| store.load(black_box(&root)).unwrap())
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
