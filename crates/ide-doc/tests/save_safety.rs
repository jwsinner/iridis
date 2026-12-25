//! Save-path integrity (hardening batch H, ADR 1070, 1071): a save that cannot finish leaves
//! the file as it was; a save through a symbolic link writes the link's target; hard links,
//! modes and extended attributes survive; a read-only file is refused; overlapping saves of
//! one document never leave the older text on disk; a read caught mid-write is never
//! stamped "unchanged".

// Most cases need Unix permissions, links or rlimits; their helpers are unused elsewhere.
#![cfg_attr(not(unix), allow(unused_imports, dead_code))]
#![allow(clippy::disallowed_macros, clippy::disallowed_types)] // HOT-OK: tests only

mod common;

use std::fs;
use std::path::Path;

use ide_doc::{DiskState, DocStore, Finished, LoadedFile, SaveError};

/// Runs `body` in a child copy of this test binary (only test `name`, one thread), for
/// process-wide state such as `RLIMIT_FSIZE` that must not leak into the other tests.
#[cfg(unix)]
fn in_child(name: &str, body: impl FnOnce()) {
    const VAR: &str = "IDE_DOC_SAVE_SAFETY_CHILD";
    if std::env::var(VAR).as_deref() == Ok(name) {
        body();
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(VAR, name)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "child failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "the child ran no test"
    );
}

/// Limits the size of any file this process writes to `bytes` (a stand-in for a full disk
/// or a quota that needs no privileges), with SIGXFSZ ignored so the write fails with EFBIG.
#[cfg(unix)]
fn limit_file_size(bytes: u64) {
    // SAFETY: plain libc calls with valid arguments, in a single-threaded child process.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        let lim = libc::rlimit {
            rlim_cur: bytes as libc::rlim_t,
            rlim_max: libc::RLIM_INFINITY,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lim), 0);
    }
}

fn open_and_edit(p: &Path, text: &str) -> (DocStore, ide_doc::DocId) {
    let mut s = DocStore::new();
    let id = s.open(p).unwrap();
    let d = s.get_mut(id).unwrap();
    let n = d.len();
    d.replace(0..n, text).unwrap();
    (s, id)
}

/// VSC-02 / JB-01: the probe shrank an 88,000-byte file to 32,768 bytes of the new text.
#[cfg(unix)]
#[test]
fn a_save_that_does_not_fit_keeps_the_original() {
    in_child("a_save_that_does_not_fit_keeps_the_original", || {
        let dir = common::TempDir::new();
        let p = dir.path().join("big.ex");
        let original = "o".repeat(88_000);
        fs::write(&p, &original).unwrap();
        let (mut s, id) = open_and_edit(&p, &"n".repeat(90_000));
        limit_file_size(32_768);
        let r = s.get_mut(id).unwrap().save();
        match &r {
            Err(SaveError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::FileTooLarge),
            other => panic!("expected an I/O error, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), original, "original intact");
        assert!(s.get(id).unwrap().is_dirty(), "the buffer stays dirty");
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "no temporary file left behind");
    });
}

/// VSC-03 / JB-08: saving through a link replaced the link with a regular file.
#[cfg(unix)]
#[test]
fn a_save_through_a_symlink_writes_the_target() {
    let dir = common::TempDir::new();
    let real_dir = dir.path().join("dotfiles");
    fs::create_dir_all(&real_dir).unwrap();
    let real = real_dir.join("real.exs");
    let link = dir.path().join("link.exs");
    fs::write(&real, "old\n").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let (mut s, id) = open_and_edit(&link, "new\n");
    s.get_mut(id).unwrap().save().unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "new\n");
    assert_eq!(
        s.get(id).unwrap().check_disk().unwrap(),
        Some(DiskState::Unchanged)
    );
    // A relative link, two hops.
    let hop = dir.path().join("hop.exs");
    std::os::unix::fs::symlink("link.exs", &hop).unwrap();
    let (mut s, id) = open_and_edit(&hop, "newer\n");
    s.get_mut(id).unwrap().save().unwrap();
    assert!(fs::symlink_metadata(&hop).unwrap().file_type().is_symlink());
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "newer\n");
}

