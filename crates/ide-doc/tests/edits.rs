//! Edits, versions, transactions, undo groups, change log, view sync, positions.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use ide_doc::{
    Changes, Cursor, DocStore, EditError, HistoryLimits, LoadedFile, LogLimits, Pos, Rope,
    SyncError, Version, ViewEdit,
};

fn doc_with(text: &str) -> (DocStore, ide_doc::DocId) {
    let mut s = DocStore::new();
    let id = s.create(text);
    (s, id)
}

#[test]
fn versions_and_change_log() {
    let (mut s, id) = doc_with("hello world");
    let d = s.get_mut(id).unwrap();
    assert_eq!(d.version(), Version::INITIAL);
    let mut cur = Cursor::new(d);
    let mut mirror = d.text_string();

    let a = d.insert(5, ",").unwrap();
    assert_eq!((a.old.get(), a.new.get()), (1, 2));
    d.replace(0..5, "goodbye").unwrap();
    d.delete(8..9).unwrap();
    assert_eq!(d.text_string(), "goodbye,world");
    assert_eq!(d.version().get(), 4);

    let changes = cur.poll(d);
    match &changes {
        Changes::Edits(it) => {
            assert_eq!(it.old_version().get(), 1);
            assert_eq!(it.new_version().get(), 4);
            assert_eq!(it.remaining(), 3);
        }
        other => panic!("{other:?}"),
    }
    common::replay(&mut mirror, changes, d);
    assert_eq!(mirror, d.text_string());
    assert!(matches!(cur.poll(d), Changes::UpToDate));
}

#[test]
fn edit_errors_leave_document_unchanged() {
    let (mut s, id) = doc_with("héllo");
    let d = s.get_mut(id).unwrap();
    assert_eq!(
        d.insert(2, "x"),
        Err(EditError::NotCharBoundary { offset: 2 })
    );
    assert!(matches!(
        d.delete(3..99),
        Err(EditError::OutOfBounds { len: 6, .. })
    ));
    assert_eq!(d.version(), Version::INITIAL);
    // An empty edit is not a change.
    let a = d.insert(1, "").unwrap();
    assert!(!a.changed());
}

#[test]
fn transaction_commit_and_rollback() {
    let (mut s, id) = doc_with("abc");
    let d = s.get_mut(id).unwrap();
    let mut cur = Cursor::new(d);
    {
        let mut tx = d.transaction().unwrap();
        tx.insert(0, "1").unwrap();
        tx.insert(4, "2").unwrap();
        assert_eq!(tx.rope().to_string(), "1abc2");
        let a = tx.commit();
        assert_eq!(a.new.get(), 2);
    }
    {
        let mut tx = d.transaction().unwrap();
        tx.replace(0..5, "zz").unwrap();
        assert!(tx.insert(9, "x").is_err());
        // Dropped without commit: reverted.
    }
    assert_eq!(d.text_string(), "1abc2");
    assert_eq!(d.version().get(), 2);
    let mut mirror = "abc".to_string();
    common::replay(&mut mirror, cur.poll(d), d);
    assert_eq!(mirror, "1abc2");
    // One undo group for the transaction.
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "abc");
}

#[test]
fn undo_groups_coalesce_typing_and_deletion() {
    let (mut s, id) = doc_with("");
    let d = s.get_mut(id).unwrap();
    for (i, c) in "hello".char_indices() {
        d.insert(i, c.encode_utf8(&mut [0; 4])).unwrap();
    }
    d.insert(5, "\n").unwrap();
    for (i, c) in "wörld".char_indices() {
        d.insert(6 + i, c.encode_utf8(&mut [0; 4])).unwrap();
    }
    assert_eq!(d.text_string(), "hello\nwörld");
    // Groups: "hello", "\n", "wörld".
    assert_eq!(d.undo_depth(), (3, 0));
    // Backspace three times: one group.
    for _ in 0..3 {
        let len = d.len();
        let start = d.rope().floor_char_boundary(len - 1);
        d.delete(start..len).unwrap();
    }
    assert_eq!(d.text_string(), "hello\nwö");
    assert_eq!(d.undo_depth(), (4, 0));
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "hello\nwörld");
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "hello\n");
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "hello");
    d.redo().unwrap().unwrap();
    d.redo().unwrap().unwrap();
    assert_eq!(d.text_string(), "hello\nwörld");
    assert_eq!(d.undo_depth(), (3, 1));
    // A new edit drops the redo group.
    d.insert(0, "x").unwrap();
    assert_eq!(d.undo_depth(), (4, 0));
    assert!(d.redo().unwrap().is_none());
    // Explicit boundary.
    d.insert(1, "y").unwrap();
    d.break_undo_group();
    d.insert(2, "z").unwrap();
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "xyhello\nwörld");
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "hello\nwörld");
    // Undo yields new versions.
    assert!(d.version().get() > 10);
}

