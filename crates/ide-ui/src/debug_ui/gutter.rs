//! Breakpoints and execution points in the editor gutter (DBG-10; ADR 0552).
//!
//! The editor has one icon column (gpui-kit), shared with test markers and diagnostics
//! (`editor::lsp_sync::DiagGutter`). Debugger marks win on their row: a breakpoint is what
//! the user set there, and the execution point is where a process is. Marks are computed
//! from the published [`DebugSnapshot`] when it changes (one pass over the file's
//! breakpoints and the paused processes) and handed to the open tabs; the provider that
//! paints them does a binary search per frame and allocates only its result.

use std::path::Path;

use gpui_kit::{App, Hsla};
use ide_debug::decode::Status;
use ide_debug::model::{BpState, Breakpoint, DebugSnapshot};

use super::present;
use crate::design::{self, Palette};

/// What the gutter shows on a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// Set, not sent yet (no debuggable VM): the plain breakpoint dot.
    Unarmed,
    /// Armed, with a condition or a hit count (DBG-05): the dot with `=` cut out.
    Conditional,
    /// Armed log point (DBG-05): a diamond; it logs and never stops.
    LogPoint,
    /// Its condition or log message failed at the latest hit (DBG-05): the dot with `!`
    /// cut out; the error is in the tooltip.
    OptionsError,
    /// Armed at its own line.
    Verified,
    /// Armed at a later line (the next one with code): the requested line shows this.
    Moved,
    /// Where a moved breakpoint stops (no breakpoint of its own here).
    MovedHere,
    /// The engine could not arm it (the reason is in the tooltip).
    Unverified,
    /// Being sent, or the module's instrumenting waits for old code.
    Pending,
    /// The request failed.
    Failed,
    /// Another paused process is at this line.
    OtherProcess,
    /// The selected process's selected frame is at this line.
    Execution,
    /// The execution line is on one of the user's breakpoints (stopped there): the
    /// breakpoint dot with the pointer cut out, so both read at once (IntelliJ, Xcode).
    ExecutionAtBreakpoint,
}

/// Opacity of the execution line's tint: the line must read at a glance while stepping
/// (IntelliJ's and Xcode's are strong), yet keep the code legible.
const EXEC_ALPHA: f32 = 0.24;

/// Icon paths of the debugger's own gutter glyphs (`assets.rs`).
pub mod icons {
    /// A filled dot.
    pub const BREAKPOINT: &str = "iridis/breakpoint.svg";
    /// A dot with a downward notch: armed at a later line.
    pub const MOVED: &str = "iridis/breakpoint-moved.svg";
    /// A small ring: where a moved breakpoint stops.
    pub const TARGET: &str = "iridis/breakpoint-target.svg";
    /// A ring: not armed.
    pub const UNVERIFIED: &str = "iridis/breakpoint-unverified.svg";
    /// A dashed ring: on its way.
    pub const PENDING: &str = "iridis/breakpoint-pending.svg";
    /// The execution pointer.
    pub const EXECUTION: &str = "iridis/execution.svg";
    /// A breakpoint dot with the execution pointer cut out.
    pub const EXECUTION_AT_BREAKPOINT: &str = "iridis/execution-breakpoint.svg";
    /// A dot with `=` cut out: a condition or hit count.
    pub const CONDITIONAL: &str = "iridis/breakpoint-conditional.svg";
    /// A diamond: a log point.
    pub const LOG_POINT: &str = "iridis/breakpoint-log.svg";
    /// A dot with `!` cut out: its condition or log message failed.
    pub const OPTIONS_ERROR: &str = "iridis/breakpoint-error.svg";
}

