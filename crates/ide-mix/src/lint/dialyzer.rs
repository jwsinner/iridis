//! Dialyxir's output (`mix dialyzer --format dialyxir`; Dialyxir 1.4, Apache-2.0: read
//! for the line shapes only).
//!
//! - **Warnings** go to stderr, each a header `lib/x.ex:11:invalid_contract` (or
//!   `file:line:column:name`) followed by the explanation lines and a rule of 80
//!   underscores. [`parse`] reads them.
//! - **Progress** goes to stdout, one line per step: `Finding suitable PLTs`, `Checking
//!   PLT...`, for each PLT that must be built `Creating`/`Copying … to <plt>`, `Adding N
//!   modules to <plt>`, `done in 0m15.18s`, or `PLT is up to date!`, then `Starting
//!   Dialyzer` and `Total errors: N, Skipped: S, Unnecessary Skips: U`. [`Progress`]
//!   follows them.
//!
//! The note every Dialyzer result carries ([`NOTE`]) is ours.

use std::path::Path;
use std::time::Duration;

use super::{Issue, IssueKind, Level, absolute};

/// Shown with every Dialyzer result (Problems and the popover).
pub const NOTE: &str = "Dialyzer infers success typings: a warning means this code can never \
                        work as written or as its @spec says, but no warning is not a proof \
                        that the code is correct.";

/// The rule Dialyxir prints after each warning in its long format.
const RULE: &str =
    "________________________________________________________________________________";

/// The warnings in Dialyxir's stderr (long format), files made absolute against `cwd`.
/// Lines that are not part of a warning (`done (warnings were emitted)`) are skipped.
pub fn parse(stderr: &str, cwd: &Path) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut cur: Option<(Issue, Vec<&str>)> = None;
    let finish = |cur: Option<(Issue, Vec<&str>)>, out: &mut Vec<Issue>| {
        if let Some((mut issue, body)) = cur {
            let text = body.join("\n");
            let text = text.trim();
            issue.message = if text.is_empty() {
                format!("Dialyzer: {}", issue.kind.code())
            } else {
                text.to_owned()
            };
            out.push(issue);
        }
    };
    for raw in stderr.lines() {
        let line = raw.trim_end_matches('\r');
        if let Some(issue) = header(line, cwd) {
            finish(cur.take(), &mut out);
            if issue.message.is_empty() {
                cur = Some((issue, Vec::new()));
            } else {
                // The short format: the message is on the header line.
                out.push(issue);
            }
        } else if line == RULE || line.starts_with("done (") || line.starts_with("Halting VM") {
            finish(cur.take(), &mut out);
        } else if let Some((_, body)) = &mut cur {
            body.push(line);
        }
    }
    finish(cur, &mut out);
    out
}

/// `path:line[:column]:warning_name` (the short format puts the message after a space on
/// the same line: that is kept as the first body line).
fn header(line: &str, cwd: &Path) -> Option<Issue> {
    let (head, rest) = match line.split_once(' ') {
        Some((h, r)) => (h, Some(r)),
        None => (line, None),
    };
    let segs: Vec<&str> = head.rsplitn(4, ':').collect();
    let name = *segs.first()?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
        return None;
    }
    let num = |i: usize| segs.get(i).and_then(|s| s.parse::<u32>().ok());
    let (line_no, column) = match (num(1), num(2)) {
        // file:line:column:name
        (Some(c), Some(l)) if segs.len() == 4 => (l, Some(c)),
        // file:line:name
        (Some(l), _) => (l, None),
        _ => return None,
    };
    let mut cut = name.len() + 1 + segs[1].len() + 1;
    if column.is_some() {
        cut += segs[2].len() + 1;
    }
    let file = head.get(..head.len().checked_sub(cut)?)?;
    finish_header(file, line_no, column, name, rest, cwd)
}

fn finish_header(
    file: &str,
    line: u32,
    column: Option<u32>,
    name: &str,
    rest: Option<&str>,
    cwd: &Path,
) -> Option<Issue> {
    let looks_like_file = [".ex", ".exs", ".erl", ".hrl", ".eex", ".heex"]
        .iter()
        .any(|e| file.ends_with(e));
    if !looks_like_file || file.contains(' ') {
        return None;
    }
    Some(Issue {
        path: absolute(cwd, file),
        line: line.max(1),
        column: column.filter(|&c| c > 0),
        column_end: None,
        span: None,
        offsets: None,
        message: rest.unwrap_or_default().to_owned(),
        level: Level::Warning,
        kind: IssueKind::Dialyzer {
            warning: name.to_owned(),
        },
        fixes: Vec::new(),
    })
}