#[test]
fn undo_back_to_saved_text_is_clean_after_refresh() {
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    std::fs::write(&p, "abc").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    assert!(!d.is_dirty());
    d.insert(3, "d").unwrap();
    assert!(d.is_dirty());
    assert!(d.refresh_dirty());
    d.undo().unwrap();
    assert!(d.is_dirty());
    assert!(!d.refresh_dirty());
}

#[test]
fn history_limits_drop_oldest_groups() {
    let (mut s, id) = doc_with("");
    let d = s.get_mut(id).unwrap();
    d.set_history_limits(HistoryLimits {
        max_bytes: 1 << 20,
        max_groups: 10,
    });
    for i in 0..25 {
        d.insert(0, "x\n").unwrap();
        let _ = i;
    }
    let (undo, _) = d.undo_depth();
    assert!((5..=10).contains(&undo), "{undo}");
    while d.undo().unwrap().is_some() {}
    assert_eq!(d.len(), 2 * (25 - undo));
    // A single change bigger than the byte limit clears the history.
    d.set_history_limits(HistoryLimits {
        max_bytes: 8,
        max_groups: 10,
    });
    d.insert(0, "0123456789").unwrap();
    assert_eq!(d.undo_depth(), (0, 0));
}

#[test]
fn log_overflow_and_compaction_resync() {
    let (mut s, id) = doc_with("");
    let d = s.get_mut(id).unwrap();
    d.set_log_limits(LogLimits {
        max_bytes: 64,
        max_entries: 8,
    });
    let old = Cursor::new(d);
    let mut recent = Cursor::new(d);
    let mut mirror = String::new();
    for i in 0..20 {
        d.insert(0, "ab").unwrap();
        if i % 3 == 0 {
            common::replay(&mut mirror, recent.poll(d), d);
            assert_eq!(mirror, d.text_string());
        }
    }
    let mut old = old;
    assert!(matches!(old.poll(d), Changes::Resync { .. }));
    // One change larger than the log: everyone behind resyncs, the next change is logged.
    let mut c = Cursor::new(d);
    d.insert(0, &"y".repeat(100)).unwrap();
    assert!(matches!(c.poll(d), Changes::Resync { .. }));
    d.insert(0, "z").unwrap();
    assert!(matches!(c.poll(d), Changes::Edits(_)));
}

#[test]
fn positions_with_non_ascii_and_crlf() {
    let text = "défi\r\n😀x = 1\n\nend";
    let (s, id) = doc_with(text);
    let d = s.get(id).unwrap();
    assert_eq!(d.line_count(), 4);
    assert_eq!(d.line_start(1), Some(7));
    assert_eq!(d.line_end(0), Some(6)); // the \r is content
    let x = text.find('x').unwrap();
    assert_eq!(d.pos(x), Pos { line: 1, col: 4 });
    assert_eq!(d.pos_utf16(x), Pos { line: 1, col: 2 });
    assert_eq!(d.pos_chars(x), Pos { line: 1, col: 1 });
    assert_eq!(d.byte_of(Pos { line: 1, col: 4 }), Some(x));
    assert_eq!(d.byte_of(Pos { line: 1, col: 2 }), None); // inside the emoji
    assert_eq!(d.byte_of(Pos { line: 0, col: 6 }), Some(6));
    assert_eq!(d.byte_of(Pos { line: 0, col: 7 }), None);
    assert_eq!(d.byte_of(Pos { line: 9, col: 0 }), None);
    assert_eq!(d.byte_of_utf16(Pos { line: 1, col: 2 }), Some(x));
    assert_eq!(d.byte_of_utf16(Pos { line: 1, col: 1 }), Some(7)); // inside the pair
    assert_eq!(d.pos(d.len() + 5), Pos { line: 3, col: 3 });
    assert_eq!(d.byte_of(Pos { line: 3, col: 3 }), Some(d.len()));
}

