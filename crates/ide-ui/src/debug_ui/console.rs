//! Evaluate in frame, watches, log points and breakpoint options in the window (DBG-05;
//! ADR 0578), on DBG-10's panel and breakpoint editor.
//!
//! **The console** under the Debug panel's tabs is a transcript: each evaluation the user
//! sends (with the process and frame it ran in) and each log point's message, newest last.
//! An evaluation keeps its answer after its process resumes, so the transcript reads like a
//! REPL session. The engine evaluates in a separate process with the frame's binding; the
//! paused process is never touched (ADR 0570).
//!
//! **Watches** are the session's: each stop evaluates them in the top frame of the process
//! that stopped, and the Watches tab shows the selected process's values.
//!
//! **Trust (G9; ADR 0573).** Evaluation, conditions and log points run only in a trusted
//! folder. The workspace hands the service the folder's grant; until then the console,
//! the Watches tab and the editor's Condition and Log Message fields say why they are off.
//! Hit counts are not code and work everywhere.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use ide_debug::decode::{EvalOutcome, EvalResult};
use ide_debug::model::{
    DebugSnapshot, EvalGate, EvalId, EvalState, LogLine, ProcessHandle, WatchId,
};
use ide_debug::wire::{BreakpointOptions, HitCount, HitMode, Scope};

use super::result_tree::ValueKey;
use super::{DebugEvent, DebugService, present, process_label, stack};

/// Most transcript entries kept (older ones are dropped).
pub const CONSOLE_MAX: usize = 500;

/// Where a transcript entry stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Sent; no answer yet.
    Pending,
    /// The value's preview, and how long the evaluation took in the VM (µs).
    Value(SharedString, u64),
    /// The expression raised, threw, exited, timed out or did not compile.
    Error(SharedString),
    /// The request failed (the process resumed, evaluation is off...).
    Failed(SharedString),
}

impl Outcome {
    /// The state of an evaluation as the transcript shows it.
    pub fn of(state: &EvalState) -> Outcome {
        match state {
            EvalState::Pending => Outcome::Pending,
            EvalState::Done(r) => match &r.outcome {
                EvalOutcome::Value { preview, .. } => {
                    Outcome::Value(preview.to_string().into(), r.us)
                }
                EvalOutcome::Error { kind, message } => Outcome::Error(error_text(kind, message)),
            },
            EvalState::Failed(e) => Outcome::Failed(e.to_string().into()),
            EvalState::Skipped => {
                Outcome::Failed("Not evaluated: too many requests at this stop".into())
            }
        }
    }
}

/// The text of an evaluation error: Elixir's own message (`** (KeyError) …`), or what kind
/// of failure it was when the engine has no message.
pub fn error_text(kind: &str, message: &str) -> SharedString {
    if !message.is_empty() {
        return message.to_owned().into();
    }
    match kind {
        "timeout" => "The evaluation timed out".into(),
        "syntax" => "Syntax error".into(),
        "compile" => "Did not compile".into(),
        other => format!("Failed ({other})").into(),
    }
}

/// One line of the transcript.
#[derive(Clone, Debug)]
pub enum Entry {
    /// An evaluation the user sent.
    Eval {
        /// The process it ran in.
        handle: ProcessHandle,
        /// Its id in that stop.
        id: EvalId,
        /// The expression.
        expr: SharedString,
        /// `Shop.Catalog · frame 2`.
        context: SharedString,
        /// Its answer.
        outcome: Outcome,
        /// The engine's answer when it is a value: the console opens it as a tree
        /// ([`super::result_tree`]).
        result: Option<Arc<EvalResult>>,
    },
    /// A log point's message.
    Log {
        /// `catalog.ex:33`.
        at: SharedString,
        /// The process that logged it.
        who: SharedString,
        /// The message (masked by the engine).
        message: SharedString,
    },
}

/// The console's transcript.
#[derive(Default)]
pub struct Console {
    /// Entries, oldest first (at most [`CONSOLE_MAX`]).
    pub entries: VecDeque<Entry>,
    /// Log messages already taken from the snapshot (its `stats.logs`).
    logs_seen: u64,
    /// Bumped on every change, for the panel's scroll-to-bottom.
    pub version: u64,
}

impl Console {
    fn push(&mut self, e: Entry) {
        if self.entries.len() >= CONSOLE_MAX {
            self.entries.pop_front();
        }
        self.entries.push_back(e);
        self.version += 1;
    }