impl Mark {
    /// Icon and colour.
    pub fn icon(self, cx: &App) -> (&'static str, Hsla) {
        let p = design::colors(cx);
        match self {
            Mark::Unarmed | Mark::Verified => (icons::BREAKPOINT, p.danger),
            Mark::Moved => (icons::MOVED, p.danger),
            Mark::MovedHere => (icons::TARGET, p.danger),
            Mark::Unverified => (icons::UNVERIFIED, p.text_muted),
            Mark::Pending => (icons::PENDING, p.warning),
            Mark::Failed => (icons::UNVERIFIED, p.danger),
            Mark::OtherProcess => (icons::EXECUTION, p.text_muted),
            Mark::Execution => (icons::EXECUTION, p.accent),
            Mark::ExecutionAtBreakpoint => (icons::EXECUTION_AT_BREAKPOINT, p.danger),
            Mark::Conditional => (icons::CONDITIONAL, p.danger),
            Mark::LogPoint => (icons::LOG_POINT, p.danger),
            Mark::OptionsError => (icons::OPTIONS_ERROR, p.warning),
        }
    }

    /// The row's background, for the execution line.
    pub fn background(self, cx: &App) -> Option<Hsla> {
        let p = design::colors(cx);
        match self {
            Mark::Execution | Mark::ExecutionAtBreakpoint => Some(Palette::over(
                Hsla {
                    a: EXEC_ALPHA,
                    ..p.info
                },
                p.editor,
            )),
            _ => None,
        }
    }

    /// A breakpoint the user set on this row (clicking it clears it).
    pub fn is_breakpoint(self) -> bool {
        !matches!(self, Mark::MovedHere | Mark::OtherProcess | Mark::Execution)
    }
}

/// The mark of a breakpoint at its requested line: its state, and for an armed (or not yet
/// sent) one at its own line, its options (DBG-05).
pub fn breakpoint_mark(b: &Breakpoint) -> Mark {
    let m = state_mark(b);
    if !matches!(m, Mark::Verified | Mark::Unarmed) {
        return m;
    }
    if b.report.last_error.is_some() && b.options.evaluates() {
        Mark::OptionsError
    } else if b.options.log_message.is_some() {
        Mark::LogPoint
    } else if !b.options.is_empty() {
        Mark::Conditional
    } else {
        m
    }
}

fn state_mark(b: &Breakpoint) -> Mark {
    match &b.state {
        BpState::Unarmed => Mark::Unarmed,
        BpState::Sending => Mark::Pending,
        BpState::Failed(_) => Mark::Failed,
        BpState::Resolved { status, line, .. } => match status {
            // The engine's line is the VM's (`armed`); an edit may have moved `line` since.
            Status::Verified if *line == Some(b.armed) || line.is_none() => Mark::Verified,
            Status::Verified | Status::Moved => Mark::Moved,
            Status::Pending => Mark::Pending,
            Status::Unverified | Status::Unresolved | Status::Unknown => Mark::Unverified,
        },
    }
}

/// The gutter marks of `file` (0-based rows, sorted): its breakpoints, where moved ones
/// stop, other paused processes, and the execution line `exec` (1-based) of the selected
/// frame. One mark per row; the execution line wins, then the user's breakpoint. `sel`,
/// the selected process, is not an "other" process.
pub fn marks_for(
    snap: &DebugSnapshot,
    file: &Path,
    exec: Option<u32>,
    sel: Option<ide_debug::model::ProcessHandle>,
) -> Vec<(usize, Mark)> {
    let mut out: Vec<(usize, Mark)> = Vec::new();
    let Some(fid) = snap.files.iter().position(|p| p == file) else {
        return exec
            .map(|l| vec![(l as usize - 1, Mark::Execution)])
            .unwrap_or_default();
    };
    let lo = snap
        .breakpoints
        .partition_point(|b| (b.file.0 as usize) < fid);
    for b in snap.breakpoints[lo..]
        .iter()
        .take_while(|b| b.file.0 as usize == fid)
    {
        let m = breakpoint_mark(b);
        out.push((b.line.saturating_sub(1) as usize, m));
        if m == Mark::Moved
            && let BpState::Resolved { line: Some(at), .. } = b.state
        {
            // Where it stops, moved by the same unsaved edits as the breakpoint (ADR 0984).
            let at = (at as i64 + b.line as i64 - b.armed as i64).max(1) as usize;
            out.push((at - 1, Mark::MovedHere));
        }
    }
    for p in snap.paused.iter().filter(|p| Some(p.handle) != sel) {
        if let Some(l) = p.stop.paused.line
            && stop_file(snap, p).is_some_and(|f| f == file)
        {
            out.push((l.saturating_sub(1) as usize, Mark::OtherProcess));
        }
    }
    if let Some(l) = exec {
        out.push((l.saturating_sub(1) as usize, Mark::Execution));
    }
    // Highest-priority mark per row: Execution > OtherProcess > the breakpoint > MovedHere.
    out.sort_by(|a, b| a.0.cmp(&b.0).then(rank(b.1).cmp(&rank(a.1))));
    // The execution line on a breakpoint of the user's shows both.
    for w in 0..out.len() {
        if out[w].1 == Mark::Execution {
            let row = out[w].0;
            let on_bp = out[w + 1..].iter().take_while(|m| m.0 == row).any(|m| {
                matches!(
                    m.1,
                    Mark::Verified
                        | Mark::Moved
                        | Mark::Unarmed
                        | Mark::Conditional
                        | Mark::LogPoint
                        | Mark::OptionsError
                )
            });
            if on_bp {
                out[w].1 = Mark::ExecutionAtBreakpoint;
            }
        }
    }
    out.dedup_by_key(|m| m.0);
    out
}

