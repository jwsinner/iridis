//! Watching at the edges (hardening N, ADR 1150): an OS watch limit is reported as a lasting
//! state with a working fallback (VSC-12, ZED-23), and a root that goes away and comes
//! back as a new folder, as a remounted volume does, is watched again (VSC-16).

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::TempDir;
use ide_fs::ignore::GlobalExcludes;
use ide_fs::service::{FsWorkspace, WorkspaceEvent};
use ide_fs::watch::{WatchConfig, WatchLimit};
use ide_fs::{ProjectTree, WalkOptions};

fn opts() -> WalkOptions {
    WalkOptions {
        global_excludes: GlobalExcludes::None,
        case_insensitive: Some(false),
        ..WalkOptions::default()
    }
}

/// Events until `done` holds for one of them, or `limit`; every event seen.
fn until(
    ws: &FsWorkspace,
    limit: Duration,
    mut done: impl FnMut(&WorkspaceEvent) -> bool,
) -> (bool, Vec<WorkspaceEvent>) {
    let end = Instant::now() + limit;
    let mut seen = Vec::new();
    while Instant::now() < end {
        if let Some(e) = ws.recv_timeout(Duration::from_millis(25)) {
            let hit = done(&e);
            seen.push(e);
            if hit {
                return (true, seen);
            }
        }
    }
    (false, seen)
}

#[cfg(unix)]
fn has(rel: &'static str) -> impl Fn(&WorkspaceEvent) -> bool {
    move |e| matches!(e, WorkspaceEvent::Tree(t) if t.find_rel(rel).is_some())
}

fn first_tree(ws: &FsWorkspace) -> Arc<ProjectTree> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < end, "no tree");
        if let Some(WorkspaceEvent::Tree(t)) = ws.recv_timeout(Duration::from_millis(25)) {
            return t;
        }
    }
}

/// A project of `n` folders under `lib/`, each with one file.
fn project(root: &Path, n: usize) {
    for i in 0..n {
        let d = root.join(format!("lib/d{i:02}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.ex"), "x").unwrap();
    }
}

/// VSC-12: past the watch limit, folders go unwatched. Main reported that once as a
/// 4-second status notice (`WorkspaceEvent::Warning`) and nothing else: a file created in
/// an unwatched folder never appeared. Now the limit is a lasting state, reported once, and
/// a rescan (the window regaining focus) finds what the watcher missed.
#[cfg(any(target_os = "linux", target_os = "android"))] // per-folder watches
#[test]
fn past_the_watch_limit_the_state_lasts_and_a_rescan_catches_up() {
    let d = TempDir::new();
    let root = d.path().to_path_buf();
    project(&root, 12);
    let cfg = WatchConfig {
        watch_cap: Some(4),
        ..WatchConfig::default()
    };
    let ws = FsWorkspace::open(&root, opts(), cfg, || {});
    let (limited, _) = until(&ws, Duration::from_secs(10), |e| {
        matches!(e, WorkspaceEvent::Watching(Some(WatchLimit::Watches)))
    });
    assert!(limited, "the limit was not reported as a lasting state");
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    // The last folders sorted are the ones past the cap.
    fs::write(root.join("lib/d11/new.ex"), "x").unwrap();
    let (seen, events) = until(&ws, Duration::from_millis(800), has("lib/d11/new.ex"));
    assert!(
        !seen,
        "the folder was watched after all: the cap did not apply"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, WorkspaceEvent::Watching(_))),
        "the limit is reported once, not per change"
    );
    ws.rescan();
    let (seen, _) = until(&ws, Duration::from_secs(5), has("lib/d11/new.ex"));
    assert!(seen, "a rescan did not find the file the watcher missed");
}

/// VSC-16: a volume unmounted and mounted again (here: the folder moved away and an equal
/// one put in its place) has a new inode, and the old watches report nothing. On main,
/// files created after that were never seen. A rescan (focus) notices the new root, watches
/// it, reads it again, and reports a batch covering the root so open documents are checked
/// (their "deleted" marks clear).
#[cfg(unix)]
#[test]
fn a_root_that_comes_back_as_a_new_folder_is_watched_again() {
    let d = TempDir::new();
    let root = d.path().join("proj");
    project(&root, 3);
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    first_tree(&ws);
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    // Gone, then back with the same content.
    let away = d.path().join("proj.away");
    fs::rename(&root, &away).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    project(&root, 3);
    std::thread::sleep(Duration::from_millis(200));
    ws.rescan();
    let (batch, _) = until(
        &ws,
        Duration::from_secs(5),
        |e| matches!(e, WorkspaceEvent::Changes(b) if b.rescan.iter().any(|r| r == &root)),
    );
    assert!(batch, "no batch covering the returned root");
    fs::write(root.join("lib/d01/new.ex"), "x").unwrap();
    let (seen, _) = until(&ws, Duration::from_secs(5), has("lib/d01/new.ex"));
    assert!(seen, "a file created in the returned root was not seen");
    let _ = fs::remove_dir_all(away);
}

