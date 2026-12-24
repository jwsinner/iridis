//! Encodings across every path a document takes (hardening batch K1; VSC-25, JB-35,
//! ZED-42, ZED-14; ADRs 1113, 1116): a UTF-8 byte order mark kept through edits, reloads and
//! recovery; multi-byte characters across the 256 KiB write buffer; UTF-16 and 8-bit files
//! never written; undo of multi-byte text; and a recovery snapshot in the first release's
//! format read by today's code.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;
use std::time::Duration;

use ide_doc::{DocStore, Encoding, LoadedFile, NotText, SaveError, recovery};

const WAIT: Duration = Duration::from_secs(10);
/// `write_rope`'s buffer (ide-doc `io.rs`): saves and snapshots stream through it.
const CHUNK: usize = 256 << 10;

#[test]
fn a_bom_survives_edits_saves_reloads_and_recovery() {
    let tmp = common::TempDir::new();
    let p = tmp.path().join("bom.ex");
    fs::write(&p, b"\xEF\xBB\xBFdefmodule A do\r\nend\r\n").unwrap();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    assert_eq!(d.encoding(), Encoding::Utf8Bom);
    assert_eq!(d.text_string(), "defmodule A do\r\nend\r\n");
    d.insert(0, "# é\r\n").unwrap();
    d.save().unwrap();
    assert_eq!(
        fs::read(&p).unwrap(),
        b"\xEF\xBB\xBF# \xC3\xA9\r\ndefmodule A do\r\nend\r\n"
    );

    // An external rewrite with a BOM, reloaded: still a BOM file, and saved with one.
    fs::write(&p, b"\xEF\xBB\xBFx = 1\r\n").unwrap();
    let d = s.get_mut(id).unwrap();
    d.reload(LoadedFile::read(&p).unwrap()).unwrap();
    assert_eq!(d.encoding(), Encoding::Utf8Bom);
    d.insert(0, "y").unwrap();
    d.save().unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"\xEF\xBB\xBFyx = 1\r\n");

    // The recovery snapshot records the BOM, and the restored document saves with it.
    let d = s.get_mut(id).unwrap();
    d.insert(0, "z").unwrap();
    assert!(s.snapshot_all(WAIT));
    let found = recovery::scan(&dir).unwrap();
    let rec = found.into_iter().next().unwrap().1.unwrap();
    assert_eq!(rec.encoding, Encoding::Utf8Bom);
    assert_eq!(rec.text, "zyx = 1\r\n");
    drop(s);
    let mut s = DocStore::new();
    let id = s.restore(&rec).unwrap();
    s.get_mut(id).unwrap().save().unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"\xEF\xBB\xBFzyx = 1\r\n");
}

/// A text whose multi-byte characters straddle every multiple of the write buffer: a
/// two-byte `é` across the first boundary, a four-byte emoji across the second.
fn straddling() -> String {
    let mut t = String::new();
    while t.len() < CHUNK - 1 {
        t.push_str(if t.len().is_multiple_of(97) {
            "\r\n"
        } else {
            "a"
        });
    }
    t.truncate(CHUNK - 1);
    t.push('é'); // bytes CHUNK-1 and CHUNK
    while t.len() < 2 * CHUNK - 2 {
        t.push('b');
    }
    t.push('😀'); // bytes 2*CHUNK-2 ..= 2*CHUNK+1
    t.push_str("\r\nend\r\n");
    t
}

#[test]
fn multi_byte_characters_across_the_write_buffer_round_trip() {
    let tmp = common::TempDir::new();
    let text = straddling();
    assert!(!text.is_char_boundary(CHUNK) && !text.is_char_boundary(2 * CHUNK));
    for bom in [false, true] {
        let p = tmp.path().join(format!("big-{bom}.txt"));
        let mut bytes = if bom {
            b"\xEF\xBB\xBF".to_vec()
        } else {
            Vec::new()
        };
        bytes.extend_from_slice(text.as_bytes());
        fs::write(&p, &bytes).unwrap();
        let dir = tmp.path().join(format!("rec-{bom}"));
        let mut s = DocStore::with_recovery(&dir).unwrap();
        let id = s.open(&p).unwrap();
        let d = s.get_mut(id).unwrap();
        assert!(!d.is_read_only());
        assert_eq!(d.text_string(), text);
        // An edit and its undo, then a save: byte for byte the file.
        d.insert(1, "é").unwrap();
        d.undo().unwrap();
        d.save().unwrap();
        assert_eq!(fs::read(&p).unwrap(), bytes, "bom {bom}: save");
        // A snapshot of the edited text comes back exactly.
        let d = s.get_mut(id).unwrap();
        d.insert(0, "€").unwrap();
        assert!(s.snapshot_all(WAIT));
        let rec = recovery::scan(&dir).unwrap().remove(0).1.unwrap();
        assert_eq!(rec.text, format!("€{text}"), "bom {bom}: snapshot");
        assert_eq!(
            rec.encoding,
            if bom {
                Encoding::Utf8Bom
            } else {
                Encoding::Utf8
            }
        );
    }
}

