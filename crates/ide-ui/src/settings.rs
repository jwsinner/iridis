//! User settings that survive a restart (ADR 0274): "run stale tests on save" (D-04, T6),
//! "format on save" (C-07, ADR 0362) and "warm up on open" (C-08, ADR 0400), all opt-in,
//! off by default. Warm-up has a per-folder override (`warm.folder on|off <path>`). The
//! appearance keys (B-07, ADR 0452) are `ui.theme system|light|dark`, `ui.font_family <name>`,
//! `ui.font_size <px>`, `editor.font_family <name>` and `editor.font_size <px>`; a key not
//! in the file means the OS default. `editor.completion_accept both|tab|enter` (ADR 0590)
//! picks the keys that insert the selected completion; both by default.
//! `ui.whats_new_seen <edition>` (F-05a, ADR 0634) records which What's New sheet was shown,
//! so it opens once per edition. `editor.vim on|off` (V-01, ADR 0683) turns Vim mode on;
//! off by default. The editor toggles (B-08, ADR 0778) are `editor.line_numbers`,
//! `editor.whitespace`, `editor.indent_guides`, `editor.inline_diagnostics` and
//! `editor.soft_wrap`, each `on|off`, written only when not the default.
//! `credo.on_save on|off` (C-22, ADR 0834) runs Credo on the saved files of a project that
//! depends on it; on by default, written only when off. `debug.enable_on_launch on|off`
//! (DBG-09, ADR 0917) starts every app VM with `+D` on OTP 29+, so Debug attaches to it
//! without a restart; on by default, written only when off.
//!
//! The file is `settings.txt` in the app-data directory, in the session file's style: a
//! header line, then `key value` lines. Unknown keys are kept as they are (a newer build's
//! settings survive an older one), a wrong header or a missing file gives the defaults, and
//! writes go through the safe writer (`fsync`, a unique temporary file, rename; a symlinked
//! file stays a link). A file with a header this build does not know is never overwritten
//! (JB-05, ADR 1076); changes from two processes are serialised by `settings.lock`.
//! Nothing secret is ever stored here.

use std::path::{Path, PathBuf};

pub const FILE: &str = "settings.txt";
const HEADER: &str = "iridis-settings 1";
const KEY_STALE: &str = "tests.stale_on_save";
const KEY_FORMAT: &str = "format.on_save";
const KEY_CREDO: &str = "credo.on_save";
const KEY_DEBUG_LAUNCH: &str = "debug.enable_on_launch";
const KEY_WARM: &str = "warm.on_open";
const KEY_WARM_TEST: &str = "warm.test_env";
const KEY_WARM_DEPS: &str = "warm.fetch_deps";
const KEY_WARM_FOLDER: &str = "warm.folder";
const KEY_THEME: &str = "ui.theme";
const KEY_UI_FONT: &str = "ui.font_family";
const KEY_UI_SIZE: &str = "ui.font_size";
const KEY_CODE_FONT: &str = "editor.font_family";
const KEY_CODE_SIZE: &str = "editor.font_size";
const KEY_ACCEPT: &str = "editor.completion_accept";
const KEY_WHATS_NEW: &str = "ui.whats_new_seen";
const KEY_VIM: &str = "editor.vim";
const KEY_LINE_NUMBERS: &str = "editor.line_numbers";
const KEY_WHITESPACE: &str = "editor.whitespace";
const KEY_INDENT_GUIDES: &str = "editor.indent_guides";
const KEY_INLINE_DIAGS: &str = "editor.inline_diagnostics";
const KEY_SOFT_WRAP: &str = "editor.soft_wrap";

/// Every key a user sets by hand (not the What's New edition or the per-folder warm-up
/// lines): the settings file's key list documents each one (ADR 1023).
#[cfg(test)]
pub const USER_KEYS: &[&str] = &[
    KEY_THEME,
    KEY_UI_FONT,
    KEY_UI_SIZE,
    KEY_CODE_FONT,
    KEY_CODE_SIZE,
    KEY_VIM,
    KEY_ACCEPT,
    KEY_LINE_NUMBERS,
    KEY_WHITESPACE,
    KEY_INDENT_GUIDES,
    KEY_INLINE_DIAGS,
    KEY_SOFT_WRAP,
    KEY_FORMAT,
    KEY_CREDO,
    KEY_STALE,
    KEY_DEBUG_LAUNCH,
    KEY_WARM,
    KEY_WARM_TEST,
    KEY_WARM_DEPS,
];

/// The editor's view toggles (B-08, ADR 0778): one palette action each, for every editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorToggles {
    /// Line numbers in the gutter (on by default).
    pub line_numbers: bool,
    /// Spaces and tabs drawn as dots and arrows (off by default).
    pub whitespace: bool,
    /// Indent guides (on by default).
    pub indent_guides: bool,
    /// Expert's diagnostics underlined in the text, with their hover (on by default). Off,
    /// the gutter markers and Problems still show them.
    pub inline_diagnostics: bool,
    /// Long lines wrap at the editor's width (off by default: ADR 0150).
    pub soft_wrap: bool,
}

