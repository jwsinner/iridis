//! The fast iteration loop (ticket C-10; spec T5; ADRs 0470–0473): saving never restarts a
//! running VM. How a running session picks up saved code, and what the IDE shows about it.
//!
//! - [`Reloader`] says how a session loads changes: an IEx session recompiles when the user
//!   asks (`recompile`, sent by the IDE's Recompile action); a Phoenix dev server
//!   (`mix phx.server`) recompiles on the next request through its code reloader; anything
//!   else keeps running the code it booted with. Nothing here starts, stops or restarts a
//!   VM.
//! - [`Iteration`] is one session's state: saves not loaded yet, a recompile or reload in
//!   flight, and the last outcome (loaded N modules so long after the save, nothing to do,
//!   or a compile error). Its inputs are saves, the Recompile action, Mix's compile
//!   notifications for the build directory (`ide_runtime::mix_events`: exact, with the OS
//!   pid that compiled) and the session's console output ([`OutputWatch`]: compile start,
//!   compile errors, IEx's `recompile` result), which also covers Elixir versions without
//!   the notifications.
//! - [`prompt_state`] tells from the terminal's cursor row whether IEx waits at an empty
//!   prompt, so Recompile never types into a half-written expression or a busy shell.
//!
//! Pure logic: no I/O, no clock reads (callers pass `Instant`s), tested without a VM.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::run_config::{Command, EnvValue, RunConfig};

/// What the Recompile action types into an IEx session.
pub const RECOMPILE_INPUT: &[u8] = b"recompile\r";

/// How a running session picks up saved code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reloader {
    /// `iex -S mix …`: `recompile` in the session (the IDE's Recompile action). `server`:
    /// the session also runs `phx.server`, whose code reloader recompiles on requests.
    Iex {
        /// Runs `phx.server` too.
        server: bool,
    },
    /// `mix phx.server` in dev: Phoenix's code reloader recompiles on the next request.
    CodeReloader,
    /// Nothing reloads (`mix run --no-halt`, a production server, a custom program): saved
    /// code is not loaded until the user restarts the session.
    None,
}

impl Reloader {
    /// For a session started as `iex` (`iex`: true) or `mix` with `args` (after `-S mix`
    /// for IEx) and `MIX_ENV` (`None`: dev).
    pub fn for_command(iex: bool, args: &[&str], mix_env: Option<&str>) -> Reloader {
        let server = args.first() == Some(&"phx.server") && mix_env.is_none_or(|e| e == "dev");
        match (iex, server) {
            (true, server) => Reloader::Iex { server },
            (false, true) => Reloader::CodeReloader,
            (false, false) => Reloader::None,
        }
    }

    /// For a run configuration (custom programs: [`Reloader::None`]).
    pub fn for_config(cfg: &RunConfig) -> Reloader {
        let env = cfg
            .env
            .iter()
            .find_map(|e| match (&e.value, e.name.as_str()) {
                (EnvValue::Plain(v), "MIX_ENV") => Some(v.as_str()),
                _ => None,
            });
        match &cfg.command {
            Command::Iex { args } => {
                let a: Vec<&str> = args.iter().map(String::as_str).collect();
                Reloader::for_command(true, &a, env)
            }
            Command::Mix { task, .. } => Reloader::for_command(false, &[task.as_str()], env),
            Command::Custom { .. } => Reloader::None,
        }
    }

    /// The session takes a Recompile action.
    pub fn recompiles(self) -> bool {
        matches!(self, Reloader::Iex { .. })
    }

    /// The session recompiles by itself on requests.
    pub fn on_request(self) -> bool {
        matches!(
            self,
            Reloader::CodeReloader | Reloader::Iex { server: true }
        )
    }
}

/// What a saved file means for a running session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    /// Code a recompile loads: `.ex`, `.heex`/`.eex`/`.leex`, `.erl`/`.hrl` outside
    /// `test/`, `deps/` and `_build/`.
    Code,
    /// `mix.exs` or `config/*.exs`: Mix recompiles for it, but the running VM keeps the
    /// configuration it booted with (shown, never acted on).
    Config,
    /// Anything else (tests, assets, docs): nothing to load.
    Other,
}

/// Classifies `path` (inside `root`; anything outside is [`SaveKind::Other`]).
pub fn save_kind(root: &Path, path: &Path) -> SaveKind {
    let Ok(rel) = path.strip_prefix(root) else {
        return SaveKind::Other;
    };
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let first = parts.next().unwrap_or_default();
    if matches!(
        &*first,
        "deps" | "_build" | "test" | ".elixir_ls" | ".expert"
    ) {
        return SaveKind::Other;
    }
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let ext = rel
        .extension()
        .map(|e| e.to_string_lossy())
        .unwrap_or_default();
    let in_config = rel.components().any(|c| c.as_os_str() == "config");
    let in_test = rel.components().any(|c| c.as_os_str() == "test");
    match &*ext {
        "exs" if name == "mix.exs" || in_config => SaveKind::Config,
        "ex" | "heex" | "eex" | "leex" | "erl" | "hrl" if !in_test => SaveKind::Code,
        _ => SaveKind::Other,
    }
}