/// The Dialyxir module that documents `warning` (its `@moduledoc` explains the warning):
/// `Dialyxir.Warnings.<CamelCase>`, except for Dialyzer's abbreviated names.
pub fn doc_module(warning: &str) -> Option<String> {
    // Dialyzer's tag → Dialyxir's module name, where it is not the tag in CamelCase.
    const NAMES: &[(&str, &str)] = &[
        ("bin_construction", "BinaryConstruction"),
        ("callback_arg_type_mismatch", "CallbackArgumentTypeMismatch"),
        (
            "callback_spec_arg_type_mismatch",
            "CallbackSpecArgumentTypeMismatch",
        ),
        ("call_to_missing", "CallToMissingFunction"),
        ("exact_eq", "ExactEquality"),
        ("fun_app_args", "FunctionApplicationArguments"),
        ("fun_app_no_fun", "FunctionApplicationNoFunction"),
        ("guard_fail_pat", "GuardFailPattern"),
        ("improper_list_constr", "ImproperListConstruction"),
        ("neg_guard_fail", "NegativeGuardFail"),
        ("opaque_eq", "OpaqueEquality"),
        ("opaque_neq", "OpaqueNonequality"),
        ("pattern_match_cov", "PatternMatchCovered"),
        ("record_constr", "RecordConstruction"),
        ("unused_fun", "UnusedFunction"),
    ];
    if warning.is_empty() || !warning.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
        return None;
    }
    let name = match NAMES.iter().find(|(w, _)| *w == warning) {
        Some((_, m)) => (*m).to_owned(),
        None => warning
            .split('_')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let mut c = p.chars();
                c.next()
                    .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            })
            .collect(),
    };
    Some(format!("Dialyxir.Warnings.{name}"))
}

/// The three PLTs Dialyxir builds, in order (each copied from the one before).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PltPart {
    /// `dialyxir_erlang-<otp>.plt`: erts, kernel, stdlib, crypto (shared by projects).
    Erlang,
    /// `dialyxir_erlang-<otp>_elixir-<v>.plt`: Elixir's own applications (shared).
    Elixir,
    /// `…_deps-<env>.plt`: the project's dependencies (per project).
    Deps,
}

impl PltPart {
    fn of(plt: &str) -> PltPart {
        if plt.contains("_deps-") || !plt.starts_with("dialyxir_") {
            PltPart::Deps
        } else if plt.contains("_elixir-") {
            PltPart::Elixir
        } else {
            PltPart::Erlang
        }
    }

    /// 1-based step number of 3.
    pub fn step(self) -> u32 {
        self as u32 + 1
    }

    /// What it holds, for the progress text.
    pub fn label(self) -> &'static str {
        match self {
            PltPart::Erlang => "Erlang/OTP",
            PltPart::Elixir => "Elixir",
            PltPart::Deps => "dependencies",
        }
    }
}

/// Where a Dialyzer run is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Started; nothing printed yet (Mix loading, compiling dependencies).
    Starting,
    /// `Compiling N files`: the project.
    Compiling,
    /// Looking for and checking the PLTs.
    CheckingPlt,
    /// Building PLT `part` (`modules` being added, when printed).
    BuildingPlt {
        /// Which one.
        part: PltPart,
        /// `Adding N modules`.
        modules: Option<u32>,
    },
    /// `Starting Dialyzer`: analysing the project.
    Analysing,
    /// `Total errors: …` printed.
    Done {
        /// Warnings Dialyzer reported (before Dialyxir's ignore file).
        total: u32,
        /// Skipped by the ignore file.
        skipped: u32,
    },
}

/// Follows Dialyxir's progress lines (stdout). Feed every line in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The current phase.
    pub phase: Phase,
    /// PLTs built in this run, with Dialyxir's time for each.
    pub built: Vec<(PltPart, Duration)>,
    /// `PLT is up to date!`: the cached PLT was used as it was.
    pub plt_up_to_date: bool,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            phase: Phase::Starting,
            built: Vec::new(),
            plt_up_to_date: false,
        }
    }
}

