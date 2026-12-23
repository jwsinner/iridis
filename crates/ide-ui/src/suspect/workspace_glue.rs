//! The workspace's side of actionable errors (O-02; ADRs 0861–0865): Go to Suspect from an
//! output entry (CONSOLE, the RUN dock, a readable view), a TEST RESULTS failure, a
//! Problems row, the failed-recompile notice or F4; the card over the editor; Ctrl+.'s
//! quick fixes; the fix preview and its Apply.
//!
//! - **Lazy.** An analysis starts only when the user asks (or, for the recompile notice,
//!   once per failed compile): a copy of the entry or the buffer goes to a worker with
//!   [`UiSources`]; the card shows when it is done. A newer request drops an older answer.
//! - **The helper's clause match** (CLAUSE_MATCH, ADR 0858) runs only in a trusted folder
//!   with the app attached, after the card is up; the card says why when it cannot.
//! - **Apply** edits each file's buffer as one editor edit (one undo step) after checking
//!   it is still the text the fix was made on; a file that is not open is opened first.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_exunit::{FailureView, FrameClass};
use ide_lsp::TextPos;
use ide_mix::explain::{Explanation, Report, explain};
use ide_mix::jobs::JobKind;
use ide_output::{Entry, EntryId, Kind};
use ide_runtime::helper::PendingReply;
use ide_runtime::helper::clause::ClauseMatch;
use ide_suspect::clause::{self, Matched};
use ide_suspect::{Analysis, ClauseRequest, Command, Confidence, Diagnostic, Frame, Sources as _};

use super::{Aux, Workspace};
use crate::actions;
use crate::editor::suspect::CursorInfo;
use crate::readable::model::{Readable, Shared, classifier_for, lock};
use crate::runtime_ui::console::FailedNotice;
use crate::suspect::card::{CardEvent, Shown, SuspectCard, Where};
use crate::suspect::preview::{FixPreview, PreviewEvent};
use crate::suspect::{FileEdit, Offer, OfferAction, UiSources, dedup, offer_of, offer_of_line_fix};

/// Where the card sits: below the toolbar and the tab strip, at the editor's right.
const CARD_TOP: Rems = rems(5.25);
const CARD_RIGHT: Rems = rems(1.25);
/// How long Ctrl+. waits for Expert's code actions (it lists Iridis's alone after).
const LSP_WAIT: Duration = Duration::from_millis(350);
const LSP_POLL: Duration = Duration::from_millis(15);
/// The failed-recompile notice waits this long for the compile error's lines to reach
/// the output model (the readers feed it from their own threads).
const RECOMPILE_SETTLE: Duration = Duration::from_millis(300);
/// The terminal's last lines read for a failed recompile in an IEx run.
const TERM_TAIL_LINES: usize = 600;
/// How long the database probe of a refused connection waits.
const DB_PROBE: Duration = Duration::from_millis(300);
/// Opening a file for Apply: how long to wait for it to load.
const OPEN_WAIT: Duration = Duration::from_secs(3);

/// One finished analysis, ready to show.
#[derive(Clone)]
pub(crate) struct Found {
    shown: Shown,
    request: Option<ClauseRequest>,
    clause_text: Option<Arc<str>>,
    /// The location the compiler reported (`lib/x.ex:42`), for the recompile notice.
    reported: Option<String>,
}

/// Workspace state for O-02.
#[derive(Default)]
pub(crate) struct SuspectUi {
    card: Option<(Entity<SuspectCard>, Subscription)>,
    /// Ctrl+.'s quick fixes and Expert's other actions (`Payload::QuickFix(i)`), with the
    /// explanation each preview shows.
    picker: Vec<(Offer, Option<Explanation>)>,
    /// The last failed recompile's analysis (its notice's Go to Suspect and Fix).
    recompile: Option<Found>,
    /// Bumped per request: a late answer for an older one is dropped.
    serial: u64,
    recompile_serial: u64,
    clause_task: Option<Task<()>>,
}

impl SuspectUi {
    /// The card as the journey probe reports it (ADR 0950): what failed, where and how
    /// sure, the clause comparison's size, the fixes in order, the explanation's title;
    /// and whether a failed recompile is waiting for Go to Suspect.
    pub(crate) fn journey_json(&self, cx: &App) -> serde_json::Value {
        let card = self.card.as_ref().map(|(c, _)| {
            let s = c.read(cx).shown();
            serde_json::json!({
                "title": s.title.as_ref(),
                "message": s.message.as_ref(),
                "at": s.at.as_ref().map(|w| serde_json::json!({
                    "path": w.path,
                    "text": w.text.as_ref(),
                    "line": w.line,
                    "label": w.label.confidence.word(),
                    "why": w.label.why,
                })),
                "clauses": s.clauses.as_ref().map(|r| serde_json::json!({
                    "function": r.function,
                    "args": r.args,
                    "count": r.clauses.len(),
                })),
                "mismatch": s.mismatch,
                "notes": s.notes,
                "offers": s.offers.iter().map(|o| serde_json::json!({
                    "title": o.title,
                    "badge": o.badge(),
                    "disabled": o.disabled,
                })).collect::<Vec<_>>(),
                "explained": s.explanation.as_ref().map(|e| e.title.clone()),
            })
        });
        serde_json::json!({
            "card": card,
            "recompile_failed": self.recompile.as_ref().and_then(|f| f.reported.clone()),
        })
    }
}

