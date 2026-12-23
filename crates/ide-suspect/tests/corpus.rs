//! O-02's acceptance corpus (ADR 0864): real output of real errors, captured on Elixir
//! 1.19.7 and 1.20.5, each with the expected suspect location, label and fix.
//!
//! - `tests/corpus/cases/<id>/case.txt`: the base project, what was run, which entry of
//!   the output to analyse, and the expectations (`expect.kind` is N-01's topic key,
//!   `expect.suspect` the right `file:line`, `expect.label` certain or likely,
//!   `expect.fix` a fix title that must be offered, `check` what proves the fix: the
//!   project compiles, or the failing test passes).
//! - `files/`: the case's own files, over the base project (`fixtures/library`, or
//!   `fixtures/phoenix` with O-01's overlay).
//! - `elixir-<version>.log`: what Elixir printed (`capture.sh`), or O-01's recording of
//!   the phoenix fixture (`log: ide-output:<name>`).
//!
//! [`corpus`] analyses every case on both versions: every *certain* suspect must be right,
//! *likely* ones must be right in at least 80 % of the cases, and the expected fix must be
//! offered. It prints the table and the misses. Applying each fix and undoing it must give
//! the original bytes back.
//!
//! The gated [`fixes_compile_or_pass`] (`IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-suspect
//! --test corpus -- --ignored --nocapture`) applies each library case's fix in a scratch
//! copy and runs `mix compile` or the failing test with Elixir 1.20.5.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ide_output::Output;
use ide_output::frames::Classifier;
use ide_suspect::{Analysis, Confidence, Edit, Sources, apply_edits, entry};

const VERSIONS: [&str; 2] = ["1.19.7", "1.20.5"];

fn here() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Case {
    id: String,
    fields: BTreeMap<String, String>,
}

impl Case {
    fn get(&self, k: &str) -> &str {
        self.fields.get(k).map_or("", String::as_str)
    }

    fn bases(&self) -> Vec<PathBuf> {
        let r = repo();
        let ov = r.join("crates/ide-output/tests/corpus/overlay");
        match self.get("base") {
            "library" => vec![r.join("fixtures/library")],
            "phoenix" => vec![ov.join("base"), r.join("fixtures/phoenix")],
            "phoenix+warnings" => vec![
                ov.join("warnings"),
                ov.join("base"),
                r.join("fixtures/phoenix"),
            ],
            b => panic!("{}: base {b}", self.id),
        }
    }

    fn log(&self, version: &str) -> Option<String> {
        let p = match self.get("log").strip_prefix("ide-output:") {
            Some(name) => repo().join(format!(
                "crates/ide-output/tests/corpus/elixir-{version}/{name}.log"
            )),
            None => here()
                .join("cases")
                .join(&self.id)
                .join(format!("elixir-{version}.log")),
        };
        std::fs::read_to_string(p).ok()
    }

    fn apps(&self) -> &'static [&'static str] {
        if self.get("base") == "library" {
            &["sample_bank"]
        } else {
            &["shop"]
        }
    }
}

fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut dirs: Vec<_> = std::fs::read_dir(here().join("cases"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|d| d.path())
        .collect();
    dirs.sort();
    for d in dirs {
        let text = std::fs::read_to_string(d.join("case.txt")).unwrap();
        let fields = text
            .lines()
            .filter_map(|l| {
                l.split_once(": ")
                    .or_else(|| l.strip_suffix(':').map(|k| (k, "")))
            })
            .map(|(k, v)| (k.to_owned(), v.replace("\\n", "\n")))
            .collect();
        out.push(Case {
            id: d.file_name().unwrap().to_string_lossy().into_owned(),
            fields,
        });
    }
    out
}

/// The case's files over its base project, from disk; the index's module table from
/// `defmodule` lines.
struct Project {
    roots: Vec<PathBuf>,
    modules: Vec<(String, String)>,
}

