//! Recovery snapshots: schedule, cleanup, and restoration after a real crash (a child
//! process that aborts with unsaved text).

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;
#[path = "common/fixture.rs"]
mod fixture;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use ide_doc::{DocStore, Finished, RecoveryPolicy, recovery};

const CHILD_ENV: &str = "IDE_DOC_CRASH_CHILD";
const WAIT: Duration = Duration::from_secs(10);

/// The unsaved text the crashing child produces from `orig`.
fn edited(orig: &str) -> String {
    format!("# unsaved é😀\r\n{orig}\nmore\n")
}

/// Runs in the child: open, edit, let the snapshot be written, then die without cleanup.
fn child(dir: &Path, file: &Path) -> ! {
    let mut s = DocStore::with_recovery(dir).unwrap();
    let id = s.open(file).unwrap();
    let orig = s.get(id).unwrap().text_string();
    let d = s.get_mut(id).unwrap();
    d.insert(0, "# unsaved é😀\r\n").unwrap();
    let len = d.len();
    d.insert(len, "\nmore\n").unwrap();
    assert_eq!(d.text_string(), edited(&orig));
    s.tick(); // sees the version
    s.tick(); // unchanged for one tick: snapshot queued
    assert!(s.flush_recovery(WAIT));
    // A second untitled buffer.
    let u = s.create("untitled text\n");
    let _ = u;
    s.tick();
    s.tick();
    assert!(s.flush_recovery(WAIT));
    std::process::abort();
}

#[test]
fn crash_then_restore_exact_unsaved_text() {
    if let Ok(spec) = std::env::var(CHILD_ENV) {
        let (dir, file) = spec.split_once('\n').unwrap();
        child(Path::new(dir), Path::new(file));
    }
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("recovery");
    let file = tmp.path().join("lib.ex");
    let orig = fixture::large_file(2_000);
    fs::write(&file, &orig).unwrap();

    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_then_restore_exact_unsaved_text",
            "--nocapture",
        ])
        .env(CHILD_ENV, format!("{}\n{}", dir.display(), file.display()))
        .status()
        .unwrap();
    assert!(!status.success(), "the child must crash");

    // The file on disk is untouched; the snapshot holds the unsaved text exactly.
    assert_eq!(fs::read_to_string(&file).unwrap(), orig);
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 2, "{found:?}");
    let recs: Vec<_> = found.into_iter().map(|(_, r)| r.unwrap()).collect();
    let rec = recs.iter().find(|r| r.path.is_some()).unwrap();
    assert_eq!(rec.path.as_deref(), Some(file.as_path()));
    assert_eq!(rec.text, edited(&orig));
    assert!(!rec.disk_changed().unwrap());
    let untitled = recs.iter().find(|r| r.path.is_none()).unwrap();
    assert_eq!(untitled.text, "untitled text\n");

    // Restore in a new session: the document holds the unsaved text, dirty; saving writes
    // it and the snapshot goes away.
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.restore(rec).unwrap();
    let d = s.get_mut(id).unwrap();
    assert_eq!(d.text_string(), edited(&orig));
    assert!(d.is_dirty());
    d.save().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), edited(&orig));
    untitled.discard().unwrap();
    s.tick();
    assert!(s.flush_recovery(WAIT));
    drop(s); // joins the writer
    assert!(recovery::scan(&dir).unwrap().is_empty());
}

#[test]
fn schedule_snapshots_and_cleans_up() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "abc").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    s.set_recovery_policy(RecoveryPolicy {
        idle_ticks: 1,
        max_ticks: 3,
    });
    let id = s.open(&file).unwrap();
    // Clean documents are never snapshotted.
    s.tick();
    s.tick();
    assert!(s.flush_recovery(WAIT));
    assert!(recovery::scan(&dir).unwrap().is_empty());

    // Continuous typing: a snapshot after max_ticks even though it never pauses.
    for i in 0..3 {
        s.get_mut(id).unwrap().insert(i, "x").unwrap();
        s.tick();
    }
    assert!(s.flush_recovery(WAIT));
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1.as_ref().unwrap().text, "xxxabc");

    // Undo back to the saved text: clean again after refresh, snapshot deleted.
    let d = s.get_mut(id).unwrap();
    d.undo().unwrap();
    d.refresh_dirty();
    assert!(!d.is_dirty());
    s.tick();
    s.tick();
    assert!(s.flush_recovery(WAIT));
    drop(s);
    assert!(recovery::scan(&dir).unwrap().is_empty());
}