/// Saves not loaded yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    /// The first of them.
    pub first: Instant,
    /// The last.
    pub last: Instant,
    /// How many saves.
    pub saves: u32,
    /// One was a configuration file.
    pub config: bool,
}

/// A recompile or reload in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inflight {
    /// The IDE typed `recompile` (at).
    Recompile(Instant),
    /// The session's output says it compiles (a code reloader, the user's own
    /// `recompile`), since.
    Compiling(Instant),
}

/// The last thing that happened to the session's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The session's VM compiled and loaded `modules` modules; `after_save`: since the
    /// oldest save it covers (none if nothing was saved in the IDE).
    Loaded {
        /// When the IDE learned it.
        at: Instant,
        /// Modules changed, added or removed.
        modules: u32,
        /// From the first save it covered.
        after_save: Option<Duration>,
    },
    /// `recompile` answered `:noop`: nothing had changed.
    UpToDate(Instant),
    /// The compile failed (`file` if the output named it). The VM keeps running; what it
    /// runs for that file depends on the reloader (IEx purges the stale module, Phoenix's
    /// code reloader keeps a backup of the endpoint only).
    Failed {
        /// When.
        at: Instant,
        /// The file in error, as Mix printed it.
        file: Option<String>,
    },
    /// Another OS process (a terminal's `mix compile`) compiled the project: the session
    /// loads those modules at its next recompile or request.
    CompiledElsewhere(Instant),
}

/// How the IDE draws a session's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Nothing to say.
    Idle,
    /// Saved, not loaded.
    Pending,
    /// A recompile or reload is running.
    Busy,
    /// The change is loaded (or nothing needed loading).
    Ok,
    /// The compile failed.
    Error,
}

/// The state as text: a short badge and a sentence (tooltip, status bar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// How to draw it.
    pub level: Level,
    /// A few words for a tab or a dock row ("reloaded · 0.3 s").
    pub badge: String,
    /// One sentence.
    pub detail: String,
}

/// One running session's iteration state (see the module docs).
#[derive(Clone, Debug)]
pub struct Iteration {
    /// How the session reloads.
    pub reloader: Reloader,
    /// Saves not loaded yet.
    pub pending: Option<Pending>,
    /// A recompile or reload in flight.
    pub inflight: Option<Inflight>,
    /// The last outcome.
    pub last: Option<Outcome>,
    /// The session's VM's latest compile, whatever it concluded (ADR 0982).
    pub compile: Option<OwnCompile>,
}

/// One compile of the session's own VM, by the times its signals were read (ADR 0982).
///
/// The signals come on three threads: a save's `Saved` on the UI thread after the write
/// finished on a background one, the compile line on the session's reader thread, Mix's
/// notification on the listener's. On a loaded machine they reach the UI out of order, so
/// the state follows the instants at which each was read, never the arrival order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnCompile {
    /// When it started: the IDE typed `recompile`, or the output said `Compiling` (Mix
    /// prints it once it has picked the stale files). `None` when neither was seen.
    pub started: Option<Instant>,
    /// When Mix's notification was read.
    pub done: Instant,
    /// Modules changed, added or removed.
    pub modules: u32,
    /// It was the session's boot compile (nothing reloaded).
    pub booted: bool,
    /// The earliest save judged in it by `done` alone (no start seen yet): a start that
    /// shows up later, before that save's write, takes it back out.
    covered: Option<Instant>,
}

impl OwnCompile {
    /// A file written at `written` is in this compile: Mix picked the stale files after
    /// it was on disk. Without a start, a compile that ended after the write is taken to
    /// have it (a compile already running when a save lands is the rare case; the next
    /// request or Recompile loads it anyway).
    pub fn covers(&self, written: Instant) -> bool {
        match self.started {
            Some(s) => s >= written,
            None => self.done > written,
        }
    }
}

/// What [`Iteration::compiled`] concluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The session's own VM loaded the change; `after_save` from the first pending save.
    Loaded {
        /// From the first save the load covers.
        after_save: Option<Duration>,
    },
    /// Someone else compiled; the session loads it later.
    Elsewhere,
    /// The session's own boot compile (`mix run`, `iex -S mix` compile before they start
    /// the app): nothing was saved or recompiled since it started, so nothing reloaded.
    Booted,
    /// The session's VM compiled, but the saves pending were written after that compile
    /// had picked its files: they are still not loaded.
    Older,
}

impl Iteration {
    /// A new session.
    pub fn new(reloader: Reloader) -> Iteration {
        Iteration {
            reloader,
            pending: None,
            inflight: None,
            last: None,
            compile: None,
        }
    }

