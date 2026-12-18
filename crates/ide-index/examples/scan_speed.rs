//! Scratch: single-thread scanner throughput on preloaded files.
#![allow(clippy::disallowed_macros)]
use ide_index::{Scanner, list_sources};
use std::time::Instant;
fn main() {
    let root = std::env::args().nth(1).unwrap();
    let files = list_sources(std::path::Path::new(&root), true).unwrap();
    let texts: Vec<Vec<u8>> = files
        .iter()
        .map(|(p, _)| std::fs::read(p).unwrap())
        .collect();
    let bytes: usize = texts.iter().map(|t| t.len()).sum();
    let mut bw = f64::MAX;
    for _ in 0..20 {
        let t = Instant::now();
        let f = list_sources(std::path::Path::new(&root), true).unwrap();
        std::hint::black_box(f);
        bw = bw.min(t.elapsed().as_secs_f64());
    }
    let mut bwr = f64::MAX;
    for _ in 0..20 {
        let t = Instant::now();
        let mut stack = vec![std::path::PathBuf::from(&root)];
        let mut n = 0;
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let ft = e.file_type().unwrap();
                if ft.is_dir() {
                    stack.push(e.path())
                } else {
                    n += 1
                }
            }
        }
        std::hint::black_box(n);
        bwr = bwr.min(t.elapsed().as_secs_f64());
    }
    println!(
        "walk (list_sources) {:.3} ms; raw read_dir walk {:.3} ms",
        bw * 1e3,
        bwr * 1e3
    );
    let mut sc = Scanner::new();
    let mut best = f64::MAX;
    let mut n = 0;
    for _ in 0..20 {
        let t = Instant::now();
        for x in &texts {
            n += sc.scan(x).functions.len();
        }
        best = best.min(t.elapsed().as_secs_f64());
    }
    let mut bl = f64::MAX;
    let mut nt = 0;
    for _ in 0..20 {
        let t = Instant::now();
        nt = 0;
        for x in &texts {
            nt += sc.bench_lex(x);
        }
        bl = bl.min(t.elapsed().as_secs_f64());
    }
    let mut bm = f64::MAX;
    let mut nl = 0;
    for _ in 0..20 {
        let t = Instant::now();
        nl = 0;
        for x in &texts {
            nl += memchr::memchr_iter(b'\n', x).count();
        }
        bm = bm.min(t.elapsed().as_secs_f64());
    }
    println!(
        "lex only {:.2} ms ({nt} tokens, {:.1} B/token); newline count {:.2} ms ({nl} lines)",
        bl * 1e3,
        bytes as f64 / nt as f64,
        bm * 1e3
    );
    println!(
        "{} files {} bytes: best {:.2} ms, {:.0} MB/s ({n})",
        texts.len(),
        bytes,
        best * 1e3,
        bytes as f64 / best / 1e6
    );
}
#[allow(dead_code)]
fn unused() {}