/// Hardening Q (finding 1): a document closed with `close_keeping` (a tab kept after Move to
/// Trash, when its Undo window ends or Iridis quits) keeps its unsaved text: the latest text
/// is written to the given file, and the document's own snapshot goes, so a new document of
/// the same path cannot overwrite it. A clean one leaves nothing. `close`, used before,
/// deleted the snapshot: the text was gone.
#[test]
fn close_keeping_keeps_the_unsaved_text() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let held = tmp.path().join("held");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&file).unwrap();
    s.get_mut(id).unwrap().insert(0, "# first\n").unwrap();
    assert!(s.snapshot_all(WAIT));
    // Typed after the last snapshot: the kept text is the latest.
    s.get_mut(id).unwrap().insert(0, "# latest\n").unwrap();
    let kept = held.join("kept-1.snap");
    s.close_keeping(id, kept.clone()).unwrap();
    // The same path opened again and edited: its own snapshot, not the kept one.
    let again = s.open(&file).unwrap();
    s.get_mut(again).unwrap().insert(0, "# new\n").unwrap();
    assert!(s.snapshot_all(WAIT));
    s.close(again).unwrap();
    // A clean document leaves nothing.
    let clean = s.open(&file).unwrap();
    s.close_keeping(clean, held.join("kept-2.snap")).unwrap();
    drop(s);
    let r = recovery::read(&kept).expect("the kept text is on disk");
    assert_eq!(r.text, "# latest\n# first\ndefmodule A do\nend\n");
    assert_eq!(r.path.as_deref(), Some(file.as_path()));
    assert!(
        recovery::scan(&dir).unwrap().is_empty(),
        "its own snapshot is gone"
    );
    assert_eq!(recovery::scan(&held).unwrap().len(), 1);
}

/// Two open documents of one path (a tab kept after Move to Trash, and a tab of a file made
/// again at that path, which the editor opens as a document of its own) each keep their own
/// snapshot. They used to share one file: the latest write won, so a crash lost the other's
/// text, and closing the kept one deleted the open tab's snapshot.
#[test]
fn two_documents_of_one_path_keep_their_own_snapshots() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let held = tmp.path().join("held");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let kept = s.open(&file).unwrap();
    s.get_mut(kept).unwrap().insert(0, "# kept tab\n").unwrap();
    let open = s.open_file(ide_doc::LoadedFile::read(&file).unwrap());
    s.get_mut(open).unwrap().insert(0, "# open tab\n").unwrap();
    assert!(s.snapshot_all(WAIT));
    let mut texts: Vec<String> = recovery::scan(&dir)
        .unwrap()
        .into_iter()
        .map(|(_, r)| r.unwrap().text)
        .collect();
    texts.sort();
    assert_eq!(
        texts,
        [
            "# kept tab\ndefmodule A do\nend\n",
            "# open tab\ndefmodule A do\nend\n"
        ],
        "one snapshot overwrote the other"
    );
    // The kept tab's Undo ends: the open tab's snapshot stays.
    s.close_keeping(kept, held.join("kept-1.snap")).unwrap();
    // Dropping the store waits for the snapshot writer; the open tab is still unsaved.
    drop(s);
    let left = recovery::scan(&dir).unwrap();
    assert_eq!(
        left.len(),
        1,
        "closing the kept tab deleted the open tab's snapshot"
    );
    assert_eq!(
        left[0].1.as_ref().unwrap().text,
        "# open tab\ndefmodule A do\nend\n"
    );
    assert_eq!(recovery::scan(&held).unwrap().len(), 1);
}

/// A kept text whose target cannot be written (here its folder is a file) is written to the
/// store's own folder instead, under a name no document uses, so the next start offers it.
/// Before, the write failed silently and the text, already out of the store, was gone.
#[test]
fn a_kept_text_survives_an_unwritable_target() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let blocked = tmp.path().join("held");
    fs::write(&blocked, "not a folder").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&file).unwrap();
    // Typed just before the close: no snapshot of its own yet.
    s.get_mut(id).unwrap().insert(0, "# just typed\n").unwrap();
    s.close_keeping(id, blocked.join("kept-1.snap")).unwrap();
    drop(s);
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1, "the kept text was lost");
    assert_eq!(
        found[0].1.as_ref().unwrap().text,
        "# just typed\ndefmodule A do\nend\n"
    );
}