    /// A file of the project was saved; `written`: when the write had finished (read on
    /// the thread that wrote it, not when the UI heard of it).
    pub fn saved(&mut self, kind: SaveKind, written: Instant) {
        if kind == SaveKind::Other {
            return;
        }
        // Mix's notification of a compile that already has this file came first (the UI
        // thread was late with the save; C-10's badge race, ADR 0982).
        if let Some(c) = self.compile.as_mut()
            && c.covers(written)
        {
            if c.started.is_none() && c.covered.is_none_or(|w| written < w) {
                c.covered = Some(written);
            }
            let (done, booted) = (c.done, c.booted);
            if !booted
                && let Some(Outcome::Loaded { at, after_save, .. }) = self.last.as_mut()
                && *at == done
            {
                after_save.get_or_insert(done.saturating_duration_since(written));
            }
            return;
        }
        let now = written;
        let p = self.pending.get_or_insert(Pending {
            first: now,
            last: now,
            saves: 0,
            config: false,
        });
        p.last = now;
        p.saves += 1;
        p.config |= kind == SaveKind::Config;
    }

    /// The IDE typed `recompile` into the session.
    pub fn recompile_sent(&mut self, now: Instant) {
        self.inflight = Some(Inflight::Recompile(now));
    }

    /// Mix compiled the project's modules: in this session's VM (`own`) or elsewhere.
    /// `now`: when the notification was read.
    pub fn compiled(&mut self, own: bool, modules: usize, now: Instant) -> Applied {
        if !own {
            self.last = Some(Outcome::CompiledElsewhere(now));
            return Applied::Elsewhere;
        }
        let modules = modules.min(u32::MAX as usize) as u32;
        let started = match self.inflight {
            Some(Inflight::Recompile(t) | Inflight::Compiling(t)) => Some(t),
            None => None,
        };
        // Before this, every start showed "reloaded" with no change made (F-03a).
        let booted = self.last.is_none()
            && self.pending.is_none()
            && !matches!(self.inflight, Some(Inflight::Recompile(_)));
        self.inflight = None;
        let c = OwnCompile {
            started,
            done: now,
            modules,
            booted,
            covered: None,
        };
        self.compile = Some(c);
        if booted {
            return Applied::Booted;
        }
        // Saves whose write came after the compile picked its files are not in it (the
        // notification was read before the UI heard of an earlier save, or the save landed
        // while this compile ran).
        let after_save = match self.pending {
            Some(p) if c.covers(p.last) => {
                self.pending = None;
                Some(now.saturating_duration_since(p.first))
            }
            Some(p) => {
                if c.covers(p.first) {
                    self.pending = Some(Pending {
                        first: p.last,
                        saves: 1,
                        ..p
                    });
                }
                self.last = Some(Outcome::Loaded {
                    at: now,
                    modules,
                    after_save: None,
                });
                return Applied::Older;
            }
            None => None,
        };
        self.last = Some(Outcome::Loaded {
            at: now,
            modules,
            after_save,
        });
        Applied::Loaded { after_save }
    }

    /// Something the session printed ([`OutputWatch`]). Returns true if the state changed.
    pub fn output(&mut self, ev: &OutputEvent, now: Instant) -> bool {
        match ev {
            OutputEvent::Compiling => {
                // The start line of a compile whose notification was read after it: read
                // late on the reader thread, it is not a new compile (ADR 0982).
                if let Some(c) = self.compile.as_mut()
                    && now <= c.done
                {
                    if c.started.is_none() {
                        c.started = Some(now);
                        // A save judged in it by its end alone was written after it began.
                        if let Some(w) = c.covered.take()
                            && now < w
                        {
                            self.pending = Some(Pending {
                                first: w,
                                last: w,
                                saves: 1,
                                config: false,
                            });
                            return true;
                        }
                    }
                    return false;
                }
                if self.inflight.is_none() {
                    self.inflight = Some(Inflight::Compiling(now));
                    return true;
                }
                false
            }
            OutputEvent::CompileError { file } => {
                self.inflight = None;
                self.last = Some(Outcome::Failed {
                    at: now,
                    file: file.clone(),
                });
                true
            }
            OutputEvent::Iex(r) => {
                if !matches!(self.inflight, Some(Inflight::Recompile(_))) {
                    return false;
                }
                self.inflight = None;
                match r {
                    // Loaded: the compile notification normally came first and already
                    // said so; without notifications (Elixir < 1.18) this is the signal.
                    IexResult::Ok => {
                        if !matches!(self.last, Some(Outcome::Loaded { at, .. }) if self.pending.is_none() && now.saturating_duration_since(at) < Duration::from_secs(5))
                        {
                            let after_save = self
                                .pending
                                .take()
                                .map(|p| now.saturating_duration_since(p.first));
                            self.last = Some(Outcome::Loaded {
                                at: now,
                                modules: 0,
                                after_save,
                            });
                        }
                    }
                    IexResult::Noop => {
                        self.pending = None;
                        self.last = Some(Outcome::UpToDate(now));
                    }
                    IexResult::Error => {
                        if !matches!(self.last, Some(Outcome::Failed { .. })) {
                            self.last = Some(Outcome::Failed {
                                at: now,
                                file: None,
                            });
                        }
                    }
                }
                true
            }
        }
    }