impl Default for EditorToggles {
    fn default() -> Self {
        EditorToggles {
            line_numbers: true,
            whitespace: false,
            indent_guides: true,
            inline_diagnostics: true,
            soft_wrap: false,
        }
    }
}

impl EditorToggles {
    fn keys(&self) -> [(&'static str, bool, bool); 5] {
        let d = EditorToggles::default();
        [
            (KEY_LINE_NUMBERS, self.line_numbers, d.line_numbers),
            (KEY_WHITESPACE, self.whitespace, d.whitespace),
            (KEY_INDENT_GUIDES, self.indent_guides, d.indent_guides),
            (
                KEY_INLINE_DIAGS,
                self.inline_diagnostics,
                d.inline_diagnostics,
            ),
            (KEY_SOFT_WRAP, self.soft_wrap, d.soft_wrap),
        ]
    }

    fn set(&mut self, key: &str, on: bool) -> bool {
        match key {
            KEY_LINE_NUMBERS => self.line_numbers = on,
            KEY_WHITESPACE => self.whitespace = on,
            KEY_INDENT_GUIDES => self.indent_guides = on,
            KEY_INLINE_DIAGS => self.inline_diagnostics = on,
            KEY_SOFT_WRAP => self.soft_wrap = on,
            _ => return false,
        }
        true
    }
}

/// The keys that insert the selected completion (ADR 0590). The other key does what it does
/// without a menu: Tab indents, Enter starts a new line, and the menu closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompletionAccept {
    /// Tab and Enter (the default).
    #[default]
    Both,
    /// Tab only.
    Tab,
    /// Enter only.
    Enter,
}

impl CompletionAccept {
    fn parse(v: &str) -> Option<CompletionAccept> {
        match v.trim() {
            "both" => Some(CompletionAccept::Both),
            "tab" => Some(CompletionAccept::Tab),
            "enter" => Some(CompletionAccept::Enter),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            CompletionAccept::Both => "both",
            CompletionAccept::Tab => "tab",
            CompletionAccept::Enter => "enter",
        }
    }

    /// Tab inserts the completion.
    pub fn tab(self) -> bool {
        self != CompletionAccept::Enter
    }

    /// Enter inserts the completion.
    pub fn enter(self) -> bool {
        self != CompletionAccept::Tab
    }

    /// What the status notice says.
    pub fn label(self) -> &'static str {
        match self {
            CompletionAccept::Both => "Tab or Enter",
            CompletionAccept::Tab => "Tab only (Enter starts a new line)",
            CompletionAccept::Enter => "Enter only (Tab indents)",
        }
    }
}

/// Light, dark, or the OS's appearance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePref {
    /// Follow the OS (the default on macOS and Windows).
    #[default]
    System,
    /// Always light.
    Light,
    /// Always dark.
    Dark,
}

impl ThemePref {
    fn parse(v: &str) -> Option<ThemePref> {
        match v.trim() {
            "system" => Some(ThemePref::System),
            "light" => Some(ThemePref::Light),
            "dark" => Some(ThemePref::Dark),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            ThemePref::System => "system",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
        }
    }
}

/// Theme and fonts (B-07). `None` is the OS default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Appearance {
    /// `None`: the OS default (follow the system on macOS and Windows, dark on Linux).
    pub theme: Option<ThemePref>,
    /// The UI font family.
    pub ui_font_family: Option<String>,
    /// The UI text size in px (13 by default; scales the whole UI).
    pub ui_font_size: Option<f32>,
    /// The editor's font family.
    pub code_font_family: Option<String>,
    /// The editor's font size in px.
    pub code_font_size: Option<f32>,
}

/// Warm-on-open (C-08): the user's default and the per-folder overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warm {
    /// Warm up trusted folders when they open. Off by default.
    pub on_open: bool,
    /// Also compile the test environment (`envs = ["dev", "test"]`).
    pub test_env: bool,
    /// Run `mix deps.get` first when dependencies are missing (on by default).
    pub fetch_deps: bool,
    /// Folders that override `on_open`: (folder, on).
    pub folders: Vec<(std::path::PathBuf, bool)>,
}

impl Default for Warm {
    fn default() -> Self {
        Self {
            on_open: false,
            test_env: false,
            fetch_deps: true,
            folders: Vec::new(),
        }
    }
}

impl Warm {
    /// The override for `folder`, if one is set.
    pub fn folder(&self, folder: &Path) -> Option<bool> {
        self.folders
            .iter()
            .find(|(p, _)| p == folder)
            .map(|(_, on)| *on)
    }

    /// Sets (`Some`) or clears (`None`) the override for `folder`.
    pub fn set_folder(&mut self, folder: &Path, on: Option<bool>) {
        self.folders.retain(|(p, _)| p != folder);
        if let Some(on) = on {
            self.folders.push((folder.to_owned(), on));
        }
    }

