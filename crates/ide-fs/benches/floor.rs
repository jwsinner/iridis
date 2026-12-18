//! The walk's floor: list exactly the directories the walk lists, with the fewest
//! syscalls (Linux: `openat` relative to the parent + `getdents64` into one 64 KiB buffer +
//! `close`; elsewhere `read_dir`), storing nothing, sorting nothing, matching nothing
//! (docs/perf/b-03-walk.md).

#![allow(dead_code)]

use ide_fs::{EntryFlags, NO_PARENT, ProjectTree};

/// Lists every directory `tree` walked; returns the number of entries seen.
pub fn floor(tree: &ProjectTree) -> usize {
    imp::floor(tree)
}

fn walked(tree: &ProjectTree, ix: u32) -> bool {
    let e = &tree.entries()[ix as usize];
    e.is_dir && !e.flags.contains(EntryFlags::UNLOADED)
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use rustix::fd::OwnedFd;
    use rustix::fs::{Mode, OFlags, RawDir, openat};
    use std::mem::MaybeUninit;

    const FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);

    fn list(fd: &OwnedFd, buf: &mut [MaybeUninit<u8>]) -> usize {
        let mut n = 0;
        let mut it = RawDir::new(fd, buf);
        while let Some(Ok(_)) = it.next() {
            n += 1;
        }
        n
    }

    fn rec(tree: &ProjectTree, dir: u32, fd: &OwnedFd, buf: &mut [MaybeUninit<u8>]) -> usize {
        let mut n = list(fd, buf);
        for c in tree.children(dir).collect::<Vec<_>>() {
            if walked(tree, c)
                && let Ok(child) = openat(fd, tree.name(c), FLAGS, Mode::empty())
            {
                n += rec(tree, c, &child, buf);
            }
        }
        n
    }

    pub fn floor(tree: &ProjectTree) -> usize {
        let mut buf = vec![MaybeUninit::uninit(); 64 * 1024];
        let fd = rustix::fs::open(tree.root(), FLAGS, Mode::empty()).unwrap();
        rec(tree, NO_PARENT, &fd, &mut buf)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    use std::path::Path;

    fn rec(tree: &ProjectTree, dir: u32, path: &Path) -> usize {
        let mut n = std::fs::read_dir(path).map(|rd| rd.count()).unwrap_or(0);
        for c in tree.children(dir).collect::<Vec<_>>() {
            if walked(tree, c) {
                n += rec(tree, c, &path.join(tree.name(c)));
            }
        }
        n
    }

    pub fn floor(tree: &ProjectTree) -> usize {
        rec(tree, NO_PARENT, tree.root())
    }
}