/// Registers Go to Suspect on the workspace root.
pub(super) fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    el.on_action(
        cx.listener(|this, _: &actions::GoToSuspect, window, cx| this.go_to_suspect(window, cx)),
    )
}

/// `Shop.Cart.add/2` from a test frame.
fn frame_of(f: &ide_exunit::cockpit::FrameView) -> Frame {
    let fr = &f.frame;
    let module = fr.module.as_deref().unwrap_or_default();
    let module = module.strip_prefix("Elixir.").unwrap_or(module);
    let function = match (fr.function.as_deref(), fr.arity) {
        (Some(fun), Some(n)) if module.is_empty() => format!("{fun}/{n}"),
        (Some(fun), Some(n)) => format!("{module}.{fun}/{n}"),
        _ => f.label.clone(),
    };
    Frame {
        file: fr.file.clone().unwrap_or_default(),
        line: fr.line.unwrap_or(0),
        function,
        project: matches!(f.class, FrameClass::Project(_)),
    }
}

/// The card's title for an entry.
fn title_of(e: &Entry) -> String {
    match e.kind {
        Kind::Compile if e.is_error() || e.compile.as_ref().is_some_and(|c| c.error) => {
            "Compile error".to_owned()
        }
        Kind::Compile => "Compiler warning".to_owned(),
        Kind::TestFailure => "Test failed".to_owned(),
        _ => e
            .error()
            .map(|x| x.module.clone())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "Error".to_owned()),
    }
}