    /// What warm-on-open does in `folder`.
    pub fn effective(&self, folder: &Path) -> ide_mix::warm::WarmSettings {
        let mut envs = vec!["dev".to_owned()];
        if self.test_env {
            envs.push("test".to_owned());
        }
        ide_mix::warm::WarmSettings {
            enabled: self.folder(folder).unwrap_or(self.on_open),
            envs,
            fetch_deps: self.fetch_deps,
        }
    }
}

/// Credo and Dialyzer settings (C-22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lint {
    /// Run Credo on saved files when the project depends on it (trusted folders only).
    pub credo_on_save: bool,
}

impl Default for Lint {
    fn default() -> Self {
        Self {
            credo_on_save: true,
        }
    }
}

/// Debugger settings (DBG-09).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Debug {
    /// Start every app VM (Run, Run in IEx, the Phoenix server, run configurations) with
    /// `+D` on OTP 29+, so Debug attaches without a restart (on by default).
    pub enable_on_launch: bool,
}

impl Default for Debug {
    fn default() -> Self {
        Self {
            enable_on_launch: true,
        }
    }
}

/// The settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// Run `mix test --stale` after saves (trusted folders only). Off by default.
    pub stale_on_save: bool,
    /// Format Elixir files before an explicit save (trusted folders only). Off by default.
    pub format_on_save: bool,
    /// Warm-on-open (C-08).
    pub warm: Warm,
    /// Theme and fonts (B-07).
    pub appearance: Appearance,
    /// The keys that insert a completion (ADR 0590).
    pub completion_accept: CompletionAccept,
    /// The What's New edition already shown (ADR 0634); `None` before the first launch.
    pub whats_new_seen: Option<String>,
    /// Vim mode (V-01). Off by default.
    pub vim: bool,
    /// The editor toggles (B-08).
    pub toggles: EditorToggles,
    /// Credo and Dialyzer (C-22).
    pub lint: Lint,
    /// The debugger (DBG-09).
    pub debug: Debug,
    /// Lines this build does not know, kept verbatim.
    other: Vec<String>,
}

impl Settings {
    /// Parses the file's text (see the module docs).
    pub fn parse(text: &str) -> Settings {
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(HEADER) {
            return Settings::default();
        }
        let mut s = Settings::default();
        for line in lines {
            let line = line.trim_end_matches(['\r', '\n']);
            match line.split_once(' ') {
                Some((KEY_STALE, v)) => s.stale_on_save = v.trim() == "on",
                Some((KEY_FORMAT, v)) => s.format_on_save = v.trim() == "on",
                Some((KEY_CREDO, v)) if matches!(v.trim(), "on" | "off") => {
                    s.lint.credo_on_save = v.trim() == "on"
                }
                Some((KEY_DEBUG_LAUNCH, v)) if matches!(v.trim(), "on" | "off") => {
                    s.debug.enable_on_launch = v.trim() == "on"
                }
                Some((KEY_WARM, v)) => s.warm.on_open = v.trim() == "on",
                Some((KEY_WARM_TEST, v)) => s.warm.test_env = v.trim() == "on",
                Some((KEY_WARM_DEPS, v)) => s.warm.fetch_deps = v.trim() != "off",
                Some((KEY_WARM_FOLDER, v)) => match v.split_once(' ') {
                    Some((on @ ("on" | "off"), path)) if !path.is_empty() => {
                        let on = on == "on";
                        s.warm.set_folder(Path::new(path), Some(on));
                    }
                    _ => s.other.push(line.to_owned()),
                },
                Some((KEY_THEME, v)) if ThemePref::parse(v).is_some() => {
                    s.appearance.theme = ThemePref::parse(v)
                }
                Some((KEY_UI_FONT, v)) if !v.trim().is_empty() => {
                    s.appearance.ui_font_family = Some(v.trim().to_owned())
                }
                Some((KEY_CODE_FONT, v)) if !v.trim().is_empty() => {
                    s.appearance.code_font_family = Some(v.trim().to_owned())
                }
                Some((KEY_UI_SIZE, v)) if v.trim().parse::<f32>().is_ok_and(f32::is_finite) => {
                    s.appearance.ui_font_size = v.trim().parse().ok()
                }
                Some((KEY_CODE_SIZE, v)) if v.trim().parse::<f32>().is_ok_and(f32::is_finite) => {
                    s.appearance.code_font_size = v.trim().parse().ok()
                }
                Some((KEY_ACCEPT, v)) if CompletionAccept::parse(v).is_some() => {
                    s.completion_accept = CompletionAccept::parse(v).unwrap_or_default()
                }
                Some((KEY_VIM, v)) if matches!(v.trim(), "on" | "off") => s.vim = v.trim() == "on",
                Some((k, v))
                    if matches!(v.trim(), "on" | "off") && s.toggles.set(k, v.trim() == "on") => {}
                Some((KEY_WHATS_NEW, v)) if !v.trim().is_empty() => {
                    s.whats_new_seen = Some(v.trim().to_owned())
                }
                _ if line.trim().is_empty() => {}
                _ => s.other.push(line.to_owned()),
            }
        }
        s
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        out.push('\n');
        out.push_str(KEY_STALE);
        out.push_str(if self.stale_on_save {
            " on\n"
        } else {
            " off\n"
        });
        out.push_str(KEY_FORMAT);
        out.push_str(if self.format_on_save {
            " on\n"
        } else {
            " off\n"
        });
        let on_off = |b: bool| if b { " on\n" } else { " off\n" };
        if !self.lint.credo_on_save {
            out.push_str(KEY_CREDO);
            out.push_str(on_off(false));
        }
        if !self.debug.enable_on_launch {
            out.push_str(KEY_DEBUG_LAUNCH);
            out.push_str(on_off(false));
        }
        for (key, v) in [
            (KEY_WARM, self.warm.on_open),
            (KEY_WARM_TEST, self.warm.test_env),
            (KEY_WARM_DEPS, self.warm.fetch_deps),
        ] {
            out.push_str(key);
            out.push_str(on_off(v));
        }
        for (path, on) in &self.warm.folders {
            // A path with a line break cannot be stored in this format; it is not kept.
            let Some(p) = path.to_str().filter(|p| !p.contains(['\n', '\r'])) else {
                continue;
            };
            out.push_str(KEY_WARM_FOLDER);
            out.push_str(if *on { " on " } else { " off " });
            out.push_str(p);
            out.push('\n');
        }
        let a = &self.appearance;
        if let Some(t) = a.theme {
            out.push_str(&format!("{KEY_THEME} {}\n", t.name()));
        }
        for (key, v) in [
            (KEY_UI_FONT, &a.ui_font_family),
            (KEY_CODE_FONT, &a.code_font_family),
        ] {
            if let Some(v) = v.as_deref().filter(|v| !v.contains(['\n', '\r'])) {
                out.push_str(&format!("{key} {v}\n"));
            }
        }
        for (key, v) in [
            (KEY_UI_SIZE, a.ui_font_size),
            (KEY_CODE_SIZE, a.code_font_size),
        ] {
            if let Some(v) = v {
                out.push_str(&format!("{key} {v}\n"));
            }
        }
        if self.completion_accept != CompletionAccept::default() {
            out.push_str(&format!("{KEY_ACCEPT} {}\n", self.completion_accept.name()));
        }
        if self.vim {
            out.push_str(KEY_VIM);
            out.push_str(" on\n");
        }
        for (key, v, default) in self.toggles.keys() {
            if v != default {
                out.push_str(key);
                out.push_str(on_off(v));
            }
        }
        if let Some(e) = self
            .whats_new_seen
            .as_deref()
            .filter(|e| !e.contains(['\n', '\r']))
        {
            out.push_str(&format!("{KEY_WHATS_NEW} {e}\n"));
        }
        for l in &self.other {
            out.push_str(l);
            out.push('\n');
        }
        out
    }

