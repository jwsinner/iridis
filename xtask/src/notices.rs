//! `cargo xtask notices`: third-party notices for a shipped binary (ticket F-02, ADR 0281).
//!
//! The notices cover every crate in the binary's *normal* dependency graph for one target
//! (`cargo metadata --filter-platform`). Build and dev dependencies are left out because they
//! are not distributed. Proc-macros are kept, because code they generate is in the binary.
//! For each crate the file gives its name, version, licence expression and repository, plus
//! every licence, copying and notice file the published package ships. Identical texts are
//! printed once, with the list of crates that use them.
//!
//! A crate that ships no licence file gets the vendored standard text (`xtask/licenses/`)
//! of a licence its expression allows (MIT preferred, then Apache-2.0), headed by the authors
//! from its `Cargo.toml`. Any other crate without a file is an error, so a new dependency can't
//! slip into a build without its notice. The output is deterministic: the same `Cargo.lock`
//! gives the same bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::util::{self, Res};

const MIT: &str = include_str!("../licenses/MIT.txt");
const APACHE: &str = include_str!("../licenses/Apache-2.0.txt");

/// The binary crate whose graph is covered.
pub const BINARY_PACKAGE: &str = "ide-ui";
/// Name of the file inside a package.
pub const FILE_NAME: &str = "THIRD-PARTY-NOTICES.txt";

const USAGE: &str = "usage: cargo xtask notices [--target <triple>] [--out <file>] [--check <file>]
  Writes the third-party notices for ide-ui's dependency graph on <triple>
  (default x86_64-pc-windows-msvc) to <file> (default stdout). --check fails if <file> differs.";

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    source: Option<String>,
    license: Option<String>,
    license_file: Option<String>,
    repository: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<NodeDep>,
}

#[derive(Deserialize)]
struct NodeDep {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}

#[derive(Deserialize)]
struct DepKind {
    kind: Option<String>,
}

/// One crate's entry in the notices.
#[derive(Debug, PartialEq)]
pub struct Crate {
    pub name: String,
    pub version: String,
    pub license: String,
    pub repository: String,
    /// `(label, text)`: a file the package ships, or the vendored text it falls back to.
    pub texts: Vec<(String, String)>,
}

/// Runs `cargo xtask notices`.
pub fn cmd(args: &[String]) -> Res<()> {
    let mut target = "x86_64-pc-windows-msvc".to_owned();
    let mut out: Option<PathBuf> = None;
    let mut check: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--target" => target = val()?,
            "--out" => out = Some(PathBuf::from(val()?)),
            "--check" => check = Some(PathBuf::from(val()?)),
            _ => return Err(USAGE.into()),
        }
    }
    let text = generate(&target)?;
    if let Some(c) = check {
        let have = fs::read_to_string(&c).map_err(|e| format!("{}: {e}", c.display()))?;
        if have != text {
            return Err(format!(
                "{} is out of date: run cargo xtask notices --out",
                c.display()
            ));
        }
        eprintln!("{}: up to date", c.display());
    }
    match out {
        Some(p) => fs::write(&p, &text).map_err(|e| format!("{}: {e}", p.display()))?,
        None if !args.iter().any(|a| a == "--check") => print!("{text}"),
        None => {}
    }
    Ok(())
}

/// The notices text for [`BINARY_PACKAGE`] on `target`.
pub fn generate(target: &str) -> Res<String> {
    let json = util::output(util::cargo().current_dir(util::root()).args([
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        target,
    ]))?;
    let meta: Metadata = serde_json::from_str(&json).map_err(|e| format!("cargo metadata: {e}"))?;
    let crates = collect(&meta)?;
    Ok(render(target, &crates))
}

