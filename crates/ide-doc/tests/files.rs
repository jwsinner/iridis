//! Byte-identical round trips (LF, CRLF, mixed, CR, BOM), conflict-checked saves, disk
//! state for external-change detection.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;

use ide_doc::{DiskState, DocStore, Encoding, LineEnding, LoadedFile, SaveError};

const CASES: &[(&str, &[u8])] = &[
    ("lf", b"defmodule A do\n  def f, do: 1\nend\n"),
    ("crlf", b"defmodule A do\r\n  def f, do: 1\r\nend\r\n"),
    ("mixed", b"a\r\nb\nc\rd\r\n\n\r\r\n"),
    ("cr", b"a\rb\rc"),
    ("bom-lf", b"\xEF\xBB\xBFdefmodule A do\nend\n"),
    ("bom-crlf", b"\xEF\xBB\xBFa\r\nb\r\n"),
    ("bom-only", b"\xEF\xBB\xBF"),
    ("empty", b""),
    ("no-final-newline", b"x = 1"),
    ("unicode", "défi 😀 \u{200b}\r\nend".as_bytes()),
    ("double-bom", b"\xEF\xBB\xBF\xEF\xBB\xBFx"),
];

#[test]
fn round_trip_is_byte_identical() {
    let dir = common::TempDir::new();
    for (name, bytes) in CASES {
        let p = dir.path().join(format!("{name}.ex"));
        fs::write(&p, bytes).unwrap();
        let mut s = DocStore::new();
        let id = s.open(&p).unwrap();
        let d = s.get_mut(id).unwrap();
        assert!(!d.is_read_only(), "{name}");
        // Save unchanged.
        d.save().unwrap();
        assert_eq!(fs::read(&p).unwrap(), *bytes, "{name}: unchanged save");
        // Edit and undo, then save: still identical.
        d.insert(0, "x").unwrap();
        d.undo().unwrap();
        d.save().unwrap();
        assert_eq!(fs::read(&p).unwrap(), *bytes, "{name}: after edit + undo");
        // An edit changes exactly the edited bytes.
        d.insert(d.len(), "!").unwrap();
        d.save().unwrap();
        let mut expected = bytes.to_vec();
        expected.push(b'!');
        assert_eq!(fs::read(&p).unwrap(), expected, "{name}: appended");
        assert!(!d.is_dirty());
        assert_eq!(
            d.check_disk().unwrap(),
            Some(DiskState::Unchanged),
            "{name}"
        );
    }
}

#[test]
fn encoding_and_line_ending_detection() {
    let f = LoadedFile::decode(None, b"\xEF\xBB\xBFa\r\nb\r\nc\n".to_vec(), None);
    assert_eq!(f.encoding(), Encoding::Utf8Bom);
    assert_eq!(f.text(), "a\r\nb\r\nc\n");
    assert_eq!(f.line_endings().dominant(), LineEnding::CrLf);
    assert!(f.line_endings().is_mixed());
    let mut s = DocStore::new();
    let id = s.open_file(f);
    assert_eq!(s.get(id).unwrap().newline().as_str(), "\r\n");
}

#[test]
fn non_utf8_opens_read_only_and_is_never_written() {
    let dir = common::TempDir::new();
    let p = dir.path().join("latin1.txt");
    let bytes = b"caf\xE9\r\n".to_vec();
    fs::write(&p, &bytes).unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    assert!(d.is_read_only());
    assert_eq!(d.text_string(), "caf\u{FFFD}\r\n");
    assert!(matches!(d.save(), Err(SaveError::ReadOnly)));
    assert!(matches!(
        d.save_as_job(dir.path().join("b")),
        Err(SaveError::ReadOnly)
    ));
    assert_eq!(fs::read(&p).unwrap(), bytes);
}

#[test]
fn saves_refuse_to_overwrite_external_changes() {
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    fs::write(&p, "one").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..3, "mine").unwrap();

    // Someone else changes the file (different length, so even a coarse mtime sees it).
    fs::write(&p, "external change").unwrap();
    match d.check_disk().unwrap() {
        Some(DiskState::Modified(st)) => assert_eq!(st.len, 15),
        other => panic!("{other:?}"),
    }
    match d.save() {
        Err(SaveError::Conflict { current: Some(c) }) => assert_eq!(c.len, 15),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read_to_string(&p).unwrap(), "external change");
    assert!(d.is_dirty());

    // The user chooses "Overwrite".
    let done = d.save_job().unwrap().force().run().unwrap();
    assert!(matches!(d.finish_save(done), ide_doc::Finished::Saved));
    assert_eq!(fs::read_to_string(&p).unwrap(), "mine");
    assert!(!d.is_dirty());

    // Same content rewritten (touch): not a conflict. The new modification time is set
    // explicitly (Q-01) so the touch is always seen, whatever the clock's granularity.
    fs::write(&p, "mine").unwrap();
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(100))
        .unwrap();
    let st = d.check_disk().unwrap().unwrap();
    assert!(matches!(st, DiskState::Touched(_)), "{st:?}");
    d.insert(4, "!").unwrap();
    d.save().unwrap();

    // Deleted on disk.
    fs::remove_file(&p).unwrap();
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Deleted));
    assert!(matches!(
        d.save(),
        Err(SaveError::Conflict { current: None })
    ));
}

#[test]
fn background_save_while_typing() {
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    fs::write(&p, "abc").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.insert(3, "d").unwrap();
    let job = d.save_job().unwrap();
    let handle = std::thread::spawn(move || job.run());
    d.insert(4, "e").unwrap(); // typing continues
    let done = handle.join().unwrap().unwrap();
    assert_eq!(done.version().get(), 2);
    assert!(matches!(d.finish_save(done), ide_doc::Finished::Saved));
    assert!(d.is_dirty(), "changed while saving");
    assert_eq!(fs::read_to_string(&p).unwrap(), "abcd");
}

#[test]
fn save_as_untitled_and_reload() {
    let dir = common::TempDir::new();
    let mut s = DocStore::new();
    let id = s.create("new\n");
    let d = s.get_mut(id).unwrap();
    assert!(d.is_dirty());
    assert!(matches!(d.save(), Err(SaveError::NoPath)));
    let p = dir.path().join("new.ex");
    let done = d.save_as_job(&p).unwrap().run().unwrap();
    assert!(matches!(d.finish_save(done), ide_doc::Finished::Saved));
    assert_eq!(d.path(), Some(p.as_path()));
    assert!(!d.is_dirty());
    // Save-as over an existing other file is a conflict unless forced.
    let other = dir.path().join("other.ex");
    fs::write(&other, "x").unwrap();
    assert!(matches!(
        d.save_as_job(&other).unwrap().run(),
        Err(SaveError::Conflict { .. })
    ));

    // Reload from disk after an external change: one undoable change, clean afterwards.
    fs::write(&p, "\u{FEFF}reloaded\r\n").unwrap();
    let f = LoadedFile::read(&p).unwrap();
    let a = d.reload(f).unwrap();
    assert!(a.changed());
    assert_eq!(d.text_string(), "reloaded\r\n");
    assert_eq!(d.encoding(), Encoding::Utf8Bom);
    assert!(!d.is_dirty());
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
    d.undo().unwrap().unwrap();
    assert_eq!(d.text_string(), "new\n");
}
