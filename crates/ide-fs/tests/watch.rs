//! Watchers end to end on the real OS backend (B-06): storm handling (10k files changed
//! as by `git checkout`), rename detection, external changes of open documents, and
//! non-ASCII / space-containing names.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

use common::TempDir;
use ide_doc::DocStore;
use ide_fs::docs::{DocAction, decide_batch};
use ide_fs::ignore::GlobalExcludes;
use ide_fs::service::{FsWorkspace, WorkspaceEvent};
use ide_fs::watch::{FsBatch, FsChange, FsWatcher, WatchConfig};
use ide_fs::{ProjectTree, WalkOptions};

fn opts() -> WalkOptions {
    WalkOptions {
        global_excludes: GlobalExcludes::None,
        case_insensitive: Some(false),
        ..WalkOptions::default()
    }
}

fn watcher(root: &Path, cfg: WatchConfig) -> (FsWatcher, Receiver<FsBatch>) {
    let (tx, rx) = channel();
    let mut w = FsWatcher::new(root, cfg, move |b| {
        let _ = tx.send(b);
    })
    .unwrap();
    let tree = ide_fs::walk(root, &opts()).unwrap();
    w.sync_dirs(&tree).unwrap();
    // Let the OS watcher settle (FSEvents delivers events from slightly before the start).
    std::thread::sleep(Duration::from_millis(200));
    while rx.try_recv().is_ok() {}
    (w, rx)
}

/// Collects batches until `done` holds for the union of what was seen, or `limit`.
fn collect(
    rx: &Receiver<FsBatch>,
    limit: Duration,
    mut done: impl FnMut(&[FsBatch]) -> bool,
) -> Vec<FsBatch> {
    let end = Instant::now() + limit;
    let mut v = Vec::new();
    while Instant::now() < end {
        if let Ok(b) = rx.recv_timeout(Duration::from_millis(50)) {
            v.push(b);
            if done(&v) {
                break;
            }
        }
    }
    v
}

#[test]
fn rename_is_detected() {
    let d = TempDir::new();
    fs::create_dir_all(d.path().join("lib")).unwrap();
    let from = d.path().join("lib/old name.ex");
    let to = d.path().join("lib/nouveau nom é.ex");
    fs::write(&from, "x").unwrap();
    let (_w, rx) = watcher(d.path(), WatchConfig::default());
    fs::rename(&from, &to).unwrap();
    let got = collect(&rx, Duration::from_secs(5), |v| {
        v.iter()
            .flat_map(|b| &b.changes)
            .any(|c| c.paths().any(|p| p == to))
    });
    let changes: Vec<_> = got.iter().flat_map(|b| b.changes.clone()).collect();
    if cfg!(target_os = "linux") || cfg!(windows) {
        assert!(
            changes.contains(&FsChange::Renamed {
                from: from.clone(),
                to: to.clone()
            }),
            "{changes:?}"
        );
    } else {
        // FSEvents does not pair renames: the final state decides.
        assert!(
            changes.iter().any(|c| c.paths().any(|p| p == to)),
            "{changes:?}"
        );
    }
}

#[test]
fn create_modify_delete_are_distinguished() {
    let d = TempDir::new();
    let keep = d.path().join("keep.ex");
    let gone = d.path().join("gone.ex");
    fs::write(&keep, "x").unwrap();
    fs::write(&gone, "x").unwrap();
    let (_w, rx) = watcher(d.path(), WatchConfig::default());
    let new = d.path().join("new file.ex");
    fs::write(&new, "x").unwrap();
    fs::write(&keep, "changed").unwrap();
    fs::remove_file(&gone).unwrap();
    let want = [
        FsChange::Created(new.clone()),
        FsChange::Modified(keep.clone()),
        FsChange::Removed(gone.clone()),
    ];
    let got = collect(&rx, Duration::from_secs(5), |v| {
        let all: Vec<_> = v.iter().flat_map(|b| b.changes.clone()).collect();
        want.iter().all(|w| all.contains(w))
    });
    let all: Vec<_> = got.iter().flat_map(|b| b.changes.clone()).collect();
    for w in &want {
        assert!(all.contains(w), "missing {w:?} in {all:?}");
    }
}

