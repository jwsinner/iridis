//! Startup recovery of unsaved text (G7, ADR 0152): snapshots a previous session left behind.
//!
//! `ide-doc` writes a snapshot of every dirty document to `<data>/recovery/` about once a
//! second and deletes it when the document is saved or closed clean, so a snapshot that is
//! still there at startup is text the user never saved (a crash, a kill, a power cut).
//!
//! [`start`] runs on a plain thread from `main()`, before the UI exists, so nothing here
//! touches the UI thread:
//!
//! 1. Every readable snapshot whose text equals its file on disk is deleted: nothing would be
//!    lost (the user saved elsewhere, or undid back to the saved text).
//! 2. The rest move to `<data>/recovery/held/` before this session's store can write a
//!    snapshot under the same name (snapshot names derive from the file's path), so editing
//!    that file again cannot overwrite the text waiting for a decision. A move never replaces
//!    a held snapshot (ADR 1181): one with the same text makes the new one a duplicate; one
//!    with other text stays, and the new one gets the next free name.
//! 3. Everything in `held/` (including ones the user put off last time) is offered in the
//!    recovery dialog, the newest snapshot of each file first (older ones are said to be
//!    kept, and offered once it is restored or discarded). Restore applies the text to the file's tab as an undoable edit, then
//!    deletes the held snapshot; Discard deletes it; Decide Later leaves it for the next start
//!    or the "Restore Unsaved Changes…" command.
//!
//! Unreadable or corrupt snapshots are logged and left where they are (never deleted).
//!
//! **One folder per running Iridis** (VSC-05 / JB-03, ADR 1075): each process writes its
//! snapshots to `<data>/recovery/run-<pid>-<n>/`, holding an exclusive lock on its
//! `owner.lock` for as long as it runs (the OS drops the lock when the process dies, however
//! it dies). Triage takes only folders whose lock it can get, so a second Iridis never sees
//! the first one's live snapshots; it holds those of dead processes, plus any left directly
//! in `<data>/recovery/` by an older build.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};

use ide_doc::{LoadedFile, Recovered, recovery};

/// `<data>/recovery`: the root of the snapshot folders.
pub fn dir() -> Option<PathBuf> {
    crate::paths::data_dir().map(|d| d.join("recovery"))
}

const OWNER: &str = "owner.lock";
const RUN: &str = "run-";

/// This process's snapshot folder under [`dir`], created and locked on first use and kept
/// locked until the process exits. `None` without a data directory or if it cannot be
/// made (recovery snapshots are then off, as before).
pub fn instance_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<(PathBuf, File)>> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = dir()?;
        claim(&root)
            .inspect_err(|e| log::warn!("recovery: cannot claim a folder: {e}"))
            .ok()
    })
    .as_ref()
    .map(|(p, _)| p.clone())
}

/// Creates `root/run-<pid>-<n>/` and locks its `owner.lock`. The returned file holds the
/// lock: keep it for the process's lifetime.
///
/// A triage in another Iridis can run between the folder and its lock (ADR 1183). It never
/// takes a folder whose lock it cannot get, and it takes one without a lock file by making
/// and locking that file itself, so the two cannot both win: a claim that finds the lock
/// taken, or its folder removed, moves on to the next name.
pub(crate) fn claim(root: &Path) -> std::io::Result<(PathBuf, File)> {
    claim_with(root, &|_| {})
}

