//! A stand-in for the app's [`Target`], so ide-nvim's goldens need no GPUI. It reads the
//! action list and Vim mode's default mappings from ide-ui's sources and repeats Vim mode's
//! Ex command names; ide-ui's own test runs the same fixtures through the real target and
//! must produce the same goldens, so a drift here fails there.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ide_nvim::translate::{Mode, Target};

pub struct Replica {
    actions: BTreeSet<String>,
    normal: BTreeMap<String, String>,
    visual: BTreeMap<String, String>,
}

fn source(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ide-ui/src")
        .join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// `("lhs", "Action"),` pairs between `start` and `end` in `text`.
fn pairs(text: &str, start: &str, end: &str) -> BTreeMap<String, String> {
    let from = text.find(start).expect(start);
    let rest = &text[from..];
    let rest = &rest[..rest.find(end).expect(end)];
    rest.lines()
        .filter_map(|l| {
            let l = l.trim().strip_prefix("(\"")?;
            let (lhs, r) = l.split_once("\", \"")?;
            let action = r.strip_suffix("\"),")?;
            Some((lhs.to_owned(), action.to_owned()))
        })
        .collect()
}

impl Replica {
    pub fn new() -> Self {
        let actions_rs = source("actions.rs");
        let start = actions_rs
            .find("actions!(\n    iridis,")
            .expect("actions! block");
        let block = &actions_rs[start..];
        let block = &block[..block.find("]\n);").expect("end of actions!")];
        let actions = block
            .lines()
            .skip(2)
            .map(|l| l.split("//").next().unwrap_or("").trim())
            .flat_map(|l| l.split(','))
            .map(str::trim)
            .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(str::to_owned)
            .collect();
        let mapping = source("vim/mapping.rs");
        Replica {
            actions,
            normal: pairs(&mapping, "let normal: &[(&str, &str)]", "];"),
            visual: pairs(&mapping, "let visual: &[(&str, &str)]", "];"),
        }
    }
}

/// Vim mode's Ex command names (`vim/ex.rs::parse`): full name and shortest abbreviation.
const EX: &[(&str, usize)] = &[
    ("substitute", 1),
    ("write", 1),
    ("wall", 2),
    ("wq", 2),
    ("xit", 1),
    ("exit", 3),
    ("wqall", 3),
    ("xall", 2),
    ("quit", 1),
    ("close", 3),
    ("qall", 2),
    ("quitall", 5),
    ("edit", 1),
    ("nohlsearch", 3),
    ("split", 2),
    ("new", 3),
    ("vsplit", 2),
    ("vnew", 3),
    ("delete", 1),
    ("yank", 1),
    ("move", 1),
    ("copy", 2),
    ("t", 1),
    ("join", 1),
    ("set", 2),
    ("registers", 3),
    ("display", 2),
    ("marks", 4),
    ("bnext", 2),
    ("tabnext", 4),
    ("bprevious", 2),
    ("bNext", 2),
    ("tabprevious", 4),
    ("bdelete", 2),
    ("bwipeout", 2),
    ("tabclose", 4),
    ("help", 1),
];

/// The IDE's Ctrl keys outside macOS that Vim mode leaves to the IDE (ADR 0681), and what
/// they run.
const CTRL: &[(&str, &str, &str)] = &[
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

/// Insert mode leaves these to the IDE as well (Vim takes o r w u t d n p h [ there).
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

impl Target for Replica {
    fn is_action(&self, name: &str) -> bool {
        self.actions.contains(name)
    }

    fn ex(&self, cmd: &str) -> bool {
        let cmd = cmd.trim_start_matches([' ', ':']);
        let cmd = cmd.trim_start_matches(|c: char| c.is_ascii_digit() || "%,.$".contains(c));
        let end = cmd
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(cmd.len());
        let name = &cmd[..end];
        if name.is_empty() {
            return cmd.is_empty() || cmd.starts_with(['&', '>', '<']);
        }
        EX.iter()
            .any(|(full, min)| name.len() >= *min && full.starts_with(name))
    }

    fn keys_ok(&self, _keys: &str) -> Result<(), String> {
        Ok(())
    }

    fn default_mapping(&self, mode: Mode, lhs: &str) -> Option<String> {
        match mode {
            Mode::Normal => self.normal.get(lhs).cloned(),
            Mode::Visual => self.visual.get(lhs).cloned(),
            _ => None,
        }
    }

    fn ide_key(&self, mode: Mode, lhs: &str) -> Option<(String, String)> {
        let table = match mode {
            Mode::Normal | Mode::Visual => CTRL,
            Mode::Insert => CTRL_INSERT,
            _ => return None,
        };
        table
            .iter()
            .find(|(k, _, _)| *k == lhs)
            .map(|(_, a, n)| ((*a).to_owned(), (*n).to_owned()))
    }

    fn user_line(&self, _mode: Mode, _lhs: &str) -> Option<usize> {
        None
    }
}