#[test]
fn close_deletes_snapshot_and_snapshot_all() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.create("draft");
    assert!(s.snapshot_all(WAIT));
    assert_eq!(recovery::scan(&dir).unwrap().len(), 1);
    s.close(id).unwrap();
    drop(s);
    assert!(recovery::scan(&dir).unwrap().is_empty());
    // Torn or foreign files are reported, not restored.
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("0000000000000001.snap"),
        "iridis-recovery 1\nversion 1\n\nxx",
    )
    .unwrap();
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].1.is_err());
}

/// Hardening batch AF (ADR 1331): more dirty documents than the writer's queue holds (a
/// project-wide replace) are all written by one `snapshot_all`. It ran one tick, which queued
/// 16 and left the rest for a tick that never came at a system end, and reported success.
#[test]
fn snapshot_all_writes_every_dirty_document_past_the_queue() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    for n in 0..40 {
        s.create(&format!("draft {n}\n"));
    }
    let all = s.snapshot_all(WAIT);
    let on_disk = recovery::scan(&dir).unwrap().len();
    assert_eq!(
        (all, on_disk),
        (true, 40),
        "snapshot_all said {all}; {on_disk} of 40 on disk"
    );
}

/// A snapshot that cannot be written (its folder gone, a full disk) is not reported as
/// written (ADR 1332): the system end would log the text as kept when it is not.
#[test]
fn snapshot_all_reports_a_write_that_failed() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    s.create("draft\n");
    fs::remove_dir_all(&dir).unwrap();
    assert!(
        !s.snapshot_all(WAIT),
        "snapshot_all said the text was written; on disk: {}",
        dir.exists()
    );
}

/// `snapshot_all` waits at most its timeout, however many writes are slow (ADR 1333): a
/// write already in flight made it wait twice, once before and once after queueing the rest.
#[cfg(unix)]
#[test]
fn snapshot_all_waits_at_most_its_timeout() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let a = s.create("a\n");
    assert!(s.snapshot_all(WAIT));
    let (_, first) = recovery::scan(&dir).unwrap().remove(0);
    let name = first.unwrap().file;
    // The next write of `a` hangs: its temporary name is a FIFO nobody reads yet.
    let mut fifo = name.as_os_str().to_owned();
    fifo.push(".tmp");
    let fifo = std::path::PathBuf::from(fifo);
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    s.get_mut(a).unwrap().insert(0, "more ").unwrap();
    s.set_recovery_policy(RecoveryPolicy {
        idle_ticks: 0,
        max_ticks: 0,
    });
    s.tick(); // `a`'s write is in flight, and hangs
    s.create("b\n");
    let timeout = Duration::from_millis(500);
    let t0 = std::time::Instant::now();
    let all = s.snapshot_all(timeout);
    let took = t0.elapsed();
    // Unblock the writer (a reader takes what it writes) so the store can be dropped.
    let reader = std::thread::spawn(move || fs::read(&fifo));
    drop(s);
    let _ = reader.join();
    assert!(!all, "a write still hanging is not written");
    assert!(
        took < Duration::from_millis(900),
        "snapshot_all({timeout:?}) took {took:?}"
    );
}

/// Hardening batch AI (ADR 1360): a dirty document whose file was moved (a rename in the file
/// tree, a module move) keeps its snapshot current: the snapshot names the new path, so the
/// next start offers the text for the file where it now is. `set_path` changed the path but
/// not the snapshot, which still named the old file: triage offered it as deleted since, and
/// Restore made the old file again.
#[test]
fn a_moved_document_snapshot_names_its_new_path() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let from = tmp.path().join("a.ex");
    let to = tmp.path().join("b.ex");
    fs::write(&from, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&from).unwrap();
    s.get_mut(id).unwrap().insert(0, "# unsaved\n").unwrap();
    assert!(s.snapshot_all(WAIT));
    fs::rename(&from, &to).unwrap();
    s.get_mut(id).unwrap().set_path(Some(to.clone()));
    // The next ticks (or a system end's snapshot_all) write the moved document again.
    s.tick();
    s.tick();
    assert!(s.snapshot_all(WAIT));
    drop(s);
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1, "one snapshot for the document: {found:?}");
    let rec = found[0].1.as_ref().unwrap();
    assert_eq!(
        rec.path.as_deref(),
        Some(to.as_path()),
        "snapshot path after move = {:?} (doc now at {:?})",
        rec.path,
        to
    );
    assert_eq!(rec.text, "# unsaved\ndefmodule A do\nend\n");
    assert!(
        !rec.disk_changed().unwrap(),
        "a rename keeps the file's stamp"
    );
}

