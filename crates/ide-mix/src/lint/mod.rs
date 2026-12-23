//! Credo and Dialyzer for Problems (ticket C-22; ADRs 0830–0842).
//!
//! UI-independent: which tools a project has ([`Linters::detect`], from the application
//! model, files only), the exact Mix jobs that run them ([`credo_request`],
//! [`dialyzer_request`]; they go through the C-05 [`JobQueue`](crate::jobs::JobQueue) like
//! every other Mix job, so trust (G9) and one-writer-per-build-root hold), and pure parsers
//! for what they print ([`credo::parse`], [`dialyzer::parse`], [`dialyzer::Progress`]).
//! Nothing here touches the UI thread or the file system on the caller's behalf:
//! [`resolve`] reads the affected source lines through a closure the caller supplies, off
//! the UI thread.
//!
//! - **Credo** runs as `mix credo --format json --mute-exit-status [files…]`. Nothing on the
//!   command line overrides `.credo.exs`, so its `strict:` and its checks apply as on the
//!   command line. A save runs only the saved files ([`schedule::SaveScheduler`]: debounced,
//!   coalesced, out of the way of test runs); "Run Credo" runs the project.
//! - **Dialyzer** runs as `mix dialyzer --format dialyxir --ignore-exit-status`, on demand
//!   only. Dialyxir builds and caches its PLTs itself (core PLTs under `plt_core_path`,
//!   default `MIX_HOME`; the project PLT under `plt_local_path`, default `_build/<env>`), and
//!   [`dialyzer::Progress`] turns its step lines into a progress the UI shows.
//! - **Issues** ([`Issue`]) carry the tool's own classification (Credo's check, category
//!   and priority; Dialyzer's warning name) and a list of [`Fix`]es in N-01's record shape
//!   (ADR 0694), so O-02 can add its own fixes to the same list. Credo's "disable for this
//!   line" is one ([`disable::disable_fix`]), in the project's own comment style
//!   ([`disable::CommentStyle::detect`]).

pub mod credo;
pub mod dialyzer;
pub mod disable;
pub mod schedule;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::explain::Fix;
use crate::jobs::{JobKind, JobRequest};
use crate::project::{Dep, ProjectModel, join_mix_path};

/// Credo's JSON is read from stdout, kept apart from stderr (ADR 0832). A project with
/// thousands of issues prints a few MB; more than this is reported, not cut silently.
pub const CREDO_STDOUT_CAP: usize = 16 << 20;

/// Dialyzer's warnings (stderr) and its progress lines (stdout), each.
pub const DIALYZER_STREAM_CAP: usize = 4 << 20;

/// A saved-files run checks at most this many files; more saved at once runs the project.
pub const MAX_SAVE_FILES: usize = 64;

/// Which tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tool {
    /// `mix credo`.
    Credo,
    /// `mix dialyzer` (Dialyxir).
    Dialyzer,
}

impl Tool {
    /// The name shown in Problems and the status bar.
    pub fn label(self) -> &'static str {
        match self {
            Tool::Credo => "Credo",
            Tool::Dialyzer => "Dialyzer",
        }
    }

    /// The Hex package (and OTP application) that provides it.
    pub fn package(self) -> &'static str {
        match self {
            Tool::Credo => "credo",
            Tool::Dialyzer => "dialyxir",
        }
    }
}

/// Where and how a tool runs for this project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDep {
    /// The tool.
    pub tool: Tool,
    /// The Mix project root (the umbrella's root for an umbrella).
    pub root: PathBuf,
    /// The directory it runs in: the root, or the umbrella child that declares it.
    pub cwd: PathBuf,
    /// The umbrella child, when it runs in one.
    pub app: Option<String>,
    /// `MIX_ENV`: `dev` when the dependency is available there, else its first `only:`
    /// environment.
    pub mix_env: String,
}

/// The tools a project depends on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Linters {
    /// `credo` is a dependency.
    pub credo: Option<ToolDep>,
    /// `dialyxir` is a dependency.
    pub dialyzer: Option<ToolDep>,
}

impl Linters {
    /// From the application model (probed or provisional: files only, nothing runs). The
    /// root's own dependencies win; otherwise the first umbrella child that declares one.
    pub fn detect(model: &ProjectModel) -> Linters {
        let find = |tool: Tool| -> Option<ToolDep> {
            let name = tool.package();
            let root_deps: &[Dep] = match &model.probe {
                Some(p) if model.umbrella => &p.root_deps,
                _ => &[],
            };
            let at_root = root_deps.iter().find(|d| d.name == name).or_else(|| {
                (!model.umbrella)
                    .then(|| model.apps.first())
                    .flatten()
                    .and_then(|a| a.deps.iter().find(|d| d.name == name))
            });
            if let Some(d) = at_root {
                return Some(ToolDep {
                    tool,
                    root: model.root.clone(),
                    cwd: model.root.clone(),
                    app: None,
                    mix_env: env_for(d),
                });
            }
            model.apps.iter().find_map(|a| {
                let d = a.deps.iter().find(|d| d.name == name)?;
                let in_child = model.umbrella && a.dir != model.root;
                Some(ToolDep {
                    tool,
                    root: model.root.clone(),
                    cwd: a.dir.clone(),
                    app: in_child.then(|| a.name.clone()),
                    mix_env: env_for(d),
                })
            })
        };
        Linters {
            credo: find(Tool::Credo),
            dialyzer: find(Tool::Dialyzer),
        }
    }