    /// Takes the snapshot's new log lines and the answers of pending evaluations.
    pub(super) fn sync(&mut self, snap: &DebugSnapshot, root: Option<&std::path::Path>) {
        if snap.stats.logs < self.logs_seen {
            // A new session.
            self.logs_seen = 0;
        }
        let new = (snap.stats.logs - self.logs_seen) as usize;
        if new > 0 {
            let skip = snap.logs.len().saturating_sub(new);
            let lines: Vec<Entry> = snap
                .logs
                .iter()
                .skip(skip)
                .map(|l| log_entry(snap, l, root))
                .collect();
            for e in lines {
                self.push(e);
            }
            self.logs_seen = snap.stats.logs;
        }
        let mut changed = false;
        for e in self.entries.iter_mut() {
            let Entry::Eval {
                handle,
                id,
                outcome,
                result,
                ..
            } = e
            else {
                continue;
            };
            if *outcome != Outcome::Pending {
                continue;
            }
            let next = match snap.paused(*handle) {
                Some(p) => match p.eval(*id) {
                    Some(ev) => {
                        if let EvalState::Done(r) = &ev.state
                            && matches!(r.outcome, EvalOutcome::Value { .. })
                        {
                            *result = Some(r.clone());
                        }
                        Outcome::of(&ev.state)
                    }
                    None => Outcome::Failed("Not evaluated".into()),
                },
                None => Outcome::Failed("The process resumed before the answer came".into()),
            };
            if next != *outcome {
                *outcome = next;
                changed = true;
            }
        }
        if changed {
            self.version += 1;
        }
    }
}

fn log_entry(snap: &DebugSnapshot, l: &LogLine, root: Option<&std::path::Path>) -> Entry {
    let at = l
        .breakpoint
        .and_then(|id| snap.breakpoints.iter().find(|b| b.id == id))
        .map(|b| {
            format!(
                "{}:{}",
                present::short_path(snap.file(b.file), root),
                b.line
            )
        })
        .unwrap_or_default();
    Entry::Log {
        at: at.into(),
        who: present::pid_text(l.pid.id, l.pid.serial).into(),
        message: l.message.to_string().into(),
    }
}

/// What the editor's breakpoint editor shows of a breakpoint (prefill and errors).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BpEditing {
    /// The file.
    pub path: PathBuf,
    /// 1-based line.
    pub line: u32,
    /// Its options.
    pub options: BreakpointOptions,
    /// Which processes it stops (DBG-07).
    pub scope: Scope,
    /// The engine's latest condition or log error.
    pub error: Option<SharedString>,
    /// Hits counted for its hit count.
    pub count: u64,
}

/// Reads the hit-count field: empty is none, else a positive whole number.
pub fn parse_hits(text: &str, mode: HitMode) -> Result<Option<HitCount>, &'static str> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<u64>() {
        Ok(n) if n >= 1 => Ok(Some(HitCount { mode, n })),
        _ => Err("Hit count must be a whole number of 1 or more"),
    }
}

/// The options typed in the breakpoint editor (blank fields are unset).
pub fn options_from(
    condition: &str,
    log: &str,
    hits: &str,
    mode: HitMode,
) -> Result<BreakpointOptions, &'static str> {
    let text = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| Box::<str>::from(t))
    };
    Ok(BreakpointOptions {
        condition: text(condition),
        hit_count: parse_hits(hits, mode)?,
        log_message: text(log),
    })
}

