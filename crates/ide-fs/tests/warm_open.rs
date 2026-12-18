//! Saved trees validated on open (P-03, ADR 0301): after changes made while "closed", a
//! warm open gives exactly what a cold walk gives, on the generated fixtures and on the
//! fetched project fixtures; journal gaps and damaged files fall back to a walk.
//!
//! Stamps taken within 2 s of a directory's last change are never trusted, so each test
//! that expects directories to be skipped waits that long between building its fixture
//! and the walk it saves.

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;
#[path = "common/fixture.rs"]
mod fixture;
#[path = "../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::TempDir;
use ide_fs::service::{FsWorkspace, Persist, WorkspaceEvent};
use ide_fs::snapshot::{
    ChangeSource, Changes, ColdReason, JournalCursor, Outcome, Restat, TreeCache,
};
use ide_fs::watch::WatchConfig;
use ide_fs::{DirtyDir, EntryFlags, ProjectTree, Refresh, WalkOptions, walk};

fn opts() -> WalkOptions {
    WalkOptions {
        global_excludes: ide_fs::ignore::GlobalExcludes::None,
        dir_stamps: true,
        ..WalkOptions::default()
    }
}

/// Every entry as (path, is_dir, flags), and the file list.
fn listing(t: &ProjectTree) -> (Vec<(String, bool, u8)>, Vec<String>) {
    let entries = t
        .iter()
        .map(|(ix, e)| (t.rel_path(ix), e.is_dir, e.flags.0))
        .collect();
    let files = t.file_rel_paths().map(str::to_owned).collect();
    (entries, files)
}

/// A cold walk of `root` with the same directories loaded as `like`.
fn cold_like(root: &Path, like: &ProjectTree) -> ProjectTree {
    let mut t = walk(root, &opts()).unwrap();
    let mut want: Vec<String> = like
        .iter()
        .filter(|(_, e)| e.is_dir && !e.flags.contains(EntryFlags::UNLOADED))
        .map(|(ix, _)| like.rel_path(ix))
        .collect();
    want.sort();
    // Load in path order: a parent before its children.
    for rel in want {
        if let Some(ix) = t.find_rel(&rel)
            && t.entry(ix).flags.contains(EntryFlags::UNLOADED)
        {
            t = t.load_subtree(t.entry(ix).id).unwrap();
        }
    }
    t
}

fn assert_same(warm: &ProjectTree, cold: &ProjectTree, what: &str) {
    let (a, b) = (listing(warm), listing(cold));
    if a != b {
        let missing: Vec<_> = b.0.iter().filter(|e| !a.0.contains(e)).take(10).collect();
        let extra: Vec<_> = a.0.iter().filter(|e| !b.0.contains(e)).take(10).collect();
        panic!("{what}: warm differs from cold\n  missing {missing:?}\n  extra {extra:?}");
    }
    assert_eq!(a.1, b.1, "{what}: file lists");
}

/// Copy of `src` with files hard-linked (fetched fixtures are shared and never changed)
/// except ignore files, which are copied so they can be edited in place.
fn link_copy(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let ty = e.file_type().unwrap();
        let (s, d) = (e.path(), dst.join(e.file_name()));
        if ty.is_dir() {
            link_copy(&s, &d);
        } else if ty.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&s).unwrap(), &d).unwrap();
        } else {
            let name = e.file_name();
            let copy = name == ".gitignore" || name == ".ignore";
            if copy || fs::hard_link(&s, &d).is_err() {
                fs::copy(&s, &d).unwrap();
            }
        }
    }
}

fn wait_out_racy() {
    std::thread::sleep(Duration::from_millis(2_100));
}

/// Walked directories of `t` at depth ≥ 1 with at least one ordinary file, outside
/// `deps/` and `_build/`, in pre-order.
fn candidate_dirs(t: &ProjectTree) -> Vec<String> {
    t.iter()
        .filter(|(ix, e)| {
            e.is_dir
                && e.depth >= 1
                && !e.flags.intersects(EntryFlags(
                    EntryFlags::UNLOADED.0
                        | EntryFlags::DEPENDENCY.0
                        | EntryFlags::BUILD.0
                        | EntryFlags::IGNORED.0,
                ))
                && t.children(*ix).any(|c| !t.entry(c).is_dir)
        })
        .map(|(ix, _)| t.rel_path(ix))
        .collect()
}