fn collect(meta: &Metadata) -> Res<Vec<Crate>> {
    let pkgs: BTreeMap<&str, &Package> = meta.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let nodes: BTreeMap<&str, &Node> = meta
        .resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let root = meta
        .packages
        .iter()
        .find(|p| p.name == BINARY_PACKAGE && p.source.is_none())
        .ok_or_else(|| format!("{BINARY_PACKAGE} is not in the workspace"))?;
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut stack = vec![root.id.as_str()];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let node = nodes
            .get(id)
            .ok_or_else(|| format!("{id}: not in the resolve graph"))?;
        for d in &node.deps {
            // `kind: null` is a normal dependency; "build" and "dev" are not shipped.
            if d.dep_kinds.iter().any(|k| k.kind.is_none()) {
                stack.push(&d.pkg);
            }
        }
    }
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for id in seen {
        let p = pkgs[id];
        if p.source.is_none() {
            continue; // Iridis' own crates
        }
        // Which licences are allowed is deny.toml's job (`cargo deny check`), not this one's.
        let license = p
            .license
            .clone()
            .unwrap_or_else(|| "(none given)".to_owned());
        let dir = p
            .manifest_path
            .parent()
            .ok_or("manifest without a directory")?;
        let mut texts = shipped_texts(dir, p.license_file.as_deref())?;
        if texts.is_empty() {
            match fallback(&license) {
                Some((spdx, body)) => texts.push((
                    format!("{spdx} (standard text; the package ships no licence file)"),
                    with_authors(p, body),
                )),
                None => missing.push(format!("{} {} ({license})", p.name, p.version)),
            }
        }
        out.push(Crate {
            name: p.name.clone(),
            version: p.version.clone(),
            license,
            repository: p.repository.clone().unwrap_or_default(),
            texts,
        });
    }
    if !missing.is_empty() {
        return Err(format!(
            "no licence file and no vendored text for: {}\n\
             add the licence's standard text to xtask/licenses/ and to `fallback` (ADR 0281)",
            missing.join(", ")
        ));
    }
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(out)
}

/// True for the file names that carry licence terms or attribution.
fn is_notice_name(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "NOTICE",
        "COPYRIGHT",
        "UNLICENSE",
        "AUTHORS",
    ]
    .iter()
    .any(|p| u.starts_with(p))
}

/// Licence files at the top of the package and in a `LICENSES/` directory (REUSE layout),
/// plus `license-file` from its manifest. Sorted by path.
fn shipped_texts(dir: &Path, license_file: Option<&str>) -> Res<Vec<(String, String)>> {
    let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
    let list = |d: &Path| -> Vec<PathBuf> {
        fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    for p in list(dir) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if p.is_file() && is_notice_name(name) {
            paths.insert(p);
        } else if p.is_dir() && name.eq_ignore_ascii_case("LICENSES") {
            paths.extend(list(&p).into_iter().filter(|f| f.is_file()));
        }
    }
    if let Some(f) = license_file {
        let p = dir.join(f);
        if p.is_file() {
            paths.insert(p);
        }
    }
    let mut out = Vec::new();
    for p in paths {
        let bytes = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let rel = p
            .strip_prefix(dir)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        out.push((rel, normalize(&String::from_utf8_lossy(&bytes))));
    }
    Ok(out)
}

/// The vendored licence a crate without a file is given: MIT if its expression allows it,
/// else Apache-2.0. Expressions with `AND` need every term, so only those two are handled.
fn fallback(expr: &str) -> Option<(&'static str, &'static str)> {
    let words: Vec<&str> = expr
        .split(|c: char| c.is_whitespace() || "()/".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    if words.contains(&"AND") || words.contains(&"WITH") {
        return None;
    }
    if words.contains(&"MIT") {
        Some(("MIT", MIT))
    } else if words.contains(&"Apache-2.0") {
        Some(("Apache-2.0", APACHE))
    } else {
        None
    }
}

/// `Copyright (c) <authors>` over the standard text. Email addresses are left out.
fn with_authors(p: &Package, body: &str) -> String {
    let names: Vec<String> = p
        .authors
        .iter()
        .map(|a| a.split('<').next().unwrap_or(a).trim().to_owned())
        .filter(|a| !a.is_empty())
        .collect();
    let holder = if names.is_empty() {
        format!("the {} authors", p.name)
    } else {
        names.join(", ")
    };
    format!("Copyright (c) {holder}\n\n{}", normalize(body))
}

/// LF line ends, no trailing spaces, one final newline: so the same text dedupes.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.trim_start_matches('\u{feff}').lines() {
        out.push_str(line.trim_end());
        out.push('\n');
    }
    let t = out.trim_end_matches('\n').len();
    out.truncate(t);
    out.push('\n');
    out
}

/// Where the GPU shaders in the binary come from: they are compiled from a crate's source,
/// so that crate's licence covers them.
fn shader_note(target: &str) -> &'static str {
    if target.contains("windows") {
        "The Direct3D shader bytecode in iridis.exe is compiled from\n\
         gpui_renderer_d3d11's shaders.hlsl and is covered by that crate's licence."
    } else if target.contains("apple") {
        "The Metal shader library in Iridis is compiled from\n\
         gpui_platform_apple's shaders.metal and is covered by that crate's licence."
    } else {
        "The GPU shaders in iridis are compiled at run time from\n\
         gpui_renderer_wgpu's WGSL sources and are covered by that crate's licence."
    }
}

