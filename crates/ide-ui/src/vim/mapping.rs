//! Vim key mappings (ADR 0678): the defaults (LazyVim's habits, space as leader) and the
//! user's lines in `keymap.txt` (ADR 0454), which V-02 imports into.
//!
//! ```text
//! let mapleader = " "
//! nmap <leader>ff QuickOpen          " an Iridis action by name
//! nnoremap <leader>w :w<CR>          " keys, not remapped
//! imap jk <Esc>                      " keys, remapped
//! nmap <leader>r <Action>(RenameSymbol)
//! nunmap gr
//! ```
//!
//! A right-hand side that is one word naming an Iridis action (`QuickOpen`,
//! `iridis::QuickOpen`, or IdeaVim's `<Action>(QuickOpen)`) runs the action; anything else
//! is keys. `map` covers normal, visual and operator-pending mode, `map!` insert and
//! command-line mode. `<silent>`, `<buffer>`, `<nowait>` and `<unique>` are accepted and
//! ignored; `<expr>` mappings are refused (there is no Vim script).

use super::keys::{self, Key};

/// The modes a mapping applies in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMode {
    Normal,
    Visual,
    OpPending,
    Insert,
    Cmdline,
}

impl MapMode {
    fn ix(self) -> usize {
        self as usize
    }
}

/// What a mapping does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rhs {
    /// Keys, typed as if by the user; `noremap`: not mapped again.
    Keys { keys: Vec<Key>, noremap: bool },
    /// An Iridis action by its name (`QuickOpen`) or full name (`picker::Confirm`).
    Action(String),
}

/// One mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub lhs: Vec<Key>,
    pub rhs: Rhs,
    /// From the user's keymap (a default otherwise).
    pub user: bool,
}

/// The result of looking typed keys up.
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup<'a> {
    /// No mapping starts with these keys.
    None,
    /// Some mapping starts with them; wait for more.
    Prefix,
    /// A mapping matches; `longer`: others start with these keys too (wait for the timeout).
    Exact(&'a Mapping, bool),
}

/// Every mapping, by mode.
#[derive(Clone, Debug, Default)]
pub struct Mappings {
    modes: [Vec<Mapping>; 5],
}

impl Mappings {
    /// Whether `mode` has any mapping (insert mode usually has none: a key costs nothing).
    pub fn any(&self, mode: MapMode) -> bool {
        !self.modes[mode.ix()].is_empty()
    }

    /// Adds (or replaces) a mapping.
    pub fn add(&mut self, mode: MapMode, m: Mapping) {
        let list = &mut self.modes[mode.ix()];
        list.retain(|x| x.lhs != m.lhs);
        if !m.lhs.is_empty() {
            list.push(m);
        }
    }

    /// Removes the mapping of `lhs`.
    pub fn remove(&mut self, mode: MapMode, lhs: &[Key]) {
        self.modes[mode.ix()].retain(|x| x.lhs != lhs);
    }

    /// Looks `typed` up in `mode`.
    pub fn lookup(&self, mode: MapMode, typed: &[Key]) -> Lookup<'_> {
        let mut exact = None;
        let mut longer = false;
        for m in &self.modes[mode.ix()] {
            if m.lhs.len() < typed.len() || m.lhs[..typed.len()] != *typed {
                continue;
            }
            if m.lhs.len() == typed.len() {
                exact = Some(m);
            } else {
                longer = true;
            }
        }
        match exact {
            Some(m) => Lookup::Exact(m, longer),
            None if longer => Lookup::Prefix,
            None => Lookup::None,
        }
    }

    /// The mappings of `mode` (for listing).
    pub fn of(&self, mode: MapMode) -> &[Mapping] {
        &self.modes[mode.ix()]
    }
}

/// A parsed keymap line about Vim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// `let mapleader = "x"`.
    Leader(Key),
    /// A mapping in some modes.
    Map(Vec<MapMode>, Mapping),
    /// `unmap`: remove in some modes.
    Unmap(Vec<MapMode>, Vec<Key>),
    /// `set ic sw=4`: options, as `:set` takes them (V-02 writes these from Neovim).
    Set(String),
}