/// The first line of `message`, at most `max` characters.
fn first_line(message: &str, max: usize) -> String {
    let l = message
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if l.chars().count() <= max {
        return l.to_owned();
    }
    let mut out: String = l.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// An analysis as the card shows it, its fixes resolved against the project.
fn found_of(
    a: Analysis,
    title: String,
    message: String,
    explanation: Option<Explanation>,
    src: &UiSources,
    trusted: bool,
) -> Found {
    let at = a.suspect.as_ref().and_then(|s| {
        Some(Where {
            path: src.resolve(&s.place.file)?,
            text: s.place.text().into(),
            line: s.place.line,
            label: s.label.clone(),
            what: s.what.clone().into(),
        })
    });
    let mut offers: Vec<Offer> = a
        .fixes
        .iter()
        .filter_map(|q| offer_of(q, src, trusted))
        .collect();
    // N-01's one-line fixes on the suspect line, after the analysis's own.
    if let (Some(x), Some(w)) = (&explanation, &at)
        && let Some(text) = src.read(&src.rel(&w.path))
        && let Some(r) = ide_suspect::line_range(&text, w.line)
    {
        for f in &x.fixes {
            if let Some(o) =
                offer_of_line_fix(f, &w.path, src.rel(&w.path), &text, r.clone(), "N-01")
            {
                offers.push(o);
            }
        }
    }
    dedup(&mut offers);
    let mut notes = a.notes;
    // A refused database connection: is anything answering there now?
    if let Some((host, port)) = &a.endpoint {
        notes.push(reachable_note(host, *port));
    }
    let clause_text = a
        .clause_request
        .as_ref()
        .and_then(|r| r.file.as_deref())
        .and_then(|f| src.read(f));
    Found {
        shown: Shown {
            title: title.into(),
            message: message.into(),
            at,
            clauses: a.clauses,
            clause_note: None,
            mismatch: a.mismatch,
            notes,
            offers,
            explanation,
        },
        request: a.clause_request,
        clause_text,
        reported: None,
    }
}

/// An output entry's analysis (on a worker).
fn found_of_entry(
    e: &Entry,
    text: &str,
    headline: String,
    src: &UiSources,
    trusted: bool,
) -> Option<Found> {
    let a = ide_suspect::entry::analyze_text(text, e, src)?;
    // A compile error's own words (`missing terminator: end`), not its `** (…Error) … on
    // file:line:` header.
    let headline = (e.kind == Kind::Compile)
        .then(|| compile_message(text))
        .flatten()
        .unwrap_or(headline);
    let reported = (e.kind == Kind::Compile)
        .then(|| ide_suspect::entry::diagnostic_location(text))
        .flatten()
        .map(|(f, l, _)| format!("{f}:{l}"));
    let mut f = found_of(
        a,
        title_of(e),
        headline,
        ide_output::display::explanation(e),
        src,
        trusted,
    );
    f.reported = reported;
    Some(f)
}

/// Whether a TCP connection to the database's host and port opens now (on a worker; a
/// connect only, nothing is sent).
fn reachable_note(host: &str, port: u16) -> String {
    use std::net::{TcpStream, ToSocketAddrs};
    let open = (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .is_some_and(|addr| TcpStream::connect_timeout(&addr, DB_PROBE).is_ok());
    if open {
        format!("Something answers at {host}:{port} now: the database may have been starting.")
    } else {
        format!("Nothing answers at {host}:{port} now: is Postgres running?")
    }
}

/// The last `n` lines of `text`.
fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The last compile error of `out`.
fn last_compile_error(out: &ide_output::Output) -> Option<&Entry> {
    out.entries().rev().find(|e| {
        e.kind == Kind::Compile && (e.is_error() || e.compile.as_ref().is_some_and(|c| c.error))
    })
}

/// What a clause-match answer that is not a comparison means, for the card.
fn clause_note_of(m: &ClauseMatch, function: &str) -> String {
    match m {
        ClauseMatch::Clauses(_) => String::new(),
        ClauseMatch::NotLoaded => {
            "The running app has not loaded the module, so its clauses cannot be compared."
                .to_owned()
        }
        ClauseMatch::Stale => {
            "The running app runs older code than the compiled module on disk: recompile, then Go to Suspect again."
                .to_owned()
        }
        ClauseMatch::NoDebugInfo => {
            "The module was compiled without debug info, so its clauses cannot be read.".to_owned()
        }
        ClauseMatch::NoFunction(arities) if arities.is_empty() => {
            format!("The running app has no `{function}` of this arity.")
        }
        ClauseMatch::NoFunction(arities) => format!(
            "The running app has no `{function}` of this arity; it has arity {}.",
            arities
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ClauseMatch::NoElixir => "The running VM has no Elixir to read the arguments.".to_owned(),
    }
}

/// The `error:` line of a compile error block, when it has one.
fn compile_message(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("error: "))
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty())
}

/// A message short enough for the notice: `missing terminator: end (for "do" …)` is
/// "missing `end`".
fn notice_message(message: &str) -> String {
    let l = first_line(message, 90);
    match l.strip_prefix("missing terminator: ") {
        Some(t) => format!("missing `{}`", t.split_whitespace().next().unwrap_or(t)),
        None => l,
    }
}

/// The failed-recompile notice for an analysis.
fn notice_of(f: &Found) -> FailedNotice {
    let s = &f.shown;
    let mut text = String::from("Recompile failed");
    let reported = f
        .reported
        .clone()
        .or_else(|| s.at.as_ref().map(|w| w.text.to_string()));
    if let Some(r) = &reported {
        text.push_str(": ");
        text.push_str(r);
    }
    let msg = ide_output::mask::mask_text(&notice_message(&s.message)).into_owned();
    if !msg.is_empty() {
        text.push_str(if reported.is_some() { ", " } else { ": " });
        text.push_str(&msg);
    }
    if let Some(w) = &s.at
        && reported.as_deref() != Some(&*w.text)
    {
        let word = match w.label.confidence {
            Confidence::Certain => "at",
            Confidence::Likely => "likely",
        };
        let after = s.message.contains("missing terminator") || s.message.contains("missing `end`");
        text.push_str(&format!(
            " ({word} {}line {})",
            if after { "after " } else { "" },
            w.line
        ));
    }
    FailedNotice {
        text: text.into(),
        fix: s
            .offers
            .iter()
            .find(|o| o.disabled.is_none() && matches!(o.action, OfferAction::Edits(_)))
            .map(|o| o.title.clone().into()),
    }
}

/// The quick fixes for the diagnostics on the cursor's line (on a worker): the analysis's
/// fixes, N-01's one-line fixes, the tools' fixes (C-22), each with its explanation.
pub(super) fn cursor_offers(
    info: &CursorInfo,
    src: &UiSources,
    trusted: bool,
) -> Vec<(Offer, Option<Explanation>)> {
    let rel = src.rel(&info.path);
    let mut out = Vec::new();
    for d in &info.diags {
        let col = d.range.start.saturating_sub(info.line_range.start) as u32 + 1;
        let a = ide_suspect::compiler::analyze(
            &Diagnostic {
                message: &d.message,
                file: &rel,
                line: info.line + 1,
                col: Some(col),
            },
            src,
        );
        let x = explain(&Report::Diagnostic {
            message: &d.message,
        });
        for q in &a.fixes {
            if let Some(o) = offer_of(q, src, trusted) {
                out.push((o, x.clone()));
            }
        }
        let line_fix = |f: &ide_mix::explain::Fix, origin: &'static str| {
            offer_of_line_fix(
                f,
                &info.path,
                rel.clone(),
                &info.text,
                info.line_range.clone(),
                origin,
            )
        };
        if let Some(e) = &x {
            for f in &e.fixes {
                if let Some(o) = line_fix(f, "N-01") {
                    out.push((o, x.clone()));
                }
            }
        }
        for f in &d.tool_fixes {
            if let Some(o) = line_fix(f, d.tool.unwrap_or("tool")) {
                out.push((o, x.clone()));
            }
        }
    }
    out
}

/// Where `ShowRepoConfig` opens: the Repo's `config` line in the dev, runtime or base
/// configuration (1-based), if any.
fn repo_config(root: &Path) -> Option<(PathBuf, u32)> {
    for f in ["config/dev.exs", "config/runtime.exs", "config/config.exs"] {
        let path = root.join(f);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(i) = text
            .lines()
            .position(|l| l.trim_start().starts_with("config ") && l.contains("Repo"))
        {
            return Some((path, i as u32 + 1));
        }
    }
    None
}

impl Workspace {
    /// What `ide-suspect` reads the project through, as the editors are now.
    pub(super) fn suspect_sources(&self, cx: &App) -> Option<UiSources> {
        let root = self.root.clone()?;
        Some(UiSources::new(
            root,
            self.editors.read(cx).unsaved_texts(),
            crate::windex::current(&self.index.handle),
        ))
    }