/// A dangling link: saving creates the target (as writing through the link would), and the
/// link stays a link.
#[cfg(unix)]
#[test]
fn a_save_as_through_a_dangling_symlink_creates_the_target() {
    let dir = common::TempDir::new();
    let real = dir.path().join("missing.exs");
    let link = dir.path().join("link.exs");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut s = DocStore::new();
    let id = s.create("made\n");
    let d = s.get_mut(id).unwrap();
    let done = d.save_as_job(&link).unwrap().force().run().unwrap();
    assert!(matches!(d.finish_save(done), Finished::Saved));
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "made\n");
}

/// JB-16: a file with two names keeps both in step (written in place after a full copy
/// proved the new text fits).
#[cfg(unix)]
#[test]
fn a_hard_linked_file_keeps_every_name() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = common::TempDir::new();
    let a = dir.path().join("a.ex");
    let b = dir.path().join("b.ex");
    fs::write(&a, "a long original text\n").unwrap();
    fs::hard_link(&a, &b).unwrap();
    let ino = fs::metadata(&a).unwrap().ino();
    let (mut s, id) = open_and_edit(&a, "short\n");
    s.get_mut(id).unwrap().save().unwrap();
    assert_eq!(fs::read_to_string(&a).unwrap(), "short\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "short\n");
    assert_eq!(fs::metadata(&a).unwrap().ino(), ino, "same inode");
    assert_eq!(fs::metadata(&a).unwrap().nlink(), 2);
    assert_eq!(
        s.get(id).unwrap().check_disk().unwrap(),
        Some(DiskState::Unchanged)
    );
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 2, "no temporary file left behind");
}

