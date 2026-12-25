//! Hardening batch AM (review of batch AK): the file a save left at its document's old name
//! after the file moved (ADR 1380) is put away only when it is that save's own file under
//! that name, never the moved file itself under another name, a link the user made there or
//! a file someone wrote there since (ADR 1400); a save as is never undone by an older save
//! (ADR 1401); a move during the write is seen by the save itself (ADR 1402); a file that
//! keeps moving is chased a bounded number of times (ADR 1403).

#![allow(clippy::disallowed_macros, clippy::disallowed_types)] // HOT-OK: tests only

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ide_doc::{DocStore, Document, Finished};
use ide_write::fault::{self, Fault};

/// A test trash: the stray goes to `<its folder>/.trash/`, so a test can see it was put
/// away and not removed. Set once for this test binary.
fn test_bin(p: &Path) -> std::io::Result<()> {
    let dir = p.parent().unwrap().join(".trash");
    fs::create_dir_all(&dir)?;
    fs::rename(p, dir.join(p.file_name().unwrap()))
}

fn with_trash() {
    ide_doc::set_stray_bin(test_bin);
}

fn trashed(p: &Path) -> PathBuf {
    p.parent()
        .unwrap()
        .join(".trash")
        .join(p.file_name().unwrap())
}

fn open_edit(s: &mut DocStore, p: &Path, text: &str) -> ide_doc::DocId {
    let id = s.open(p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..d.len(), text).unwrap();
    id
}

/// Moves `from` to `to` once, from inside the next write of `from` (after its conflict check,
/// just before its rename): another program's move landing in the save's `fsync`.
fn move_inside_the_write(from: &Path, to: &Path) {
    let (a, b) = (from.to_path_buf(), to.to_path_buf());
    let once = AtomicBool::new(false);
    fault::inject(
        from,
        Fault::BeforeRename(Arc::new(move || {
            if !once.swap(true, Ordering::SeqCst) {
                fs::rename(&a, &b).unwrap();
            }
        })),
    );
}

/// Runs `d`'s save and its follow-ups (ADR 1380) to the end, as Ctrl+S does.
fn save_to_the_end(d: &mut Document, done: ide_doc::SaveDone) {
    let mut done = done;
    for _ in 0..8 {
        match d.finish_save(done) {
            Finished::Saved => return,
            Finished::Moved(again) => done = again.run().unwrap(),
        }
    }
    panic!("the save kept moving");
}

/// Finding 1. The save's old name and the document's new one are the same file: a case-only
/// rename on APFS or NTFS (`Money.ex` → `money.ex`), or a tab handed an alias path. Simulated
/// with a symbolic link to the folder (no case-insensitive file system without root here).
/// Main took the file at the old name for a stray (other path, same bytes and time) and
/// removed it: the only copy, with the document clean.
#[cfg(unix)]
#[test]
fn the_moved_file_under_its_old_name_is_never_put_away() {
    with_trash();
    let dir = common::TempDir::new();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let old = alias.join("Money.ex");
    let new = real.join("Money.ex");
    fs::write(&old, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &old, "saved\n");
    let d = s.get_mut(id).unwrap();
    let done = d.save_job().unwrap().run().unwrap();
    // The tab is handed the other name of the same file while the save's result is on its
    // way (a case-only rename, `retarget`, `move_tab`).
    d.set_path(Some(new.clone()));
    save_to_the_end(d, done);
    assert!(new.exists(), "the only copy was removed");
    assert_eq!(fs::read_to_string(&new).unwrap(), "saved\n");
    assert!(!d.is_dirty());
}

/// Finding 2a. The user moved `a.ex` to `b.ex` and kept the old name as a hard link. Main
/// removed `a.ex` (same bytes and time: the same file).
#[cfg(unix)]
#[test]
fn a_hard_link_left_at_the_old_name_is_kept() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    let done = d.save_job().unwrap().run().unwrap();
    fs::rename(&a, &b).unwrap();
    fs::hard_link(&b, &a).unwrap();
    d.set_path(Some(b.clone()));
    save_to_the_end(d, done);
    assert!(a.exists(), "the user's hard link a.ex was removed");
    assert_eq!(fs::read_to_string(&b).unwrap(), "saved\n");
}