    /// Runs `job` on a worker, then shows its card (or says there is nothing to show).
    fn suspect_run(
        &mut self,
        what: &'static str,
        job: impl FnOnce(&UiSources, bool) -> Option<Found> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.suspect_sources(cx) else {
            self.status_notice("Open a Mix project to go to a suspect", cx);
            return;
        };
        let trusted = self.trust_ui.trusted;
        self.suspect_ui.serial += 1;
        let serial = self.suspect_ui.serial;
        let t0 = Instant::now();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { job(&src, trusted) })
                .await;
            this.update_in(cx, |this, window, cx| {
                if this.suspect_ui.serial != serial {
                    return;
                }
                log::info!(
                    "suspect: {what} analysed in {:.1} ms",
                    t0.elapsed().as_secs_f64() * 1e3
                );
                match found {
                    Some(f) if f.shown.at.is_some() || !f.shown.offers.is_empty() => {
                        this.suspect_show(f, window, cx)
                    }
                    Some(_) => this
                        .status_notice("No suspect: the error names no line in this project", cx),
                    None => {
                        this.status_notice("No suspect: no error here that Iridis recognises", cx)
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Go to Suspect for an output entry.
    pub(super) fn suspect_entry(
        &mut self,
        model: Shared,
        id: EntryId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copied = {
            let m = lock(&model);
            m.out.get(id).map(|e| {
                (
                    e.clone(),
                    m.out.entry_text(e),
                    ide_output::display::headline(&m.out, e),
                )
            })
        };
        let Some((e, text, headline)) = copied else {
            return;
        };
        self.suspect_run(
            "entry",
            move |src, trusted| found_of_entry(&e, &text, headline, src, trusted),
            window,
            cx,
        );
    }

    /// Go to Suspect for a TEST RESULTS failure: below the test when the stack has a frame
    /// there; "Use Actual Value as Expected" for a literal `==`.
    pub(super) fn suspect_failure(
        &mut self,
        v: Arc<FailureView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.suspect_run(
            "test failure",
            move |src, trusted| {
                let f = v.failures.first()?;
                let frames: Vec<Frame> = f.frames.iter().map(frame_of).collect();
                let assertion = f.assertion.as_ref().map(|a| &a.assertion);
                let exception = f.exception.as_deref().unwrap_or("ExUnit.AssertionError");
                let message = f
                    .message
                    .as_deref()
                    .or_else(|| assertion.and_then(|a| a.message.as_deref()))
                    .unwrap_or_default()
                    .to_owned();
                let a = match assertion.and_then(|a| {
                    Some((a.expr.as_deref()?, a.left.as_deref()?, a.right.as_deref()?))
                }) {
                    Some((expr, left, right)) => {
                        let at = frames
                            .iter()
                            .find(|fr| fr.file.ends_with("_test.exs"))
                            .map(|fr| (fr.file.clone(), fr.line))
                            .or_else(|| Some((v.file.clone()?, v.line?)))?;
                        ide_suspect::assertion::analyze(
                            &ide_suspect::Assertion {
                                expr,
                                left,
                                right,
                                at: (&at.0, at.1),
                            },
                            &frames,
                            src,
                        )
                    }
                    // ExUnit's own block, plain (its blame keeps the `-…-` marks).
                    None => ide_suspect::entry::test_failure(
                        &v.formatted
                            .clone()
                            .filter(|t| t.contains("** ("))
                            .unwrap_or_else(|| format!("** ({exception}) {message}")),
                        &frames,
                        src,
                    ),
                };
                let code = assertion.and_then(|a| a.expr.as_deref());
                let x = explain(&Report::Exception {
                    module: exception,
                    message: &message,
                    code,
                });
                let title = match &v.describe {
                    Some(d) => format!("Test failed: {d}"),
                    None => "Test failed".to_owned(),
                };
                let headline = if message.is_empty() {
                    v.name.clone()
                } else {
                    first_line(&message, 160)
                };
                Some(found_of(a, title, headline, x, src, trusted))
            },
            window,
            cx,
        );
    }

    /// Go to Suspect for a diagnostic (a Problems row, the cursor's line).
    pub(super) fn suspect_problem(
        &mut self,
        path: PathBuf,
        at: TextPos,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.suspect_run(
            "diagnostic",
            move |src, trusted| {
                let rel = src.rel(&path);
                let a = ide_suspect::compiler::analyze(
                    &Diagnostic {
                        message: &message,
                        file: &rel,
                        line: at.line + 1,
                        col: Some(at.col + 1),
                    },
                    src,
                );
                let x = explain(&Report::Diagnostic { message: &message });
                Some(found_of(
                    a,
                    "Problem".to_owned(),
                    first_line(&message, 200),
                    x,
                    src,
                    trusted,
                ))
            },
            window,
            cx,
        );
    }

    /// F4: the cursor's error, else the error of the panel shown (TEST RESULTS, the RUN
    /// dock's output, CONSOLE), else the last failed recompile or the app's last error.
    fn go_to_suspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::lsp_ui::Bottom;
        let info = self.editors.read(cx).cursor_info(cx);
        if let Some(info) = &info
            && let Some(d) = info.diags.iter().find(|d| d.error)
        {
            let col = d.range.start.saturating_sub(info.line_range.start) as u32;
            let (path, message) = (info.path.clone(), d.message.clone());
            self.suspect_problem(path, TextPos::new(info.line, col), message, window, cx);
            return;
        }
        let console_model = self
            .runtime
            .console
            .read(cx)
            .readable()
            .read(cx)
            .model()
            .clone();
        let has_error = |m: &Shared| lock(m).last_error();
        match self.lsp_ui.bottom {
            Some(Bottom::Results) => {
                if let Some(v) = self.tests_ui.results.read(cx).failure() {
                    self.suspect_failure(v, window, cx);
                    return;
                }
            }
            Some(Bottom::Run) => {
                if let Some(m) = self.tests_ui.dock.read(cx).readable_model(cx)
                    && let Some(id) = has_error(&m)
                {
                    self.suspect_entry(m, id, window, cx);
                    return;
                }
            }
            Some(Bottom::Terminal) => {
                if let Some(v) = self.terminal.panel.read(cx).active_view() {
                    let session = v.read(cx).session().clone();
                    self.suspect_terminal(session, window, cx);
                    return;
                }
            }
            _ => {}
        }
        if let Some(f) = self.suspect_ui.recompile.clone() {
            self.suspect_show(f, window, cx);
            return;
        }
        // An IEx run: its terminal is the app's output.
        if let Some(session) = self.runtime.console.read(cx).term_session(cx) {
            self.suspect_terminal(session, window, cx);
            return;
        }
        if let Some(id) = has_error(&console_model) {
            self.suspect_entry(console_model, id, window, cx);
            return;
        }
        if let Some(v) = self.tests_ui.results.read(cx).failure() {
            self.suspect_failure(v, window, cx);
            return;
        }
        if let Some(info) = info
            && let Some(d) = info.diags.first()
        {
            let col = d.range.start.saturating_sub(info.line_range.start) as u32;
            let (path, message) = (info.path.clone(), d.message.clone());
            self.suspect_problem(path, TextPos::new(info.line, col), message, window, cx);
            return;
        }
        self.status_notice(
            "No error to go to: none on this line, in TEST RESULTS or in the app's output",
            cx,
        );
    }

    /// Go to Suspect for a terminal's last error (an IEx run, a TERMINAL tab): its last
    /// lines recognised as output entries (O-01) on a worker.
    fn suspect_terminal(
        &mut self,
        session: Arc<ide_term::session::Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let classifier = classifier_for(self.root.as_deref(), None);
        self.suspect_run(
            "terminal",
            move |src, trusted| {
                let all = session.emu().lock().all_text();
                let r = Readable::from_text(&tail_lines(&all, TERM_TAIL_LINES), classifier);
                let e = r.out.get(r.last_error()?)?;
                let text = r.out.entry_text(e);
                found_of_entry(
                    e,
                    &text,
                    ide_output::display::headline(&r.out, e),
                    src,
                    trusted,
                )
            },
            window,
            cx,
        );
    }

    /// Opens the suspect line and the card over it; asks the helper for the clause
    /// comparison when there is one to make.
    fn suspect_show(&mut self, f: Found, window: &mut Window, cx: &mut Context<Self>) {
        let Found {
            mut shown,
            request,
            clause_text,
            ..
        } = f;
        if let Some(at) = &shown.at {
            self.open_file(at.path.clone(), Some(at.line.saturating_sub(1)), window, cx);
        }
        // No comparison yet, or blame whose marks were colours (ADR 0857).
        let compared = shown
            .clauses
            .as_ref()
            .is_some_and(|r| r.evidence != clause::Evidence::BlameUnmarked);
        let ask = (!compared).then_some(request).flatten();
        if ask.is_some() {
            shown.clause_note = Some(self.clause_note_before(cx).into());
        }
        let card = cx.new(|cx| SuspectCard::new(shown, cx));
        let sub = cx.subscribe_in(&card, window, Self::suspect_card_event);
        self.suspect_ui.card = Some((card.clone(), sub));
        if let Some(req) = ask {
            self.suspect_clauses(card.downgrade(), req, clause_text, cx);
        }
        let path = card.read(cx).shown().at.as_ref().map(|w| w.path.clone());
        self.suspect_focus_card(path, window, cx);
        cx.notify();
    }

    /// Focuses the card once `path` is the active editor: opening a file loads it on a
    /// worker, and the new tab takes focus when it arrives.
    fn suspect_focus_card(
        &mut self,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((card, _)) = &self.suspect_ui.card else {
            return;
        };
        let card = card.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let t0 = Instant::now();
            loop {
                let open = this
                    .update(cx, |this, cx| {
                        path.as_ref().is_none_or(|p| {
                            this.editors.read(cx).active().is_some_and(|t| t.path == *p)
                        })
                    })
                    .unwrap_or(true);
                if open || t0.elapsed() > OPEN_WAIT {
                    break;
                }
                cx.background_executor().timer(LSP_POLL).await;
            }
            // A frame later: the tab focuses its editor as it is inserted.
            cx.background_executor().timer(LSP_POLL).await;
            card.update_in(cx, |c, window, cx| window.focus(&c.focus_handle(cx), cx))
                .ok();
        })
        .detach();
    }

    /// The card's clause note while the comparison is asked for, or why it cannot be.
    fn clause_note_before(&self, cx: &App) -> &'static str {
        if !self.trust_ui.trusted || self.services.read(cx).trust_token().is_none() {
            "Trust this folder to compare each clause in the running app."
        } else if self.runtime.service.read(cx).client().is_none() {
            "Run the app to compare each clause against the arguments (the helper reads the loaded code; nothing runs)."
        } else {
            "Comparing each clause in the running app…"
        }
    }