/// The mode and a `user.*` extended attribute survive the rename.
#[cfg(target_os = "linux")]
#[test]
fn mode_and_extended_attributes_survive_a_save() {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = common::TempDir::new();
    let p = dir.path().join("run.sh");
    fs::write(&p, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).unwrap();
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: valid C strings and buffer.
    let set = unsafe {
        libc::setxattr(
            c.as_ptr(),
            c"user.iridis-test".as_ptr(),
            b"1".as_ptr().cast(),
            1,
            0,
        )
    };
    let xattrs = set == 0;
    let (mut s, id) = open_and_edit(&p, "#!/bin/sh\necho hi\n");
    s.get_mut(id).unwrap().save().unwrap();
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o7777,
        0o750
    );
    if xattrs {
        let mut buf = [0u8; 8];
        // SAFETY: valid C strings and buffer.
        let n = unsafe {
            libc::getxattr(
                c.as_ptr(),
                c"user.iridis-test".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        assert_eq!(n, 1, "the xattr survived");
        assert_eq!(buf[0], b'1');
    } else {
        eprintln!("user xattrs not supported here: mode checked only");
    }
}

/// JB-15: a write-protected file is refused, not replaced.
#[cfg(unix)]
#[test]
fn a_read_only_file_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = common::TempDir::new();
    let p = dir.path().join("ro.ex");
    fs::write(&p, "ro\n").unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();
    let (mut s, id) = open_and_edit(&p, "changed\n");
    match s.get_mut(id).unwrap().save() {
        Err(SaveError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied),
        other => panic!("expected a permission error, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&p).unwrap(), "ro\n");
    assert!(s.get(id).unwrap().is_dirty());
}

/// A read-only folder: no temporary file can be made next to the file, so the save fails
/// and the file is untouched (it is never rewritten in place without a full copy first).
#[cfg(unix)]
#[test]
fn a_read_only_folder_fails_the_save_and_keeps_the_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = common::TempDir::new();
    let sub = dir.path().join("locked");
    fs::create_dir_all(&sub).unwrap();
    let p = sub.join("a.ex");
    fs::write(&p, "original\n").unwrap();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
    let probe = sub.join("probe");
    if fs::write(&probe, "").is_ok() {
        // Running as root: permissions are not enforced, nothing to test.
        let _ = fs::remove_file(&probe);
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let (mut s, id) = open_and_edit(&p, "new\n");
    let r = s.get_mut(id).unwrap().save();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(r, Err(SaveError::Io(_))), "{r:?}");
    assert_eq!(fs::read_to_string(&p).unwrap(), "original\n");
}

/// VSC-01 P3: job A (Ctrl+S), typing, job B, then A runs and B runs. B used to fail with a
/// false "changed on disk": A's write is the document's own.
#[test]
fn sequential_saves_captured_before_either_ran_do_not_conflict() {
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    fs::write(&p, "one\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.insert(0, "a").unwrap();
    let a = d.save_job().unwrap();
    d.insert(0, "b").unwrap();
    let b = d.save_job().unwrap();
    let done_a = a.run().unwrap();
    let done_b = b.run().unwrap();
    assert!(matches!(d.finish_save(done_a), Finished::Saved));
    assert!(matches!(d.finish_save(done_b), Finished::Saved));
    assert_eq!(fs::read_to_string(&p).unwrap(), "baone\n");
    assert!(!d.is_dirty());
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
}

/// VSC-01 P4 / JB-02, made deterministic: the newer save (B) ends first, then the older one
/// (A) runs. A must not put the older text back, and finishing them in either order leaves
/// the stamp on B.
#[test]
fn an_older_save_that_ends_last_does_not_overwrite_a_newer_one() {
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    fs::write(&p, "x\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..1, "older").unwrap();
    let a = d.save_job().unwrap();
    d.replace(0..d.len(), "newer\n").unwrap();
    let b = d.save_job().unwrap();
    let done_b = b.run().unwrap();
    let done_a = a.run().unwrap();
    assert_eq!(fs::read_to_string(&p).unwrap(), "newer\n");
    assert!(matches!(d.finish_save(done_b), Finished::Saved));
    assert!(matches!(d.finish_save(done_a), Finished::Saved));
    assert!(!d.is_dirty(), "the buffer is what is on disk");
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
}

/// VSC-01 P4 / JB-02 stress: two saves of one document on two threads, 300 rounds with
/// different sizes. The disk always ends with the newer text, both report success, and
/// no temporary file is left.
#[test]
fn concurrent_saves_of_one_document_stress() {
    let dir = common::TempDir::new();
    let p = dir.path().join("race.ex");
    let mut bad = Vec::new();
    for i in 0..300 {
        fs::write(&p, "x\n").unwrap();
        let mut s = DocStore::new();
        let id = s.open(&p).unwrap();
        let d = s.get_mut(id).unwrap();
        d.replace(0..1, &"A".repeat(200_000 + i)).unwrap();
        let j1 = d.save_job().unwrap();
        d.replace(0..d.len(), "B\n").unwrap();
        let j2 = d.save_job().unwrap();
        let go = std::sync::Arc::new(std::sync::Barrier::new(2));
        let g = go.clone();
        let t1 = std::thread::spawn(move || {
            g.wait();
            j1.run()
        });
        go.wait();
        let r2 = j2.run();
        let r1 = t1.join().unwrap();
        let disk = fs::read(&p).unwrap();
        match (r1, r2) {
            (Ok(a), Ok(b)) => {
                assert!(matches!(d.finish_save(a), Finished::Saved));
                assert!(matches!(d.finish_save(b), Finished::Saved));
            }
            (a, b) => bad.push(format!("round {i}: {:?} / {:?}", a.err(), b.err())),
        }
        if disk != b"B\n" {
            bad.push(format!("round {i}: disk has {} bytes", disk.len()));
        }
        if d.is_dirty() || d.check_disk().unwrap() != Some(DiskState::Unchanged) {
            bad.push(format!("round {i}: stamp out of step"));
        }
    }
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 1, "temporary files left: {left:?}");
    assert!(
        bad.is_empty(),
        "{} bad rounds: {:?}",
        bad.len(),
        &bad[..bad.len().min(5)]
    );
}

/// VSC-06: a file rewritten in place while it is read. Every read's stamp describes the
/// bytes actually read, so a partial read is never "unchanged" once the writer is done.
#[test]
fn a_read_caught_mid_write_is_never_stamped_unchanged() {
    let dir = common::TempDir::new();
    let p = dir.path().join("big.ex");
    let full = "x".repeat(8 << 20);
    fs::write(&p, &full).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (p, stop, full) = (p.clone(), stop.clone(), full.clone());
        std::thread::spawn(move || {
            use std::io::Write as _;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let mut f = fs::File::create(&p).unwrap(); // truncate, then write in chunks
                for c in full.as_bytes().chunks(64 << 10) {
                    f.write_all(c).unwrap();
                }
            }
        })
    };
    let mut reads = Vec::new();
    for _ in 0..200 {
        if let Ok(f) = LoadedFile::read(&p) {
            reads.push(f);
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    // The writer is done: the file is complete and its mtime no longer moves.
    let mut bad = 0;
    let mut partial = 0;
    for f in &reads {
        let st = f.stamp().unwrap();
        assert_eq!(st.len, f.text().len() as u64, "stamp length = bytes read");
        assert_eq!(st.hash, ide_doc::content_hash(f.text().as_bytes()));
        if f.text().len() != full.len() {
            partial += 1;
            if ide_doc::disk_state(&p, &st).unwrap() == DiskState::Unchanged {
                bad += 1;
            }
        }
    }
    eprintln!("{} reads, {partial} partial", reads.len());
    assert_eq!(bad, 0, "partial reads stamped unchanged");
}

/// VSC-01, driven by a hook rather than timing: save A is held just before its rename
/// while save B (newer) starts on another thread. B must wait for A (one save in flight per
/// document), then write; the disk ends with B and neither reports a conflict.
#[test]
fn a_save_waits_for_the_one_in_flight() {
    use ide_write::fault::{self, Fault};
    use std::sync::mpsc;
    let dir = common::TempDir::new();
    let p = dir.path().join("held.ex");
    fs::write(&p, "x\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..1, "A").unwrap();
    let a = d.save_job().unwrap();
    d.replace(0..d.len(), "B\n").unwrap();
    let b = d.save_job().unwrap();

    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release, release_rx) = mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    let entered_tx = std::sync::Mutex::new(entered_tx);
    let held = std::sync::atomic::AtomicBool::new(false);
    fault::inject(
        &p,
        Fault::BeforeRename(std::sync::Arc::new(move || {
            // Hold only the first write to reach the rename (A's).
            if !held.swap(true, std::sync::atomic::Ordering::SeqCst) {
                entered_tx.lock().unwrap().send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
            }
        })),
    );
    let ta = std::thread::spawn(move || a.run());
    entered.recv().unwrap(); // A is inside its write
    let (b_done_tx, b_done) = mpsc::channel();
    let tb = std::thread::spawn(move || {
        let r = b.run();
        b_done_tx.send(()).unwrap();
        r
    });
    // B cannot finish while A holds the document's save: it waits however long A takes.
    assert!(
        b_done
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err(),
        "B finished while A was still writing"
    );
    assert_eq!(
        fs::read_to_string(&p).unwrap(),
        "x\n",
        "nothing renamed yet"
    );
    release.send(()).unwrap();
    let ra = ta.join().unwrap().unwrap();
    let rb = tb.join().unwrap().unwrap();
    fault::clear(&p);
    assert_eq!(fs::read_to_string(&p).unwrap(), "B\n");
    assert!(matches!(d.finish_save(rb), Finished::Saved));
    assert!(matches!(d.finish_save(ra), Finished::Saved));
    assert!(!d.is_dirty());
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
}

/// Waiting for a save in flight (window close) runs the same job again: it writes nothing
/// when that version is already on disk, and still conflicts if the file changed since.
#[cfg(unix)]
#[test]
fn running_a_finished_save_again_writes_nothing() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = common::TempDir::new();
    let p = dir.path().join("a.ex");
    fs::write(&p, "x\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&p).unwrap();
    let d = s.get_mut(id).unwrap();
    d.insert(0, "y").unwrap();
    let job = d.save_job().unwrap();
    let first = job.clone().run().unwrap();
    let ino = fs::metadata(&p).unwrap().ino();
    let again = job.clone().run().unwrap();
    assert_eq!(fs::metadata(&p).unwrap().ino(), ino, "not rewritten");
    assert_eq!(again.stamp(), first.stamp());
    assert!(matches!(d.finish_save(again), Finished::Saved));
    assert!(!d.is_dirty());
    fs::write(&p, "someone else\n").unwrap();
    assert!(matches!(job.run(), Err(SaveError::Conflict { .. })));
}

/// JB-04 (ADR 1072): on a file system with whole-second times (FAT, exFAT, HFS+, many SMB
/// shares) a same-length change within the same second keeps the length and the time. The
/// stamp must not be trusted on (length, time) alone there: the bytes are compared.
#[test]
fn a_same_length_change_with_a_coarse_time_is_seen() {
    let dir = common::TempDir::new();
    let p = dir.path().join("coarse.ex");
    fs::write(&p, "defmodule A do end\n").unwrap();
    let second = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(second)
        .unwrap();
    let stamp = LoadedFile::read(&p).unwrap().stamp().unwrap();
    assert_eq!(stamp.modified, Some(second));
    // Another program rewrites it to the same length within that second.
    fs::write(&p, "defmodule B do end\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(second)
        .unwrap();
    assert!(
        matches!(
            ide_doc::disk_state(&p, &stamp).unwrap(),
            DiskState::Modified(_)
        ),
        "a same-length change hidden by a whole-second time"
    );
}

/// Hardening batch AK (ADR 1380): the file is moved while its save is inside the write,
/// after the conflict check and before the rename (held there by a hook). The rename then
/// makes `a.ex` again next to the moved `b.ex`, which keeps the text from before the save.
/// The document must end at `b.ex` with the saved text. The stray `a.ex` goes to the app's
/// trash (`strays.rs`); this test binary sets none, so it is left and reported, never
/// removed outright (hardening batch AM, ADR 1400).
#[test]
fn a_save_written_after_its_file_moved_reports_the_stray_it_cannot_put_away() {
    use ide_write::fault::{self, Fault};
    let dir = common::TempDir::new();
    let from = dir.path().join("a.ex");
    let to = dir.path().join("b.ex");
    fs::write(&from, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&from).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..d.len(), "saved\n").unwrap();
    let job = d.save_job().unwrap();
    let (a, b) = (from.clone(), to.clone());
    let once = std::sync::atomic::AtomicBool::new(false);
    fault::inject(
        &from,
        Fault::BeforeRename(std::sync::Arc::new(move || {
            if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                fs::rename(&a, &b).unwrap();
            }
        })),
    );
    let done = job.run().unwrap();
    fault::clear(&from);
    d.set_path(Some(to.clone()));
    assert!(from.exists(), "the save made a.ex again");
    let Finished::Moved(again) = d.finish_save(done) else {
        panic!("a save that wrote the old path was taken as saved");
    };
    assert_eq!(
        fs::read_to_string(&to).unwrap(),
        "old\n",
        "the move took the old text"
    );
    let done = again.run().unwrap();
    assert_eq!(done.stray_left(), Some(from.as_path()), "no trash: left");
    assert!(matches!(d.finish_save(done), Finished::Saved));
    assert_eq!(d.path(), Some(to.as_path()), "doc path after finish_save");
    assert_eq!(fs::read_to_string(&to).unwrap(), "saved\n", "b.ex");
    assert_eq!(fs::read_to_string(&from).unwrap(), "saved\n", "a.ex kept");
    assert!(!d.is_dirty());
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
}

/// ADR 1380: the file moved before its save ran, so the save found the old path gone ("was
/// deleted on disk") and wrote nothing. The same save goes to the moved file; text typed
/// meanwhile stays unsaved.
#[test]
fn a_save_that_ran_after_its_file_moved_is_made_where_the_file_is() {
    let dir = common::TempDir::new();
    let from = dir.path().join("a.ex");
    let to = dir.path().join("b.ex");
    fs::write(&from, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&from).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..d.len(), "saved\n").unwrap();
    let job = d.save_job().unwrap();
    d.insert(0, "# typed\n").unwrap();
    fs::rename(&from, &to).unwrap();
    d.set_path(Some(to.clone()));
    let r = job.clone().run();
    assert!(
        matches!(r, Err(SaveError::Conflict { current: None })),
        "{r:?}"
    );
    assert!(!from.exists());
    let again = d.save_job_after_move(&job).expect("the file moved");
    assert!(
        d.save_job_after_move(&again).is_none(),
        "already where the file is"
    );
    let done = again.run().unwrap();
    assert!(matches!(d.finish_save(done), Finished::Saved));
    assert_eq!(fs::read_to_string(&to).unwrap(), "saved\n");
    assert!(!from.exists(), "a.ex was made again");
    assert!(d.is_dirty(), "typed after Ctrl+S");
    assert_eq!(d.check_disk().unwrap(), Some(DiskState::Unchanged));
}