/// A rescan while everything is watched does nothing (one `stat` of the root): no tree, no
/// batch, so focusing the window costs nothing on a healthy project.
#[test]
fn a_rescan_with_nothing_missed_is_quiet() {
    let d = TempDir::new();
    let root = d.path().to_path_buf();
    project(&root, 3);
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    first_tree(&ws);
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    ws.rescan();
    let (any, _) = until(&ws, Duration::from_millis(500), |_| true);
    assert!(
        !any,
        "a rescan of a fully watched project published something"
    );
}

/// The OS errors behind each limit are recognised.
#[test]
fn limit_errors_are_recognised() {
    let e = std::io::Error::other(WatchLimit::Watches);
    assert_eq!(WatchLimit::of(&e), Some(WatchLimit::Watches));
    #[cfg(target_os = "linux")]
    {
        let e = std::io::Error::from_raw_os_error(28); // ENOSPC
        assert_eq!(WatchLimit::of(&e), Some(WatchLimit::Watches));
        // EMFILE while this process can still open files: the per-user instance limit.
        let e = std::io::Error::from_raw_os_error(24);
        assert_eq!(WatchLimit::of(&e), Some(WatchLimit::Instances));
    }
    let e = std::io::Error::from(std::io::ErrorKind::NotFound);
    assert_eq!(WatchLimit::of(&e), None);
}

/// ZED-25: an open file that is a symbolic link to a file outside the project (a shared
/// config, a dotfile). Main watched only the link's folder, so a change of the real file,
/// in place or by an atomic replace, was never reported for the open tab's path. Now every
/// change is reported for the link.
#[cfg(unix)]
#[test]
fn a_kept_link_to_a_file_outside_reports_its_changes() {
    let d = TempDir::new();
    let root = d.path().join("proj");
    project(&root, 1);
    let outside = d.path().join("shared");
    fs::create_dir_all(&outside).unwrap();
    let real = outside.join("config.exs");
    fs::write(&real, "v0").unwrap();
    let link = root.join("lib/config.exs");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    first_tree(&ws);
    ws.keep_watching(vec![link.clone()]);
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    for round in 1..=3 {
        if round == 2 {
            fs::write(&real, "in place").unwrap();
        } else {
            let tmp = outside.join(format!(".config.exs.tmp{round}"));
            fs::write(&tmp, format!("v{round}")).unwrap();
            fs::rename(&tmp, &real).unwrap();
        }
        let (seen, _) = until(
            &ws,
            Duration::from_secs(5),
            |e| matches!(e, WorkspaceEvent::Changes(b) if b.touches(&link)),
        );
        assert!(
            seen,
            "change {round} of the real file was not reported for the link"
        );
        std::thread::sleep(Duration::from_millis(300));
        while ws.try_recv().is_some() {}
    }
}

/// JB-19: a symlinked folder (a monorepo's `apps/shared -> ../../shared`) is listed as a
/// folder, flagged as a link and not walked until asked (no loops, no double counting);
/// loading it walks it, its files are found and watched, and a link back to an ancestor
/// inside it stays unloaded, so loading never recurses. Passes on main: Covered by design.
#[cfg(unix)]
#[test]
fn a_symlinked_folder_is_listed_loads_on_request_and_is_watched() {
    use ide_fs::EntryFlags;
    let d = TempDir::new();
    let root = d.path().join("umbrella");
    project(&root, 1);
    let shared = d.path().join("shared");
    fs::create_dir_all(shared.join("lib")).unwrap();
    fs::write(shared.join("lib/shared.ex"), "x").unwrap();
    std::os::unix::fs::symlink(&root, shared.join("back")).unwrap(); // a loop
    fs::create_dir_all(root.join("apps")).unwrap();
    std::os::unix::fs::symlink(&shared, root.join("apps/shared")).unwrap();
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    let t = first_tree(&ws);
    let ix = t.find_rel("apps/shared").expect("the link is listed");
    let e = t.entry(ix);
    assert!(e.is_dir);
    assert!(e.flags.contains(EntryFlags::SYMLINK));
    assert!(
        e.flags.contains(EntryFlags::UNLOADED),
        "not walked until asked"
    );
    assert!(t.find_rel("apps/shared/lib/shared.ex").is_none());
    ws.load_subtree(e.id);
    let (seen, events) = until(
        &ws,
        Duration::from_secs(5),
        has("apps/shared/lib/shared.ex"),
    );
    assert!(seen, "loading the link did not walk it");
    let t = events
        .iter()
        .rev()
        .find_map(|e| match e {
            WorkspaceEvent::Tree(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap();
    let back = t.entry(
        t.find_rel("apps/shared/back")
            .expect("the loop link is listed"),
    );
    assert!(
        back.flags.contains(EntryFlags::UNLOADED),
        "the loop is not followed"
    );
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    fs::write(root.join("apps/shared/lib/new.ex"), "x").unwrap();
    let (seen, _) = until(&ws, Duration::from_secs(5), has("apps/shared/lib/new.ex"));
    assert!(seen, "a file created in the loaded link was not seen");
}