/// Finding 2b. The user moved `a.ex` to `b.ex` and left a symbolic link `a.ex → b.ex`. Main
/// followed the link, saw the save's bytes and time, and removed the link.
#[cfg(unix)]
#[test]
fn a_symlink_left_at_the_old_name_is_kept() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    let done = d.save_job().unwrap().run().unwrap();
    fs::rename(&a, &b).unwrap();
    std::os::unix::fs::symlink("b.ex", &a).unwrap();
    d.set_path(Some(b.clone()));
    save_to_the_end(d, done);
    assert!(
        fs::symlink_metadata(&a).is_ok_and(|m| m.file_type().is_symlink()),
        "the user's link a.ex was removed"
    );
    assert_eq!(fs::read_to_string(&b).unwrap(), "saved\n");
}

/// Finding 2c. Someone wrote a fresh `a.ex` with the same bytes after the stray was made,
/// and the file system's clock is coarse (FAT 2 s, HFS+ and SMB 1 s), so it has the stray's
/// time too (set here exactly). Main removed it.
#[test]
fn a_fresh_file_with_the_strays_bytes_and_time_is_kept() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    let job = d.save_job().unwrap();
    move_inside_the_write(&a, &b);
    let done = job.run().unwrap();
    fault::clear(&a);
    let when = fs::metadata(&a).unwrap().modified().unwrap();
    fs::remove_file(&a).unwrap();
    fs::write(&a, "saved\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(when)
        .unwrap();
    d.set_path(Some(b.clone()));
    save_to_the_end(d, done);
    assert!(a.exists(), "a file someone wrote at a.ex was removed");
    assert_eq!(fs::read_to_string(&b).unwrap(), "saved\n");
}

/// Finding 3. Ctrl+S on `a.ex`, then Save As `b.ex` with the same text; the Ctrl+S result
/// lands last. Main took it for a save whose file moved to `b.ex`, and removed `a.ex` (the
/// original, which the Save As left alone) as its stray.
#[test]
fn an_older_save_ending_after_a_save_as_leaves_the_original() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    let ctrl_s = d.save_job().unwrap();
    let save_as = d.save_as_job(&b).unwrap();
    let done_s = ctrl_s.run().unwrap();
    let done_as = save_as.run().unwrap();
    assert!(matches!(d.finish_save(done_as), Finished::Saved));
    assert_eq!(d.path(), Some(b.as_path()));
    save_to_the_end(d, done_s);
    assert!(a.exists(), "the original a.ex was removed");
    assert!(!trashed(&a).exists(), "the original a.ex was put away");
    assert_eq!(fs::read_to_string(&a).unwrap(), "saved\n");
    assert_eq!(d.path(), Some(b.as_path()));
    assert!(!d.is_dirty());
}

/// Finding 4. Save As `b.ex`, the file renamed to `c.ex`, a save with nothing new (it
/// writes nothing and is restamped at `c.ex`); the file moves again to `e.ex` before that
/// save ends. Main's restamped result kept the Save As's `save_as` and put the document
/// back at `c.ex`.
#[test]
fn a_restamped_save_is_not_a_save_as() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    let c = dir.path().join("c.ex");
    let e = dir.path().join("e.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    let done = d.save_as_job(&b).unwrap().run().unwrap();
    assert!(matches!(d.finish_save(done), Finished::Saved));
    fs::rename(&b, &c).unwrap();
    d.set_path(Some(c.clone()));
    let done = d.save_job().unwrap().run().unwrap();
    fs::rename(&c, &e).unwrap();
    d.set_path(Some(e.clone()));
    save_to_the_end(d, done);
    assert_eq!(
        d.path(),
        Some(e.as_path()),
        "the document went back to c.ex"
    );
    assert_eq!(fs::read_to_string(&e).unwrap(), "saved\n");
    assert!(!c.exists());
}