fn ex_files(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root.join(rel)) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name();
        let r = rel.join(&name);
        let n = name.to_string_lossy();
        if n == "_build" || n == "deps" || n.starts_with('.') {
            continue;
        }
        if e.path().is_dir() {
            ex_files(root, &r, out);
        } else if n.ends_with(".ex") {
            out.push(r);
        }
    }
}

impl Project {
    fn new(case: &Case) -> Project {
        let mut roots = vec![here().join("cases").join(&case.id).join("files")];
        roots.extend(case.bases());
        let mut modules = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for r in &roots {
            let mut files = Vec::new();
            ex_files(r, Path::new(""), &mut files);
            for f in files {
                let rel = f.to_string_lossy().replace('\\', "/");
                if !seen.insert(rel.clone()) {
                    continue;
                }
                let text = std::fs::read_to_string(r.join(&f)).unwrap_or_default();
                for l in text.lines() {
                    if let Some(m) = l.trim_start().strip_prefix("defmodule ")
                        && let Some(m) = m.strip_suffix(" do")
                    {
                        modules.push((m.trim().to_owned(), rel.clone()));
                    }
                }
            }
        }
        Project { roots, modules }
    }
}

impl Sources for Project {
    fn read(&self, file: &str) -> Option<Arc<str>> {
        self.roots
            .iter()
            .find_map(|r| std::fs::read_to_string(r.join(file)).ok())
            .map(Arc::from)
    }

    fn modules_named(&self, last: &str) -> Vec<String> {
        self.modules
            .iter()
            .filter(|(m, _)| m.rsplit('.').next() == Some(last))
            .map(|(m, _)| m.clone())
            .collect()
    }

    fn module_file(&self, module: &str) -> Option<String> {
        self.modules
            .iter()
            .find(|(m, _)| m == module)
            .map(|(_, f)| f.clone())
    }
}

fn select<'a>(out: &'a Output, sel: &str) -> Option<&'a ide_output::Entry> {
    if sel == "first-error" {
        return out.entries().find(|e| e.is_error() && !e.hidden);
    }
    let needle = sel.strip_prefix("contains:")?;
    out.entries().find(|e| out.entry_text(e).contains(needle))
}

struct Outcome {
    analysis: Option<Analysis>,
}

fn analyse(case: &Case, version: &str, src: &Project) -> Option<Outcome> {
    let log = case.log(version)?;
    let out = Output::from_text(&log, Classifier::with_apps(case.apps()));
    let e = select(&out, case.get("select"))?;
    Some(Outcome {
        analysis: entry::analyze(&out, e, src),
    })
}

fn place_text(a: &Analysis) -> String {
    a.suspect
        .as_ref()
        .map_or("-".into(), |s| format!("{}:{}", s.place.file, s.place.line))
}