/// Hardening batch AI (ADR 1361): a save that finishes after the document's snapshot was
/// written (a system end keeps the text first, then lets the save in flight finish) has the
/// snapshot written again with the saved file's stamp. It kept the stamp from before the save,
/// so the next start said the file changed on disk since, though only Iridis's own save had
/// changed it.
#[test]
fn a_save_finished_after_the_snapshot_leaves_no_disk_change() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&file).unwrap();
    s.get_mut(id).unwrap().insert(0, "# saved\n").unwrap();
    // Ctrl+S: the save is captured here and runs later.
    let job = s.get(id).unwrap().save_job().unwrap();
    // Typing goes on while the save runs.
    s.get_mut(id).unwrap().insert(0, "# typed after\n").unwrap();
    // The system end keeps the text first...
    assert!(s.snapshot_all(WAIT));
    // ...then the save in flight finishes and is recorded...
    let done = job.run().unwrap();
    assert!(matches!(
        s.get_mut(id).unwrap().finish_save(done),
        Finished::Saved
    ));
    assert!(s.get(id).unwrap().is_dirty(), "typed after the save");
    // ...and the snapshots are written again.
    assert!(s.snapshot_all(WAIT));
    drop(s);
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    let rec = found[0].1.as_ref().unwrap();
    assert_eq!(rec.text, "# typed after\n# saved\ndefmodule A do\nend\n");
    assert_eq!(
        rec.disk_changed().ok(),
        Some(false),
        "disk_changed after Iridis's own save"
    );
}

/// Hardening batch AI (ADR 1362): a snapshot write of an older version that failed just
/// before `snapshot_all` (the folder briefly unwritable) does not stop the current version
/// from being written. The failure was recorded per document, so the current text was never
/// tried, and the system end logged it as not written.
#[test]
fn snapshot_all_retries_at_the_current_version_after_an_older_write_failed() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let a = s.create("a\n");
    assert!(s.snapshot_all(WAIT));
    let (_, first) = recovery::scan(&dir).unwrap().remove(0);
    let name = first.unwrap().file;
    // The next write fails: its temporary name is a folder.
    let mut tmp_name = name.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let blocker = std::path::PathBuf::from(tmp_name);
    fs::create_dir(&blocker).unwrap();
    s.get_mut(a).unwrap().insert(0, "older ").unwrap();
    s.set_recovery_policy(RecoveryPolicy {
        idle_ticks: 0,
        max_ticks: 0,
    });
    s.tick(); // the older version's write is queued, and fails
    std::thread::sleep(Duration::from_millis(500));
    fs::remove_dir(&blocker).unwrap();
    s.get_mut(a).unwrap().insert(0, "current ").unwrap();
    let all = s.snapshot_all(WAIT);
    drop(s);
    let text = recovery::scan(&dir).unwrap().remove(0).1.unwrap().text;
    assert_eq!(
        (all, text.as_str()),
        (true, "current older a\n"),
        "the current version was not written after an older one failed"
    );
}

/// Hardening batch AI (ADR 1364): a kept text (`close_keeping`) counts as kept only once the
/// writer acknowledged it: one whose target and fallback cannot be written is reported as
/// failed, and `snapshot_all` waits for those still queued. The system end counted a kept tab
/// when it was queued.
#[test]
fn a_held_text_counts_only_once_written() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let file = tmp.path().join("a.ex");
    fs::write(&file, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let ok = s.open(&file).unwrap();
    s.get_mut(ok).unwrap().insert(0, "# kept\n").unwrap();
    let lost = s.create("no room for it\n");
    s.close_keeping(ok, tmp.path().join("held/kept-1.snap"))
        .unwrap();
    assert!(s.snapshot_all(WAIT), "the kept text is waited for");
    assert_eq!(
        s.held(),
        ide_doc::Held {
            queued: 1,
            written: 1,
            failed: 0
        }
    );
    // Neither the target (its folder is a file) nor the fallback (the store's own folder,
    // gone) can be written.
    let blocked = tmp.path().join("blocked");
    fs::write(&blocked, "not a folder").unwrap();
    fs::remove_dir_all(&dir).unwrap();
    fs::write(&dir, "not a folder either").unwrap();
    s.close_keeping(lost, blocked.join("kept-2.snap")).unwrap();
    s.snapshot_all(WAIT);
    assert_eq!(
        s.held(),
        ide_doc::Held {
            queued: 2,
            written: 1,
            failed: 1
        },
        "a kept text that could not be written counted as kept"
    );
}