fn rank(m: Mark) -> u8 {
    match m {
        Mark::Execution | Mark::ExecutionAtBreakpoint => 9,
        Mark::OtherProcess => 8,
        Mark::MovedHere => 1,
        _ => 5,
    }
}

/// The source file of a paused process's top frame, from the stop's frames.
pub fn stop_file<'a>(_snap: &DebugSnapshot, p: &'a ide_debug::model::Paused) -> Option<&'a Path> {
    let f = p.stop.frames.frames.first()?;
    let r = f.file?;
    Some(Path::new(p.stop.text.get(r)))
}

/// The tooltip of the breakpoint at `file`:`line` (1-based): its state, then its options
/// and their latest error (DBG-05).
pub fn tooltip(snap: &DebugSnapshot, file: &Path, line: u32) -> Option<String> {
    let b = snap.breakpoint_at(file, line)?;
    let mut t = state_tooltip(snap, b);
    // DBG-06: the line is code a macro generated (`use`, `plug`, a router's `get`).
    if let Some((m, at)) = &b.generated
        && b.state.is_armed()
    {
        let call = at
            .map(|l| format!(", called on line {l}"))
            .unwrap_or_default();
        t.push_str(&format!(
            "\nIn code the {} macro generated{call}",
            present::module_name(m)
        ));
    }
    if let Some(o) = super::console::describe(&b.options) {
        t.push('\n');
        t.push_str(&o);
        if b.options.hit_count.is_some() && b.report.count > 0 {
            t.push_str(&format!(" (counted {})", b.report.count));
        }
    }
    if let Some(e) = &b.report.last_error {
        let what = if b.options.condition.is_some() {
            "Condition failed"
        } else {
            "Log message failed"
        };
        t.push_str(&format!("\n{what}: {e}"));
    }
    Some(t)
}

fn state_tooltip(snap: &DebugSnapshot, b: &Breakpoint) -> String {
    let func = b
        .function
        .as_ref()
        .map(|(f, a)| present::function_label(snap.module(b.module), f, *a));
    let hits = match b.hits {
        0 => String::new(),
        1 => " · 1 hit".to_owned(),
        n => format!(" · {n} hits"),
    };
    let scope = super::scope::describe(&b.scope, |pid| {
        snap.paused
            .iter()
            .find(|p| p.handle.pid == pid)
            .map(|p| super::process_label(p).0)
    });
    // An unsaved edit moved it (ADR 0984): the VM still runs the saved code.
    let moved = if b.line != b.armed && !matches!(b.state, BpState::Unarmed) {
        format!(
            "\nMoved with your edit from line {}: armed here when you save",
            b.armed
        )
    } else {
        String::new()
    };
    let shown = |at: u32| (at as i64 + b.line as i64 - b.armed as i64).max(1);
    let t = match &b.state {
        BpState::Unarmed => format!(
            "Breakpoint in {}{scope}. Arms when you Debug the app.",
            present::module_name(snap.module(b.module))
        ),
        BpState::Sending => "Breakpoint: arming…".to_owned(),
        BpState::Failed(why) => format!("Breakpoint not set: {why}"),
        BpState::Resolved {
            status,
            line: at,
            reason,
        } => match (status, at) {
            (Status::Verified, Some(at)) if *at == b.armed => format!(
                "Breakpoint in {}{hits}{scope}",
                func.as_deref().unwrap_or("this function")
            ),
            (Status::Verified | Status::Moved, Some(at)) => format!(
                "Breakpoint moved to line {}, the next line with code{hits}{scope}",
                shown(*at)
            ),
            (Status::Pending, _) => {
                present::unverified_reason(reason.as_deref().unwrap_or("old_code_in_use"))
                    .into_owned()
            }
            _ => format!(
                "Breakpoint not armed: {}",
                present::unverified_reason(reason.as_deref().unwrap_or("unknown"))
            ),
        },
    };
    t + &moved
}

