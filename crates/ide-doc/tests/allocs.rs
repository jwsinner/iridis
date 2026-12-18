//! Allocation discipline (tickets §3.4, B-01 acceptance): steady-state keystrokes on the
//! 50k-line fixture allocate nothing, on both the headless and the view (GUI) path; so do
//! consumers catching up and taking snapshots.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

#[path = "common/fixture.rs"]
mod fixture;

use ide_doc::{Changes, Cursor, DocStore, LoadedFile, Rope, ViewEdit};
use ide_perf::assert_allocs;

#[global_allocator]
static ALLOC: ide_perf::alloc::CountingAlloc = ide_perf::alloc::CountingAlloc::system();

fn fixture() -> String {
    fixture::large_file(50_000)
}

fn middle(text: &str) -> usize {
    text[..text.len() / 2].rfind('\n').unwrap() + 5
}

#[test]
fn headless_keystrokes_allocate_nothing() {
    let text = fixture();
    let at = middle(&text);
    let mut s = DocStore::new();
    let id = s.create(&text);
    let d = s.get_mut(id).unwrap();
    let mut cur = Cursor::new(d);
    // Warm up: the first keystroke splits the (full) leaf and grows nothing else.
    d.insert(at, "w").unwrap();
    d.delete(at..at + 1).unwrap();
    d.insert(at, "w").unwrap();
    let _ = cur.poll(d);

    let mut pos = at + 1;
    for _ in 0..20 {
        assert_allocs!(0, || d.insert(pos, "x").unwrap());
        pos += 1;
    }
    for _ in 0..10 {
        assert_allocs!(0, || d.delete(pos - 1..pos).unwrap());
        pos -= 1;
    }
    // A consumer catching up with the 30 keystrokes.
    let n = assert_allocs!(0, || match cur.poll(d) {
        Changes::Edits(it) => it.map(|e| e.text.len() + e.start).sum::<usize>(),
        _ => 0,
    });
    assert!(n > 0);
    // Position conversion.
    assert_allocs!(0, || {
        let p = d.pos(pos);
        let b = d.byte_of(p);
        let u = d.pos_utf16(pos);
        (p, b, u)
    });
    // Snapshot for a background writer: O(1), no allocation.
    let snap = assert_allocs!(0, || d.snapshot());
    drop(snap);
    // Undo of the typing group and redo: no allocation either.
    assert_allocs!(0, || d.undo().unwrap());
    assert_allocs!(0, || d.redo().unwrap());
}

#[test]
fn view_sync_keystrokes_allocate_nothing() {
    let text = fixture();
    let at = middle(&text);
    let mut view = Rope::from_str(&text);
    let mut s = DocStore::new();
    let opened = s
        .open_viewed(LoadedFile::untitled(text.as_str()), &view)
        .unwrap();
    let d = s.get_mut(opened.id).unwrap();
    let mut pos = at;
    // Warm up (the view's first edit splits its leaf; the log grows once).
    for _ in 0..2 {
        view.insert(pos, "w");
        let after = view.clone();
        d.sync_from_view([ViewEdit {
            start: pos,
            old_end: pos,
            new_end: pos + 1,
            after: &after,
        }])
        .unwrap();
        pos += 1;
    }
    for _ in 0..20 {
        // The editor's own work, outside the measurement.
        view.insert(pos, "x");
        let after = view.clone();
        assert_allocs!(0, || d
            .sync_from_view([ViewEdit {
                start: pos,
                old_end: pos,
                new_end: pos + 1,
                after: &after,
            }])
            .unwrap());
        pos += 1;
    }
    assert_eq!(*d.rope(), view);
}

#[test]
fn recovery_tick_allocates_nothing_on_the_input_thread() {
    let dir = std::env::temp_dir().join(format!("ide-doc-alloc-{}", std::process::id()));
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.create(&fixture());
    s.tick();
    // Queues a snapshot job (rope clone into a preallocated channel slot).
    assert_allocs!(0, || s.tick());
    assert!(s.flush_recovery(std::time::Duration::from_secs(10)));
    assert_eq!(ide_doc::recovery::scan(&dir).unwrap().len(), 1);
    // Typing after the writer released the snapshot: no path copy, no allocation.
    let d = s.get_mut(id).unwrap();
    d.insert(10, "w").unwrap();
    assert_allocs!(0, || d.insert(11, "x").unwrap());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