/// A clean document closed at a system end never waits for room in the writer's queue (ADR
/// 1363): with the writer stuck, `close_without_waiting` returns at once.
#[cfg(unix)]
#[test]
fn close_without_waiting_does_not_wait_for_a_stuck_writer() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let stuck = s.create("stuck\n");
    assert!(s.snapshot_all(WAIT));
    let (_, first) = recovery::scan(&dir).unwrap().remove(0);
    let mut fifo = first.unwrap().file.into_os_string();
    fifo.push(".tmp");
    let fifo = std::path::PathBuf::from(fifo);
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    s.get_mut(stuck).unwrap().insert(0, "more ").unwrap();
    s.set_recovery_policy(RecoveryPolicy {
        idle_ticks: 0,
        max_ticks: 0,
    });
    s.tick(); // `stuck`'s write hangs on the FIFO
    // More clean documents with snapshots than the queue (16) holds.
    let mut clean = Vec::new();
    for n in 0..40 {
        let id = s.create(&format!("draft {n}\n"));
        clean.push(id);
    }
    s.tick();
    for id in &clean {
        let d = s.get_mut(*id).unwrap();
        let len = d.len();
        d.replace(0..len, "").unwrap();
        d.refresh_dirty();
    }
    let t0 = std::time::Instant::now();
    for id in clean {
        s.close_without_waiting(id);
    }
    let took = t0.elapsed();
    let reader = std::thread::spawn(move || fs::read(&fifo));
    drop(s);
    let _ = reader.join();
    assert!(took < Duration::from_secs(1), "closing took {took:?}");
}

/// Hardening batch AK (ADR 1380): Ctrl+S writes `a.ex`, then the file is moved to `b.ex`
/// (a module rename, Rename… in Files, `git mv` seen by the watcher) before the save's result
/// reaches the document. `finish_save` took the save's path for a Save As and put the
/// document back on `a.ex`: the snapshot named the deleted file, the next save wrote it again.
#[test]
fn a_save_finished_after_its_file_moved_keeps_the_new_path() {
    let tmp = common::TempDir::new();
    let dir = tmp.path().join("rec");
    let from = tmp.path().join("a.ex");
    let to = tmp.path().join("b.ex");
    fs::write(&from, "defmodule A do\nend\n").unwrap();
    let mut s = DocStore::with_recovery(&dir).unwrap();
    let id = s.open(&from).unwrap();
    s.get_mut(id).unwrap().insert(0, "# saved\n").unwrap();
    let job = s.get(id).unwrap().save_job().unwrap();
    let done = job.run().unwrap();
    // The move lands between the write and its result.
    fs::rename(&from, &to).unwrap();
    s.get_mut(id).unwrap().set_path(Some(to.clone()));
    // Nothing is recorded: the same save is to be put where the file is now...
    let Finished::Moved(again) = s.get_mut(id).unwrap().finish_save(done) else {
        panic!("a save that ended after its file moved was taken as saved");
    };
    assert_eq!(again.path(), to.as_path());
    // ...where the move took the saved bytes: nothing is written, the save is recorded.
    let before = fs::metadata(&to).unwrap().modified().unwrap();
    let done = again.run().unwrap();
    assert_eq!(
        fs::metadata(&to).unwrap().modified().unwrap(),
        before,
        "b.ex rewritten"
    );
    assert!(matches!(
        s.get_mut(id).unwrap().finish_save(done),
        Finished::Saved
    ));
    let d = s.get(id).unwrap();
    assert_eq!(
        d.path(),
        Some(to.as_path()),
        "doc path after finish_save: {:?}",
        d.path()
    );
    assert!(!d.is_dirty(), "the saved text is in b.ex");
    assert_eq!(d.check_disk().unwrap(), Some(ide_doc::DiskState::Unchanged));
    assert!(!from.exists(), "a.ex was made again");
    // Typing after the save: the snapshot names b.ex.
    s.get_mut(id).unwrap().insert(0, "# typed\n").unwrap();
    assert!(s.snapshot_all(WAIT));
    drop(s);
    let found = recovery::scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    let rec = found[0].1.as_ref().unwrap();
    assert_eq!(rec.path.as_deref(), Some(to.as_path()), "snapshot path");
    assert_eq!(rec.disk_changed().ok(), Some(false));
    assert!(!from.exists(), "a.ex was made again");
}