/// Finding 5, in the document: another program moves `a.ex` to `b.ex` inside the save's
/// write (one `fsync`), so the save's rename makes `a.ex` again and no watcher rename is
/// reported (inotify's pair is dropped once `a.ex` exists again; FSEvents never pairs).
/// Main ended at `a.ex` with the saved text, `b.ex` keeping the old text: the move undone
/// and the file doubled. Now the save sees the move itself (ADR 1402) and follows it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_move_inside_the_write_is_seen_by_the_save() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    move_inside_the_write(&a, &b);
    let r = d.save();
    fault::clear(&a);
    r.unwrap();
    assert_eq!(d.path(), Some(b.as_path()), "the document stayed at a.ex");
    assert_eq!(fs::read_to_string(&b).unwrap(), "saved\n", "b.ex");
    assert!(!a.exists(), "a.ex made again beside b.ex");
    assert_eq!(fs::read_to_string(trashed(&a)).unwrap(), "saved\n");
    assert!(!d.is_dirty());
    assert_eq!(d.check_disk().unwrap(), Some(ide_doc::DiskState::Unchanged));
}

/// Finding 6. The file moves inside the save's write, and again inside the follow-up's
/// write. `Document::save` chases it (bounded) to where it ends.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_file_that_moves_twice_during_a_save_is_chased() {
    with_trash();
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    let c = dir.path().join("c.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    move_inside_the_write(&a, &b);
    move_inside_the_write(&b, &c);
    let r = d.save();
    fault::clear(&a);
    fault::clear(&b);
    r.unwrap();
    assert_eq!(d.path(), Some(c.as_path()));
    assert_eq!(fs::read_to_string(&c).unwrap(), "saved\n");
    assert!(!a.exists() && !b.exists(), "a stray is left");
    assert!(!d.is_dirty());
}

/// ADR 1402: a project opened through a linked folder keeps its own names when the save
/// sees its file move (the system names the file through the link's target).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_move_seen_by_the_save_keeps_the_projects_names() {
    with_trash();
    let dir = common::TempDir::new();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let a = alias.join("a.ex");
    let b = alias.join("b.ex");
    fs::write(&a, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &a, "saved\n");
    let d = s.get_mut(id).unwrap();
    move_inside_the_write(&a, &b);
    let r = d.save();
    fault::clear(&a);
    r.unwrap();
    assert_eq!(d.path(), Some(b.as_path()));
    assert_eq!(fs::read_to_string(&b).unwrap(), "saved\n");
    assert!(!a.exists());
}

/// ADR 1403: a file that never stops moving is chased a bounded number of times, then the
/// save says so; the saved text is at the file's last name and nothing was removed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_file_that_keeps_moving_is_chased_a_bounded_number_of_times() {
    with_trash();
    let dir = common::TempDir::new();
    let name = |i: usize| dir.path().join(format!("m{i}.ex"));
    fs::write(name(0), "old\n").unwrap();
    let mut s = DocStore::new();
    let id = open_edit(&mut s, &name(0), "saved\n");
    let d = s.get_mut(id).unwrap();
    for i in 0..=ide_doc::MOVES_CHASED {
        move_inside_the_write(&name(i), &name(i + 1));
    }
    let r = d.save();
    for i in 0..=ide_doc::MOVES_CHASED {
        fault::clear(&name(i));
    }
    assert!(r.is_err(), "{r:?}");
    let last = name(ide_doc::MOVES_CHASED);
    assert_eq!(d.path(), Some(last.as_path()));
    assert!(d.is_dirty(), "not recorded as saved");
    let kept: usize = (0..=ide_doc::MOVES_CHASED + 1)
        .filter(|i| name(*i).exists() || trashed(&name(*i)).exists())
        .count();
    assert!(kept >= 2, "files were removed");
}