    /// Parses the file's text if this build can read it: `None` for a header it does not
    /// know (a newer or foreign file) or text that is not a settings file. An empty file
    /// holds nothing to lose and reads as the defaults (JB-05, ADR 1076).
    pub fn parse_checked(text: &str) -> Option<Settings> {
        if text.trim().is_empty() {
            return Some(Settings::default());
        }
        (text.lines().next().map(str::trim_end) == Some(HEADER)).then(|| Settings::parse(text))
    }

    /// Reads the settings (one small file). Missing or unreadable: the defaults (in memory
    /// only: an unreadable file is never overwritten, see [`Settings::update`]).
    pub fn load() -> Settings {
        crate::paths::data_dir()
            .and_then(|d| std::fs::read_to_string(d.join(FILE)).ok())
            .map_or_else(Settings::default, |t| Settings::parse(&t))
    }

    /// The settings file exists but this build cannot read it (a newer build's header, or
    /// not text): changes are not saved until it is fixed. The message says so, for a
    /// notice at start.
    pub fn unreadable_notice() -> Option<String> {
        let dir = crate::paths::data_dir()?;
        let path = dir.join(FILE);
        let ok = match std::fs::read(&path) {
            Err(_) => true,
            Ok(b) => std::str::from_utf8(&b).is_ok_and(|t| Settings::parse_checked(t).is_some()),
        };
        (!ok).then(|| {
            format!(
                "{} is not a settings file this build can read: settings changes are not saved until it is fixed or removed",
                path.display()
            )
        })
    }

    /// Changes one setting in the file: reads it again, applies `f`, writes it through the
    /// safe writer (`fsync`, a unique temporary file, a symlinked file kept), under
    /// `settings.lock`, so two parts of the app, or two Iridis processes, never undo each
    /// other's change. A file this build cannot read is never overwritten: it is copied to
    /// `settings.txt.bak` and the change is not saved.
    ///
    /// Never blocks (ADR 1242): the change goes to the settings writer, one thread that
    /// makes the changes in the order they were asked for, so call it where the setting
    /// changed (the UI thread), and quick changes (zoom steps, toggles) are written in order,
    /// the last one last. Changes waiting together are written at once.
    pub fn update(f: impl FnOnce(&mut Settings) + Send + 'static) {
        let Some(dir) = crate::paths::data_dir() else {
            return;
        };
        update_later(dir, f);
    }
}