/// 10k files written in 100 directories as fast as possible (a `git checkout`): memory
/// stays bounded (distinct paths held ≤ max_paths), few batches are delivered, and the
/// workspace ends with the correct tree.
#[test]
fn storm_of_10k_changes_is_bounded_and_ends_correct() {
    let d = TempDir::new();
    let root = d.path().to_path_buf();
    for i in 0..100 {
        fs::create_dir_all(root.join("lib").join(format!("ctx_{i:02}"))).unwrap();
    }
    fs::write(root.join("mix.exs"), "x").unwrap();
    let cfg = WatchConfig::default();
    let max_paths = cfg.max_paths as u64;

    // Raw watcher: bounded state.
    let (w, rx) = watcher(&root, cfg.clone());
    // Workspace: the tree the UI would show.
    let (wake_tx, wake_rx) = channel::<()>();
    let ws = FsWorkspace::open(&root, opts(), cfg, move || {
        let _ = wake_tx.send(());
    });
    let mut tree: Option<Arc<ProjectTree>> = None;
    let mut trees = 0;
    let drain = |tree: &mut Option<Arc<ProjectTree>>, trees: &mut usize| {
        while let Some(e) = ws.try_recv() {
            if let WorkspaceEvent::Tree(t) = e {
                *tree = Some(t);
                *trees += 1;
            }
        }
    };
    let start = Instant::now();
    while tree.as_ref().is_none_or(|t| t.file_count() != 1)
        && start.elapsed() < Duration::from_secs(10)
    {
        let _ = wake_rx.recv_timeout(Duration::from_millis(50));
        drain(&mut tree, &mut trees);
    }
    assert_eq!(tree.as_ref().unwrap().file_count(), 1);
    std::thread::sleep(Duration::from_millis(300));
    drain(&mut tree, &mut trees);
    let trees_before = trees;

    let t0 = Instant::now();
    for i in 0..10_000 {
        let p = root
            .join("lib")
            .join(format!("ctx_{:02}", i % 100))
            .join(format!("mod_{i:05}.ex"));
        fs::write(p, "defmodule M do end\n").unwrap();
    }
    let write_ms = t0.elapsed().as_millis();
    // The caller (UI thread) only polls: measure the longest time a poll took.
    let mut worst_poll = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(30);
    while tree.as_ref().is_none_or(|t| t.file_count() != 10_001) && Instant::now() < deadline {
        let _ = wake_rx.recv_timeout(Duration::from_millis(20));
        let p0 = Instant::now();
        drain(&mut tree, &mut trees);
        worst_poll = worst_poll.max(p0.elapsed());
    }
    let settle_ms = t0.elapsed().as_millis();
    let t = tree.unwrap();
    assert_eq!(t.file_count(), 10_001, "final tree has every file");
    let batches: Vec<_> = collect(&rx, Duration::from_millis(800), |_| false);
    let stats = w.stats();
    let peak = stats.peak_paths.load(Ordering::Relaxed);
    let delivered_trees = trees - trees_before;
    eprintln!(
        "storm: wrote 10k files in {write_ms} ms; tree correct after {settle_ms} ms; \
         {} OS events, {} dropped, {} storms, peak {peak} paths held, {} raw batches, \
         {delivered_trees} tree snapshots, worst UI poll {:?}",
        stats.events.load(Ordering::Relaxed),
        stats.dropped.load(Ordering::Relaxed),
        stats.storms.load(Ordering::Relaxed),
        stats.batches.load(Ordering::Relaxed),
        worst_poll,
    );
    assert!(peak <= max_paths + 1, "held {peak} paths");
    assert!(stats.storms.load(Ordering::Relaxed) >= 1 || stats.dropped.load(Ordering::Relaxed) > 0);
    let rescans: usize = batches.iter().map(|b| b.rescan.len()).sum();
    let _ = rescans;
    assert!(
        delivered_trees < 60,
        "{delivered_trees} tree snapshots for one storm"
    );
    assert!(
        worst_poll < Duration::from_millis(50),
        "a poll took {worst_poll:?}"
    );
}