    /// Asks the helper's matcher (pure, bounded; ADR 0858) and puts its comparison on the
    /// card.
    fn suspect_clauses(
        &mut self,
        card: WeakEntity<SuspectCard>,
        req: ClauseRequest,
        text: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        let (Some(grant), Some(client)) = (
            self.services
                .read(cx)
                .trust_token()
                .filter(|_| self.trust_ui.trusted),
            self.runtime.service.read(cx).client(),
        ) else {
            return;
        };
        let t0 = Instant::now();
        let (module, function, args) = (req.module.clone(), req.function.clone(), req.args.clone());
        let task = cx.background_spawn(async move {
            client
                .clause_match(&grant, &module, &function, &args)
                .and_then(PendingReply::wait)
        });
        self.suspect_ui.clause_task = Some(cx.spawn(async move |_, cx| {
            let r = task.await;
            log::info!(
                "suspect: clause match answered in {:.1} ms",
                t0.elapsed().as_secs_f64() * 1e3
            );
            let name = format!("{}.{}/{}", req.module, req.function, req.args.len());
            card.update(cx, |c, cx| {
                let mut s = c.shown().clone();
                match r {
                    Ok(ClauseMatch::Clauses(cs)) => {
                        let m: Vec<Matched> = cs
                            .into_iter()
                            .map(|c| Matched {
                                line: c.line,
                                args: c.args,
                                guard: c.guard,
                                has_guard: c.has_guard,
                            })
                            .collect();
                        s.clauses =
                            Some(clause::from_helper(&name, &req.args, &m, text.as_deref()));
                        s.clause_note = None;
                    }
                    Ok(other) => s.clause_note = Some(clause_note_of(&other, &name).into()),
                    Err(e) => {
                        s.clause_note =
                            Some(format!("The running app did not compare the clauses: {e}").into())
                    }
                }
                c.set(s, cx);
            })
            .ok();
        }));
    }