#[test]
fn corpus() {
    let cases = cases();
    assert!(cases.len() >= 25, "{} cases", cases.len());
    let (mut certain, mut certain_ok, mut likely, mut likely_ok) = (0, 0, 0, 0);
    let mut problems: Vec<String> = Vec::new();
    let mut likely_misses: Vec<String> = Vec::new();
    let mut records = 0;
    println!(
        "{:<30} {:<7} {:<55} {:<8} first fix",
        "case", "elixir", "suspect", "label"
    );
    for c in &cases {
        let src = Project::new(c);
        for v in VERSIONS {
            let Some(o) = analyse(c, v, &src) else {
                problems.push(format!(
                    "{} {v}: no log or no entry matching `{}`",
                    c.id,
                    c.get("select")
                ));
                continue;
            };
            records += 1;
            let Some(a) = o.analysis else {
                problems.push(format!("{} {v}: not analysed", c.id));
                continue;
            };
            let got = place_text(&a);
            let label = a.suspect.as_ref().map(|s| s.label.confidence);
            println!(
                "{:<30} {:<7} {:<55} {:<8} {}",
                c.id,
                v,
                got,
                label.map_or("-", Confidence::word),
                a.fixes.first().map_or("-", |f| f.title.as_str())
            );
            let right = got == c.get("expect.suspect");
            match label {
                Some(Confidence::Certain) => {
                    certain += 1;
                    certain_ok += usize::from(right);
                    if !right {
                        problems.push(format!(
                            "{} {v}: certain suspect {got}, expected {}",
                            c.id,
                            c.get("expect.suspect")
                        ));
                    }
                }
                Some(Confidence::Likely) => {
                    likely += 1;
                    likely_ok += usize::from(right);
                    if !right {
                        likely_misses.push(format!(
                            "{} {v}: {got}, expected {}",
                            c.id,
                            c.get("expect.suspect")
                        ));
                    }
                }
                None => problems.push(format!("{} {v}: no suspect", c.id)),
            }
            if let Some(l) = label
                && l.word() != c.get("expect.label")
            {
                problems.push(format!(
                    "{} {v}: label {}, expected {}",
                    c.id,
                    l.word(),
                    c.get("expect.label")
                ));
            }
            let kind = c.get("expect.kind");
            if !kind.is_empty() && a.topic.map(|t| t.key()) != Some(kind) {
                problems.push(format!(
                    "{} {v}: topic {:?}, expected {kind}",
                    c.id,
                    a.topic.map(|t| t.key())
                ));
            }
            let fix = c.get("expect.fix");
            if !fix.is_empty() && !a.fixes.iter().any(|f| f.title == fix) {
                problems.push(format!(
                    "{} {v}: no fix `{fix}` (got {:?})",
                    c.id,
                    a.fixes.iter().map(|f| &f.title).collect::<Vec<_>>()
                ));
            }
            // A secret in the arguments: in the evidence, never in what is shown (ADR 1000).
            let secret = c.get("expect.secret");
            if !secret.is_empty() {
                match &a.clauses {
                    Some(r) if r.args.iter().any(|x| x.contains(secret)) => {
                        let m = r.masked();
                        if m.args.iter().any(|x| x.contains(secret)) {
                            problems.push(format!("{} {v}: shown args {:?}", c.id, m.args));
                        }
                    }
                    other => problems.push(format!(
                        "{} {v}: no clause args with the secret: {other:?}",
                        c.id
                    )),
                }
                for f in &a.fixes {
                    if f.title.contains(secret) || f.edits().iter().any(|e| e.text.contains(secret))
                    {
                        problems.push(format!("{} {v}: fix `{}` writes it", c.id, f.title));
                    }
                }
            }
            // Apply and undo: one step each way, byte-identical.
            for f in &a.fixes {
                let mut by_file: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
                for e in f.edits() {
                    by_file.entry(e.file.as_str()).or_default().push(e);
                }
                for (file, edits) in by_file {
                    let before = src.read(file).unwrap();
                    let Some(after) = apply_edits(&before, &edits) else {
                        problems.push(format!("{} {v}: fix `{}` does not apply", c.id, f.title));
                        continue;
                    };
                    let undo = ide_suspect_undo(&before, &after);
                    assert_eq!(
                        undo.as_deref(),
                        Some(&*before),
                        "{} {v}: undo of `{}`",
                        c.id,
                        f.title
                    );
                }
            }
        }
    }
    println!();
    println!(
        "{} cases, {records} recordings: certain {certain_ok}/{certain}, likely {likely_ok}/{likely}",
        cases.len()
    );
    for m in &likely_misses {
        println!("likely miss: {m}");
    }
    for p in &problems {
        println!("PROBLEM: {p}");
    }
    assert!(problems.is_empty(), "{} problems", problems.len());
    assert_eq!(certain_ok, certain);
    assert!(
        likely == 0 || likely_ok * 100 >= likely * 80,
        "likely {likely_ok}/{likely} < 80 %"
    );
}