/// The modes and the "noremap" flag of a map command (`nnoremap` → normal, true).
fn map_command(cmd: &str) -> Option<(Vec<MapMode>, bool, bool)> {
    use MapMode::*;
    let (base, unmap) = match cmd.strip_suffix("unmap") {
        Some(b) => (b, true),
        None => (cmd, false),
    };
    if unmap {
        let modes = match base {
            "" => vec![Normal, Visual, OpPending],
            "n" => vec![Normal],
            "v" | "x" => vec![Visual],
            "o" => vec![OpPending],
            "i" => vec![Insert],
            "c" => vec![Cmdline],
            _ => return None,
        };
        return Some((modes, false, true));
    }
    let (prefix, noremap) = if let Some(p) = cmd.strip_suffix("noremap!") {
        return (p.is_empty()).then(|| (vec![Insert, Cmdline], true, false));
    } else if let Some(p) = cmd.strip_suffix("map!") {
        return (p.is_empty()).then(|| (vec![Insert, Cmdline], false, false));
    } else if let Some(p) = cmd.strip_suffix("noremap") {
        (p, true)
    } else if let Some(p) = cmd.strip_suffix("nore") {
        (p, true)
    } else if let Some(p) = cmd.strip_suffix("map") {
        (p, false)
    } else {
        // Abbreviated forms: nn, vn, xn, ino, cno.
        match cmd {
            "nn" => ("n", true),
            "vn" => ("v", true),
            "xn" => ("x", true),
            "ono" => ("o", true),
            "ino" => ("i", true),
            "cno" => ("c", true),
            "nm" => ("n", false),
            "vm" => ("v", false),
            "xm" => ("x", false),
            "om" => ("o", false),
            "im" => ("i", false),
            "cm" => ("c", false),
            _ => return None,
        }
    };
    let modes = match prefix {
        "" => vec![Normal, Visual, OpPending],
        "n" => vec![Normal],
        "v" | "x" | "s" => vec![Visual],
        "o" => vec![OpPending],
        "i" => vec![Insert],
        "c" => vec![Cmdline],
        _ => return None,
    };
    Some((modes, noremap, false))
}

/// Whether a keymap line is about Vim (a map command, `let mapleader` or `set`), so the
/// GPUI keymap parser leaves it alone.
pub fn is_vim_line(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    first == "let" || first == "set" || map_command(first).is_some()
}

/// Parses one line. `leader` is the leader key at this point of the file; `is_action`
/// says whether a word names an Iridis action. `Ok(None)` for a line that is not about Vim.
pub fn parse_line(
    line: &str,
    leader: Key,
    is_action: &dyn Fn(&str) -> bool,
) -> Result<Option<Line>, String> {
    let line = line.trim();
    let mut words = line.splitn(2, char::is_whitespace);
    let cmd = words.next().unwrap_or("");
    let rest = words.next().unwrap_or("").trim();
    if cmd == "let" {
        let (name, value) = rest
            .split_once('=')
            .ok_or_else(|| "expected `let mapleader = \"…\"`".to_owned())?;
        let name = name.trim().trim_start_matches("g:");
        if name != "mapleader" && name != "maplocalleader" {
            return Err(format!("only mapleader can be set here, not {name}"));
        }
        let v = value.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .ok_or_else(|| "the leader must be quoted".to_owned())?;
        let k = keys::parse(v, leader)?;
        return match k.as_slice() {
            [k] if name == "mapleader" => Ok(Some(Line::Leader(*k))),
            [_] => Ok(None),
            _ => Err("the leader must be one key".to_owned()),
        };
    }
    if cmd == "set" {
        return Ok(Some(Line::Set(rest.to_owned())));
    }
    let Some((modes, noremap, unmap)) = map_command(cmd) else {
        return Ok(None);
    };
    // `<silent>` and friends come first.
    let mut rest = rest;
    loop {
        let lower = rest.to_ascii_lowercase();
        let special = [
            "<silent>",
            "<buffer>",
            "<nowait>",
            "<unique>",
            "<special>",
            "<script>",
        ]
        .into_iter()
        .find(|s| lower.starts_with(s));
        if let Some(s) = special {
            rest = rest[s.len()..].trim_start();
            continue;
        }
        if lower.starts_with("<expr>") {
            return Err("<expr> mappings need Vim script, which Iridis does not run".to_owned());
        }
        break;
    }
    let mut parts = rest.splitn(2, char::is_whitespace);
    let lhs_s = parts.next().unwrap_or("");
    if lhs_s.is_empty() {
        return Err("no keys to map".to_owned());
    }
    let lhs = keys::parse(lhs_s, leader)?;
    if unmap {
        return Ok(Some(Line::Unmap(modes, lhs)));
    }
    let rhs_s = parts.next().unwrap_or("").trim();
    if rhs_s.is_empty() {
        return Err(format!("{lhs_s}: nothing to map to"));
    }
    let rhs = rhs_of(rhs_s, leader, noremap, is_action)?;
    Ok(Some(Line::Map(
        modes,
        Mapping {
            lhs,
            rhs,
            user: true,
        },
    )))
}

