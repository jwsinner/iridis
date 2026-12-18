//! Where the fetched and generated fixtures live (ticket A-03, ADR 0181), for benchmarks,
//! examples and tests. Std-only; included with `#[path]` by `xtask` (which fills the
//! cache) and by any bench or example that needs a fixture:
//!
//! ```ignore
//! #[path = "../../../fixtures/support/fixture_paths.rs"]
//! mod fixture_paths;
//!
//! let Some(root) = fixture_paths::project_or_skip("phoenix-with-deps") else { return };
//! ```
//!
//! The cache directory is `IRIDIS_FIXTURES_DIR` if set, else `<cargo target dir>/fixtures`
//! (found from `CARGO_TARGET_DIR`, then from the running executable's `CACHEDIR.TAG`
//! ancestor, then `<workspace>/target`). A fixture counts as present only when its stamp
//! file (`<cache>/<name>.stamp`, written last by `cargo xtask fixtures fetch`) names the
//! pin `fixtures/manifest.toml` has now, so a bench never measures a stale checkout.

#![allow(dead_code)] // each includer uses a subset

use std::path::{Path, PathBuf};

/// `fixtures/manifest.toml`, compiled in so the pin check needs no TOML parser.
pub const MANIFEST: &str = include_str!("../manifest.toml");

/// The value of `key` (a one-line string, quotes stripped) in the `[[fixture]]` table whose
/// `name` is `name`.
pub fn manifest_value(name: &str, key: &str) -> Option<&'static str> {
    let mut current: Option<&str> = None;
    for line in MANIFEST.lines() {
        let line = line.trim();
        if line == "[[fixture]]" {
            current = None;
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        let Some(v) = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
            continue;
        };
        if k == "name" {
            current = Some(v);
        } else if k == key && current == Some(name) {
            return Some(v);
        }
    }
    None
}

/// The workspace root (the directory holding `fixtures/manifest.toml`).
pub fn workspace_root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors()
        .find(|d| d.join("fixtures/manifest.toml").is_file())
        .unwrap_or(here)
        .to_path_buf()
}

fn target_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CARGO_TARGET_DIR").filter(|d| !d.is_empty()) {
        let d = PathBuf::from(d);
        return if d.is_absolute() {
            d
        } else {
            workspace_root().join(d)
        };
    }
    // Benchmarks and examples run from `<target>/<profile>/…`; cargo marks the target
    // directory with CACHEDIR.TAG. This also holds inside the Valgrind container, which
    // mounts the target directory at the same path.
    if let Ok(exe) = std::env::current_exe()
        && let Some(t) = exe.ancestors().find(|d| d.join("CACHEDIR.TAG").is_file())
    {
        return t.to_path_buf();
    }
    workspace_root().join("target")
}

/// The fixture cache directory.
pub fn cache_dir() -> PathBuf {
    match std::env::var_os("IRIDIS_FIXTURES_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => target_dir().join("fixtures"),
    }
}

/// The stamp file of `name` (`key = "value"` lines; written last by the fetcher).
pub fn stamp_path(cache: &Path, name: &str) -> PathBuf {
    cache.join(format!("{name}.stamp"))
}

/// The value of `key` in a stamp's text.
pub fn stamp_value<'a>(stamp: &'a str, key: &str) -> Option<&'a str> {
    stamp.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"'))
    })
}

/// The root of fetched fixture `name` (a project directory, `subdir` applied), or why it
/// can't be used.
pub fn project(name: &str) -> Result<PathBuf, String> {
    let Some(commit) = manifest_value(name, "commit") else {
        return Err(format!(
            "fixture {name} is not a fetched fixture in fixtures/manifest.toml"
        ));
    };
    let cache = cache_dir();
    let hint = format!("run `cargo xtask fixtures fetch {name}`");
    let stamp = std::fs::read_to_string(stamp_path(&cache, name)).map_err(|_| {
        format!(
            "fixture {name} not fetched into {} ({hint})",
            cache.display()
        )
    })?;
    if stamp_value(&stamp, "commit") != Some(commit) {
        return Err(format!(
            "fixture {name} in {} is not at the pinned commit ({hint})",
            cache.display()
        ));
    }
    let mut root = cache.join(name);
    if let Some(sub) = manifest_value(name, "subdir").filter(|s| !s.is_empty()) {
        root.push(sub);
    }
    Ok(root)
}

/// [`project`], printing a skip message to stderr instead of failing.
pub fn project_or_skip(name: &str) -> Option<PathBuf> {
    match project(name) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("skip: {e}");
            None
        }
    }
}

/// Every fetched fixture named in the manifest, in manifest order (`kind = "git"`).
pub fn fetched_names() -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut name = None;
    for line in MANIFEST.lines().map(str::trim) {
        if line == "[[fixture]]" {
            name = None;
        } else if let Some(v) = line.strip_prefix("name = ") {
            name = Some(v.trim_matches('"'));
        } else if line == "kind = \"git\""
            && let Some(n) = name
        {
            out.push(n);
        }
    }
    out
}