/// ADR 1380: a Save As still takes its new path, and leaves the old file alone.
#[test]
fn a_save_as_still_moves_the_document() {
    let dir = common::TempDir::new();
    let from = dir.path().join("a.ex");
    let to = dir.path().join("c.ex");
    fs::write(&from, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&from).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..d.len(), "saved\n").unwrap();
    // An earlier save to a.ex, so the document's last write is there.
    d.save().unwrap();
    d.insert(0, "# more\n").unwrap();
    let done = d.save_as_job(&to).unwrap().run().unwrap();
    assert!(matches!(d.finish_save(done), Finished::Saved));
    assert_eq!(d.path(), Some(to.as_path()));
    assert_eq!(
        fs::read_to_string(&from).unwrap(),
        "saved\n",
        "a.ex left alone"
    );
    assert_eq!(fs::read_to_string(&to).unwrap(), "# more\nsaved\n");
    assert!(!d.is_dirty());
}

/// ADR 1380: a file someone makes at the old path after the save's stray is not ours, and
/// is never removed.
#[test]
fn a_file_made_at_the_old_path_since_is_not_removed() {
    use ide_write::fault::{self, Fault};
    let dir = common::TempDir::new();
    let from = dir.path().join("a.ex");
    let to = dir.path().join("b.ex");
    fs::write(&from, "old\n").unwrap();
    let mut s = DocStore::new();
    let id = s.open(&from).unwrap();
    let d = s.get_mut(id).unwrap();
    d.replace(0..d.len(), "saved\n").unwrap();
    let job = d.save_job().unwrap();
    let (a, b) = (from.clone(), to.clone());
    let once = std::sync::atomic::AtomicBool::new(false);
    fault::inject(
        &from,
        Fault::BeforeRename(std::sync::Arc::new(move || {
            if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                fs::rename(&a, &b).unwrap();
            }
        })),
    );
    let done = job.run().unwrap();
    fault::clear(&from);
    d.set_path(Some(to.clone()));
    // Someone writes a.ex (the same text) after the stray was made.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&from, "saved\n").unwrap();
    let Finished::Moved(again) = d.finish_save(done) else {
        panic!("taken as saved");
    };
    let done = again.run().unwrap();
    assert!(matches!(d.finish_save(done), Finished::Saved));
    assert_eq!(fs::read_to_string(&to).unwrap(), "saved\n");
    assert_eq!(fs::read_to_string(&from).unwrap(), "saved\n", "a.ex kept");
}
