//! Instruction counts for the document store on the 50k-line fixture (budgets `edit.input`
//! core share and `edit.open` core share; speed-of-light analysis in docs/perf/b-01-doc.md).
//! Run with `cargo xtask bench instr --package ide-doc`. Setup (building the document,
//! warming the leaf at the cursor) is not counted; every benchmark returns what it built so
//! dropping it is not counted either.

// gungraun's macros generate undocumented public items and call `format!`.
#![allow(missing_docs)]
#![allow(clippy::disallowed_macros)] // HOT-OK: benchmark harness only

#[path = "../tests/common/fixture.rs"]
mod fixture;

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use ide_doc::{DocStore, LoadedFile, Pos, Rope, ViewEdit};

fn fixture() -> String {
    fixture::large_file(50_000)
}

fn cursor_in(text: &str) -> usize {
    text[..text.len() / 2].rfind('\n').unwrap() + 5
}

/// A headless document with the previous keystroke already typed at the cursor (the leaf
/// split and buffer growth of the first keystroke are behind us: the steady state).
fn headless() -> (DocStore, ide_doc::DocId, usize) {
    let text = fixture();
    let at = cursor_in(&text);
    let mut s = DocStore::new();
    let id = s.create(&text);
    let d = s.get_mut(id).unwrap();
    d.insert(at, "w").unwrap();
    d.insert(at + 1, "w").unwrap();
    let _ = d.pos(10);
    let _ = d.byte_of(Pos { line: 3, col: 1 });
    (s, id, at + 2)
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn insert_char((mut s, id, at): (DocStore, ide_doc::DocId, usize)) -> DocStore {
    s.get_mut(id).unwrap().insert(black_box(at), "x").unwrap();
    s
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn delete_char((mut s, id, at): (DocStore, ide_doc::DocId, usize)) -> DocStore {
    s.get_mut(id)
        .unwrap()
        .delete(black_box(at - 1)..at)
        .unwrap();
    s
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn undo_typing_group((mut s, id, _): (DocStore, ide_doc::DocId, usize)) -> DocStore {
    s.get_mut(id).unwrap().undo().unwrap();
    s
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn pos_round_trip((s, id, at): (DocStore, ide_doc::DocId, usize)) -> (DocStore, Option<usize>) {
    let d = s.get(id).unwrap();
    let p = d.pos(black_box(at));
    let b = d.byte_of(black_box(p));
    (s, b)
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn pos_utf16_round_trip(
    (s, id, at): (DocStore, ide_doc::DocId, usize),
) -> (DocStore, Option<usize>) {
    let d = s.get(id).unwrap();
    let p = d.pos_utf16(black_box(at));
    let b = d.byte_of_utf16(black_box(p));
    (s, b)
}

#[library_benchmark]
#[bench::mid_50k(setup = headless)]
fn snapshot((s, id, _): (DocStore, ide_doc::DocId, usize)) -> (DocStore, ide_doc::Snapshot) {
    let snap = s.get(id).unwrap().snapshot();
    (s, snap)
}

/// The view (GUI) path: the editor already applied the keystroke to its rope; the store
/// records it and adopts that rope.
fn viewed() -> (DocStore, ide_doc::DocId, usize, Rope) {
    let text = fixture();
    let mut pos = cursor_in(&text);
    let mut view = Rope::from_str(&text);
    let mut s = DocStore::new();
    let id = s
        .open_viewed(LoadedFile::untitled(text.as_str()), &view)
        .unwrap()
        .id;
    for _ in 0..2 {
        view.insert(pos, "w");
        let after = view.clone();
        s.get_mut(id)
            .unwrap()
            .sync_from_view([ViewEdit {
                start: pos,
                old_end: pos,
                new_end: pos + 1,
                after: &after,
            }])
            .unwrap();
        pos += 1;
    }
    view.insert(pos, "x");
    (s, id, pos, view)
}

#[library_benchmark]
#[bench::mid_50k(setup = viewed)]
fn sync_view_char((mut s, id, at, after): (DocStore, ide_doc::DocId, usize, Rope)) -> DocStore {
    s.get_mut(id)
        .unwrap()
        .sync_from_view([ViewEdit {
            start: black_box(at),
            old_end: at,
            new_end: at + 1,
            after: &after,
        }])
        .unwrap();
    s
}

fn paste_input() -> (DocStore, ide_doc::DocId, usize, String) {
    let (s, id, at) = headless();
    let p = fixture::paste(1 << 20);
    (s, id, at, p)
}

#[library_benchmark]
#[bench::mib_into_50k(setup = paste_input)]
fn paste_1mib((mut s, id, at, p): (DocStore, ide_doc::DocId, usize, String)) -> (DocStore, String) {
    s.get_mut(id).unwrap().insert(black_box(at), &p).unwrap();
    (s, p)
}

/// The file's bytes, as read (the read syscall itself is in the wall-clock benchmark).
fn file_bytes() -> (Vec<u8>, Rope) {
    let text = fixture();
    // Warm the code paths on a small input.
    let mut s = DocStore::new();
    s.open_file(LoadedFile::decode(None, b"x\r\ny\n".to_vec(), None));
    let view = Rope::from_str(&text);
    (text.into_bytes(), view)
}

// `edit.open` core share, headless: hash (disk stamp), decode (BOM, UTF-8, line endings),
// build the rope.
#[library_benchmark]
#[bench::file_50k(setup = file_bytes)]
fn open_headless((bytes, view): (Vec<u8>, Rope)) -> (DocStore, u64, Rope) {
    let h = ide_doc::content_hash(black_box(&bytes));
    let mut s = DocStore::new();
    s.open_file(LoadedFile::decode(None, bytes, None));
    (s, h, view)
}

// `edit.open` core share, view path: hash, decode, compare with the editor's rope (which
// gpui-kit built) instead of building one.
#[library_benchmark]
#[bench::file_50k(setup = file_bytes)]
fn open_viewed((bytes, view): (Vec<u8>, Rope)) -> (DocStore, u64, Rope, String) {
    let h = ide_doc::content_hash(black_box(&bytes));
    let mut s = DocStore::new();
    let opened = s
        .open_viewed(LoadedFile::decode(None, bytes, None), &view)
        .unwrap();
    (s, h, view, opened.text)
}

library_benchmark_group!(
    name = keystroke,
    benchmarks = [insert_char, delete_char, sync_view_char, undo_typing_group]
);
library_benchmark_group!(
    name = position,
    benchmarks = [pos_round_trip, pos_utf16_round_trip]
);
library_benchmark_group!(
    name = bulk,
    benchmarks = [snapshot, paste_1mib, open_headless, open_viewed]
);
main!(library_benchmark_groups = keystroke, position, bulk);