    fn suspect_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.suspect_ui.card.take().is_some() {
            self.suspect_ui.clause_task = None;
            self.editors.update(cx, |e, cx| e.focus_active(window, cx));
            cx.notify();
        }
    }

    fn suspect_card_event(
        &mut self,
        card: &Entity<SuspectCard>,
        ev: &CardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            CardEvent::Close => self.suspect_close(window, cx),
            CardEvent::Open(path, line) => {
                self.open_file(path.clone(), Some(line.saturating_sub(1)), window, cx);
                self.suspect_focus_card(Some(path.clone()), window, cx);
            }
            CardEvent::Choose(i) => {
                let shown = card.read(cx).shown();
                let Some(o) = shown.offers.get(*i).cloned() else {
                    return;
                };
                let x = shown.explanation.clone();
                self.suspect_take(o, x, window, cx);
            }
        }
    }

    /// Ctrl+.'s quick fix `i`.
    pub(super) fn suspect_pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((o, x)) = self.suspect_ui.picker.get(i).cloned() {
            self.suspect_take(o, x, window, cx);
        }
    }

    /// Ctrl+.'s quick fixes and Expert's other actions, kept for the picker's rows.
    pub(super) fn suspect_set_picker(&mut self, offers: Vec<(Offer, Option<Explanation>)>) {
        self.suspect_ui.picker = offers;
    }

    /// Takes an offer: an edit opens its preview; a command runs (trusted folders); a
    /// place opens.
    fn suspect_take(
        &mut self,
        o: Offer,
        x: Option<Explanation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(why) = o.disabled.clone() {
            self.status_notice(why, cx);
            return;
        }
        self.suspect_ui.card = None;
        self.suspect_ui.clause_task = None;
        match o.action.clone() {
            OfferAction::Edits(_) => {
                let view = cx.new(|cx| FixPreview::new(o, x, cx));
                let sub = cx.subscribe_in(&view, window, Self::suspect_preview_event);
                self.aux = Some(Aux::FixPreview {
                    view: view.clone(),
                    _sub: sub,
                });
                let focus = view.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                cx.notify();
            }
            OfferAction::Open(path, line) => {
                self.open_file(path, Some(line.saturating_sub(1)), window, cx)
            }
            OfferAction::Command(c) => self.suspect_command(c, window, cx),
        }
    }

    fn suspect_command(&mut self, c: Command, window: &mut Window, cx: &mut Context<Self>) {
        match c {
            Command::DepsGet => self.run_mix(
                JobKind::DepsGet,
                Vec::new(),
                "mix deps.get".into(),
                window,
                cx,
            ),
            Command::AddDependency { package } => self.open_package(package, window, cx),
            Command::RebuildDependency { dep } => {
                let Some(root) = self.root.clone() else {
                    return;
                };
                let args = ide_mix::deps_build::rebuild_args(&dep).to_vec();
                let hook = ide_mix::deps_build::rebuild_hook(&root, &dep);
                self.run_mix_with(
                    JobKind::DepsCompile,
                    args,
                    format!("Rebuild {dep}").into(),
                    Some(hook),
                    window,
                    cx,
                )
            }
            Command::RunMigrations => self.run_mix(
                JobKind::Task("ecto.migrate".into()),
                Vec::new(),
                "mix ecto.migrate".into(),
                window,
                cx,
            ),
            Command::ShowRepoConfig => {
                let Some(root) = self.root.clone() else {
                    return;
                };
                cx.spawn_in(window, async move |this, cx| {
                    let found = cx
                        .background_executor()
                        .spawn(async move { repo_config(&root) })
                        .await;
                    this.update_in(cx, |this, window, cx| match found {
                        Some((path, line)) => {
                            this.open_file(path, Some(line.saturating_sub(1)), window, cx)
                        }
                        None => this.status_notice("No Repo configuration under config/", cx),
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    fn suspect_preview_event(
        &mut self,
        view: &Entity<FixPreview>,
        ev: &PreviewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            PreviewEvent::Cancel => {
                if matches!(self.aux, Some(Aux::FixPreview { .. })) {
                    self.close_aux(window, cx);
                }
            }
            PreviewEvent::Open(path, line) => {
                self.open_file(path.clone(), Some(line.saturating_sub(1)), window, cx)
            }
            PreviewEvent::Apply => self.suspect_apply(view.clone(), window, cx),
        }
    }

    /// Applies the previewed fix: every file must still be what the fix was made on;
    /// files that are not open are opened, then each buffer takes its edits as one edit.
    fn suspect_apply(
        &mut self,
        view: Entity<FixPreview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offer = view.read(cx).offer().clone();
        let OfferAction::Edits(files) = offer.action.clone() else {
            return;
        };
        // Check first, so that nothing changes when one file moved on.
        let mut closed = Vec::new();
        for f in &files {
            let now = self.editors.read(cx).text_of(&f.path);
            let same = match &now {
                Some(t) => t.as_str() == &*f.before,
                None => {
                    closed.push(f.path.clone());
                    std::fs::read_to_string(&f.path).is_ok_and(|t| t.as_str() == &*f.before)
                }
            };
            if !same {
                view.update(cx, |v, cx| {
                    v.refused(
                        format!(
                            "{} changed since this preview: close it and ask again",
                            f.rel
                        ),
                        cx,
                    )
                });
                return;
            }
        }
        for p in &closed {
            self.editors
                .update(cx, |e, cx| e.open(p.clone(), None, window, cx));
        }
        if closed.is_empty() {
            self.suspect_apply_now(&view, &offer.title, &files, window, cx);
            return;
        }
        // Wait for the files to load, then apply.
        let title = offer.title.clone();
        cx.spawn_in(window, async move |this, cx| {
            let t0 = Instant::now();
            loop {
                let ready = this
                    .update(cx, |this, cx| {
                        let e = this.editors.read(cx);
                        closed.iter().all(|p| e.text_of(p).is_some())
                    })
                    .unwrap_or(true);
                if ready || t0.elapsed() > OPEN_WAIT {
                    break;
                }
                cx.background_executor().timer(LSP_POLL).await;
            }
            this.update_in(cx, |this, window, cx| {
                this.suspect_apply_now(&view, &title, &files, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn suspect_apply_now(
        &mut self,
        view: &Entity<FixPreview>,
        title: &str,
        files: &[FileEdit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for f in files {
            let r = self.editors.update(cx, |e, cx| {
                e.apply_text_edits(&f.path, &f.before, &f.edits, window, cx)
            });
            if let Err(why) = r {
                view.update(cx, |v, cx| v.refused(format!("{}: {why}", f.rel), cx));
                return;
            }
        }
        if matches!(self.aux, Some(Aux::FixPreview { .. })) {
            self.aux = None;
        }
        if let Some(f) = files.first() {
            self.open_file(
                f.path.clone(),
                Some(f.first_line().saturating_sub(1)),
                window,
                cx,
            );
        }
        let undo = actions::shortcut_label("Ctrl+Z");
        let title = title.replace('`', "");
        self.status_notice(format!("Applied “{title}”; {undo} undoes it"), cx);
        cx.notify();
    }

    /// The card over the editors, when one is open.
    pub(super) fn suspect_overlay(&self) -> Option<AnyElement> {
        let (card, _) = self.suspect_ui.card.as_ref()?;
        Some(
            div()
                .absolute()
                .top(CARD_TOP)
                .right(CARD_RIGHT)
                .child(card.clone())
                .into_any_element(),
        )
    }

    /// A RUNTIME session's recompile failed: analyse its compile error (once, after the
    /// output settles) and show the notice over CONSOLE. `None` clears it.
    pub(super) fn suspect_recompile_failed(&mut self, failed: bool, cx: &mut Context<Self>) {
        self.suspect_ui.recompile_serial += 1;
        let serial = self.suspect_ui.recompile_serial;
        if !failed {
            self.suspect_ui.recompile = None;
            self.runtime
                .console
                .update(cx, |c, cx| c.set_failed(None, cx));
            return;
        }
        let Some(src) = self.suspect_sources(cx) else {
            return;
        };
        let trusted = self.trust_ui.trusted;
        let console = self.runtime.console.read(cx);
        let model = console.readable().read(cx).model().clone();
        let session = console.term_session(cx);
        let classifier = classifier_for(self.root.as_deref(), None);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECOMPILE_SETTLE).await;
            let found = cx
                .background_executor()
                .spawn(async move {
                    let (e, text, headline) = match session {
                        // An IEx run: the terminal's last lines.
                        Some(s) => {
                            let all = s.emu().lock().all_text();
                            let r =
                                Readable::from_text(&tail_lines(&all, TERM_TAIL_LINES), classifier);
                            let e = last_compile_error(&r.out)?;
                            (
                                e.clone(),
                                r.out.entry_text(e),
                                ide_output::display::headline(&r.out, e),
                            )
                        }
                        None => {
                            let m = lock(&model);
                            let e = last_compile_error(&m.out)?;
                            (
                                e.clone(),
                                m.out.entry_text(e),
                                ide_output::display::headline(&m.out, e),
                            )
                        }
                    };
                    let mut f = found_of_entry(&e, &text, headline, &src, trusted)?;
                    f.shown.title = "Recompile failed".into();
                    Some(f)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.suspect_ui.recompile_serial != serial {
                    return;
                }
                let notice = match &found {
                    Some(f) => notice_of(f),
                    None => FailedNotice {
                        text: "Recompile failed: see the output for the error".into(),
                        fix: None,
                    },
                };
                this.suspect_ui.recompile = found;
                this.runtime
                    .console
                    .update(cx, |c, cx| c.set_failed(Some(notice), cx));
            })
            .ok();
        })
        .detach();
    }

    /// The failed-recompile notice's Go to Suspect, or (`fix`) its Fix: the first edit's
    /// preview.
    pub(super) fn suspect_recompile(
        &mut self,
        fix: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.suspect_ui.recompile.clone() else {
            self.status_notice("The compile error is no longer in the output", cx);
            return;
        };
        if fix
            && let Some(o) = f
                .shown
                .offers
                .iter()
                .find(|o| o.disabled.is_none() && matches!(o.action, OfferAction::Edits(_)))
                .cloned()
        {
            if let Some(at) = &f.shown.at {
                self.open_file(at.path.clone(), Some(at.line.saturating_sub(1)), window, cx);
            }
            self.suspect_take(o, f.shown.explanation.clone(), window, cx);
            return;
        }
        self.suspect_show(f, window, cx);
    }

    /// Waits (briefly) for Expert's code actions.
    pub(super) async fn suspect_await_lsp(
        rx: Option<async_channel::Receiver<Result<Vec<ide_lsp::CodeAction>, ide_lsp::LspError>>>,
        cx: &mut AsyncWindowContext,
    ) -> Vec<ide_lsp::CodeAction> {
        let Some(rx) = rx else {
            return Vec::new();
        };
        let t0 = Instant::now();
        loop {
            match rx.try_recv() {
                Ok(Ok(actions)) => return actions,
                Ok(Err(e)) => {
                    log::debug!("code actions: {e}");
                    return Vec::new();
                }
                Err(async_channel::TryRecvError::Closed) => return Vec::new(),
                Err(async_channel::TryRecvError::Empty) => {}
            }
            if t0.elapsed() > LSP_WAIT {
                log::info!("code actions: Expert did not answer in {LSP_WAIT:?}");
                return Vec::new();
            }
            cx.background_executor().timer(LSP_POLL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Found, compile_message, first_line, notice_of, reachable_note, tail_lines};
    use crate::suspect::card::{Shown, Where};
    use ide_suspect::Label;
    use std::path::PathBuf;

    fn found(reported: Option<&str>, line: u32, label: Label, message: &str) -> Found {
        Found {
            shown: Shown {
                title: "Recompile failed".into(),
                message: message.to_owned().into(),
                at: Some(Where {
                    path: PathBuf::from("/p/lib/shop/cart.ex"),
                    text: format!("lib/shop/cart.ex:{line}").into(),
                    line,
                    label,
                    what: "".into(),
                }),
                ..Shown::default()
            },
            request: None,
            clause_text: None,
            reported: reported.map(str::to_owned),
        }
    }

    #[test]
    fn the_recompile_notice_says_where_and_how_sure() {
        let f = found(
            Some("lib/shop/cart.ex:42"),
            37,
            Label::likely("indentation"),
            "missing terminator: end (for \"do\" starting at line 3)",
        );
        assert_eq!(
            notice_of(&f).text.as_ref(),
            "Recompile failed: lib/shop/cart.ex:42, missing `end` (likely after line 37)"
        );
        assert_eq!(
            compile_message("** (TokenMissingError) token missing on lib/x.ex:9:4:\n    error: missing terminator: end\n    │\n").as_deref(),
            Some("missing terminator: end")
        );
        // The compiler's own line: no second location.
        let f = found(
            Some("lib/shop/cart.ex:9"),
            9,
            Label::certain("the compiler said so"),
            "undefined variable \"x\"",
        );
        assert_eq!(
            notice_of(&f).text.as_ref(),
            "Recompile failed: lib/shop/cart.ex:9, undefined variable \"x\""
        );
        assert_eq!(notice_of(&f).fix, None);
    }

    #[test]
    fn the_database_probe_only_connects() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(reachable_note("127.0.0.1", port).starts_with("Something answers"));
        drop(l);
        assert!(reachable_note("127.0.0.1", port).starts_with("Nothing answers"));
    }

    #[test]
    fn lines_are_cut() {
        assert_eq!(first_line("\n  abc def  \nx", 80), "abc def");
        assert_eq!(first_line("abcdef", 4), "abc…");
        assert_eq!(tail_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(tail_lines("a", 5), "a");
    }
}