    /// The state to draw.
    pub fn status(&self) -> Status {
        let s = |level, badge: &str, detail: String| Status {
            level,
            badge: badge.to_owned(),
            detail,
        };
        match self.inflight {
            Some(Inflight::Recompile(_)) => {
                return s(
                    Level::Busy,
                    "recompiling…",
                    "Recompiling in IEx…".to_owned(),
                );
            }
            Some(Inflight::Compiling(_)) => {
                return s(
                    Level::Busy,
                    "reloading…",
                    "The app is compiling the change…".to_owned(),
                );
            }
            None => {}
        }
        // A compile error after the last save is what the user needs to see.
        let failed_since_save = matches!(
            (&self.pending, &self.last),
            (Some(p), Some(Outcome::Failed { at, .. })) if *at >= p.last
        );
        if let Some(p) = self.pending.filter(|_| !failed_since_save) {
            let n = if p.saves == 1 {
                "A saved change is".to_owned()
            } else {
                let mut t = p.saves.to_string();
                t.push_str(" saved changes are");
                t
            };
            let how = match self.reloader {
                Reloader::Iex { server: true } => {
                    "not loaded yet: Recompile, or the next request reloads it"
                }
                Reloader::Iex { server: false } => "not loaded yet: Recompile to load it",
                Reloader::CodeReloader => {
                    "not loaded yet: the code reloader loads it on the next request"
                }
                Reloader::None => {
                    "not loaded: this run has no code reloader (restart it to load the change)"
                }
            };
            let mut detail = n;
            detail.push(' ');
            detail.push_str(how);
            detail.push('.');
            if p.config {
                detail.push_str(
                    " Configuration changes need a restart: the VM keeps the configuration it booted with.",
                );
            }
            let badge = match self.reloader {
                Reloader::Iex { .. } => "saved · Recompile",
                Reloader::CodeReloader => "saved · next request",
                Reloader::None => "saved · not loaded",
            };
            return s(Level::Pending, badge, detail);
        }
        match &self.last {
            None => s(Level::Idle, "", String::new()),
            Some(Outcome::Loaded {
                modules,
                after_save,
                ..
            }) => {
                let mut badge = String::from("reloaded");
                let mut detail = String::from("The running app reloaded ");
                if *modules > 0 {
                    detail.push_str(&modules.to_string());
                    detail.push_str(if *modules == 1 { " module" } else { " modules" });
                } else {
                    detail.push_str("the change");
                }
                if let Some(d) = after_save {
                    let secs = secs_text(*d);
                    badge.push_str(" · ");
                    badge.push_str(&secs);
                    detail.push(' ');
                    detail.push_str(&secs);
                    detail.push_str(" after the save");
                }
                detail.push('.');
                s(Level::Ok, &badge, detail)
            }
            Some(Outcome::UpToDate(_)) => s(
                Level::Ok,
                "up to date",
                "Nothing to recompile: the session runs the saved code.".to_owned(),
            ),
            Some(Outcome::Failed { file, .. }) => {
                let mut detail = String::from("Compile error");
                if let Some(f) = file {
                    detail.push_str(" in ");
                    detail.push_str(f);
                }
                detail.push_str(": the change is not loaded (see the app's output).");
                s(Level::Error, "compile error", detail)
            }
            Some(Outcome::CompiledElsewhere(_)) => s(
                Level::Pending,
                "compiled elsewhere",
                match self.reloader {
                    Reloader::Iex { .. } => {
                        "Another process compiled the project: Recompile loads its modules."
                    }
                    Reloader::CodeReloader => {
                        "Another process compiled the project: the next request loads its modules."
                    }
                    Reloader::None => {
                        "Another process compiled the project: this run keeps its code until restarted."
                    }
                }
                .to_owned(),
            ),
        }
    }
}

/// `0.31 s`, `12 s`.
pub fn secs_text(d: Duration) -> String {
    let s = d.as_secs_f64();
    let mut out = if s < 10.0 {
        let tenths = (s * 100.0).round() / 100.0;
        let mut t = tenths.to_string();
        if !t.contains('.') {
            t.push_str(".0");
        }
        t
    } else {
        (s.round() as u64).to_string()
    };
    out.push_str(" s");
    out
}

/// IEx's answer to `recompile`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IexResult {
    /// `:ok`: compiled and loaded.
    Ok,
    /// `:noop`: nothing to do.
    Noop,
    /// `:error`: the compile failed.
    Error,
}

/// Something a session printed that matters for reloading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    /// `Compiling N files (.ex)`.
    Compiling,
    /// `== Compilation error in file lib/x.ex ==` (or an `** (…Error)` without it).
    CompileError {
        /// The file, when named.
        file: Option<String>,
    },
    /// A line that is just `:ok`, `:noop` or `:error` (IEx's result echo).
    Iex(IexResult),
}

