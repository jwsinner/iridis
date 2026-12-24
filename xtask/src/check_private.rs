//! `cargo xtask check-private`: no tracked file holds this machine's home folder or the
//! user name it runs as (the repository is public). It reuses the scan the demo builds run
//! on their binaries (ADR 1211): the home folder as a path, the user name as a whole word,
//! in UTF-8 and UTF-16, with common account names (`root`, `user`, …) left out.
//!
//! Compressed files (PNG screenshots, zips) can't be read this way: look at a screenshot
//! before committing it.

use std::fs;

use crate::demo::linux::{build_identity, private_traces};
use crate::util::{self, Res};

/// Files larger than this are not read (none is tracked today; a large blob would be a
/// mistake of its own).
const MAX_BYTES: u64 = 64 * 1024 * 1024;

pub fn cmd(rest: &[String]) -> Res<()> {
    if !rest.is_empty() {
        return Err(format!("check-private takes no arguments, got {rest:?}"));
    }
    let root = util::root();
    let (home, user) = build_identity();
    let listing = util::output(util::git(&root).args(["ls-files", "-z"]))?;
    let mut found = Vec::new();
    let mut files = 0usize;
    for path in listing.split('\0').filter(|p| !p.is_empty()) {
        let full = root.join(path);
        let Ok(meta) = fs::metadata(&full) else {
            continue; // deleted in the working tree
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            continue;
        }
        let bytes = fs::read(&full).map_err(|e| format!("{path}: {e}"))?;
        files += 1;
        for (offset, context) in private_traces(&bytes, &home, &user) {
            found.push(format!("{path} (byte {offset}): {context}"));
        }
    }
    if found.is_empty() {
        println!("{files} tracked files: no home folder or user name of this machine");
        Ok(())
    } else {
        Err(format!(
            "{} trace(s) of this machine's home folder or user name in tracked files:\n  {}",
            found.len(),
            found.join("\n  ")
        ))
    }
}