    /// The tool's entry, if the project has it.
    pub fn get(&self, tool: Tool) -> Option<&ToolDep> {
        match tool {
            Tool::Credo => self.credo.as_ref(),
            Tool::Dialyzer => self.dialyzer.as_ref(),
        }
    }

    /// True when neither tool is a dependency.
    pub fn is_empty(&self) -> bool {
        self.credo.is_none() && self.dialyzer.is_none()
    }
}

fn env_for(d: &Dep) -> String {
    let only = &d.options.only;
    if only.is_empty() || only.iter().any(|e| e == "dev") {
        "dev".to_owned()
    } else {
        only[0].clone()
    }
}

/// What a Credo run checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The whole project, as `.credo.exs` includes it.
    Project,
    /// Only these files (absolute paths), the ones saved since the last run.
    Files(Vec<PathBuf>),
}

/// The job that runs Credo: `mix credo --format json --mute-exit-status [files…]` in the
/// tool's directory and environment, stdout kept apart for the JSON. Files are passed
/// relative to that directory; `.credo.exs`'s exclusions still apply to them.
pub fn credo_request(dep: &ToolDep, scope: &Scope) -> JobRequest {
    let mut args: Vec<OsString> = ["--format", "json", "--mute-exit-status"]
        .into_iter()
        .map(OsString::from)
        .collect();
    if let Scope::Files(files) = scope {
        args.extend(files.iter().map(|f| {
            f.strip_prefix(&dep.cwd)
                .map(Path::as_os_str)
                .unwrap_or(f.as_os_str())
                .to_owned()
        }));
    }
    with_place(
        JobRequest::new(JobKind::Task("credo".into()), &dep.root)
            .args(args)
            .separate_streams(CREDO_STDOUT_CAP),
        dep,
    )
}

/// The job that runs Dialyzer: `mix dialyzer --format dialyxir --ignore-exit-status`
/// (warnings in Dialyxir's long form on stderr, progress on stdout; exit 0 unless it
/// failed).
pub fn dialyzer_request(dep: &ToolDep) -> JobRequest {
    with_place(
        JobRequest::new(JobKind::Task("dialyzer".into()), &dep.root)
            .args(["--format", "dialyxir", "--ignore-exit-status"])
            .separate_streams(DIALYZER_STREAM_CAP),
        dep,
    )
}

fn with_place(mut req: JobRequest, dep: &ToolDep) -> JobRequest {
    req = req.mix_env(dep.mix_env.clone());
    if dep.cwd != dep.root {
        req = req.cwd(dep.cwd.clone());
    }
    if let Some(app) = &dep.app {
        req = req.app(app.clone());
    }
    req
}

/// How serious an issue is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// A yellow squiggle: Credo's `warning` category or a priority of `high` and above;
    /// every Dialyzer warning.
    Warning,
    /// A blue squiggle: Credo's other issues.
    Info,
}

/// What reported an issue, in the tool's own terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IssueKind {
    /// A Credo check.
    Credo {
        /// `Credo.Check.Warning.IoInspect`.
        check: String,
        /// Its category.
        category: credo::Category,
        /// The issue's priority (Credo's number).
        priority: i32,
    },
    /// A Dialyzer warning.
    Dialyzer {
        /// Dialyzer's warning name (`invalid_contract`, `no_return`).
        warning: String,
    },
}

impl IssueKind {
    /// The tool.
    pub fn tool(&self) -> Tool {
        match self {
            IssueKind::Credo { .. } => Tool::Credo,
            IssueKind::Dialyzer { .. } => Tool::Dialyzer,
        }
    }

    /// The check or warning name, as the diagnostic's code.
    pub fn code(&self) -> &str {
        match self {
            IssueKind::Credo { check, .. } => check,
            IssueKind::Dialyzer { warning } => warning,
        }
    }

    /// The module whose installed docs explain it (`Credo.Check.Warning.IoInspect`,
    /// `Dialyxir.Warnings.InvalidContract`), if known.
    pub fn doc_module(&self) -> Option<String> {
        match self {
            IssueKind::Credo { check, .. } => Some(check.clone()),
            IssueKind::Dialyzer { warning } => dialyzer::doc_module(warning),
        }
    }
}