/// One queued change to the settings.
type Change = Box<dyn FnOnce(&mut Settings) + Send>;

/// A piece of work for the settings writer.
enum Job {
    /// A change to `settings.txt` in the folder.
    Update(PathBuf, Change),
    /// Anything else that takes `settings.lock` (Open Settings File, the Neovim import).
    Run(Box<dyn FnOnce() + Send>),
}

/// The settings writer (ADR 1242): one thread, started on first use, for every piece of
/// work that waits on `settings.lock`. Another Iridis can hold the lock as long as it likes
/// (stopped in a debugger, a hung network home folder): only this thread waits, never the
/// UI thread or a background-executor thread, and the work runs in the order it was asked.
fn writer() -> Option<&'static std::sync::mpsc::Sender<Job>> {
    static TX: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Job>>> =
        std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("settings-writer".into())
            .spawn(move || write_loop(&rx))
            .map_err(|e| log::error!("settings: no writer thread: {e}"))
            .ok()?;
        Some(tx)
    })
    .as_ref()
}

fn write_loop(rx: &std::sync::mpsc::Receiver<Job>) {
    let mut next = None;
    loop {
        let job = match next.take() {
            Some(j) => j,
            None => match rx.recv() {
                Ok(j) => j,
                Err(_) => return,
            },
        };
        let run = std::panic::AssertUnwindSafe(|| match job {
            Job::Run(f) => f(),
            Job::Update(dir, f) => {
                // The changes queued behind it for the same folder (they came while the
                // lock was held, or quicker than a write): one read and one write.
                let mut fs = vec![f];
                while let Ok(j) = rx.try_recv() {
                    match j {
                        Job::Update(d, g) if d == dir => fs.push(g),
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                if let Err(e) = update_in(&dir, |s| apply_each(s, fs)) {
                    log::warn!("settings not saved: {e}");
                }
            }
        });
        if std::panic::catch_unwind(run).is_err() {
            log::error!("settings: a change panicked; the writer goes on");
        }
    }
}

/// Applies the changes written together, each on its own (ADR 1262): one that panics is
/// dropped whole (it ran on a copy, so none of its edits stay) and the others are written.
fn apply_each(s: &mut Settings, fs: Vec<Change>) {
    for f in fs {
        let mut copy = s.clone();
        let run = std::panic::AssertUnwindSafe(move || {
            f(&mut copy);
            copy
        });
        match std::panic::catch_unwind(run) {
            Ok(changed) => *s = changed,
            Err(_) => {
                log::error!("settings: a change panicked; it is dropped, the others are saved")
            }
        }
    }
}

/// Waits, at most `timeout`, for the settings writer to finish what was queued before this
/// call: quit calls it, so a zoom or a toggle just before Ctrl+Q is written, not lost with
/// the process. Returns whether it finished in time (a lock held by another Iridis can make
/// it wait; quit then goes on, and that change is lost, as it would have been before).
pub(crate) fn flush(timeout: std::time::Duration) -> bool {
    let Some(w) = writer() else {
        return true;
    };
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    if w.send(Job::Run(Box::new(move || {
        let _ = tx.send(());
    })))
    .is_err()
    {
        return true;
    }
    let done = rx.recv_timeout(timeout).is_ok();
    if !done {
        log::warn!("settings: quitting with a change still waiting for settings.lock");
    }
    done
}

/// [`Settings::update`] in `dir`: queued for the settings writer.
pub(crate) fn update_later(dir: PathBuf, f: impl FnOnce(&mut Settings) + Send + 'static) {
    match writer() {
        Some(tx) => {
            if tx.send(Job::Update(dir.clone(), Box::new(f))).is_err() {
                log::warn!("settings not saved: the writer stopped");
            }
        }
        // No thread to wait on: write here (the change is lost only if this fails too).
        None => {
            if let Err(e) = update_in(&dir, f) {
                log::warn!("settings not saved: {e}");
            }
        }
    }
}

/// Runs `f` on the settings writer, after the work asked for before it (ADR 1242): for work
/// that takes `settings.lock` and may wait on another Iridis. The result comes back on the
/// channel; await it on the UI thread. Never blocks.
pub(crate) fn in_order<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    let (tx, rx) = async_channel::bounded(1);
    let job = move || {
        let _ = tx.try_send(f());
    };
    match writer() {
        Some(w) => {
            if let Err(std::sync::mpsc::SendError(Job::Run(job))) = w.send(Job::Run(Box::new(job)))
            {
                std::thread::spawn(job);
            }
        }
        None => {
            std::thread::spawn(job);
        }
    }
    rx
}

/// Runs `f` holding the cross-process lock `settings.lock` in `dir` (made if needed). Every
/// read-modify-write of a file in the app-data folder that another part of the app, or
/// another Iridis, may change too goes through it: `settings.txt` and `keymap.txt`
/// (ADR 1188). Blocks until the lock is free: call it off the UI thread.
pub(crate) fn with_lock<T>(dir: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK))
        .map_err(|e| format!("cannot open the settings lock: {e}"))?;
    lock.lock()
        .map_err(|e| format!("cannot lock the settings: {e}"))?;
    let out = f();
    drop(lock);
    out
}