impl Progress {
    /// Reads one stdout line.
    pub fn feed(&mut self, line: &str) {
        let line = line.trim();
        if line.starts_with("Compiling ") && matches!(self.phase, Phase::Starting) {
            self.phase = Phase::Compiling;
        } else if line == "Finding suitable PLTs" || line == "Checking PLT..." {
            self.phase = Phase::CheckingPlt;
        } else if line == "PLT is up to date!" {
            self.plt_up_to_date = true;
            self.phase = Phase::CheckingPlt;
        } else if let Some(plt) = line.strip_prefix("Creating ") {
            self.building(plt, None);
        } else if let Some((_, plt)) = line
            .strip_prefix("Copying ")
            .and_then(|r| r.split_once(" to "))
        {
            self.building(plt, None);
        } else if let Some(rest) = line.strip_prefix("Adding ")
            && let Some((n, plt)) = rest.split_once(" modules to ")
        {
            self.building(plt, n.parse().ok());
        } else if let Some(t) = line.strip_prefix("done in ") {
            if let Phase::BuildingPlt { part, .. } = self.phase {
                if let Some(d) = parse_duration(t) {
                    self.built.retain(|(p, _)| *p != part);
                    self.built.push((part, d));
                }
                self.phase = Phase::CheckingPlt;
            }
        } else if line == "Starting Dialyzer" {
            self.phase = Phase::Analysing;
        } else if let Some(rest) = line.strip_prefix("Total errors: ") {
            let num = |key: &str| {
                rest.split(", ")
                    .find_map(|kv| kv.strip_prefix(key))
                    .and_then(|v| v.trim().parse().ok())
            };
            let total = rest
                .split(',')
                .next()
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            self.phase = Phase::Done {
                total,
                skipped: num("Skipped: ").unwrap_or(0),
            };
        }
    }

    fn building(&mut self, plt: &str, modules: Option<u32>) {
        let part = PltPart::of(plt.trim());
        let modules = match (&self.phase, modules) {
            (
                Phase::BuildingPlt {
                    part: p,
                    modules: m,
                },
                None,
            ) if *p == part => *m,
            _ => modules,
        };
        self.phase = Phase::BuildingPlt { part, modules };
    }

    /// True while a PLT is being built (the slow part of a first run).
    pub fn building_plt(&self) -> bool {
        matches!(self.phase, Phase::BuildingPlt { .. })
    }

    /// One line for the status bar and Problems ("Building PLT 2 of 3 · Elixir · 271
    /// modules").
    pub fn text(&self) -> String {
        match &self.phase {
            Phase::Starting => "Starting…".to_owned(),
            Phase::Compiling => "Compiling the project…".to_owned(),
            Phase::CheckingPlt if self.plt_up_to_date => "PLT up to date (cached)".to_owned(),
            Phase::CheckingPlt => "Checking the PLT…".to_owned(),
            Phase::BuildingPlt { part, modules } => {
                let mut s = format!("Building PLT {} of 3 · {}", part.step(), part.label());
                if let Some(n) = modules {
                    s.push_str(&format!(" · {n} modules"));
                }
                s
            }
            Phase::Analysing => "Analysing…".to_owned(),
            Phase::Done { total, .. } => match total {
                0 => "No warnings".to_owned(),
                1 => "1 warning".to_owned(),
                n => format!("{n} warnings"),
            },
        }
    }
}

/// Why a run that ended without a result failed, from its stderr, when Dialyzer itself said
/// so (`:dialyzer.run error: …`). Dialyxir prints a second, misleading line after it
/// (`** (Mix) Could not open <plt>: no such file or directory`), so the last line is not
/// the reason. A PLT folder that cannot be written gets the way out (ELS-10, ADR 1128).
pub fn failure(stderr: &str) -> Option<String> {
    let said = stderr.lines().find_map(|l| {
        let (_, why) = l.split_once(":dialyzer.run error:")?;
        Some(why.trim())
    })?;
    if said.is_empty() {
        return None;
    }
    let mut why = said.chars().take(300).collect::<String>();
    if said.contains("is not writable") {
        why.push_str(
            ". Make that folder writable, or point `plt_core_path` and `plt_local_path` \
             in the project's `dialyzer:` options at one that is",
        );
    }
    Some(why)
}

/// Dialyxir's `0m15.18s` (or `1m36.28s`).
fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim().strip_suffix('s')?;
    let (m, sec) = s.split_once('m')?;
    let m: u64 = m.parse().ok()?;
    let sec: f64 = sec.parse().ok()?;
    Some(Duration::from_secs(m * 60) + Duration::from_secs_f64(sec))
}