/// Watches a session's console output for [`OutputEvent`]s. ANSI sequences are skipped;
/// lines longer than 512 bytes are cut (only their start matters).
#[derive(Debug, Default)]
pub struct OutputWatch {
    line: Vec<u8>,
    esc: Esc,
    /// An `== Compilation error` line came; the `** (…)` line after it is the same error.
    in_error: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Esc {
    #[default]
    None,
    /// After ESC.
    Start,
    /// In a CSI sequence (`ESC [`).
    Csi,
    /// In an OSC string (`ESC ]`), until BEL or ST.
    Osc,
}

impl OutputWatch {
    /// Feeds a chunk; events found are appended to `out`.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<OutputEvent>) {
        for &b in chunk {
            match self.esc {
                Esc::Start => {
                    self.esc = match b {
                        b'[' => Esc::Csi,
                        b']' => Esc::Osc,
                        _ => Esc::None,
                    };
                    continue;
                }
                Esc::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.esc = Esc::None;
                    }
                    continue;
                }
                Esc::Osc => {
                    if b == 0x07 || b == 0x1b {
                        self.esc = if b == 0x1b { Esc::Start } else { Esc::None };
                    }
                    continue;
                }
                Esc::None => {}
            }
            match b {
                0x1b => self.esc = Esc::Start,
                b'\n' | b'\r' => {
                    if !self.line.is_empty() {
                        self.line_done(out);
                    }
                    self.line.clear();
                }
                _ if self.line.len() < 512 => self.line.push(b),
                _ => {}
            }
        }
    }

    fn line_done(&mut self, out: &mut Vec<OutputEvent>) {
        let l = String::from_utf8_lossy(&self.line);
        let t = l.trim();
        if t.starts_with("Compiling ") && t.contains(" file") {
            self.in_error = false;
            out.push(OutputEvent::Compiling);
            return;
        }
        if let Some(rest) = t.strip_prefix("== Compilation error in file ") {
            let file = rest.trim_end_matches('=').trim();
            self.in_error = true;
            out.push(OutputEvent::CompileError {
                file: (!file.is_empty()).then(|| file.to_owned()),
            });
            return;
        }
        if t.starts_with("** (") && t.contains("Error)") {
            if !self.in_error && is_compile_error(t) {
                out.push(OutputEvent::CompileError { file: None });
            }
            self.in_error = false;
            return;
        }
        let r = match t {
            ":ok" => IexResult::Ok,
            ":noop" => IexResult::Noop,
            ":error" => IexResult::Error,
            _ => return,
        };
        self.in_error = false;
        out.push(OutputEvent::Iex(r));
    }
}