/// [`Settings::update`] in `dir`, under the cross-process lock `settings.lock`.
pub(crate) fn update_in(dir: &Path, f: impl FnOnce(&mut Settings)) -> Result<(), String> {
    with_lock(dir, || update_locked(dir, f))
}

fn update_locked(dir: &Path, f: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let path = dir.join(FILE);
    let mut s = match std::fs::read(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        Ok(bytes) => match std::str::from_utf8(&bytes)
            .ok()
            .and_then(Settings::parse_checked)
        {
            Some(s) => s,
            None => {
                let bak = dir.join(BACKUP);
                let kept = ide_write::write(&bak, &bytes, &WRITE).is_ok();
                return Err(format!(
                    "{} is not a settings file this build can read; it was left as it is{}",
                    path.display(),
                    if kept {
                        " (a copy is in settings.txt.bak)"
                    } else {
                        ""
                    }
                ));
            }
        },
    };
    f(&mut s);
    ide_write::write(&path, s.to_text().as_bytes(), &WRITE)
        .map(|_| ())
        .map_err(|e| {
            format!(
                "cannot write {}: {}",
                path.display(),
                ide_write::describe(&e)
            )
        })
}

const LOCK: &str = "settings.lock";
const BACKUP: &str = "settings.txt.bak";
const WRITE: ide_write::Options = ide_write::Options::new("iridis-settings");