/// [`claim`], with `between` called after the folder is made and before its lock (tests).
fn claim_with(root: &Path, between: &dyn Fn(&Path)) -> std::io::Result<(PathBuf, File)> {
    for n in 0u32..64 {
        let d = root.join(format!("{RUN}{}-{n}", std::process::id()));
        match std::fs::create_dir_all(root).and_then(|()| std::fs::create_dir(&d)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
        between(&d);
        let f = match std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join(OWNER))
        {
            Ok(f) => f,
            // A triage took the folder (it looked dead) and removed it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            // Windows: a triage removed the lock file while holding it open, which leaves it
            // "delete pending" (without POSIX delete semantics: FAT, SMB, older NTFS), and
            // opening it is refused. The folder is the triage's: try the next name.
            #[cfg(windows)]
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(e),
        };
        match f.try_lock() {
            Ok(()) => {}
            // A triage holds it and will remove the folder: not ours.
            Err(std::fs::TryLockError::WouldBlock) => continue,
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        // Locked, but a triage may have removed the folder just before (it removes the
        // lock file while holding the lock): then this lock is on a file no one sees.
        if !d.join(OWNER).exists() {
            continue;
        }
        return Ok((d, f));
    }
    Err(std::io::Error::other("no free recovery folder name"))
}

/// Removes this process's folder at a clean exit, when nothing is left in it.
pub fn release_instance_dir() {
    if let Some(d) = instance_dir()
        && recovery::scan(&d).is_ok_and(|v| v.is_empty())
    {
        let _ = std::fs::remove_file(d.join(OWNER));
        let _ = std::fs::remove_dir(&d);
    }
}

/// The folders to triage: `root` itself (an older build's layout) and every `run-*` folder
/// whose owner is gone (its lock could be taken; the lock file is returned to hold it). A
/// folder without a lock file (its owner died before making one, or is making it right
/// now) gets one, locked here: whichever of the two locks first owns the folder.
fn dead_folders(root: &Path) -> Vec<(PathBuf, Option<File>)> {
    let mut out = vec![(root.to_path_buf(), None)];
    let Ok(rd) = std::fs::read_dir(root) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_dir() || !e.file_name().to_string_lossy().starts_with(RUN) {
            continue;
        }
        let opened = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(p.join(OWNER));
        match opened {
            Ok(f) => match f.try_lock() {
                Ok(()) => out.push((p, Some(f))),
                Err(std::fs::TryLockError::WouldBlock) => {
                    log::info!("recovery: {} belongs to a running Iridis", p.display());
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    log::warn!("recovery: cannot check {}: {e}", p.display());
                }
            },
            Err(e) => log::warn!("recovery: cannot check {}: {e}", p.display()),
        }
    }
    out
}

fn held_dir(dir: &Path) -> PathBuf {
    dir.join("held")
}

/// A new file name in `held/` for the unsaved text of a document closed without its tab
/// (a tab kept after Move to Trash whose Undo ended, or at quit; ADR 1180): `kept-<pid>-<n>`,
/// unique, never a name a running session's snapshots use. `None` without a data folder.
pub fn kept_path() -> Option<PathBuf> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let held = held_dir(&dir()?);
    let pid = std::process::id();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    loop {
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = held.join(format!("kept-{pid}-{now}-{n}.snap"));
        if !p.exists() {
            return Some(p);
        }
    }
}

/// One recovered file offered to the user.
pub struct Offer {
    /// The snapshot (`path` is always set: untitled buffers are not offered yet).
    pub rec: Recovered,
    /// The file on disk changed after the snapshot's session loaded or saved it.
    pub disk_changed: bool,
    /// The file no longer exists.
    pub missing: bool,
    /// Older held snapshots of the same file, kept and offered after this one (ADR 1181).
    pub older: usize,
}

/// Triage on a background thread; the receiver yields the offers (possibly none).
pub fn start() -> Option<Receiver<Vec<Offer>>> {
    let dir = dir()?;
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("iridis-recovery".into())
        .spawn(move || {
            let _ = tx.send(triage(&dir));
        })
        .ok()?;
    Some(rx)
}

/// Re-reads the held snapshots (the "Restore Unsaved Changes…" command). Blocking.
pub fn held() -> Vec<Offer> {
    dir().map(|d| offers(&held_dir(&d))).unwrap_or_default()
}