fn is_compile_error(t: &str) -> bool {
    [
        "(CompileError)",
        "(SyntaxError)",
        "(TokenMissingError)",
        "(MismatchedDelimiterError)",
        "(Kernel.TypespecError)",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Where an IEx session's input line is, from the terminal row the cursor is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptState {
    /// `iex(3)> ` with nothing typed after it: Recompile may type.
    Idle,
    /// The prompt has text after it (the user is typing).
    HasInput,
    /// A continuation prompt (`...(3)> `): an expression is half-written.
    Continuation,
    /// No IEx prompt on the cursor's row: busy evaluating, or a custom prompt.
    NotPrompt,
}

/// Reads the cursor's row (`row`: its text, `col`: the cursor's column, if known).
pub fn prompt_state(row: &str, col: Option<u16>) -> PromptState {
    let r = row.trim_end();
    let cont = r.starts_with("...(");
    if !(r.starts_with("iex(") || cont) {
        return PromptState::NotPrompt;
    }
    // `iex(1)> `, `iex(node@host)1> `: the prompt ends at the first `> ` (or `>` at the end).
    let end = match row.find("> ") {
        Some(i) => i + 2,
        // The row as the terminal gives it has its trailing blanks trimmed: IEx's prompt
        // still ends one column after the `>` (F-03a: an idle prompt read as unsent input,
        // so Recompile never typed).
        None if r.ends_with('>') => r.len() + 1,
        None => return PromptState::NotPrompt,
    };
    if cont {
        return PromptState::Continuation;
    }
    let after = row.get(end..).unwrap_or("").trim();
    if !after.is_empty() {
        return PromptState::HasInput;
    }
    // The cursor past the prompt's end means typed (then deleted) text is still there in
    // a form the row does not show; at the prompt's end (or unknown) is idle.
    match col {
        Some(c) if usize::from(c) > end => PromptState::HasInput,
        _ => PromptState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn reloader_from_commands() {
        assert_eq!(
            Reloader::for_command(true, &["phx.server"], None),
            Reloader::Iex { server: true }
        );
        assert_eq!(
            Reloader::for_command(true, &[], None),
            Reloader::Iex { server: false }
        );
        assert_eq!(
            Reloader::for_command(false, &["phx.server"], None),
            Reloader::CodeReloader
        );
        assert_eq!(
            Reloader::for_command(false, &["phx.server"], Some("prod")),
            Reloader::None
        );
        assert_eq!(
            Reloader::for_command(false, &["run", "--no-halt"], None),
            Reloader::None
        );
        assert!(Reloader::Iex { server: false }.recompiles());
        assert!(!Reloader::CodeReloader.recompiles());
        assert!(Reloader::Iex { server: true }.on_request());
    }

    #[test]
    fn reloader_from_run_configs() {
        let cfg = |command| RunConfig {
            name: "x".into(),
            command,
            cwd: None,
            env: vec![],
        };
        assert_eq!(
            Reloader::for_config(&cfg(Command::Iex {
                args: vec!["phx.server".into()]
            })),
            Reloader::Iex { server: true }
        );
        assert_eq!(
            Reloader::for_config(&cfg(Command::Mix {
                task: "phx.server".into(),
                args: vec![]
            })),
            Reloader::CodeReloader
        );
        let mut prod = cfg(Command::Mix {
            task: "phx.server".into(),
            args: vec![],
        });
        prod.env.push(crate::run_config::EnvVar {
            name: "MIX_ENV".into(),
            value: EnvValue::Plain("prod".into()),
        });
        assert_eq!(Reloader::for_config(&prod), Reloader::None);
        assert_eq!(
            Reloader::for_config(&cfg(Command::Custom {
                program: "make".into(),
                args: vec![]
            })),
            Reloader::None
        );
    }

    #[test]
    fn save_kinds() {
        let root = Path::new("/p");
        let k = |p: &str| save_kind(root, &root.join(p));
        assert_eq!(k("lib/shop_web/controllers/page.ex"), SaveKind::Code);
        assert_eq!(
            k("lib/shop_web/controllers/page_html/index.html.heex"),
            SaveKind::Code
        );
        assert_eq!(k("apps/a/lib/a.ex"), SaveKind::Code);
        assert_eq!(k("src/thing.erl"), SaveKind::Code);
        assert_eq!(k("config/dev.exs"), SaveKind::Config);
        assert_eq!(k("mix.exs"), SaveKind::Config);
        assert_eq!(k("apps/a/mix.exs"), SaveKind::Config);
        assert_eq!(k("test/shop_test.exs"), SaveKind::Other);
        assert_eq!(k("test/support/conn_case.ex"), SaveKind::Other);
        assert_eq!(k("apps/a/test/support/x.ex"), SaveKind::Other);
        assert_eq!(k("deps/phoenix/lib/phoenix.ex"), SaveKind::Other);
        assert_eq!(k("assets/js/app.js"), SaveKind::Other);
        assert_eq!(k("README.md"), SaveKind::Other);
        assert_eq!(
            save_kind(root, Path::new("/elsewhere/lib/x.ex")),
            SaveKind::Other
        );
    }

    #[test]
    fn save_then_own_compile_is_loaded_with_its_latency() {
        let t = t0();
        let mut it = Iteration::new(Reloader::CodeReloader);
        assert_eq!(it.status().level, Level::Idle);
        it.saved(SaveKind::Other, t);
        assert_eq!(it.status().level, Level::Idle);
        it.saved(SaveKind::Code, t);
        it.saved(SaveKind::Code, t + Duration::from_millis(50));
        let s = it.status();
        assert_eq!(s.level, Level::Pending);
        assert_eq!(s.badge, "saved · next request");
        assert!(
            s.detail.starts_with("2 saved changes are not loaded yet"),
            "{}",
            s.detail
        );
        assert!(it.output(&OutputEvent::Compiling, t + Duration::from_millis(60)));
        assert_eq!(it.status().level, Level::Busy);
        let a = it.compiled(true, 1, t + Duration::from_millis(310));
        assert_eq!(
            a,
            Applied::Loaded {
                after_save: Some(Duration::from_millis(310))
            }
        );
        let s = it.status();
        assert_eq!(s.level, Level::Ok);
        assert_eq!(s.badge, "reloaded · 0.31 s");
        assert_eq!(
            s.detail,
            "The running app reloaded 1 module 0.31 s after the save."
        );
        assert!(it.pending.is_none() && it.inflight.is_none());
    }

    #[test]
    fn the_boot_compile_is_not_a_reload() {
        let t = t0();
        for reloader in [
            Reloader::None,
            Reloader::Iex { server: false },
            Reloader::CodeReloader,
        ] {
            let mut it = Iteration::new(reloader);
            assert!(it.output(&OutputEvent::Compiling, t));
            assert_eq!(
                it.compiled(true, 8, t + Duration::from_millis(400)),
                Applied::Booted
            );
            let s = it.status();
            assert_eq!(
                (s.level, s.badge.as_str()),
                (Level::Idle, ""),
                "{reloader:?}"
            );
            assert!(it.inflight.is_none() && it.last.is_none());
        }
        // A save during the boot compile: the boot loaded it.
        let mut it = Iteration::new(Reloader::Iex { server: false });
        it.saved(SaveKind::Code, t);
        assert!(matches!(
            it.compiled(true, 1, t + Duration::from_millis(100)),
            Applied::Loaded { .. }
        ));
        // After the boot, a Recompile with nothing saved is still a load.
        let mut it = Iteration::new(Reloader::Iex { server: false });
        assert_eq!(it.compiled(true, 8, t), Applied::Booted);
        it.recompile_sent(t + Duration::from_secs(5));
        assert!(matches!(
            it.compiled(true, 1, t + Duration::from_secs(6)),
            Applied::Loaded { .. }
        ));
    }

    #[test]
    fn compiles_elsewhere_do_not_count_as_loaded() {
        let t = t0();
        let mut it = Iteration::new(Reloader::Iex { server: false });
        it.saved(SaveKind::Code, t);
        assert_eq!(it.compiled(false, 3, t), Applied::Elsewhere);
        // Still pending: the session has not loaded it.
        assert_eq!(it.status().level, Level::Pending);
        assert!(it.pending.is_some());
    }

    #[test]
    fn iex_recompile_results() {
        let t = t0();
        let mut it = Iteration::new(Reloader::Iex { server: false });
        it.saved(SaveKind::Code, t);
        it.recompile_sent(t);
        assert_eq!(it.status().badge, "recompiling…");
        // A Compiling line during our recompile does not change the state.
        assert!(!it.output(&OutputEvent::Compiling, t));
        it.compiled(true, 2, t + Duration::from_millis(400));
        assert!(!it.output(
            &OutputEvent::Iex(IexResult::Ok),
            t + Duration::from_millis(401)
        ));
        assert_eq!(it.status().badge, "reloaded · 0.4 s");
        // :noop
        it.recompile_sent(t);
        assert!(it.output(&OutputEvent::Iex(IexResult::Noop), t));
        assert_eq!(it.status().badge, "up to date");
        // A user's own `:ok` evaluation outside a Recompile is ignored.
        assert!(!it.output(&OutputEvent::Iex(IexResult::Ok), t));
        // Without notifications (older Elixir), `:ok` alone means loaded.
        let t = t + Duration::from_secs(1);
        it.saved(SaveKind::Code, t);
        it.recompile_sent(t + Duration::from_secs(10));
        assert!(it.output(
            &OutputEvent::Iex(IexResult::Ok),
            t + Duration::from_secs(10)
        ));
        assert_eq!(it.status().badge, "reloaded · 10 s");
        // Error.
        let t = t + Duration::from_secs(11);
        it.saved(SaveKind::Code, t);
        it.recompile_sent(t);
        it.output(
            &OutputEvent::CompileError {
                file: Some("lib/a.ex".into()),
            },
            t,
        );
        // The save is still not loaded, but the error after it is what is shown.
        assert!(it.pending.is_some());
        let s = it.status();
        assert_eq!(s.level, Level::Error);
        assert!(s.detail.contains("lib/a.ex"));
    }

    /// C-10's badge race (ADR 0982): on a loaded machine the UI hears of a save after Mix's
    /// notification of the compile that has it (the write ends on a background thread, the
    /// `Saved` event waits for the UI thread), and of the compile's `Compiling` line after
    /// the notification (the reader thread sends late). Before the fix the first left
    /// "saved · next request" and the second "reloading…" on screen until the next compile.
    #[test]
    fn late_signals_keep_the_badge_right() {
        let ms = Duration::from_millis;
        let t = t0();
        // 1. Written at t, compile line at t+20, notification at t+180; the UI takes the
        //    notification first, then the save, then the line.
        let mut it = Iteration::new(Reloader::CodeReloader);
        it.saved(SaveKind::Code, t - ms(5000));
        assert_eq!(
            it.compiled(true, 1, t - ms(4800)),
            Applied::Loaded {
                after_save: Some(ms(200))
            }
        );
        assert_eq!(
            it.compiled(true, 1, t + ms(180)),
            Applied::Loaded { after_save: None }
        );
        it.saved(SaveKind::Code, t);
        assert!(!it.output(&OutputEvent::Compiling, t + ms(20)));
        let s = it.status();
        assert_eq!(
            (s.level, s.badge.as_str()),
            (Level::Ok, "reloaded · 0.18 s")
        );
        assert!(it.pending.is_none() && it.inflight.is_none());

        // 2. The first compile of the session: its notification looked like the boot's
        //    until the late save came; the save is still loaded, not pending.
        let mut it = Iteration::new(Reloader::CodeReloader);
        assert_eq!(it.compiled(true, 1, t + ms(180)), Applied::Booted);
        it.saved(SaveKind::Code, t);
        assert!(it.pending.is_none());
        assert_ne!(it.status().level, Level::Pending);

        // 3. Only the compile line is late: no "reloading…" after "reloaded".
        let mut it = Iteration::new(Reloader::CodeReloader);
        it.saved(SaveKind::Code, t);
        it.compiled(true, 1, t + ms(180));
        assert!(!it.output(&OutputEvent::Compiling, t + ms(20)));
        assert_eq!(it.status().badge, "reloaded · 0.18 s");
        // A compile that starts after that one is a new one.
        assert!(it.output(&OutputEvent::Compiling, t + ms(400)));
        assert_eq!(it.status().badge, "reloading…");

        // 4. A save that lands while a compile runs is not in it: still pending after.
        let mut it = Iteration::new(Reloader::CodeReloader);
        it.saved(SaveKind::Code, t);
        assert!(it.output(&OutputEvent::Compiling, t + ms(20)));
        it.saved(SaveKind::Code, t + ms(50));
        assert_eq!(it.compiled(true, 1, t + ms(180)), Applied::Older);
        let s = it.status();
        assert_eq!(
            (s.level, s.badge.as_str()),
            (Level::Pending, "saved · next request")
        );
        assert_eq!(
            it.pending.map(|p| (p.first, p.saves)),
            Some((t + ms(50), 1))
        );
        // The next request's compile has it.
        assert!(it.output(&OutputEvent::Compiling, t + ms(300)));
        assert!(matches!(
            it.compiled(true, 1, t + ms(450)),
            Applied::Loaded { .. }
        ));
        assert!(it.pending.is_none());

        // 5. A notification read before the write ended, handled after the save: the
        //    compile cannot have the change.
        let mut it = Iteration::new(Reloader::CodeReloader);
        it.saved(SaveKind::Code, t - ms(5000));
        it.compiled(true, 1, t - ms(4800));
        it.saved(SaveKind::Code, t);
        assert_eq!(it.compiled(true, 1, t - ms(10)), Applied::Older);
        assert_eq!(it.status().level, Level::Pending);

        // 6. All three late, and the start line shows the compile began before the write:
        //    the save judged in it by its end alone goes back to pending.
        let mut it = Iteration::new(Reloader::CodeReloader);
        it.saved(SaveKind::Code, t - ms(5000));
        it.compiled(true, 1, t - ms(4800));
        it.compiled(true, 1, t + ms(180));
        it.saved(SaveKind::Code, t);
        assert!(it.pending.is_none());
        assert!(it.output(&OutputEvent::Compiling, t - ms(30)));
        assert_eq!(it.status().badge, "saved · next request");
    }

    #[test]
    fn no_reloader_says_restart_but_does_nothing() {
        let t = t0();
        let mut it = Iteration::new(Reloader::None);
        it.saved(SaveKind::Config, t);
        let s = it.status();
        assert_eq!(s.badge, "saved · not loaded");
        assert!(s.detail.contains("restart it"));
        assert!(s.detail.contains("Configuration changes need a restart"));
    }

    #[test]
    fn output_watch_finds_reloader_and_iex_lines() {
        let mut w = OutputWatch::default();
        let mut out = Vec::new();
        w.feed(b"Done in 44ms\r\nCompil", &mut out);
        w.feed(b"ing 1 file (.ex)\n[info] GET /products\n", &mut out);
        assert_eq!(out, vec![OutputEvent::Compiling]);
        out.clear();
        w.feed(
            b"\n== Compilation error in file lib/shop_web/controllers/product_controller.ex ==\n\
              ** (MismatchedDelimiterError) mismatched delimiter found\n",
            &mut out,
        );
        assert_eq!(
            out,
            vec![OutputEvent::CompileError {
                file: Some("lib/shop_web/controllers/product_controller.ex".into())
            }]
        );
        out.clear();
        // IEx: echo, colours, result, next prompt (no newline).
        w.feed(
            b"iex(2)> recompile\r\n\x1b[33mCompiling 1 file (.ex)\x1b[0m\r\n\x1b[36m:ok\x1b[0m\r\n\x1b]0;t\x07iex(3)> ",
            &mut out,
        );
        assert_eq!(
            out,
            vec![OutputEvent::Compiling, OutputEvent::Iex(IexResult::Ok)]
        );
        out.clear();
        w.feed(
            b"recompile\r\n:noop\r\n:error\r\n** (CompileError) lib/a.ex: oops\r\n",
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                OutputEvent::Iex(IexResult::Noop),
                OutputEvent::Iex(IexResult::Error),
                OutputEvent::CompileError { file: None }
            ]
        );
        out.clear();
        w.feed(b"** (ArgumentError) not a compile error\n", &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn prompt_states() {
        assert_eq!(prompt_state("iex(3)> ", Some(8)), PromptState::Idle);
        assert_eq!(prompt_state("iex(3)> ", None), PromptState::Idle);
        assert_eq!(
            prompt_state("iex(shop@host)12> ", Some(18)),
            PromptState::Idle
        );
        assert_eq!(
            prompt_state("iex(3)> Enum.ma", Some(15)),
            PromptState::HasInput
        );
        assert_eq!(prompt_state("iex(3)>  ", Some(12)), PromptState::HasInput);
        // The terminal's row comes trimmed: the cursor after IEx's trailing space is idle.
        assert_eq!(prompt_state("iex(1)>", Some(8)), PromptState::Idle);
        assert_eq!(prompt_state("iex(1)>", Some(10)), PromptState::HasInput);
        assert_eq!(prompt_state("...(3)> ", Some(8)), PromptState::Continuation);
        assert_eq!(
            prompt_state("Compiling 1 file (.ex)", Some(0)),
            PromptState::NotPrompt
        );
        assert_eq!(prompt_state("", Some(0)), PromptState::NotPrompt);
        assert_eq!(prompt_state("iex(3)", Some(6)), PromptState::NotPrompt);
    }

    #[test]
    fn seconds_text() {
        assert_eq!(secs_text(Duration::from_millis(310)), "0.31 s");
        assert_eq!(secs_text(Duration::from_millis(2000)), "2.0 s");
        assert_eq!(secs_text(Duration::from_millis(12_400)), "12 s");
    }
}