#[cfg(test)]
mod tests {
    use super::Settings;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hh-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// JB-05: a newer build's file (unknown header) is never overwritten with defaults; a
    /// copy is kept in settings.txt.bak and the change is refused.
    #[test]
    fn an_unreadable_file_is_kept_and_backed_up() {
        let d = scratch("unknown");
        let file = d.join(super::FILE);
        let newer = "iridis-settings 2\nformat.on_save on\nsome.future_key 7\n";
        std::fs::write(&file, newer).unwrap();
        let r = super::update_in(&d, |s| s.vim = true);
        assert!(r.is_err(), "{r:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), newer);
        assert_eq!(
            std::fs::read_to_string(d.join(super::BACKUP)).unwrap(),
            newer
        );
        // Not text at all: the same.
        std::fs::write(&file, b"\xff\xfe garbage").unwrap();
        assert!(super::update_in(&d, |s| s.vim = true).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff\xfe garbage");
        // An empty file has nothing to lose: it is written.
        std::fs::write(&file, "").unwrap();
        super::update_in(&d, |s| s.vim = true).unwrap();
        assert!(Settings::parse(&std::fs::read_to_string(&file).unwrap()).vim);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// JB-05 (c): two writers that do not share the in-process lock (standing in for two
    /// Iridis processes; the file lock is all that serialises them) lose neither change.
    #[test]
    fn two_writers_lose_neither_change() {
        let d = scratch("two");
        for round in 0..40 {
            let on = round % 2 == 0;
            std::thread::scope(|sc| {
                sc.spawn(|| super::update_in(&d, |s| s.vim = on).unwrap());
                sc.spawn(|| super::update_in(&d, |s| s.format_on_save = on).unwrap());
                sc.spawn(|| super::update_in(&d, |s| s.stale_on_save = on).unwrap());
            });
            let s = Settings::parse(&std::fs::read_to_string(d.join(super::FILE)).unwrap());
            assert_eq!(
                (s.vim, s.format_on_save, s.stale_on_save),
                (on, on, on),
                "round {round}"
            );
        }
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != super::FILE && n != super::LOCK)
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Hardening W (findings 3 and 4, ADR 1242): with another holder keeping
    /// `settings.lock` (another Iridis stopped in a debugger), 20 quick zoom steps and an
    /// Open Settings File return at once, and nothing else waits; once the lock is free the
    /// file holds the last step. On main each one parked a background-executor thread on
    /// the lock, and the steps were written in whatever order those threads woke.
    #[test]
    fn changes_wait_for_the_lock_on_one_thread_and_land_in_order() {
        let d = scratch("in-order");
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join(super::LOCK))
            .unwrap();
        lock.lock().unwrap();
        let t0 = std::time::Instant::now();
        for step in 1..=20u8 {
            super::update_later(d.clone(), move |s| {
                s.appearance.code_font_size = Some(f32::from(10 + step));
            });
        }
        let dd = d.clone();
        let opened = super::in_order(move || super::with_lock(&dd, || Ok(7)));
        assert!(
            t0.elapsed() < std::time::Duration::from_millis(500),
            "queueing waited for the lock: {:?}",
            t0.elapsed()
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(opened.try_recv().is_err(), "ran while the lock was held");
        assert!(!d.join(super::FILE).exists());
        drop(lock);
        assert_eq!(opened.recv_blocking().unwrap(), Ok(7));
        let s = Settings::parse(&std::fs::read_to_string(d.join(super::FILE)).unwrap());
        assert_eq!(s.appearance.code_font_size, Some(30.));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Hardening Y (finding 3, ADR 1262): a change that panics, queued between two good
    /// ones for the same folder (one read and one write for all three), loses only itself:
    /// the other two are written, and none of the panicking change's half-done edits. On
    /// main the three ran inside one `catch_unwind`, and the panic dropped the whole write.
    #[test]
    fn a_panicking_change_loses_only_itself() {
        let d = scratch("panic");
        let (tx, rx) = std::sync::mpsc::channel::<super::Job>();
        let job = |f: super::Change| super::Job::Update(d.clone(), f);
        tx.send(job(Box::new(|s| s.appearance.code_font_size = Some(17.))))
            .unwrap();
        tx.send(job(Box::new(|s| {
            s.vim = true;
            panic!("a change that panics (expected by the test)");
        })))
        .unwrap();
        tx.send(job(Box::new(|s| s.format_on_save = true))).unwrap();
        drop(tx);
        // Runs the queue here and returns once it is empty and closed.
        super::write_loop(&rx);
        let s = Settings::parse(&std::fs::read_to_string(d.join(super::FILE)).unwrap());
        assert_eq!(s.appearance.code_font_size, Some(17.));
        assert!(s.format_on_save);
        assert!(!s.vim, "the panicking change's edit was kept");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Quit waits for the changes already queued (a zoom just before Ctrl+Q), but not for ever
    /// when another Iridis holds the lock.
    #[test]
    fn flush_waits_for_queued_changes_but_not_for_ever() {
        let d = scratch("flush");
        super::update_later(d.clone(), |s| s.appearance.code_font_size = Some(21.));
        assert!(super::flush(std::time::Duration::from_secs(20)));
        let s = Settings::parse(&std::fs::read_to_string(d.join(super::FILE)).unwrap());
        assert_eq!(s.appearance.code_font_size, Some(21.));
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(d.join(super::LOCK))
            .unwrap();
        lock.lock().unwrap();
        super::update_later(d.clone(), |s| s.appearance.code_font_size = Some(22.));
        let t0 = std::time::Instant::now();
        assert!(!super::flush(std::time::Duration::from_millis(300)));
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        drop(lock);
        assert!(super::flush(std::time::Duration::from_secs(20)));
        let s = Settings::parse(&std::fs::read_to_string(d.join(super::FILE)).unwrap());
        assert_eq!(s.appearance.code_font_size, Some(22.));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A dotfile manager's symlinked settings file stays a link.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_settings_file_stays_a_link() {
        let d = scratch("link");
        let real = d.join("dotfiles-settings.txt");
        std::fs::write(&real, "iridis-settings 1\n").unwrap();
        std::os::unix::fs::symlink(&real, d.join(super::FILE)).unwrap();
        super::update_in(&d, |s| s.vim = true).unwrap();
        assert!(
            std::fs::symlink_metadata(d.join(super::FILE))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(Settings::parse(&std::fs::read_to_string(&real).unwrap()).vim);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stale_is_off_by_default_and_round_trips() {
        assert!(!Settings::default().stale_on_save);
        assert!(!Settings::parse("").stale_on_save);
        assert!(!Settings::parse("other-header\ntests.stale_on_save on\n").stale_on_save);
        let on = Settings {
            stale_on_save: true,
            ..Settings::default()
        };
        let back = Settings::parse(&on.to_text());
        assert_eq!(back, on);
    }

    #[test]
    fn editor_toggles_round_trip_and_default_writes_nothing() {
        let d = Settings::default();
        assert!(d.toggles.line_numbers && d.toggles.indent_guides && d.toggles.inline_diagnostics);
        assert!(!d.toggles.whitespace && !d.toggles.soft_wrap);
        assert!(!d.to_text().contains("editor.line_numbers"));
        let s = Settings::parse(
            "iridis-settings 1\neditor.line_numbers off\neditor.soft_wrap on\neditor.whitespace maybe\n",
        );
        assert!(!s.toggles.line_numbers && s.toggles.soft_wrap && !s.toggles.whitespace);
        let text = s.to_text();
        assert!(
            text.contains("editor.line_numbers off\n") && text.contains("editor.soft_wrap on\n")
        );
        // An unknown value is kept as an unknown line, not lost.
        assert!(text.contains("editor.whitespace maybe\n"));
        assert_eq!(Settings::parse(&text), s);
    }

    #[test]
    fn credo_on_save_is_on_by_default_and_written_only_when_off() {
        assert!(Settings::default().lint.credo_on_save);
        assert!(!Settings::default().to_text().contains("credo."));
        let s = Settings::parse("iridis-settings 1\ncredo.on_save off\n");
        assert!(!s.lint.credo_on_save);
        assert!(s.to_text().contains("credo.on_save off\n"));
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn debug_on_launch_is_on_by_default_and_written_only_when_off() {
        assert!(Settings::default().debug.enable_on_launch);
        assert!(!Settings::default().to_text().contains("debug."));
        let s = Settings::parse("iridis-settings 1\ndebug.enable_on_launch off\n");
        assert!(!s.debug.enable_on_launch);
        assert!(s.to_text().contains("debug.enable_on_launch off\n"));
        assert_eq!(Settings::parse(&s.to_text()), s);
        let on = Settings::parse("iridis-settings 1\ndebug.enable_on_launch on\n");
        assert!(on.debug.enable_on_launch && !on.to_text().contains("debug."));
    }

    #[test]
    fn format_on_save_is_off_by_default_and_round_trips() {
        assert!(!Settings::default().format_on_save);
        let s = Settings::parse("iridis-settings 1\nformat.on_save on\n");
        assert!(s.format_on_save && !s.stale_on_save);
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn warm_is_off_by_default_and_round_trips() {
        let d = Settings::default();
        assert!(!d.warm.on_open && !d.warm.test_env && d.warm.fetch_deps);
        let w = d.warm.effective(std::path::Path::new("/p"));
        assert!(!w.enabled);
        assert_eq!(w, ide_mix::warm::WarmSettings::default());
        let mut s = Settings::parse(
            "iridis-settings 1\nwarm.on_open on\nwarm.test_env on\nwarm.fetch_deps off\n\
             warm.folder off /home/u/my project\nwarm.folder bogus\n",
        );
        assert!(s.warm.on_open && s.warm.test_env && !s.warm.fetch_deps);
        assert_eq!(
            s.warm.folder(std::path::Path::new("/home/u/my project")),
            Some(false)
        );
        assert!(
            s.to_text().contains("warm.folder bogus\n"),
            "unknown forms are kept"
        );
        let off = s.warm.effective(std::path::Path::new("/home/u/my project"));
        assert!(!off.enabled);
        let on = s.warm.effective(std::path::Path::new("/elsewhere"));
        assert!(on.enabled && on.envs == ["dev", "test"] && !on.fetch_deps);
        s.warm
            .set_folder(std::path::Path::new("/home/u/my project"), Some(true));
        s.warm.set_folder(std::path::Path::new("/x"), Some(false));
        s.warm.set_folder(std::path::Path::new("/x"), None);
        let back = Settings::parse(&s.to_text());
        assert_eq!(back, s);
        assert_eq!(back.warm.folders.len(), 1);
    }

    #[test]
    fn appearance_defaults_to_the_os_and_round_trips() {
        assert_eq!(Settings::default().appearance, super::Appearance::default());
        let s = Settings::parse(
            "iridis-settings 1\nui.theme light\nui.font_family Inter\nui.font_size 14\n\
             editor.font_family JetBrains Mono\neditor.font_size 13.5\nui.theme bogus\n",
        );
        let a = &s.appearance;
        assert_eq!(a.theme, Some(super::ThemePref::Light));
        assert_eq!(a.ui_font_family.as_deref(), Some("Inter"));
        assert_eq!(a.code_font_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!((a.ui_font_size, a.code_font_size), (Some(14.), Some(13.5)));
        assert!(
            s.to_text().contains("ui.theme bogus\n"),
            "a bad value is kept"
        );
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn completion_accept_defaults_to_both_and_round_trips() {
        use super::CompletionAccept as A;
        let d = Settings::default();
        assert_eq!(d.completion_accept, A::Both);
        assert!(d.completion_accept.tab() && d.completion_accept.enter());
        assert!(!d.to_text().contains("completion_accept"));
        for a in [A::Tab, A::Enter, A::Both] {
            let s = Settings {
                completion_accept: a,
                ..Settings::default()
            };
            assert_eq!(Settings::parse(&s.to_text()).completion_accept, a);
        }
        assert!(A::Tab.tab() && !A::Tab.enter());
        assert!(!A::Enter.tab() && A::Enter.enter());
        // A value this build does not know is kept, and means the default.
        let s = Settings::parse("iridis-settings 1\neditor.completion_accept space\n");
        assert_eq!(s.completion_accept, A::Both);
        assert!(s.to_text().contains("editor.completion_accept space"));
    }

    #[test]
    fn vim_is_off_by_default_and_round_trips() {
        assert!(!Settings::default().vim);
        assert!(!Settings::default().to_text().contains("editor.vim"));
        let s = Settings::parse("iridis-settings 1\neditor.vim on\n");
        assert!(s.vim);
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert!(!Settings::parse("iridis-settings 1\neditor.vim off\n").vim);
        // A value this build does not know is kept, and means off.
        let s = Settings::parse("iridis-settings 1\neditor.vim maybe\n");
        assert!(!s.vim && s.to_text().contains("editor.vim maybe"));
    }

    #[test]
    fn whats_new_seen_round_trips() {
        assert_eq!(Settings::default().whats_new_seen, None);
        assert!(!Settings::default().to_text().contains("whats_new"));
        let s = Settings::parse("iridis-settings 1\nui.whats_new_seen alpha-1\n");
        assert_eq!(s.whats_new_seen.as_deref(), Some("alpha-1"));
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn unknown_lines_survive() {
        let s = Settings::parse("iridis-settings 1\nfuture.key 3\ntests.stale_on_save on\n");
        assert!(s.stale_on_save);
        assert!(s.to_text().contains("future.key 3\n"));
    }
}
