//! The API the current GUI (crates/ide-ui: file_tree.rs, workspace.rs, editor.rs) uses,
//! exercised exactly as it calls it, so ide-fs changes that would break the GUI fail here
//! (ide-ui itself needs system GUI libraries to build). See README "GUI contract".

#![allow(clippy::disallowed_macros)] // HOT-OK: tests only

mod common;

use std::fs;

use common::TempDir;
use ide_fs::{Entry, FileStamp, NO_PARENT, ProjectTree, ReadText, WalkOptions, WriteError};

#[test]
fn gui_calls_still_work() {
    let d = TempDir::new();
    for p in ["lib/a.ex", "lib/b/c.ex", "test/a_test.exs", "mix.exs"] {
        let path = d.path().join(p);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    // workspace.rs
    let tree: ProjectTree = ide_fs::walk(d.path(), &WalkOptions::default()).unwrap();
    let _ = (tree.len(), tree.file_count(), tree.truncated());
    for n in 0..tree.file_count() {
        let rel: &str = tree.file_rel_path(n);
        let path = tree.path(tree.file_entry(n));
        assert!(path.ends_with(rel));
    }
    assert_eq!(tree.file_rel_paths().count(), 4);
    // file_tree.rs
    let names: Vec<String> = (0..tree.len() as u32)
        .map(|i| tree.name(i).to_owned())
        .collect();
    assert_eq!(names.len(), tree.len());
    for (i, e) in tree.iter() {
        let e: Entry = e;
        let _ = (
            e.depth,
            e.is_dir,
            e.subtree_end,
            tree.parent(i) == NO_PARENT,
            i,
        );
        assert_eq!(tree.entry(i), e);
    }
    let mut rows = Vec::new();
    tree.visit(|ix, e| {
        rows.push(ix);
        e.depth == 0
    });
    assert!(!rows.is_empty());
    let entry = tree.find(&d.path().join("lib/b/c.ex")).unwrap();
    let mut p = tree.parent(entry);
    while p != NO_PARENT {
        p = tree.parent(p);
    }
    // editor.rs
    let path = d.path().join("lib/a.ex");
    let read: ReadText = ide_fs::read_text(&path).unwrap();
    let stamp: Option<FileStamp> = Some(read.stamp);
    let _ = (read.lossy, read.text.len());
    let _ = ide_fs::current_stamp(&path).ok().flatten();
    let s2 = ide_fs::write_text_checked(&path, "y", stamp).unwrap();
    fs::write(&path, "external").unwrap();
    match ide_fs::write_text_checked(&path, "z", Some(s2)) {
        Err(WriteError::Conflict { current }) => assert!(current.is_some()),
        Err(WriteError::Io(e)) => panic!("{e}"),
        Ok(_) => panic!("must conflict"),
    }
}

/// A symbolic link to a file outside the tree is an ordinary file of the tree (Go to File
/// lists it; batch H's save-then-quit journey opens one).
#[cfg(unix)]
#[test]
fn a_linked_file_is_listed() {
    let d = TempDir::new();
    let out = TempDir::new();
    fs::create_dir_all(d.path().join("lib")).unwrap();
    fs::write(out.path().join("money.ex"), "x").unwrap();
    std::os::unix::fs::symlink(out.path().join("money.ex"), d.path().join("lib/money.ex")).unwrap();
    let tree: ProjectTree = ide_fs::walk(d.path(), &WalkOptions::default()).unwrap();
    let files: Vec<&str> = tree.file_rel_paths().collect();
    assert_eq!(files, ["lib/money.ex"]);
}