/// A short description of a breakpoint's options, for tooltips and the Breakpoints tab:
/// `if user.id == 42 · on hit ≥ 3 · logs "…"`.
pub fn describe(o: &BreakpointOptions) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(c) = &o.condition {
        parts.push(format!("if {c}"));
    }
    if let Some(h) = o.hit_count {
        parts.push(match h.mode {
            HitMode::AtLeast => format!("from hit {}", h.n),
            HitMode::Exactly => format!("only hit {}", h.n),
            HitMode::Every => format!("every {} hits", h.n),
        });
    }
    if let Some(l) = &o.log_message {
        parts.push(format!("logs \"{l}\""));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The hit modes in the editor's order, with their labels.
pub const HIT_MODES: [(HitMode, &str); 3] = [
    (HitMode::AtLeast, "From hit"),
    (HitMode::Exactly, "Only hit"),
    (HitMode::Every, "Every"),
];

impl DebugService {
    /// The folder's trust (G9): a grant turns evaluation, watches, conditions and log
    /// points on; `None` turns them off. A grant that is revoked later turns them off by
    /// itself (the session checks it).
    pub fn set_trust(&mut self, trust: Option<ide_mix::TrustedProject>, cx: &mut Context<Self>) {
        if self.trust == trust {
            return;
        }
        self.trust = trust.clone();
        // A start refused for trust no longer applies once the folder is trusted.
        if self.trust.is_some() && self.start == super::Start::Untrusted {
            self.start = super::Start::Idle;
        }
        if let Some(s) = &self.session {
            let r = s.set_trust(trust);
            self.command(r, cx);
        }
        cx.notify();
    }

    /// Why evaluation is off, or `None` when it is on.
    pub fn eval_blocked(&self) -> Option<&'static str> {
        if !self.attached() {
            return Some("Available while debugging");
        }
        if !self.has(ide_debug::features::Feature::Evaluate) {
            return Some("The attached debug engine cannot evaluate expressions");
        }
        match self.snap.evaluation {
            EvalGate::Untrusted => {
                Some("Evaluation runs code from this folder: trust the folder to turn it on")
            }
            EvalGate::Waiting => Some("Turning evaluation on…"),
            EvalGate::On => None,
        }
    }

    /// Evaluates `expr` in the selected frame of the selected process. Returns whether it
    /// was sent.
    pub fn evaluate(&mut self, expr: &str, cx: &mut Context<Self>) -> bool {
        let expr = expr.trim();
        if expr.is_empty() {
            return false;
        }
        let Some(p) = self.selected() else {
            return false;
        };
        let handle = p.handle;
        let (set, _) = stack(p);
        let (frame, label) = match set.frames.get(self.frame) {
            Some(f) if self.frame > 0 => (Some(f.no), format!(" · frame {}", self.frame)),
            _ => (None, String::new()),
        };
        let (who, _) = process_label(p);
        let context: SharedString = format!("{}{label}", present::short_label(&who)).into();
        let r = match &self.session {
            Some(s) => s.evaluate(handle, frame, expr),
            None => return false,
        };
        match r {
            Ok(id) => {
                self.console.push(Entry::Eval {
                    handle,
                    id,
                    expr: expr.to_owned().into(),
                    context,
                    outcome: Outcome::Pending,
                    result: None,
                });
                cx.notify();
                true
            }
            Err(e) => {
                cx.emit(DebugEvent::Notice(format!("Debugger: {e}").into()));
                false
            }
        }
    }

    /// Clears the console's transcript.
    pub fn clear_console(&mut self, cx: &mut Context<Self>) {
        self.console.entries.clear();
        self.console.version += 1;
        self.values.close_evals();
        cx.notify();
    }

    /// The answer `key` shows, when it is a value.
    pub fn value_result(&self, key: ValueKey) -> Option<Arc<EvalResult>> {
        match key {
            ValueKey::Eval(h, id) => self.console.entries.iter().find_map(|e| match e {
                Entry::Eval {
                    handle,
                    id: i,
                    result,
                    ..
                } if *handle == h && *i == id => result.clone(),
                _ => None,
            }),
            ValueKey::Watch(h, w) => match self.snap.paused(h)?.watch(w)? {
                EvalState::Done(r) => Some(r.clone()),
                _ => None,
            },
        }
    }

    /// Opens or closes the tree of a console result or a watch value (no request).
    pub fn toggle_value(&mut self, key: ValueKey, cx: &mut Context<Self>) {
        if self.values.is_open(key) {
            self.values.close(key);
        } else if let Some(r) = self.value_result(key) {
            self.values.toggle(key, &r);
        }
        cx.notify();
    }

    /// A click on row `sub` below an open value: opens or closes it, or fetches the part
    /// the bounded copy left out (a "… N more" page or a cut subterm).
    pub fn value_row_click(&mut self, key: ValueKey, sub: usize, cx: &mut Context<Self>) {
        match self.values.fetch(key, sub) {
            Some(f) => {
                let token = match &self.session {
                    Some(s) => s
                        .fetch_value(f.handle, f.target, f.path, f.offset)
                        .map_err(|e| e.to_string()),
                    None => Err("The debug session ended".to_owned()),
                };
                self.values.sent(key, sub, token);
            }
            None => self.values.toggle_row(key, sub),
        }
        cx.notify();
    }

    /// Adds a watch expression (evaluated at every stop).
    pub fn add_watch(&mut self, expr: &str, cx: &mut Context<Self>) -> bool {
        let expr = expr.trim();
        if expr.is_empty() {
            return false;
        }
        let r = match self.session(cx) {
            Some(s) => s.add_watch(expr).map(|_| ()),
            None => return false,
        };
        let ok = r.is_ok();
        self.command(r, cx);
        ok
    }

    /// Removes watch `id`.
    pub fn remove_watch(&mut self, id: WatchId, cx: &mut Context<Self>) {
        let r = match &self.session {
            Some(s) => s.remove_watch(id),
            None => return,
        };
        self.command(r, cx);
    }

    /// The selected process's value of watch `id` at this stop.
    pub fn watch_value(&self, id: WatchId) -> Option<Outcome> {
        let p = self.selected()?;
        p.watch(id).map(Outcome::of)
    }

    /// Sets the options and scope of the breakpoint at `file`:`line`, or sets a breakpoint
    /// there with them (in `module`) when there is none.
    pub fn apply_breakpoint_options(
        &mut self,
        file: PathBuf,
        line: u32,
        module: Option<String>,
        options: BreakpointOptions,
        scope: Scope,
        cx: &mut Context<Self>,
    ) {
        if let Some(b) = self.snap.breakpoint_at(&file, line) {
            // A new scope re-sets the breakpoint in its own module (DBG-07).
            let rescope = (b.scope != scope).then(|| self.snap.module(b.module).to_owned());
            let r = match (self.session(cx), rescope) {
                (Some(s), Some(m)) => s.set_breakpoint_with(file, line, &m, scope, options),
                (Some(s), None) => s.set_breakpoint_options(&file, line, options),
                (None, _) => return,
            };
            self.command(r, cx);
            return;
        }
        let Some(module) = module else {
            cx.emit(DebugEvent::Notice(
                "No breakpoint: the line is not inside a module".into(),
            ));
            return;
        };
        let r = match self.session(cx) {
            Some(s) => s.set_breakpoint_with(file, line, &module, scope, options),
            None => return,
        };
        self.command(r, cx);
    }

    /// The breakpoint editor's view of every breakpoint.
    pub fn editing(&self) -> Vec<BpEditing> {
        self.snap
            .breakpoints
            .iter()
            .map(|b| BpEditing {
                path: self.snap.file(b.file).to_path_buf(),
                line: b.line,
                options: b.options.clone(),
                scope: b.scope.clone(),
                error: b.report.last_error.as_deref().map(|e| e.to_owned().into()),
                count: b.report.count,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` attribute would shadow the standard one.
    use super::{
        BreakpointOptions, HitCount, HitMode, describe, error_text, options_from, parse_hits,
    };
    use gpui_kit::SharedString;

    #[test]
    fn hit_counts_parse_and_options_describe() {
        assert_eq!(parse_hits("", HitMode::AtLeast), Ok(None));
        assert_eq!(
            parse_hits(" 3 ", HitMode::Every),
            Ok(Some(HitCount {
                mode: HitMode::Every,
                n: 3
            }))
        );
        assert!(parse_hits("0", HitMode::AtLeast).is_err());
        assert!(parse_hits("x", HitMode::AtLeast).is_err());
        let o = options_from(" user.id == 42 ", "", "2", HitMode::Exactly).unwrap();
        assert_eq!(o.condition.as_deref(), Some("user.id == 42"));
        assert!(o.log_message.is_none());
        assert_eq!(
            describe(&o).as_deref(),
            Some("if user.id == 42 · only hit 2")
        );
        assert!(describe(&BreakpointOptions::default()).is_none());
        assert!(
            options_from("", "", "", HitMode::AtLeast)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn error_text_prefers_the_message() {
        assert_eq!(
            error_text("error", "** (KeyError) key :a not found"),
            SharedString::from("** (KeyError) key :a not found")
        );
        assert_eq!(
            error_text("timeout", ""),
            SharedString::from("The evaluation timed out")
        );
    }

    #[test]
    fn the_transcript_takes_each_log_line_once() {
        use super::{Console, Entry};
        use ide_debug::model::LogLine;
        use ide_debug::wire::ProcId;
        use std::sync::Arc;
        let line = |m: &str| LogLine {
            breakpoint: None,
            pid: ProcId {
                node: 0,
                id: 512,
                serial: 0,
                creation: 0,
            },
            message: m.into(),
            t_ns: None,
        };
        let mut snap = super::super::empty_snapshot();
        let mut c = Console::default();
        snap.logs = Arc::new([line("a"), line("b")].into_iter().collect());
        snap.stats.logs = 2;
        c.sync(&snap, None);
        c.sync(&snap, None);
        assert_eq!(c.entries.len(), 2);
        // Three more arrived; the snapshot now holds only those.
        snap.logs = Arc::new([line("c"), line("d"), line("e")].into_iter().collect());
        snap.stats.logs = 5;
        c.sync(&snap, None);
        let msgs: Vec<String> = c
            .entries
            .iter()
            .map(|e| match e {
                Entry::Log { message, who, .. } => {
                    assert_eq!(who.as_ref(), "#PID<0.512.0>");
                    message.to_string()
                }
                Entry::Eval { .. } => unreachable!(),
            })
            .collect();
        assert_eq!(msgs, ["a", "b", "c", "d", "e"]);
        // A new session counts from zero again.
        snap.stats.logs = 1;
        snap.logs = Arc::new([line("f")].into_iter().collect());
        c.sync(&snap, None);
        assert_eq!(c.entries.len(), 6);
    }
}