/// The changes made while closed, chosen from the tree so they fit any fixture. Returns
/// how many directories they touch at most.
fn script(root: &Path, t: &ProjectTree) -> usize {
    let dirs = candidate_dirs(t);
    assert!(dirs.len() >= 8, "fixture too small: {} dirs", dirs.len());
    let pick = |k: usize| root.join(&dirs[k * (dirs.len() - 1) / 7]);
    let first_file = |d: &Path| {
        let mut v: Vec<PathBuf> = fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        v.sort();
        v.into_iter().next().unwrap()
    };
    // 1. a new file
    fs::write(pick(0).join("added_while_closed.ex"), "x").unwrap();
    // 2. a file deleted
    fs::remove_file(first_file(&pick(1))).unwrap();
    // 3. a file replaced by a directory of the same name, with contents
    let f = first_file(&pick(2));
    fs::remove_file(&f).unwrap();
    fs::create_dir(&f).unwrap();
    fs::write(f.join("inner.ex"), "x").unwrap();
    // 4. a new nested subtree
    fs::create_dir_all(pick(3).join("new_a/new_b")).unwrap();
    fs::write(pick(3).join("new_a/new_b/deep.ex"), "x").unwrap();
    // 5. a directory renamed (its subtree moves)
    let d = pick(4);
    fs::rename(&d, d.with_file_name("renamed_while_closed")).unwrap();
    // 6. a directory deleted
    let d = pick(6);
    if d.exists() {
        fs::remove_dir_all(&d).unwrap();
    }
    // 7. the root .gitignore edited in place (its directory's stamp does not move)
    let gi = root.join(".gitignore");
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&gi)
        .unwrap();
    std::io::Write::write_all(&mut f, b"\n*_test.exs\n").unwrap();
    // 8. a new .ignore deeper down
    fs::write(pick(5).join(".ignore"), "*.ex\n").unwrap();
    // 9. inside the loaded deps/ directory
    if root.join("deps").is_dir() {
        let mut v: Vec<PathBuf> = fs::read_dir(root.join("deps"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        v.sort();
        if let Some(dep) = v.first() {
            fs::write(dep.join("added_in_dep.ex"), "x").unwrap();
        }
    }
    12
}

/// Saves a stamped walk of `root` (with `deps/` loaded when present), runs the script,
/// opens warm and compares with a cold walk.
fn round_trip(root: &Path, what: &str) {
    let cache_dir = TempDir::new();
    let cache = TreeCache::new(Some(cache_dir.path().to_path_buf()));
    wait_out_racy();
    let mut t = walk(root, &opts()).unwrap();
    if let Some(ix) = t.find_rel("deps") {
        t = t.load_subtree(t.entry(ix).id).unwrap();
    }
    assert!(cache.save(&t, None).unwrap(), "{what}: saved");
    let dirs = t
        .iter()
        .filter(|(_, e)| e.is_dir && !e.flags.contains(EntryFlags::UNLOADED))
        .count()
        + 1;

    // Nothing changed: nothing re-listed.
    let (same, o) = cache.open(root, &opts(), &mut Restat).unwrap();
    assert_eq!(
        o,
        Outcome::Warm {
            checked: dirs,
            dirty: 0
        },
        "{what}: unchanged"
    );
    assert_same(&same, &t, what);

    let touched = script(root, &t);
    let (warm, o) = cache.open(root, &opts(), &mut Restat).unwrap();
    let Outcome::Warm { checked, dirty } = o else {
        panic!("{what}: {o:?}");
    };
    assert_eq!(checked, dirs, "{what}: every walked directory stat'ed");
    assert!(
        dirty > 0 && dirty <= touched,
        "{what}: {dirty} re-listed out of {checked}"
    );
    eprintln!(
        "{what}: {dirty} of {checked} directories re-listed, {} entries",
        warm.len()
    );
    assert_same(&warm, &cold_like(root, &warm), what);
    // IDs of entries that did not move are kept.
    let kept = t.iter().filter(|(ix, e)| {
        warm.index_of(e.id)
            .is_some_and(|w| warm.rel_path(w) == t.rel_path(*ix))
    });
    assert!(kept.count() > t.len() / 2, "{what}: IDs kept");

    // Refreshed and kept directories alike carry stamps for the next save.
    let unstamped = warm
        .iter()
        .filter(|(ix, e)| {
            e.is_dir && !e.flags.contains(EntryFlags::UNLOADED) && warm.dir_stamp(*ix).is_none()
        })
        .count();
    assert_eq!(unstamped, 0, "{what}: stamps");
    // The validated tree saves and reopens to itself.
    assert!(cache.save(&warm, None).unwrap());
    let (again, _) = cache.open(root, &opts(), &mut Restat).unwrap();
    assert_same(&again, &warm, what);
}

#[test]
fn warm_open_after_changes_matches_cold_generated() {
    let d = TempDir::new();
    let root = fixture::phoenix(d.path(), 40);
    round_trip(&root, "phoenix-40");
}

#[test]
fn warm_open_after_changes_matches_cold_fetched() {
    for name in ["phoenix-with-deps", "umbrella-with-deps"] {
        let Some(src) = fixture_paths::project_or_skip(name) else {
            continue;
        };
        let d = TempDir::new();
        let root = d.path().join(name);
        link_copy(&src, &root);
        round_trip(&root, name);
    }
}

#[test]
fn racy_stamps_are_relisted() {
    let d = TempDir::new();
    let root = fixture::phoenix(d.path(), 5);
    let cache_dir = TempDir::new();
    let cache = TreeCache::new(Some(cache_dir.path().to_path_buf()));
    let t = walk(&root, &opts()).unwrap();
    cache.save(&t, None).unwrap();
    // Within 2 s of creation every stamp is racy: everything is re-listed, still equal.
    fs::write(root.join("lib/late.ex"), "x").unwrap();
    let (warm, o) = cache.open(&root, &opts(), &mut Restat).unwrap();
    let Outcome::Warm { checked, dirty } = o else {
        panic!("{o:?}")
    };
    assert_eq!(checked, dirty);
    assert_same(&warm, &walk(&root, &opts()).unwrap(), "racy");
}

/// A journal stand-in: reports what it is told, checks the cursor it gets back.
struct FakeJournal {
    cursor: JournalCursor,
    answer: Option<Vec<DirtyDir>>,
    seen: Option<Option<JournalCursor>>,
}

impl ChangeSource for FakeJournal {
    fn cursor(&mut self, _root: &Path) -> Option<JournalCursor> {
        Some(self.cursor)
    }

    fn changes(&mut self, _tree: &ProjectTree, journal: Option<&JournalCursor>) -> Changes {
        self.seen = Some(journal.copied());
        match &self.answer {
            Some(d) => Changes::Dirs {
                dirty: d.clone(),
                checked: 0,
            },
            None => Changes::Gap,
        }
    }
}

#[test]
fn journal_cursor_round_trips_and_gap_walks() {
    let d = TempDir::new();
    let root = fixture::phoenix(d.path(), 5);
    let cache_dir = TempDir::new();
    let cache = TreeCache::new(Some(cache_dir.path().to_path_buf()));
    let t = walk(&root, &opts()).unwrap();
    let mut j = FakeJournal {
        cursor: JournalCursor {
            kind: 7,
            data: [3; 24],
        },
        answer: Some(Vec::new()),
        seen: None,
    };
    let c = j.cursor(&root);
    cache.save(&t, c.as_ref()).unwrap();
    // The journal names the one changed directory: only it is re-listed.
    fs::write(root.join("lib/journal.ex"), "x").unwrap();
    let lib = t.entry(t.find_rel("lib").unwrap()).id;
    j.answer = Some(vec![DirtyDir {
        dir: lib,
        mode: Refresh::Shallow,
    }]);
    let (warm, o) = cache.open(&root, &opts(), &mut j).unwrap();
    assert_eq!(j.seen, Some(c));
    assert_eq!(
        o,
        Outcome::Warm {
            checked: 0,
            dirty: 1
        }
    );
    assert!(warm.find_rel("lib/journal.ex").is_some());
    // A gap (journal wrapped or reset) walks.
    j.answer = None;
    fs::write(root.join("test/unseen.exs"), "x").unwrap();
    let (cold, o) = cache.open(&root, &opts(), &mut j).unwrap();
    assert_eq!(o, Outcome::Cold(ColdReason::Gap));
    assert_same(&cold, &walk(&root, &opts()).unwrap(), "gap");
}

#[test]
fn damaged_or_foreign_files_are_not_trusted() {
    let d = TempDir::new();
    let root = fixture::phoenix(d.path(), 5);
    let cache_dir = TempDir::new();
    let cache = TreeCache::new(Some(cache_dir.path().to_path_buf()));
    let t = walk(&root, &opts()).unwrap();
    let file = cache.file(&root).unwrap();
    let good = {
        cache.save(&t, None).unwrap();
        fs::read(&file).unwrap()
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("truncated", good[..good.len() / 2].to_vec()),
        ("empty", Vec::new()),
        ("flipped", {
            let mut b = good.clone();
            let i = b.len() - 7;
            b[i] ^= 0x40;
            b
        }),
        ("bad magic", {
            let mut b = good.clone();
            b[0] = b'X';
            b
        }),
    ];
    for (what, bytes) in cases {
        fs::write(&file, &bytes).unwrap();
        let (tree, o) = cache.open(&root, &opts(), &mut Restat).unwrap();
        assert_eq!(o, Outcome::Cold(ColdReason::Rejected), "{what}");
        assert!(!file.exists(), "{what}: deleted");
        assert_same(&tree, &t, what);
    }
    // Other options: not this tree's file (kept for the options it was written with).
    fs::write(&file, &good).unwrap();
    let other = WalkOptions {
        show_ignored: false,
        ..opts()
    };
    let (_, o) = cache.open(&root, &other, &mut Restat).unwrap();
    assert_eq!(o, Outcome::Cold(ColdReason::Missing));
    // Nothing saved for a truncated tree.
    let small = WalkOptions {
        max_entries: 10,
        ..opts()
    };
    let tt = walk(&root, &small).unwrap();
    assert!(tt.truncated());
    assert!(!cache.save(&tt, None).unwrap());
    // A disabled cache walks.
    let (_, o) = TreeCache::new(None)
        .open(&root, &opts(), &mut Restat)
        .unwrap();
    assert_eq!(o, Outcome::Cold(ColdReason::Disabled));
}

#[test]
fn workspace_saves_on_close_and_opens_warm() {
    let d = TempDir::new();
    let root = fixture::phoenix(d.path(), 10);
    let cache_dir = TempDir::new();
    let persist = || Persist {
        cache: TreeCache::new(Some(cache_dir.path().to_path_buf())),
        source: Box::new(Restat),
    };
    let first = |ws: &FsWorkspace| loop {
        match ws.recv_timeout(Duration::from_secs(20)) {
            Some(WorkspaceEvent::Tree(t)) => return t,
            Some(_) => {}
            None => panic!("no tree"),
        }
    };
    wait_out_racy();
    let ws = FsWorkspace::open_with(
        &root,
        opts(),
        WatchConfig::default(),
        Some(persist()),
        || {},
    );
    let t1 = first(&ws);
    assert_eq!(ws.outcome(), Some(Outcome::Cold(ColdReason::Missing)));
    drop(ws);
    fs::write(root.join("lib/while_closed.ex"), "x").unwrap();
    let ws = FsWorkspace::open_with(
        &root,
        opts(),
        WatchConfig::default(),
        Some(persist()),
        || {},
    );
    let t2 = first(&ws);
    assert!(
        matches!(ws.outcome(), Some(Outcome::Warm { dirty: 1.., .. })),
        "{:?}",
        ws.outcome()
    );
    assert!(t2.find_rel("lib/while_closed.ex").is_some());
    assert_same(&t2, &walk(&root, &opts()).unwrap(), "workspace");
    assert_eq!(
        t2.entry(t2.find_rel("lib").unwrap()).id,
        t1.entry(t1.find_rel("lib").unwrap()).id,
        "IDs survive the restart"
    );
    // Still watched after a warm open. On Linux this write usually lands before the
    // directory's watch exists (watches follow the published tree): the re-stat after
    // adding them finds it (ADR 0354).
    fs::write(root.join("lib/after_open.ex"), "x").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(WorkspaceEvent::Tree(t)) = ws.recv_timeout(Duration::from_millis(200))
            && t.find_rel("lib/after_open.ex").is_some()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "change after warm open"
        );
    }
}
