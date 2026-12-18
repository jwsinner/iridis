//! Wall clock on the 50k-line fixture (criterion; `cargo bench -p ide-doc --bench wall_doc`,
//! authoritative only on the reserved-core runner, perf/machines.md): `edit.open` core share
//! (read from the page cache, decode, stamp, build or adopt the rope), save, recovery
//! snapshot, and a floor group (raw read, raw write + fsync) measured in the same run.

#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/fixture.rs"]
mod fixture;

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use ide_doc::{DocStore, LoadedFile, Rope};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bench(c: &mut Criterion) {
    let text = fixture::large_file(50_000);
    let dir = Dir(std::env::temp_dir().join(format!("ide-doc-wall-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let file = dir.0.join("large.ex");
    std::fs::write(&file, &text).unwrap();
    let view = Rope::from_str(&text);

    let mut g = c.benchmark_group("doc_50k");
    g.bench_function("open_headless", |b| {
        b.iter(|| {
            let mut s = DocStore::new();
            let f = LoadedFile::read(black_box(&file)).unwrap();
            black_box(s.open_file(f));
            s
        })
    });
    g.bench_function("open_viewed", |b| {
        b.iter(|| {
            let mut s = DocStore::new();
            let f = LoadedFile::read(black_box(&file)).unwrap();
            let o = s.open_viewed(f, &view).unwrap();
            (s, o.text)
        })
    });
    g.bench_function("rope_build_editor_side", |b| {
        b.iter(|| Rope::from_str(black_box(&text)))
    });

    let save_path = dir.0.join("save.ex");
    std::fs::write(&save_path, &text).unwrap();
    let mut s = DocStore::new();
    let id = s.open(&save_path).unwrap();
    g.bench_function("save_fsync", |b| {
        b.iter(|| {
            let d = s.get_mut(id).unwrap();
            d.insert(0, "x").unwrap();
            d.save().unwrap()
        })
    });

    let mut s = DocStore::with_recovery(dir.0.join("recovery")).unwrap();
    let id = s.create(&text);
    g.bench_function("recovery_snapshot_fsync", |b| {
        b.iter(|| {
            s.get_mut(id).unwrap().insert(0, "x").unwrap();
            assert!(s.snapshot_all(Duration::from_secs(10)));
        })
    });
    g.finish();

    let mut g = c.benchmark_group("floor_50k");
    g.bench_function("read", |b| {
        b.iter(|| std::fs::read(black_box(&file)).unwrap())
    });
    let raw = dir.0.join("raw.ex");
    g.bench_function("write_fsync", |b| {
        b.iter(|| {
            use std::io::Write;
            let mut f = std::fs::File::create(&raw).unwrap();
            f.write_all(text.as_bytes()).unwrap();
            f.sync_all().unwrap();
        })
    });
    g.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(30).measurement_time(Duration::from_secs(4));
    targets = bench
}
criterion_main!(benches);
