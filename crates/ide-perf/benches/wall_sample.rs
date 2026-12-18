//! Wall-clock benchmark (criterion; run with `cargo xtask bench wall`, authoritative only on
//! the reserved-core runner, perf/machines.md). The same self-test sample as the
//! instruction-count bench, so `--selftest` can prove the wall-clock gate fails too.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};

fn sample_checksum(data: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in data {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    #[cfg(feature = "selftest-slow")]
    for &b in data {
        h = black_box((h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    }
    h
}

fn bench(c: &mut Criterion) {
    let data: Vec<u8> = (0..16 * 1024u32).map(|i| (i * 31 % 251) as u8).collect();
    c.bench_function("selftest/sample_kib16", |b| {
        b.iter(|| sample_checksum(black_box(&data)))
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