/// Icons and fonts (U-01; ADR 0452, 0453): what of them is in the binary, and whose.
const ART_NOTE: &str = "The icons in Iridis are Lucide icons (ISC licence), embedded from the\n\
     gpui-kit-assets crate; the Lucide licence text is in part 2 under that crate.\n\
     No fonts are bundled: Iridis draws with the operating system's own fonts.";

/// The notices file. Part 1 lists every crate; part 2 gives each distinct text once.
pub fn render(target: &str, crates: &[Crate]) -> String {
    let rule = "=".repeat(78);
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Third-party software notices for Iridis\n\n\
         Iridis includes the open-source software listed below. Each component is used under\n\
         the licence shown, and its licence and notice texts are reproduced in part 2.\n\
         Where a component offers a choice of licences, any of them may be applied.\n\n\
         Generated by `cargo xtask notices` from Cargo.lock for {target}\n\
         ({} components). {}\n\n{ART_NOTE}\n",
        crates.len(),
        shader_note(target)
    );
    let _ = writeln!(s, "{rule}\nPart 1: components\n{rule}\n");
    for c in crates {
        let _ = writeln!(s, "{} {}", c.name, c.version);
        let _ = writeln!(s, "    licence: {}", c.license);
        if !c.repository.is_empty() {
            let _ = writeln!(s, "    source:  {}", c.repository);
        }
    }
    // Distinct texts in first-appearance order, each with the crates that use it.
    let mut order: Vec<&str> = Vec::new();
    let mut users: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for c in crates {
        for (label, text) in &c.texts {
            let u = users.entry(text.as_str()).or_default();
            if u.is_empty() {
                order.push(text);
            }
            u.push(format!("{} {} ({label})", c.name, c.version));
        }
    }
    let _ = writeln!(
        s,
        "\n{rule}\nPart 2: licence and notice texts ({} distinct)\n{rule}",
        order.len()
    );
    for (i, text) in order.iter().enumerate() {
        let _ = writeln!(s, "\n--- Text {} ---\nUsed by:", i + 1);
        for u in &users[text] {
            let _ = writeln!(s, "    {u}");
        }
        let _ = writeln!(s);
        s.push_str(text);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_prefers_mit_and_refuses_and() {
        assert_eq!(fallback("MIT OR Apache-2.0").map(|f| f.0), Some("MIT"));
        assert_eq!(fallback("MIT/Apache-2.0").map(|f| f.0), Some("MIT"));
        assert_eq!(fallback("Apache-2.0").map(|f| f.0), Some("Apache-2.0"));
        assert_eq!(fallback("(MIT OR Apache-2.0) AND Unicode-3.0"), None);
        assert_eq!(fallback("BSD-3-Clause"), None);
    }

    #[test]
    fn normalize_dedupes_line_ends_and_bom() {
        assert_eq!(normalize("\u{feff}a  \r\nb\r\n\r\n"), "a\nb\n");
        assert_eq!(normalize("a\nb"), normalize("a\r\nb\n\n"));
    }

    #[test]
    fn authors_lose_emails() {
        let p = Package {
            id: String::new(),
            name: "x".into(),
            version: "1.0.0".into(),
            source: None,
            license: None,
            license_file: None,
            repository: None,
            authors: vec!["Ada <ada@example.com>".into(), "Bob".into()],
            manifest_path: PathBuf::new(),
        };
        assert!(with_authors(&p, MIT).starts_with("Copyright (c) Ada, Bob\n\nPermission"));
    }

    #[test]
    fn render_prints_each_text_once() {
        let c = |n: &str| Crate {
            name: n.into(),
            version: "1.0.0".into(),
            license: "MIT".into(),
            repository: String::new(),
            texts: vec![("LICENSE".into(), "same\n".into())],
        };
        let s = render("t", &[c("a"), c("b")]);
        assert_eq!(s.matches("\nsame\n").count(), 1);
        assert!(s.contains("Lucide icons (ISC licence)") && s.contains("No fonts are bundled"));
        assert!(s.contains("    a 1.0.0 (LICENSE)\n    b 1.0.0 (LICENSE)\n"));
    }

    #[test]
    fn vendored_texts_are_complete() {
        assert!(APACHE.contains("END OF TERMS AND CONDITIONS"));
        assert!(MIT.starts_with("Permission is hereby granted"));
    }
}
