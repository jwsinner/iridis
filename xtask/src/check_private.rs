//! `cargo xtask check-private`: no tracked file holds this machine's home folder or the
//! user name it runs as (the repository is public). It reuses the scan the demo builds run
//! on their binaries (ADRs 1211 and 1236): the home folder in each form it is written in,
//! and the user name, in UTF-8 and UTF-16, with common account names (`root`, `user`, …)
//! left out. `--file <path>` scans that file instead (a capture before it is committed).
//!
//! Compressed files (PNG screenshots, zips) can't be read this way: look at a screenshot
//! before committing it.

use std::fs;
use std::path::PathBuf;

use crate::demo::linux::{Identity, build_identity, private_traces};
use crate::util::{self, Res};

/// Files larger than this are not read (none is tracked today; a large blob would be a
/// mistake of its own).
const MAX_BYTES: u64 = 64 * 1024 * 1024;

pub fn cmd(rest: &[String]) -> Res<()> {
    let mut only: Vec<PathBuf> = Vec::new();
    let mut args = rest.iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--file" => only.push(args.next().ok_or("--file needs a path")?.into()),
            _ => return Err(format!("check-private takes only --file <path>, got {a:?}")),
        }
    }
    let root = util::root();
    let id = build_identity();
    let paths: Vec<(String, PathBuf)> = if only.is_empty() {
        let listing = util::output(util::git(&root).args(["ls-files", "-z"]))?;
        listing
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| (p.to_owned(), root.join(p)))
            .collect()
    } else {
        only.into_iter()
            .map(|p| (p.display().to_string(), p))
            .collect()
    };
    let (files, found) = scan(&paths, &id)?;
    let what = if rest.is_empty() {
        "tracked files"
    } else {
        "files"
    };
    if found.is_empty() {
        println!("{files} {what}: no home folder or user name of this machine");
        Ok(())
    } else {
        Err(format!(
            "{} trace(s) of this machine's home folder or user name in {what}:\n  {}\n\
             If the user name is an ordinary word, a hit may be just the word: look at each. \
             Run again with USER (USERNAME on Windows) set to `user` to check the home \
             folder alone.",
            found.len(),
            found.join("\n  ")
        ))
    }
}

/// Scans each `(name, path)`; deleted files, folders and files over [`MAX_BYTES`] are
/// skipped. Returns how many were read and one line per trace.
fn scan(paths: &[(String, PathBuf)], id: &Identity) -> Res<(usize, Vec<String>)> {
    let mut found = Vec::new();
    let mut files = 0usize;
    for (name, full) in paths {
        let Ok(meta) = fs::metadata(full) else {
            continue; // deleted in the working tree
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            continue;
        }
        let bytes = fs::read(full).map_err(|e| format!("{name}: {e}"))?;
        files += 1;
        for (offset, context) in private_traces(&bytes, id) {
            found.push(format!("{name} (byte {offset}): {context}"));
        }
    }
    Ok((files, found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_names_each_trace_and_skips_missing_files() {
        let dir = std::env::temp_dir().join(format!("xtask-private-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // An htop row (the user column) and a clean file.
        let capture = dir.join("htop.bin");
        fs::write(&capture, b"\x1b[0m 4242 alice     20   0 \x1b[K").unwrap();
        fs::write(dir.join("clean.txt"), b"/home/user/x malice").unwrap();
        let paths: Vec<(String, PathBuf)> = ["htop.bin", "clean.txt", "gone.txt"]
            .iter()
            .map(|n| (n.to_string(), dir.join(n)))
            .collect();
        let (files, found) = scan(&paths, &Identity::new("/home/alice", "alice")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(files, 2);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("htop.bin (byte 10): "), "{found:?}");
    }
}