#[test]
fn lossy_documents_are_read_only() {
    let mut s = DocStore::new();
    let id = s.open_file(LoadedFile::decode(None, b"a\xFFb".to_vec(), None));
    let d = s.get_mut(id).unwrap();
    assert!(d.is_read_only());
    assert_eq!(d.insert(0, "x"), Err(EditError::ReadOnly));
    assert!(matches!(d.save(), Err(ide_doc::SaveError::ReadOnly)));
}

/// Simulates gpui-kit's editor: its own rope, edits reported with the text after each.
struct FakeView {
    rope: Rope,
}

impl FakeView {
    fn edit(&mut self, start: usize, old_end: usize, text: &str) -> (usize, usize, usize, Rope) {
        self.rope.remove(start..old_end);
        self.rope.insert(start, text);
        (start, old_end, start + text.len(), self.rope.clone())
    }
}

fn sync(
    d: &mut ide_doc::Document,
    batch: &[(usize, usize, usize, Rope)],
) -> Result<ide_doc::Applied, SyncError> {
    d.sync_from_view(batch.iter().map(|(s, o, n, r)| ViewEdit {
        start: *s,
        old_end: *o,
        new_end: *n,
        after: r,
    }))
}

#[test]
fn view_sync_adopts_rope_and_logs_edits() {
    let text = "defmodule A do\n  def f, do: 1\nend\n";
    let mut view = FakeView {
        rope: Rope::from_str(text),
    };
    let mut s = DocStore::new();
    let opened = s
        .open_viewed(LoadedFile::untitled(text), &view.rope)
        .unwrap();
    assert_eq!(opened.text, text);
    let d = s.get_mut(opened.id).unwrap();
    assert!(d.has_view());
    assert_eq!(d.insert(0, "x"), Err(EditError::ViewAttached));
    let mut cur = Cursor::new(d);
    let mut mirror = text.to_string();

    let e1 = view.edit(28, 29, "2");
    let a = sync(d, &[e1]).unwrap();
    assert_eq!(a.new.get(), 2);
    // Multi-cursor: two edits, one version.
    let e2 = view.edit(0, 0, "# x\n");
    let e3 = view.edit(view.rope.len(), view.rope.len(), "# y\n");
    let a = sync(d, &[e2, e3]).unwrap();
    assert_eq!(a.new.get(), 3);
    assert_eq!(*d.rope(), view.rope);
    common::replay(&mut mirror, cur.poll(d), d);
    assert_eq!(mirror, view.rope.to_string());

    // A whole-text replacement (IME commit) is narrowed to what differs.
    let big: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let e = view.edit(0, view.rope.len(), &big);
    sync(d, &[e]).unwrap();
    let mut changed = big.clone();
    changed.replace_range(300..301, "Z");
    let e = view.edit(0, view.rope.len(), &changed);
    sync(d, &[e]).unwrap();
    let _ = cur.poll(d);
    let e = view.edit(0, view.rope.len(), &big);
    sync(d, &[e]).unwrap();
    match d.changes_since(Version::INITIAL) {
        Changes::Edits(_) => {}
        other => panic!("{other:?}"),
    }
    let mut mirror2 = changed.clone();
    match cur.poll(d) {
        Changes::Edits(mut it) => {
            let e = it.next().unwrap();
            assert_eq!((e.start, e.old_end, e.text), (300, 301, &big[300..301]));
            assert!(it.next().is_none());
            mirror2.replace_range(e.start..e.old_end, e.text);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(mirror2, big);

    // A mismatching edit is refused; resync repairs.
    let bogus = (0usize, 5usize, 3usize, Rope::from_str("nope"));
    assert_eq!(sync(d, &[bogus]), Err(SyncError::Mismatch { index: 0 }));
    view.edit(0, 0, "!");
    let a = d.resync_from_view(&view.rope).unwrap();
    assert!(a.changed());
    assert_eq!(*d.rope(), view.rope);
    common::replay(&mut mirror2, cur.poll(d), d);
    assert_eq!(mirror2, view.rope.to_string());

    // Detached: transactions again, with an empty history.
    d.detach_view();
    d.insert(0, "x").unwrap();
    assert_eq!(d.undo_depth(), (1, 0));
}

#[test]
fn open_viewed_refuses_a_normalizing_view() {
    let mut s = DocStore::new();
    let r = s.open_viewed(LoadedFile::untitled("a\r\nb"), &Rope::from_str("a\nb"));
    assert_eq!(r.unwrap_err(), SyncError::ViewDiffers);
}