/// Steps 1–3 of the module docs, over the folders of processes that are gone. Blocking.
pub fn triage(dir: &Path) -> Vec<Offer> {
    let held = held_dir(dir);
    for (folder, lock) in dead_folders(dir) {
        triage_folder(&folder, &held);
        if folder != dir {
            // Emptied: drop the folder (a snapshot left in it, unreadable, keeps it).
            let _ = std::fs::read_dir(&folder).map(|rd| {
                for e in rd.flatten() {
                    if e.file_name().to_string_lossy().ends_with(".snap.tmp") {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            });
            // The lock file goes while it is still held, so a claim of this folder that
            // raced with this triage cannot lock it after (ADR 1183).
            if recovery::scan(&folder).is_ok_and(|v| v.is_empty()) {
                let _ = std::fs::remove_file(folder.join(OWNER));
                let _ = std::fs::remove_dir(&folder);
            }
            drop(lock);
        }
    }
    offers(&held)
}

fn triage_folder(dir: &Path, held: &Path) {
    let found = match recovery::scan(dir) {
        Ok(found) => found,
        Err(e) => {
            log::warn!("recovery: cannot list {}: {e}", dir.display());
            Vec::new()
        }
    };
    for (file, rec) in found {
        let rec = match rec {
            Ok(rec) => rec,
            Err(e) => {
                log::warn!("recovery: {} left in place: {e}", file.display());
                continue;
            }
        };
        if same_as_disk(&rec) {
            log::info!(
                "recovery: {:?} matches the file on disk; snapshot deleted",
                rec.path
            );
            if let Err(e) = rec.discard() {
                log::warn!("recovery: delete {}: {e}", file.display());
            }
            continue;
        }
        if let Err(e) = hold(&file, &rec, held) {
            log::warn!("recovery: cannot hold {}: {e}", file.display());
        }
    }
}

/// Moves the snapshot `file` (read as `rec`) into `held`, never over another (ADR 1181): a
/// held snapshot with the same text makes this one a duplicate, which is deleted; one with
/// other text stays, and this one gets the next free name (`<key>-<n>.snap`).
fn hold(file: &Path, rec: &Recovered, held: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(held)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let stem = name.strip_suffix(".snap").unwrap_or(&name).to_owned();
    for n in 0u32..1000 {
        let to = if n == 0 {
            held.join(format!("{stem}.snap"))
        } else {
            held.join(format!("{stem}-{n}.snap"))
        };
        if to.exists() {
            match recovery::read(&to) {
                Ok(old) if old.path == rec.path && old.text == rec.text => {
                    log::info!("recovery: {:?} already held with this text", rec.path);
                    return std::fs::remove_file(file);
                }
                _ => continue,
            }
        }
        match place(file, &to) {
            Ok(()) => return Ok(()),
            // Another triage took the name a moment ago: try the next.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free name in the held folder"))
}

/// Moves `from` to `to` without replacing what is there: a hard link (which fails if `to`
/// exists) and an unlink; where links are not supported (FAT, exFAT, some network shares),
/// a copy into a file made with `create_new` (which fails if `to` exists), `fsync`ed, then
/// the unlink (ADR 1203). A checked rename would race a second triage taking the name, and
/// `rename` replaces.
fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    match hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => copy_new(from, to),
    }
}

/// Copies `from` into a new file `to` (never an existing one), then removes `from`. A copy
/// that fails part way is removed: it is ours, made by `create_new`.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    let bytes = std::fs::read(from)?;
    test_hooks::race();
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    if let Err(e) = f.write_all(&bytes).and_then(|()| f.sync_all()) {
        drop(f);
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    drop(f);
    std::fs::remove_file(from)
}

fn hard_link(from: &Path, to: &Path) -> std::io::Result<()> {
    if test_hooks::no_links() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    std::fs::hard_link(from, to)
}

/// Seams for the tests of [`place`]: a file system without hard links, and another triage
/// taking the name at the worst moment. No-ops outside tests.
mod test_hooks {
    #[cfg(test)]
    thread_local! {
        pub(super) static NO_LINKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub(super) static RACE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            std::cell::RefCell::new(None);
    }

    #[inline]
    pub(super) fn no_links() -> bool {
        #[cfg(test)]
        return NO_LINKS.with(std::cell::Cell::get);
        #[cfg(not(test))]
        false
    }

    #[inline]
    pub(super) fn race() {
        #[cfg(test)]
        if let Some(f) = RACE.with(|r| r.borrow_mut().take()) {
            f();
        }
    }
}

fn offers(held: &Path) -> Vec<Offer> {
    let found = match recovery::scan(held) {
        Ok(found) => found,
        Err(e) => {
            log::warn!("recovery: cannot list {}: {e}", held.display());
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for (file, rec) in found {
        let rec = match rec {
            Ok(rec) => rec,
            Err(e) => {
                log::warn!("recovery: {} left in place: {e}", file.display());
                continue;
            }
        };
        let Some(path) = rec.path.clone() else {
            log::warn!(
                "recovery: untitled buffer {} kept (no untitled tabs yet)",
                file.display()
            );
            continue;
        };
        if same_as_disk(&rec) {
            let _ = rec.discard();
            continue;
        }
        let missing = !path.exists();
        let disk_changed = !missing && rec.disk_changed().unwrap_or(true);
        let when = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        out.push((
            when,
            Offer {
                rec,
                disk_changed,
                missing,
                older: 0,
            },
        ));
    }
    // One offer per file: its newest snapshot, the rest kept for later (ADR 1181).
    out.sort_by(|(wa, a), (wb, b)| a.rec.path.cmp(&b.rec.path).then(wb.cmp(wa)));
    let mut offered: Vec<Offer> = Vec::new();
    for (_, o) in out {
        match offered.last_mut() {
            Some(last) if last.rec.path == o.rec.path => last.older += 1,
            _ => offered.push(o),
        }
    }
    offered
}

/// The snapshot's text is exactly the file's current text.
fn same_as_disk(rec: &Recovered) -> bool {
    let Some(path) = &rec.path else { return false };
    match LoadedFile::read(path) {
        Ok(f) => !f.is_lossy() && f.text() == rec.text,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_doc::DocStore;

    /// Hardening S (finding 4, ADR 1203): on a file system without hard links (FAT, exFAT,
    /// some network shares) a second triage can take the held name between the check and
    /// the move; the move must then fail, never replace that snapshot. On main the fallback
    /// was a rename, which replaced it.
    #[test]
    fn without_hard_links_a_held_snapshot_taken_meanwhile_is_not_replaced() {
        let tmp = std::env::temp_dir().join(format!("hs-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let from = tmp.join("mine.snap");
        let to = tmp.join("held.snap");
        std::fs::write(&from, "mine").unwrap();
        test_hooks::NO_LINKS.with(|n| n.set(true));
        let theirs = to.clone();
        test_hooks::RACE.with(|r| {
            *r.borrow_mut() = Some(Box::new(move || std::fs::write(&theirs, "theirs").unwrap()))
        });
        let r = place(&from, &to);
        assert_eq!(
            std::fs::read_to_string(&to).unwrap(),
            "theirs",
            "the other triage's snapshot was replaced"
        );
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            std::fs::read_to_string(&from).unwrap(),
            "mine",
            "ours is kept"
        );
        // A free name: moved (copied, then the original removed).
        let free = tmp.join("free.snap");
        place(&from, &free).unwrap();
        assert_eq!(std::fs::read_to_string(&free).unwrap(), "mine");
        assert!(!from.exists());
        test_hooks::NO_LINKS.with(|n| n.set(false));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A dirty document's snapshot survives a "crash" (the store is leaked, not closed), is
    /// held and offered; a document undone back to its saved text is not offered.
    #[test]
    fn triage_holds_unsaved_and_drops_matching() {
        let tmp = std::env::temp_dir().join(format!("iridis-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rdir = tmp.join("recovery");
        let a = tmp.join("a.ex");
        let b = tmp.join("b.ex");
        std::fs::write(&a, "defmodule A do\nend\n").unwrap();
        std::fs::write(&b, "defmodule B do\nend\n").unwrap();
        {
            let mut store = DocStore::with_recovery(rdir.clone()).unwrap();
            let ida = store.open(&a).unwrap();
            let idb = store.open(&b).unwrap();
            store
                .get_mut(ida)
                .unwrap()
                .insert(0, "# unsaved\n")
                .unwrap();
            store.get_mut(idb).unwrap().insert(0, "x").unwrap();
            assert!(store.snapshot_all(std::time::Duration::from_secs(5)));
            // b's on-disk text catches up with its snapshot (saved by another editor).
            std::fs::write(&b, "xdefmodule B do\nend\n").unwrap();
            std::mem::forget(store);
        }
        let offers = triage(&rdir);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].rec.path.as_deref(), Some(a.as_path()));
        assert_eq!(offers[0].rec.text, "# unsaved\ndefmodule A do\nend\n");
        assert!(!offers[0].disk_changed);
        assert!(offers[0].rec.file.starts_with(rdir.join("held")));
        // Nothing left in the store's own directory: a new snapshot cannot overwrite it.
        assert!(recovery::scan(&rdir).unwrap().is_empty());
        // Decide Later: offered again next time.
        assert_eq!(offers_len(&rdir), 1);
        offers[0].rec.discard().unwrap();
        assert_eq!(offers_len(&rdir), 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn offers_len(rdir: &Path) -> usize {
        triage(rdir).len()
    }

    /// VSC-05 / JB-03: a second Iridis starting while the first has unsaved text offers
    /// nothing of it and leaves its snapshot where it is; once the first is gone (its lock
    /// released), the text is offered.
    #[test]
    fn a_running_instance_keeps_its_snapshots() {
        let tmp = std::env::temp_dir().join(format!("hh-recovery-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rdir = tmp.join("recovery");
        let a = tmp.join("a.ex");
        std::fs::write(&a, "defmodule A do\nend\n").unwrap();
        // Instance A: its own locked folder, a dirty document, a snapshot written.
        let (mine, lock) = claim(&rdir).unwrap();
        let mut store = DocStore::with_recovery(mine.clone()).unwrap();
        let id = store.open(&a).unwrap();
        store
            .get_mut(id)
            .unwrap()
            .insert(0, "# A's unsaved\n")
            .unwrap();
        assert!(store.snapshot_all(std::time::Duration::from_secs(5)));
        // Instance B starts: nothing offered, A's snapshot untouched.
        assert!(triage(&rdir).is_empty(), "A's live snapshot was offered");
        assert_eq!(recovery::scan(&mine).unwrap().len(), 1);
        assert!(!rdir.join("held").exists() || offers_len(&rdir) == 0);
        // A crashes (store leaked, lock released by the "OS"): offered next time.
        std::mem::forget(store);
        drop(lock);
        // Another test spawning a process can hold a copy of the lock's descriptor between
        // its fork and exec (close-on-exec closes it only at the exec), so the lock may stay
        // taken for a moment under load. A real next start comes far later.
        let mut offers = triage(&rdir);
        for _ in 0..100 {
            if !offers.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            offers = triage(&rdir);
        }
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].rec.text, "# A's unsaved\ndefmodule A do\nend\n");
        assert!(!mine.exists(), "the dead folder is cleaned up");
        offers[0].rec.discard().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
    /// A snapshot in a folder of a process that is gone, as a crash leaves it.
    fn dead_snapshot(rdir: &Path, file: &Path, text: &str) {
        let (mine, lock) = claim(rdir).unwrap();
        let mut store = DocStore::with_recovery(mine).unwrap();
        let id = store.open(file).unwrap();
        let len = store.get(id).unwrap().len();
        store.get_mut(id).unwrap().replace(0..len, text).unwrap();
        assert!(store.snapshot_all(std::time::Duration::from_secs(5)));
        std::mem::forget(store);
        drop(lock);
    }

    /// Triage until the dead folders are taken (a forked child may hold a lock's copy for a
    /// moment, as in `a_running_instance_keeps_its_snapshots`).
    fn triage_settled(rdir: &Path) -> Vec<Offer> {
        for _ in 0..100 {
            let offers = triage(rdir);
            let left = std::fs::read_dir(rdir)
                .map(|rd| {
                    rd.flatten()
                        .any(|e| e.file_name().to_string_lossy().starts_with(RUN))
                })
                .unwrap_or(false);
            if !left {
                return offers;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        triage(rdir)
    }

    fn held_texts(rdir: &Path) -> Vec<String> {
        let mut v: Vec<String> = recovery::scan(&rdir.join("held"))
            .unwrap()
            .into_iter()
            .filter_map(|(_, r)| r.ok().map(|r| r.text))
            .collect();
        v.sort();
        v
    }

    /// Hardening Q (finding 2): a held snapshot is never replaced by another of the same
    /// file that holds different text. A: two instances die with the same file dirty. B:
    /// Decide Later, the file is edited again, and that session dies too. On main the move
    /// into `held/` removed the one already there: one text survived.
    #[test]
    fn held_snapshots_of_one_file_are_all_kept() {
        let tmp = std::env::temp_dir().join(format!("hq-recovery-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rdir = tmp.join("recovery");
        let a = tmp.join("a.ex");
        std::fs::write(&a, "defmodule A do\nend\n").unwrap();
        // A: two dead instances, each with its own unsaved text of a.ex.
        dead_snapshot(&rdir, &a, "# first window\n");
        dead_snapshot(&rdir, &a, "# second window\n");
        let offers = triage_settled(&rdir);
        assert_eq!(
            held_texts(&rdir),
            ["# first window\n", "# second window\n"],
            "a held text was deleted"
        );
        // One row per file: the newest, saying an older one is kept.
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].older, 1);
        // B: Decide Later (nothing done), then a.ex is edited again and that session dies.
        dead_snapshot(&rdir, &a, "# after Decide Later\n");
        let offers = triage_settled(&rdir);
        assert_eq!(held_texts(&rdir).len(), 3, "{:?}", held_texts(&rdir));
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].older, 2);
        // The same text twice is kept once.
        dead_snapshot(&rdir, &a, "# after Decide Later\n");
        triage_settled(&rdir);
        assert_eq!(held_texts(&rdir).len(), 3);
        // Restoring (or discarding) the one offered leaves the others offered next.
        offers[0].rec.discard().unwrap();
        let next = offers_in(&rdir);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].older, 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn offers_in(rdir: &Path) -> Vec<Offer> {
        offers(&held_dir(rdir))
    }

    /// Hardening Q (finding 4): a triage running while another Iridis is between making its
    /// folder and locking it must not take that folder. On main a folder without its lock
    /// file was taken as dead and removed, so the starting instance's claim failed (and its
    /// snapshots had nowhere to go).
    #[test]
    fn a_folder_being_claimed_is_not_taken() {
        let tmp = std::env::temp_dir().join(format!("hq-recovery-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rdir = tmp.join("recovery");
        let a = tmp.join("a.ex");
        std::fs::write(&a, "defmodule A do\nend\n").unwrap();
        let once = std::cell::Cell::new(false);
        let (mine, lock) = claim_with(&rdir, &|_| {
            // Another Iridis starts and triages right now (once).
            if !once.replace(true) {
                let _ = triage(&rdir);
            }
        })
        .expect("the claim survives a triage in the middle");
        assert!(mine.join(OWNER).exists());
        // The claimed folder works and stays ours.
        let mut store = DocStore::with_recovery(mine.clone()).unwrap();
        let id = store.open(&a).unwrap();
        store.get_mut(id).unwrap().insert(0, "# mine\n").unwrap();
        assert!(store.snapshot_all(std::time::Duration::from_secs(5)));
        assert!(triage(&rdir).is_empty(), "a live folder was offered");
        assert_eq!(recovery::scan(&mine).unwrap().len(), 1);
        drop(store);
        drop(lock);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