/// One issue, as reported, with what the UI needs to place it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    /// The file (absolute).
    pub path: PathBuf,
    /// The line, 1-based, as the tool reported it.
    pub line: u32,
    /// The column, 1-based, in characters (Credo), if reported.
    pub column: Option<u32>,
    /// Where the reported text ends, 1-based, exclusive, in characters (Credo's
    /// `column_end`).
    pub column_end: Option<u32>,
    /// The byte columns on the line (0-based, end exclusive) once [`resolve`] read it:
    /// the reported span, or the line from its first non-blank character to its end.
    pub span: Option<(u32, u32)>,
    /// The span as byte offsets into the file's text as [`resolve`] read it (the editor maps
    /// them through later edits, as it does Expert's).
    pub offsets: Option<(u32, u32)>,
    /// The message (Dialyzer's: several lines).
    pub message: String,
    /// How it is shown.
    pub level: Level,
    /// The tool's classification.
    pub kind: IssueKind,
    /// Safe one-line edits of the reported line ([`Fix`], ADR 0694), best first. Filled by
    /// [`resolve`] (Credo: disable for this line); O-02 adds its own.
    pub fixes: Vec<Fix>,
}

/// A file's text and where each of its lines starts.
type FileLines = (String, Vec<usize>);

/// Places issues on their lines: reads each file once through `read` (absolute path →
/// text; `None` when it cannot be read), sets [`Issue::span`] from the reported columns
/// (characters → bytes) and adds the fixes that apply (Credo's disable comment in `style`).
/// Run it off the UI thread; issues of unreadable files keep `span: None`.
pub fn resolve(
    issues: &mut [Issue],
    style: &disable::CommentStyle,
    mut read: impl FnMut(&Path) -> Option<String>,
) {
    let mut order: Vec<usize> = (0..issues.len()).collect();
    order.sort_by(|&a, &b| issues[a].path.cmp(&issues[b].path));
    // The file's text and where each of its lines starts.
    let mut current: Option<(PathBuf, Option<FileLines>)> = None;
    for i in order {
        let path = issues[i].path.clone();
        if current.as_ref().is_none_or(|(p, _)| *p != path) {
            let text = read(&path).map(|t| {
                let starts = std::iter::once(0)
                    .chain(t.match_indices('\n').map(|(at, _)| at + 1))
                    .collect();
                (t, starts)
            });
            current = Some((path.clone(), text));
        }
        let Some((_, Some((text, starts)))) = &current else {
            continue;
        };
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let n = issues[i].line.saturating_sub(1) as usize;
        let Some(&start) = starts.get(n) else {
            continue;
        };
        let end = starts.get(n + 1).map_or(text.len(), |&e| e - 1);
        let line = &text[start..end.max(start)];
        let line = line.strip_suffix('\r').unwrap_or(line);
        let issue = &mut issues[i];
        let span = span_on(line, issue.column, issue.column_end);
        issue.span = Some(span);
        issue.offsets = Some((start as u32 + span.0, start as u32 + span.1));
        if let IssueKind::Credo { check, .. } = &issue.kind
            && let Some(fix) = disable::disable_fix(check, line, style, eol)
            && !issue.fixes.contains(&fix)
        {
            issue.fixes.push(fix);
        }
    }
}

/// Byte columns of 1-based character columns `[from, to)` on `line`; the whole line from
/// its first non-blank character when there is no column, or it lies past the end.
pub fn span_on(line: &str, from: Option<u32>, to: Option<u32>) -> (u32, u32) {
    let byte_of = |col: u32| -> Option<usize> {
        let n = col.checked_sub(1)? as usize;
        if n == 0 {
            return Some(0);
        }
        line.char_indices()
            .nth(n)
            .map(|(b, _)| b)
            .or_else(|| (line.chars().count() == n).then_some(line.len()))
    };
    let start = from.and_then(byte_of);
    let whole = || {
        let s = line.len() - line.trim_start().len();
        (s as u32, line.trim_end().len().max(s) as u32)
    };
    match start {
        Some(s) if s < line.len() => {
            let e = to
                .and_then(byte_of)
                .filter(|&e| e > s)
                .unwrap_or_else(|| word_end(line, s));
            (s as u32, e as u32)
        }
        _ => whole(),
    }
}

/// The end of the name or token that starts at byte `s` (at least one character).
fn word_end(line: &str, s: usize) -> usize {
    let rest = &line[s..];
    let n: usize = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '?' | '!' | '@' | ':'))
        .map(char::len_utf8)
        .sum();
    s + n.max(rest.chars().next().map_or(0, char::len_utf8))
}

/// A path the tool printed (relative to `cwd`, `/`-separated) as an absolute path.
pub(crate) fn absolute(cwd: &Path, reported: &str) -> PathBuf {
    join_mix_path(cwd, reported)
}

#[cfg(test)]
mod tests;