/// The editor's undo of a whole-text change is the old text; this stands for it: the
/// one-range minimal edit from `after` back to `before`.
fn ide_suspect_undo(before: &str, after: &str) -> Option<String> {
    let p = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let s = before
        .bytes()
        .rev()
        .zip(after.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(before.len() - p)
        .min(after.len() - p);
    let mut out = after[..p].to_owned();
    out.push_str(&before[p..before.len() - s]);
    out.push_str(&after[after.len() - s..]);
    Some(out)
}

fn toolchain() -> Option<(PathBuf, PathBuf)> {
    let tc = std::env::var_os("IRIDIS_TOOLCHAINS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/iridis-toolchains"))
        })?;
    let e = tc.join("elixir-1.20.5-otp-29/bin");
    let o = tc.join("otp-29.2/bin");
    (e.is_dir() && o.is_dir()).then_some((e, o))
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let n = e.file_name();
        if n == "_build" || n == "deps" {
            continue;
        }
        let (s, d) = (e.path(), to.join(&n));
        if s.is_dir() {
            copy_dir(&s, &d);
        } else {
            std::fs::copy(&s, &d).unwrap();
        }
    }
}

#[test]
#[ignore = "needs Elixir 1.20.5 (IRIDIS_ELIXIR_TESTS=1)"]
fn fixes_compile_or_pass() {
    if std::env::var_os("IRIDIS_ELIXIR_TESTS").is_none() {
        eprintln!("IRIDIS_ELIXIR_TESTS unset: skipped");
        return;
    }
    let (ebin, obin) = toolchain().expect("toolchains");
    let path = format!(
        "{}:{}:{}",
        ebin.display(),
        obin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let scratch = std::env::var_os("O02_SCRATCH")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("o02-fixcheck-{}", std::process::id()));
    let base = scratch.join("bank");
    copy_dir(&repo().join("fixtures/library"), &base);
    let mix = |dir: &Path, env: &str, args: &[&str]| {
        std::process::Command::new("mix")
            .args(args)
            .current_dir(dir)
            .env("PATH", &path)
            .env("MIX_ENV", env)
            .env("HEX_OFFLINE", "1")
            .output()
            .unwrap()
    };
    assert!(
        mix(&base, "test", &["compile"]).status.success(),
        "base compiles"
    );
    let mut checked = 0;
    for c in cases() {
        let check = c.get("check");
        if c.get("base") != "library" || check == "none" {
            continue;
        }
        let src = Project::new(&c);
        let o = analyse(&c, "1.20.5", &src).expect("analysed");
        let a = o.analysis.expect("analysis");
        let fix = a
            .fixes
            .iter()
            .find(|f| f.title == c.get("expect.fix"))
            .unwrap_or_else(|| panic!("{}: fix", c.id));
        let dir = scratch.join(&c.id);
        let _ = std::fs::remove_dir_all(&dir);
        copy_dir(&base, &dir);
        copy_dir(&here().join("cases").join(&c.id).join("files"), &dir);
        let mut by_file: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
        for e in fix.edits() {
            by_file.entry(e.file.as_str()).or_default().push(e);
        }
        for (file, edits) in by_file {
            let before = src.read(file).unwrap();
            std::fs::write(dir.join(file), apply_edits(&before, &edits).unwrap()).unwrap();
        }
        let out = match check {
            "compile" => mix(&dir, "test", &["compile", "--warnings-as-errors"]),
            "test" => {
                let test =
                    std::fs::read_dir(here().join("cases").join(&c.id).join("files/test/o02"))
                        .unwrap()
                        .flatten()
                        .next()
                        .unwrap()
                        .file_name();
                mix(
                    &dir,
                    "test",
                    &["test", &format!("test/o02/{}", test.to_string_lossy())],
                )
            }
            k => panic!("{}: check {k}", c.id),
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{}: `{}` then `{check}` failed:\n{text}",
            c.id,
            fix.title
        );
        println!("{}: `{}` → {check} ok", c.id, fix.title);
        checked += 1;
        let _ = std::fs::remove_dir_all(&dir);
    }
    let _ = std::fs::remove_dir_all(&scratch);
    println!("{checked} fixes checked");
    assert!(checked >= 15, "{checked}");
}