#[test]
fn utf16_and_8_bit_files_open_read_only_and_are_never_written() {
    let tmp = common::TempDir::new();
    let cases: [(&str, &[u8], NotText); 4] = [
        (
            "utf16le",
            b"\xFF\xFEd\x00e\x00f\x00\r\x00\n\x00",
            NotText::Utf16Le,
        ),
        (
            "utf16be",
            b"\xFE\xFF\x00d\x00e\x00f\x00\n",
            NotText::Utf16Be,
        ),
        ("latin1", b"caf\xE9 cr\xE8me\n", NotText::Invalid),
        ("cp1252", b"\x93quoted\x94\r\n", NotText::Invalid),
    ];
    for (name, bytes, kind) in cases {
        let p = tmp.path().join(format!("{name}.txt"));
        fs::write(&p, bytes).unwrap();
        let f = LoadedFile::read(&p).unwrap();
        assert_eq!(f.not_text(), Some(kind), "{name}");
        assert!(f.is_lossy(), "{name}");
        let mut s = DocStore::new();
        let id = s.open_file(f);
        let d = s.get_mut(id).unwrap();
        assert!(d.is_read_only(), "{name}");
        assert!(d.insert(0, "x").is_err(), "{name}: edits refused");
        assert!(matches!(d.save(), Err(SaveError::ReadOnly)), "{name}");
        assert!(
            matches!(
                d.save_as_job(tmp.path().join("copy")),
                Err(SaveError::ReadOnly)
            ),
            "{name}"
        );
        assert_eq!(fs::read(&p).unwrap(), bytes, "{name}: untouched");
    }
    assert!(!tmp.path().join("copy").exists());
}

#[test]
fn undo_and_redo_of_multi_byte_text_restore_exact_bytes() {
    let tmp = common::TempDir::new();
    let p = tmp.path().join("u.ex");
    let orig = "名前 = \"é\"\r\n# 😀👨‍👩‍👧\r\n";
    fs::write(&p, orig).unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    // Delete a whole grapheme cluster, insert combining marks, replace across scripts.
    let fam = orig.find('👨').unwrap();
    let fam_end = fam + "👨‍👩‍👧".len();
    d.delete(fam..fam_end).unwrap();
    d.break_undo_group();
    d.insert(0, "e\u{301}").unwrap();
    d.break_undo_group();
    d.replace(3..9, "ナマエ").unwrap();
    let edited = d.text_string();
    for _ in 0..3 {
        d.undo().unwrap().unwrap();
    }
    assert_eq!(d.text_string(), orig);
    d.refresh_dirty();
    assert!(!d.is_dirty());
    for _ in 0..3 {
        d.redo().unwrap().unwrap();
    }
    assert_eq!(d.text_string(), edited);
    d.save().unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), edited);
}

/// A snapshot exactly as the first release wrote it (`iridis-recovery 1`), checked in: a
/// later build must read it back (ZED-14: unsaved work across an update).
#[test]
fn a_snapshot_from_the_first_release_format_is_read() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    fs::create_dir_all(&dir).unwrap();
    let file = tmp.path().join("lib").join("a.ex");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let text = "defmodule A do\n  # unsaved é😀\nend\n";
    let snap = format!(
        "iridis-recovery 1\nversion 7\nhash {:016x}\nlen {}\nencoding utf8-bom\n\
         disk 19 1734480000000000000 fedcba9876543210\npath {}\n\n{text}",
        ide_doc::content_hash(text.as_bytes()),
        text.len(),
        file.display()
    );
    fs::write(dir.join("00000000000000ab.snap"), snap).unwrap();
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    let rec = found[0].1.as_ref().unwrap();
    assert_eq!(rec.text, text);
    assert_eq!(rec.path.as_deref(), Some(file.as_path()));
    assert_eq!(rec.encoding, Encoding::Utf8Bom);
    assert_eq!(rec.version, 7);
    let disk = rec.disk.unwrap();
    assert_eq!((disk.len, disk.hash), (19, 0xfedc_ba98_7654_3210));
    // The file on disk differs from the stamp: a later session sees it changed.
    assert!(rec.disk_changed().unwrap());
}
