//! The token lint (U-01: "every surface uses the tokens; a lint or test checks this").
//!
//! Fails on ad hoc styling in views: colour literals (`rgb(`, `rgba(`, `hsla(`), pixel
//! literals (`px(12.)`), GPUI's stock text sizes (`text_sm()` …), stock radii
//! (`rounded_md()` …) and literal translucency (`.opacity(0.5)`, `.alpha(0.2)`). Allowed:
//! - everything under `design/` (where the tokens are defined);
//! - a pixel literal in a named `const` or `static` (a view's own layout dimension, such as
//!   a column width, named once);
//! - test modules (from `#[cfg(test)]` to the end of the file).
//!
//! Files that predate the tokens are listed in [`ALLOWED`] with their current count. The
//! list only shrinks: a file over its count fails (use the tokens), and a file under it
//! fails too (lower the count, or delete the line), so the list always says how much is
//! left. Files waiting on phase 2 of U-01 (the editor, the Hex views and the fetch panel,
//! owned by other lanes while U-01 runs) are among them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `(file under src/, violations allowed)`. Shrink-only.
const ALLOWED: &[(&str, usize)] = &[
    ("diff_view.rs", 2),
    ("editor/breadcrumbs.rs", 2),
    ("editor/mod.rs", 2),
    ("exunit_ui/dock.rs", 3),
    ("exunit_ui/failure.rs", 5),
    ("exunit_ui/nav.rs", 1),
    ("floor.rs", 4),
    ("git_ui/changes.rs", 1),
    ("hex_ui/detail.rs", 34),
    ("hex_ui/fetch.rs", 27),
    ("hex_ui/mod.rs", 12),
    ("lsp/providers.rs", 1),
    ("outline/mod.rs", 4),
    ("picker.rs", 1),
    ("problems.rs", 3),
    ("references.rs", 4),
    ("runtime_ui/console.rs", 1),
    ("runtime_ui/view.rs", 17),
    ("search_panel.rs", 8),
    ("terminal/element.rs", 11),
    ("terminal/mod.rs", 1),
    ("terminal/panel.rs", 1),
    ("terminal/run_ui.rs", 4),
    ("workspace.rs", 1),
    ("workspace_files.rs", 2),
    ("workspace_format.rs", 2),
    ("workspace_lsp.rs", 1),
    ("workspace_terminal.rs", 4),
    ("workspace_tests.rs", 1),
    ("workspace_trust.rs", 1),
    ("workspace_warm.rs", 1),
];

fn patterns() -> regex::Regex {
    regex::Regex::new(concat!(
        r"\brgba?\(|\bhsla\(|\bpx\(\s*-?[0-9]",
        r"|\.text_(?:xs|sm|base|lg|xl|2xl|3xl)\(\)",
        r"|\.rounded_(?:sm|md|lg|xl|2xl|3xl)\(\)",
        r"|\.opacity\(\s*[0-9.]|\.alpha\(\s*[0-9.]",
    ))
    .unwrap()
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Violations per file (relative to `src/`, `/`-separated).
fn count(src: &Path) -> BTreeMap<String, usize> {
    let re = patterns();
    let mut files = Vec::new();
    rs_files(src, &mut files);
    let mut out = BTreeMap::new();
    for f in files {
        let rel = f
            .strip_prefix(src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with("design/") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let mut n = 0;
        let mut prev_cfg_test = false;
        for line in text.lines() {
            let t = line.trim_start();
            if prev_cfg_test && t.starts_with("mod ") {
                break;
            }
            prev_cfg_test = t.starts_with("#[cfg(test)]");
            if t.starts_with("//") {
                continue;
            }
            let named = [
                "const ",
                "pub const ",
                "pub(crate) const ",
                "static ",
                "pub static ",
            ]
            .iter()
            .any(|k| t.starts_with(k));
            for m in re.find_iter(line) {
                if named && m.as_str().starts_with("px(") {
                    continue;
                }
                n += 1;
            }
        }
        if n > 0 {
            out.insert(rel, n);
        }
    }
    out
}

#[test]
fn views_use_the_design_tokens() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let have = count(&src);
    let allowed: BTreeMap<&str, usize> = ALLOWED.iter().copied().collect();
    let mut errors = Vec::new();
    for (file, &n) in &have {
        match allowed.get(file.as_str()) {
            None => errors.push(format!(
                "{file}: {n} ad hoc colour/size/text-size/radius uses; use crate::design"
            )),
            Some(&a) if n > a => errors.push(format!(
                "{file}: {n} ad hoc uses, {a} allowed; use crate::design for the new ones"
            )),
            Some(&a) if n < a => errors.push(format!(
                "{file}: {n} ad hoc uses, {a} allowed: lower its count in design/lint.rs"
            )),
            _ => {}
        }
    }
    for file in allowed.keys() {
        if !have.contains_key(*file) {
            errors.push(format!("{file}: clean now: remove it from design/lint.rs"));
        }
    }
    let table: String = have
        .iter()
        .map(|(f, n)| format!("    ({f:?}, {n}),\n"))
        .collect();
    assert!(
        errors.is_empty(),
        "{}\n\ncurrent counts:\n{table}",
        errors.join("\n")
    );
}

#[test]
fn the_lint_catches_each_pattern() {
    let re = patterns();
    for bad in [
        ".bg(rgb(0x112233))",
        "hsla(0., 0., 0., 1.)",
        ".w(px(12.))",
        ".text_sm()",
        ".rounded_md()",
        "theme.warning.opacity(0.1)",
        "c.alpha(0.5)",
    ] {
        assert!(re.is_match(bad), "{bad}");
    }
    for ok in [
        ".text_ui()",
        ".rounded(radius::SM)",
        ".h(size::ROW)",
        ".rounded_full()",
        "spx(3)",
        ".opacity(opacity::DISABLED)",
    ] {
        assert!(!re.is_match(ok), "{ok}");
    }
}
