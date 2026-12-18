#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/fixture.rs"]
mod fixture;

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};

fn text() -> String {
    fixture::large_file(50_000)
}

fn ropey_doc() -> (ropey::Rope, usize) {
    let t = text();
    let at = t.len() / 2;
    let at = t[..at].rfind('\n').unwrap() + 5;
    let mut r = ropey::Rope::from_str(&t);
    // Warm up: SIMD feature detection and the code paths, away from the measured leaf.
    r.insert(10, "y");
    r.remove(10..11);
    let _ = r.byte_to_line_idx(100, ropey::LineType::LF);
    let _ = r.line_to_byte_idx(3, ropey::LineType::LF);
    // The previous keystroke: splits the (full, freshly built) leaf once, as typing does.
    r.insert(at, "y");
    (r, at + 1)
}

fn crop_doc() -> (crop::Rope, usize) {
    let t = text();
    let at = t.len() / 2;
    let at = t[..at].rfind('\n').unwrap() + 5;
    let mut r = crop::Rope::from(t.as_str());
    r.insert(10, "y");
    r.delete(10..11);
    let _ = r.line_of_byte(100);
    let _ = r.byte_of_line(3);
    r.insert(at, "y");
    (r, at + 1)
}

fn ropey_paste() -> (ropey::Rope, usize, String) {
    let (r, at) = ropey_doc();
    (r, at, fixture::paste(1 << 20))
}

fn crop_paste() -> (crop::Rope, usize, String) {
    let (r, at) = crop_doc();
    (r, at, fixture::paste(1 << 20))
}

#[library_benchmark]
#[bench::mid_50k(setup = ropey_doc)]
fn ropey_insert_char((mut r, at): (ropey::Rope, usize)) -> ropey::Rope {
    r.insert(black_box(at), "x");
    r
}

#[library_benchmark]
#[bench::mid_50k(setup = crop_doc)]
fn crop_insert_char((mut r, at): (crop::Rope, usize)) -> crop::Rope {
    r.insert(black_box(at), "x");
    r
}

#[library_benchmark]
#[bench::mid_50k(setup = ropey_doc)]
fn ropey_delete_char((mut r, at): (ropey::Rope, usize)) -> ropey::Rope {
    r.remove(black_box(at)..at + 1);
    r
}

#[library_benchmark]
#[bench::mid_50k(setup = crop_doc)]
fn crop_delete_char((mut r, at): (crop::Rope, usize)) -> crop::Rope {
    r.delete(black_box(at)..at + 1);
    r
}

#[library_benchmark]
#[bench::mid_50k(setup = ropey_doc)]
fn ropey_byte_to_line((r, at): (ropey::Rope, usize)) -> (ropey::Rope, usize) {
    let l = r.byte_to_line_idx(black_box(at), ropey::LineType::LF);
    let b = r.line_to_byte_idx(black_box(l), ropey::LineType::LF);
    (r, b)
}

#[library_benchmark]
#[bench::mid_50k(setup = crop_doc)]
fn crop_byte_to_line((r, at): (crop::Rope, usize)) -> (crop::Rope, usize) {
    let l = r.line_of_byte(black_box(at));
    let b = r.byte_of_line(black_box(l));
    (r, b)
}

#[library_benchmark]
#[bench::mid_50k(setup = ropey_paste)]
fn ropey_paste_1mb((mut r, at, p): (ropey::Rope, usize, String)) -> (ropey::Rope, String) {
    r.insert(black_box(at), &p);
    (r, p)
}

#[library_benchmark]
#[bench::mid_50k(setup = crop_paste)]
fn crop_paste_1mb((mut r, at, p): (crop::Rope, usize, String)) -> (crop::Rope, String) {
    r.insert(black_box(at), &p);
    (r, p)
}

#[library_benchmark]
#[bench::mid_50k(setup = ropey_doc)]
fn ropey_clone_then_insert((mut r, at): (ropey::Rope, usize)) -> (ropey::Rope, ropey::Rope) {
    let snap = r.clone();
    r.insert(black_box(at), "x");
    (r, snap)
}

#[library_benchmark]
#[bench::mid_50k(setup = crop_doc)]
fn crop_clone_then_insert((mut r, at): (crop::Rope, usize)) -> (crop::Rope, crop::Rope) {
    let snap = r.clone();
    r.insert(black_box(at), "x");
    (r, snap)
}

library_benchmark_group!(
    name = compare,
    benchmarks = [
        ropey_insert_char,
        crop_insert_char,
        ropey_delete_char,
        crop_delete_char,
        ropey_byte_to_line,
        crop_byte_to_line,
        ropey_paste_1mb,
        crop_paste_1mb,
        ropey_clone_then_insert,
        crop_clone_then_insert
    ]
);

fn text_only() -> String {
    let t = text();
    let mut warm = ropey::Rope::from_str(&t[..4096]);
    warm.insert(10, "x");
    let mut warm2 = crop::Rope::from(&t[..4096]);
    warm2.insert(10, "x");
    t
}

#[library_benchmark]
#[bench::build_50k(setup = text_only)]
fn ropey_build(t: String) -> (ropey::Rope, String) {
    (ropey::Rope::from_str(black_box(&t)), t)
}

#[library_benchmark]
#[bench::build_50k(setup = text_only)]
fn crop_build(t: String) -> (crop::Rope, String) {
    (crop::Rope::from(black_box(t.as_str())), t)
}

library_benchmark_group!(name = build, benchmarks = [ropey_build, crop_build]);
main!(library_benchmark_groups = compare, build);