/// A right-hand side: an action name or keys.
fn rhs_of(
    s: &str,
    leader: Key,
    noremap: bool,
    is_action: &dyn Fn(&str) -> bool,
) -> Result<Rhs, String> {
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("<action>") {
        let name = s["<action>".len()..]
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')')
            .trim();
        return if is_action(name) {
            Ok(Rhs::Action(name.to_owned()))
        } else {
            Err(format!("{name} is not an Iridis action"))
        };
    }
    if !s.contains(char::is_whitespace) && is_action(s) {
        return Ok(Rhs::Action(s.to_owned()));
    }
    Ok(Rhs::Keys {
        keys: keys::parse(s, leader)?,
        noremap,
    })
}

/// The default mappings: IDE actions on LazyVim's keys (ADR 0678). `leader` is the leader.
pub fn defaults(leader: Key) -> Mappings {
    use MapMode::*;
    let mut m = Mappings::default();
    let normal: &[(&str, &str)] = &[
        ("gd", "GoToDefinition"),
        ("gD", "GoToDefinition"),
        ("gr", "FindReferences"),
        ("K", "ShowHover"),
        ("]d", "NextDiagnostic"),
        ("[d", "PreviousDiagnostic"),
        ("]e", "NextDiagnostic"),
        ("[e", "PreviousDiagnostic"),
        ("]h", "NextChange"),
        ("[h", "PreviousChange"),
        ("]c", "NextChange"),
        ("[c", "PreviousChange"),
        ("]b", "NextTab"),
        ("[b", "PreviousTab"),
        ("gt", "NextTab"),
        ("gT", "PreviousTab"),
        ("zR", "UnfoldAll"),
        ("zM", "FoldAll"),
        ("<leader><Space>", "QuickOpen"),
        ("<leader>ff", "QuickOpen"),
        ("<leader>fn", "NewFile"),
        ("<leader>ft", "ShowTerminal"),
        ("<leader>fe", "ShowFiles"),
        ("<leader>e", "ToggleNavigator"),
        ("<leader>/", "FindInProject"),
        ("<leader>sg", "FindInProject"),
        ("<leader>ss", "GoToSymbol"),
        ("<leader>sS", "GoToSymbol"),
        ("<leader>sd", "ToggleProblems"),
        ("<leader>sC", "CommandPalette"),
        ("<leader>ca", "RefactorThis"),
        ("<leader>cr", "RenameSymbol"),
        ("<leader>cf", "FormatDocument"),
        ("<leader>xx", "ToggleProblems"),
        ("<leader>gg", "ShowChanges"),
        ("<leader>gd", "OpenChanges"),
        ("<leader>bd", "CloseTab"),
        ("<leader>qq", "Quit"),
        ("<leader>tt", "RunTestFile"),
        ("<leader>tr", "RunTestAtCursor"),
        ("<leader>tT", "RunAllTests"),
        ("<leader>tl", "RerunLastTests"),
        ("<leader>tf", "RerunFailedTests"),
        ("<leader>ts", "ShowTests"),
        ("<leader>to", "ShowTestResults"),
        ("<leader>tS", "StopTestRun"),
        ("<leader>db", "ToggleBreakpoint"),
        ("<leader>dc", "DebugContinue"),
        ("<leader>di", "DebugStepInto"),
        ("<leader>dO", "DebugStepOver"),
        ("<leader>do", "DebugStepOut"),
        ("<leader>dt", "DebugStop"),
        ("<leader>dr", "DebugApp"),
        ("<leader>mx", "ToggleMacroViewer"),
        // `?` stays search backward; the keys sheet is on the leader (ADR 0685).
        ("<leader>?", "KeysForThisView"),
        ("<leader>sk", "KeysForThisView"),
    ];
    let visual: &[(&str, &str)] = &[
        ("<leader>cf", "FormatSelection"),
        ("<leader>ca", "RefactorThis"),
    ];
    for (modes, list) in [(Normal, normal), (Visual, visual)] {
        for (lhs, action) in list {
            if let Ok(lhs) = keys::parse(lhs, leader) {
                m.add(
                    modes,
                    Mapping {
                        lhs,
                        rhs: Rhs::Action((*action).to_owned()),
                        user: false,
                    },
                );
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACE: Key = Key::ch(' ');

    fn is_action(s: &str) -> bool {
        matches!(s, "QuickOpen" | "RenameSymbol" | "iridis::Save")
    }

    #[test]
    fn parses_vim_map_lines() {
        let l = parse_line("nmap <leader>ff QuickOpen", SPACE, &is_action).unwrap();
        let Some(Line::Map(modes, m)) = l else {
            panic!("{l:?}")
        };
        assert_eq!(modes, vec![MapMode::Normal]);
        assert_eq!(m.lhs, vec![SPACE, Key::ch('f'), Key::ch('f')]);
        assert_eq!(m.rhs, Rhs::Action("QuickOpen".into()));
        let l = parse_line("imap jk <Esc>", SPACE, &is_action).unwrap();
        let Some(Line::Map(modes, m)) = l else {
            panic!()
        };
        assert_eq!(modes, vec![MapMode::Insert]);
        assert_eq!(
            m.rhs,
            Rhs::Keys {
                keys: vec![Key::ESC],
                noremap: false
            }
        );
        let l = parse_line("nnoremap <C-h> <C-w>h", SPACE, &is_action).unwrap();
        let Some(Line::Map(_, m)) = l else { panic!() };
        assert!(matches!(m.rhs, Rhs::Keys { noremap: true, .. }));
        let l = parse_line("nnoremap <silent> <leader>w :w<CR>", SPACE, &is_action).unwrap();
        let Some(Line::Map(_, m)) = l else { panic!() };
        assert_eq!(
            keys::to_notation(match &m.rhs {
                Rhs::Keys { keys, .. } => keys,
                _ => panic!(),
            }),
            ":w<CR>"
        );
        let l = parse_line("nmap <leader>r <Action>(RenameSymbol)", SPACE, &is_action).unwrap();
        assert!(matches!(
            l,
            Some(Line::Map(
                _,
                Mapping {
                    rhs: Rhs::Action(_),
                    ..
                }
            ))
        ));
        assert!(parse_line("nmap <leader>r <Action>(Nope)", SPACE, &is_action).is_err());
        assert!(parse_line("nmap <expr> x y", SPACE, &is_action).is_err());
        let l = parse_line("map! jj <Esc>", SPACE, &is_action).unwrap();
        assert!(matches!(l, Some(Line::Map(m, _)) if m == vec![MapMode::Insert, MapMode::Cmdline]));
        let l = parse_line("let mapleader = \",\"", SPACE, &is_action).unwrap();
        assert_eq!(l, Some(Line::Leader(Key::ch(','))));
        let l = parse_line("nunmap gr", SPACE, &is_action).unwrap();
        assert!(matches!(l, Some(Line::Unmap(_, _))));
        assert_eq!(
            parse_line("secondary-e QuickOpen", SPACE, &is_action).unwrap(),
            None
        );
        assert!(is_vim_line("nnoremap x y") && is_vim_line("let mapleader = ' '"));
        assert!(!is_vim_line("secondary-p none"));
    }

    #[test]
    fn lookup_prefix_and_exact() {
        let mut m = Mappings::default();
        let k = |s: &str| keys::parse(s, SPACE).unwrap();
        m.add(
            MapMode::Insert,
            Mapping {
                lhs: k("jk"),
                rhs: Rhs::Keys {
                    keys: vec![Key::ESC],
                    noremap: false,
                },
                user: true,
            },
        );
        assert_eq!(m.lookup(MapMode::Insert, &k("j")), Lookup::Prefix);
        assert!(matches!(
            m.lookup(MapMode::Insert, &k("jk")),
            Lookup::Exact(_, false)
        ));
        assert_eq!(m.lookup(MapMode::Insert, &k("jj")), Lookup::None);
        assert_eq!(m.lookup(MapMode::Normal, &k("j")), Lookup::None);
        let d = defaults(SPACE);
        assert!(matches!(
            d.lookup(MapMode::Normal, &k("gd")),
            Lookup::Exact(_, false)
        ));
        assert_eq!(d.lookup(MapMode::Normal, &k("<leader>")), Lookup::Prefix);
    }
}
