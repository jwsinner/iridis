//! Embeds the commit the app was built from as `IRIDIS_COMMIT` (About, Export Diagnostics;
//! ADR 0631).
//!
//! - `IRIDIS_COMMIT` in the build environment wins (packaging scripts set it).
//! - Release builds ask git (`rev-parse --short=12 HEAD`) and rebuild when HEAD moves.
//!   Uncommitted changes are not flagged: this script reruns only when HEAD moves.
//! - Debug builds say `dev`: asking git there would rebuild this crate after every commit.
//!
//! No git, or not a checkout: `unknown`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=IRIDIS_COMMIT");
    let commit = match std::env::var("IRIDIS_COMMIT") {
        Ok(c) if !c.trim().is_empty() => c.trim().to_owned(),
        _ if std::env::var("PROFILE").as_deref() == Ok("release") => {
            git_commit().unwrap_or_else(|| "unknown".to_owned())
        }
        _ => "dev".to_owned(),
    };
    println!("cargo:rustc-env=IRIDIS_COMMIT={commit}");
}

fn git(args: &[&str]) -> Option<String> {
    let dir = std::env::var_os("CARGO_MANIFEST_DIR")?;
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!s.is_empty()).then_some(s)
}

fn git_commit() -> Option<String> {
    let hash = git(&["rev-parse", "--short=12", "HEAD"])?;
    // Rebuild when HEAD moves: HEAD itself, the branch it names, and packed refs. Only
    // files that exist (a missing one would rerun this script on every build).
    let git_dir = git(&["rev-parse", "--absolute-git-dir"]).map(PathBuf::from);
    let common =
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).map(PathBuf::from);
    if let Some(d) = &git_dir {
        watch(&d.join("HEAD"));
        if let Ok(head) = std::fs::read_to_string(d.join("HEAD"))
            && let Some(r) = head.trim().strip_prefix("ref: ")
        {
            for base in [Some(d), common.as_ref()].into_iter().flatten() {
                watch(&base.join(r));
            }
        }
    }
    if let Some(c) = &common {
        watch(&c.join("packed-refs"));
    }
    Some(hash)
}

fn watch(p: &Path) {
    if p.exists() {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}