/// The debugger's gutter glyphs, drawn for Iridis (24-unit grid like the Lucide set; only
/// their alpha is used, the colour comes from the mark).
pub const SVGS: &[(&str, &str)] = &[
    (
        icons::BREAKPOINT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="6.5" fill="black"/></svg>"#,
    ),
    (
        icons::MOVED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" fill-rule="evenodd" d="M12 5.5a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13zM8.8 10.4l3.2 3.2l3.2-3.2l1.1 1.1l-4.3 4.3l-4.3-4.3z"/></svg>"#,
    ),
    (
        icons::TARGET,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="3.5" fill="none" stroke="black" stroke-width="1.6"/></svg>"#,
    ),
    (
        icons::UNVERIFIED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="5.6" fill="none" stroke="black" stroke-width="1.8"/></svg>"#,
    ),
    (
        icons::PENDING,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="5.6" fill="none" stroke="black" stroke-width="1.8" stroke-dasharray="3.1 2.76"/></svg>"#,
    ),
    (
        icons::EXECUTION_AT_BREAKPOINT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" fill-rule="evenodd" d="M12 4.5a7.5 7.5 0 1 1 0 15a7.5 7.5 0 1 1 0-15zM8 9.2v5.6h4.3l3.4-2.8l-3.4-2.8z"/></svg>"#,
    ),
    (
        icons::CONDITIONAL,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" fill-rule="evenodd" d="M12 5.5a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13zM8.6 9.9h6.8v1.5H8.6zM8.6 12.6h6.8v1.5H8.6z"/></svg>"#,
    ),
    (
        icons::LOG_POINT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" d="M12 4.8l7.2 7.2l-7.2 7.2l-7.2-7.2z"/></svg>"#,
    ),
    (
        icons::OPTIONS_ERROR,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" fill-rule="evenodd" d="M12 5.5a6.5 6.5 0 1 1 0 13a6.5 6.5 0 1 1 0-13zM11.2 8.4h1.6v4.8h-1.6zM11.2 14.4h1.6v1.6h-1.6z"/></svg>"#,
    ),
    (
        icons::EXECUTION,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" d="M3.5 7.5h10.2a1.5 1.5 0 0 1 1.1.5l4.6 3.4a.8.8 0 0 1 0 1.2l-4.6 3.4a1.5 1.5 0 0 1-1.1.5H3.5z"/></svg>"#,
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_mark_per_row_by_priority() {
        let mut v = vec![
            (4, Mark::Verified),
            (4, Mark::Execution),
            (2, Mark::MovedHere),
            (2, Mark::Unarmed),
        ];
        v.sort_by(|a, b| a.0.cmp(&b.0).then(rank(b.1).cmp(&rank(a.1))));
        v.dedup_by_key(|m| m.0);
        assert_eq!(v, [(2, Mark::Unarmed), (4, Mark::Execution)]);
        assert!(Mark::ExecutionAtBreakpoint.is_breakpoint());
        assert!(Mark::Moved.is_breakpoint() && !Mark::Execution.is_breakpoint());
    }

    #[test]
    fn glyphs_parse_as_svg() {
        for (path, svg) in SVGS {
            assert!(path.starts_with("iridis/") && path.ends_with(".svg"));
            assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"), "{path}");
        }
    }
}
