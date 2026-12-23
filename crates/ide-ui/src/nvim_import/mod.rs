//! Import from Neovim (V-02; ADRs 0740-0752): the app's side of `ide-nvim`. [`AppTarget`]
//! tells the translator what this build of Iridis has (its actions, Vim mode's Ex commands,
//! key notation and defaults, the IDE's own keys, the user's keymap.txt), and
//! `workspace_glue` runs the flow: consent, the run or the static read, the report with a
//! checkbox per row, and the save into keymap.txt.

use std::sync::atomic::{AtomicU8, Ordering};

use ide_nvim::translate::{Mode, Target};

use crate::vim::Key;
use crate::vim::mapping::{self, Line, MapMode, Rhs};

#[cfg(test)]
mod tests;
mod view;

pub use view::{ImportView, WIDTH};

/// Whether Neovim or a Neovim config is on this machine: 0 not looked yet, 1 yes, 2 no.
static FOUND: AtomicU8 = AtomicU8::new(0);

/// Looks for Neovim and its config off the UI thread, once per process, for the first-run
/// sheet's "Import from Neovim…" link.
pub fn detect(cx: &mut gpui_kit::App) {
    if FOUND.load(Ordering::Relaxed) != 0 {
        return;
    }
    cx.background_executor()
        .spawn(async {
            let (nvim, config) = ide_nvim::locate::from_env();
            let found = nvim.is_some()
                || config
                    .as_deref()
                    .and_then(ide_nvim::locate::init_file)
                    .is_some();
            FOUND.store(if found { 1 } else { 2 }, Ordering::Relaxed);
        })
        .detach();
}

/// Neovim or its config was found ([`detect`] has finished and found one).
pub fn found() -> bool {
    FOUND.load(Ordering::Relaxed) == 1
}

/// The IDE's Ctrl keys outside macOS that Vim mode leaves to the IDE in normal and visual
/// mode (ADR 0681): `(Vim notation, action, its name)`. A Neovim mapping on one of them
/// takes it from the IDE while Vim mode is on.
const CTRL_NORMAL: &[(&str, &str, &str)] = &[
    ("<C-s>", "Save", "Save"),
    ("<C-p>", "QuickOpen", "Go to File"),
    ("<C-t>", "GoToSymbol", "Go to Symbol"),
    ("<C-q>", "Quit", "Quit"),
    ("<C-`>", "ShowTerminal", "Show Terminal"),
    ("<C-/>", "ToggleComment", "Toggle Comment"),
    ("<C-.>", "RefactorThis", "Refactor This"),
    ("<C-=>", "ZoomIn", "Zoom In"),
    ("<C-+>", "ZoomIn", "Zoom In"),
    ("<C-->", "ZoomOut", "Zoom Out"),
    ("<C-0>", "ZoomReset", "Reset Zoom"),
    ("<C-,>", "OpenSettingsFile", "Open Settings File"),
];

/// The same in insert mode, where Vim mode takes Ctrl o r w u t d n p h [ (ADR 0681).
const CTRL_INSERT: &[(&str, &str, &str)] = &[
    ("<C-b>", "ToggleNavigator", "Toggle Navigator"),
    ("<C-s>", "Save", "Save"),
    ("<C-q>", "Quit", "Quit"),
    ("<C-`>", "ShowTerminal", "Show Terminal"),
    ("<C-/>", "ToggleComment", "Toggle Comment"),
    ("<C-Space>", "ShowCompletions", "Show Completions"),
    ("<C-.>", "RefactorThis", "Refactor This"),
    ("<C-,>", "OpenSettingsFile", "Open Settings File"),
];

/// What this build of Iridis has, for the translator.
pub struct AppTarget {
    /// Iridis action names (`QuickOpen`), without the `iridis::` namespace.
    actions: Vec<String>,
    /// Vim mode's default mappings (leader Space, as the translator writes `<leader>`).
    defaults: mapping::Mappings,
    /// The user's own Vim lines outside the import block: `(line number, modes, keys)`.
    user: Vec<(usize, Vec<MapMode>, Vec<Key>)>,
    /// On macOS the IDE's shortcuts are on Cmd, so no Ctrl key is the IDE's.
    mac: bool,
}

impl AppTarget {
    /// `actions`: the app's action names; `keymap`: keymap.txt as it is now (`None`: no
    /// file).
    pub fn new(actions: &[&str], keymap: Option<&str>, mac: bool) -> Self {
        let actions: Vec<String> = actions
            .iter()
            .filter_map(|n| n.strip_prefix("iridis::"))
            .map(str::to_owned)
            .collect();
        let mut user = Vec::new();
        if let Some(text) = keymap {
            let is_action = |n: &str| actions.iter().any(|a| a == n);
            let mut inside = false;
            let mut leader = Key::ch(' ');
            for (i, line) in text.lines().enumerate() {
                let t = line.trim();
                if t.starts_with(ide_nvim::report::BEGIN) {
                    inside = true;
                } else if t.starts_with(ide_nvim::report::END) {
                    inside = false;
                } else if !inside && mapping::is_vim_line(t) {
                    match mapping::parse_line(t, leader, &is_action) {
                        Ok(Some(Line::Leader(k))) => leader = k,
                        Ok(Some(Line::Map(modes, m))) => user.push((i + 1, modes, m.lhs)),
                        _ => {}
                    }
                }
            }
        }
        AppTarget {
            actions,
            defaults: mapping::defaults(Key::ch(' ')),
            user,
            mac,
        }
    }

    fn keys(lhs: &str) -> Option<Vec<Key>> {
        crate::vim::keys::parse(lhs, Key::ch(' ')).ok()
    }
}

fn map_mode(m: Mode) -> MapMode {
    match m {
        Mode::Normal => MapMode::Normal,
        Mode::Visual => MapMode::Visual,
        Mode::OpPending => MapMode::OpPending,
        Mode::Insert => MapMode::Insert,
        Mode::Cmdline => MapMode::Cmdline,
    }
}

impl Target for AppTarget {
    fn is_action(&self, name: &str) -> bool {
        self.actions.iter().any(|a| a == name)
    }

    fn ex(&self, cmd: &str) -> bool {
        crate::vim::ex_ok(cmd)
    }

    fn keys_ok(&self, keys: &str) -> Result<(), String> {
        crate::vim::keys::parse(keys, Key::ch(' ')).map(|_| ())
    }

    fn default_mapping(&self, mode: Mode, lhs: &str) -> Option<String> {
        let keys = Self::keys(lhs)?;
        self.defaults
            .of(map_mode(mode))
            .iter()
            .find(|m| m.lhs == keys)
            .and_then(|m| match &m.rhs {
                Rhs::Action(a) => Some(a.clone()),
                Rhs::Keys { .. } => None,
            })
    }

    fn ide_key(&self, mode: Mode, lhs: &str) -> Option<(String, String)> {
        if self.mac {
            return None;
        }
        let table = match mode {
            Mode::Normal | Mode::Visual => CTRL_NORMAL,
            Mode::Insert => CTRL_INSERT,
            Mode::OpPending | Mode::Cmdline => return None,
        };
        table
            .iter()
            .find(|(k, _, _)| *k == lhs)
            .map(|(_, a, n)| ((*a).to_owned(), (*n).to_owned()))
    }

    fn user_line(&self, mode: Mode, lhs: &str) -> Option<usize> {
        let keys = Self::keys(lhs)?;
        let mode = map_mode(mode);
        self.user
            .iter()
            .find(|(_, modes, k)| modes.contains(&mode) && *k == keys)
            .map(|(n, _, _)| *n)
    }
}