#[test]
fn external_change_of_open_documents() {
    let d = TempDir::new();
    let clean = d.path().join("clean.ex");
    let dirty = d.path().join("dirty ü.ex");
    fs::write(&clean, "a\n").unwrap();
    fs::write(&dirty, "b\n").unwrap();
    let mut store = DocStore::new();
    let ic = store.open(&clean).unwrap();
    let id = store.open(&dirty).unwrap();
    store.get_mut(id).unwrap().insert(0, "unsaved ").unwrap();
    let (_w, rx) = watcher(d.path(), WatchConfig::default());
    fs::write(&clean, "a changed\n").unwrap();
    fs::write(&dirty, "b changed\n").unwrap();
    let mut actions = Vec::new();
    let end = Instant::now() + Duration::from_secs(5);
    while actions.len() < 2 && Instant::now() < end {
        if let Ok(b) = rx.recv_timeout(Duration::from_millis(50)) {
            actions.extend(decide_batch(&store, &b, |_| false));
        }
    }
    assert!(
        actions
            .iter()
            .any(|(i, a)| *i == ic && matches!(a, DocAction::Reload(_))),
        "{actions:?}"
    );
    assert!(
        actions
            .iter()
            .any(|(i, a)| *i == id && matches!(a, DocAction::Conflict(_))),
        "{actions:?}"
    );
    // No data loss: the dirty buffer still holds the user's text.
    assert_eq!(store.get(id).unwrap().text_string(), "unsaved b\n");
}

/// The workspace thread follows each refreshed tree's delta for its watches (P-04): a
/// directory created after the walk is watched (a file created in it later shows up), a
/// removed one stops being watched, and one created again under the same name is watched
/// again.
#[test]
fn workspace_watches_follow_tree_deltas() {
    let d = TempDir::new();
    let root = d.path().to_path_buf();
    fs::create_dir_all(root.join("lib")).unwrap();
    fs::write(root.join("lib/a.ex"), "x").unwrap();
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    let mut tree: Option<Arc<ProjectTree>> = None;
    let mut wait_for = |what: &str, f: &dyn Fn(&ProjectTree) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !tree.as_deref().is_some_and(f) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            if let Some(WorkspaceEvent::Tree(t)) = ws.recv_timeout(Duration::from_millis(50)) {
                tree = Some(t);
            }
        }
    };
    let has = |p: &'static str| move |t: &ProjectTree| t.find_rel(p).is_some();
    wait_for("the walk", &has("lib/a.ex"));
    fs::create_dir_all(root.join("lib/new/deeper")).unwrap();
    wait_for("the new directories", &has("lib/new/deeper"));
    fs::write(root.join("lib/new/deeper/x.ex"), "x").unwrap();
    wait_for(
        "a file in a directory created after the walk",
        &has("lib/new/deeper/x.ex"),
    );
    fs::remove_dir_all(root.join("lib/new")).unwrap();
    wait_for("the removal", &|t: &ProjectTree| {
        t.find_rel("lib/new").is_none()
    });
    fs::create_dir_all(root.join("lib/new/deeper")).unwrap();
    wait_for("the directories again", &has("lib/new/deeper"));
    fs::write(root.join("lib/new/deeper/y.ex"), "x").unwrap();
    wait_for(
        "a file in the re-created directory",
        &has("lib/new/deeper/y.ex"),
    );
}

/// VSC-08: an open file outside the walked tree (a dependency's source after go to
/// definition) is watched on its own. An atomic replace (rename over it, as `mix deps.update`
/// or any safe-saving editor does) used to kill that watch on Linux, so the second change was
/// never reported. Every replace must be reported.
#[test]
fn a_kept_file_outside_the_tree_survives_atomic_replaces() {
    let d = TempDir::new();
    let root = d.path().join("proj");
    fs::create_dir_all(root.join("lib")).unwrap();
    fs::write(root.join("lib/a.ex"), "x").unwrap();
    let outside = d.path().join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    let file = outside.join("dep.ex");
    fs::write(&file, "v0").unwrap();
    let ws = FsWorkspace::open(&root, opts(), WatchConfig::default(), || {});
    // The first tree, then keep the outside file.
    let end = Instant::now() + Duration::from_secs(10);
    while !matches!(
        ws.recv_timeout(Duration::from_millis(50)),
        Some(WorkspaceEvent::Tree(_))
    ) {
        assert!(Instant::now() < end, "no tree");
    }
    ws.keep_watching(vec![file.clone()]);
    std::thread::sleep(Duration::from_millis(300));
    while ws.try_recv().is_some() {}
    for round in 1..=3 {
        let tmp = outside.join(format!(".dep.ex.tmp{round}"));
        fs::write(&tmp, format!("v{round}")).unwrap();
        fs::rename(&tmp, &file).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut seen = false;
        while Instant::now() < end && !seen {
            if let Some(WorkspaceEvent::Changes(b)) = ws.recv_timeout(Duration::from_millis(50)) {
                seen = b.touches(&file);
            }
        }
        assert!(seen, "replace {round} was not reported");
        // Let the re-arm land before the next replace.
        std::thread::sleep(Duration::from_millis(300));
        while ws.try_recv().is_some() {}
    }
}
