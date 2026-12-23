//! From a [`Dump`] to a [`Report`]: one row per mapping, option and the leader, each
//! imported as keys, mapped to an Iridis action, or skipped with the reason (ADRs 0742,
//! 0743).

use std::collections::BTreeMap;

use crate::model::{Callback, Dump, KeySpec, RawMap};
use crate::notation;
use crate::table::{Facts, To, squash};

/// Vim mode's modes (V-01): the ones a keymap.txt line can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// `n`.
    Normal,
    /// `x` (Neovim's `v` is visual and select).
    Visual,
    /// `o`.
    OpPending,
    /// `i`.
    Insert,
    /// `c`.
    Cmdline,
}

impl Mode {
    /// The letter of its map command (`n` → `nmap`).
    pub fn letter(self) -> char {
        match self {
            Mode::Normal => 'n',
            Mode::Visual => 'x',
            Mode::OpPending => 'o',
            Mode::Insert => 'i',
            Mode::Cmdline => 'c',
        }
    }
}

/// What Iridis knows, for translation: ide-ui implements it from the live app (actions,
/// Vim mode's Ex commands and defaults, the IDE's keys and the user's keymap.txt).
pub trait Target {
    /// Whether `name` is an Iridis action (`QuickOpen`).
    fn is_action(&self, name: &str) -> bool;
    /// Whether Vim mode runs this Ex command line (`w`, `noh`, `bnext`).
    fn ex(&self, cmd: &str) -> bool;
    /// Whether keys in Iridis's notation parse; `Err` says why not.
    fn keys_ok(&self, keys: &str) -> Result<(), String>;
    /// Vim mode's default for `lhs` (Iridis notation, `<leader>` as written) in `mode`.
    fn default_mapping(&self, mode: Mode, lhs: &str) -> Option<String>;
    /// The IDE command that `lhs` runs today and a Vim mapping would take from it, as the
    /// action and its name (`<C-p>` in normal mode → `QuickOpen`, "Go to File"); `None`
    /// when Vim mode owns the key already.
    fn ide_key(&self, mode: Mode, lhs: &str) -> Option<(String, String)>;
    /// The line of the user's own keymap.txt (outside the import block) that maps `lhs`
    /// in `mode`.
    fn user_line(&self, mode: Mode, lhs: &str) -> Option<usize>;
}

/// What a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Runs an Iridis action (`visual`: another one in visual mode).
    Action {
        /// The action's name (`QuickOpen`).
        action: String,
        /// The one for visual mode, when another.
        visual: Option<String>,
        /// The action is the nearest Iridis has, not the same thing.
        approx: Option<String>,
    },
    /// Keys, as Neovim has them (or an Ex command Vim mode has).
    Keys {
        /// In Iridis's notation.
        keys: String,
        /// Not remapped.
        noremap: bool,
    },
    /// An option set as in Iridis already: nothing to write.
    Same(String),
    /// Not imported, and why.
    Skipped(String),
}

impl Outcome {
    /// Whether the row writes something.
    pub fn imports(&self) -> bool {
        matches!(self, Outcome::Action { .. } | Outcome::Keys { .. })
    }
}

/// A row's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// `mapleader`.
    Leader,
    /// A `set` option.
    Option,
    /// A mapping.
    Mapping,
}

/// One row of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Leader, option or mapping.
    pub kind: Kind,
    /// The modes (mappings), in V-01's order.
    pub modes: Vec<Mode>,
    /// Keys in Iridis's notation (`<leader>ff`), the option's name, or `mapleader`.
    pub lhs: String,
    /// The mapping's description, or the option's value as Neovim has it.
    pub desc: Option<String>,
    /// Where it comes from: `LazyVim`, `snacks.nvim`, `init.lua:186`, `Neovim options`.
    pub from: String,
    /// What it becomes.
    pub outcome: Outcome,
    /// Conflicts with Iridis's defaults and the IDE's keys, the user's own lines, and what
    /// an approximate action does instead.
    pub notes: Vec<String>,
    /// The keymap.txt lines it writes.
    pub lines: Vec<String>,
    /// Ticked: written on save. Skipped rows are never ticked.
    pub on: bool,
}

/// Mappings left out of the report altogether (they are not the user's: Neovim's own
/// defaults, plugin plumbing, which-key group labels).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hidden {
    /// Neovim's built-in defaults (unchanged by the config) and its bundled plugins.
    pub defaults: usize,
    /// `<Plug>` and `<SNR>` mappings.
    pub internal: usize,
    /// which-key group labels (`+git`).
    pub groups: usize,
    /// Select and terminal mode only, which Iridis's Vim mode does not have.
    pub other_modes: usize,
    /// Options at Neovim's own default, which the config did not choose.
    pub options: usize,
}

/// The import report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// `Neovim 0.13.0 · lazy.nvim · 32 plugins`, or the file the static reader read.
    pub source: String,
    /// Leader, options, then mappings.
    pub rows: Vec<Row>,
    /// What was left out, counted.
    pub hidden: Hidden,
    /// What happened around the run: downloads blocked, files put back, errors Neovim
    /// printed, what the static reader could not read.
    pub notes: Vec<String>,
}

impl Report {
    /// Counts: mapped to an action, imported as keys, skipped (mappings only).
    pub fn counts(&self) -> (usize, usize, usize) {
        let m = self.rows.iter().filter(|r| r.kind == Kind::Mapping);
        let (mut a, mut k, mut s) = (0, 0, 0);
        for r in m {
            match r.outcome {
                Outcome::Action { .. } => a += 1,
                Outcome::Keys { .. } => k += 1,
                Outcome::Same(_) | Outcome::Skipped(_) => s += 1,
            }
        }
        (a, k, s)
    }
}

/// One mapping before grouping by mode.
struct Entry {
    mode: String,
    lhs: String,
    rhs: Option<String>,
    desc: Option<String>,
    noremap: bool,
    expr: bool,
    callback: Option<Callback>,
    /// Origin label.
    from: String,
}

/// Neovim's mode letters as V-01 modes. Select, terminal and langmap modes have none.
fn modes_of(letter: &str) -> Vec<Mode> {
    use Mode::*;
    match letter {
        "n" => vec![Normal],
        "x" | "v" => vec![Visual],
        "o" => vec![OpPending],
        "i" => vec![Insert],
        "c" => vec![Cmdline],
        " " | "" => vec![Normal, Visual, OpPending],
        "!" => vec![Insert, Cmdline],
        _ => Vec::new(),
    }
}

/// The plugin or file a path belongs to: `$DATA/lazy/snacks.nvim/…` → `snacks.nvim`,
/// `$CONFIG/lua/config/keymaps.lua` → `lua/config/keymaps.lua`.
pub fn origin(path: &str, line: Option<i64>) -> String {
    let p = path.trim_start_matches('@').replace('\\', "/");
    for marker in ["/lazy/", "/pack/"] {
        if let Some(i) = p.find(marker) {
            let rest = &p[i + marker.len()..];
            // pack/<group>/{start,opt}/<name>/
            let rest = if marker == "/pack/" {
                rest.splitn(3, '/').nth(2).unwrap_or(rest)
            } else {
                rest
            };
            if let Some(name) = rest.split('/').next()
                && !name.is_empty()
            {
                return name.to_owned();
            }
        }
    }
    if p.starts_with("$VIMRUNTIME") {
        return "Neovim".to_owned();
    }
    let file = p.strip_prefix("$CONFIG/").unwrap_or(&p);
    match line {
        Some(l) if l > 0 => format!("{file}:{l}"),
        _ => file.to_owned(),
    }
}

/// `@…/lua/vim/lsp/buf.lua` with `function M.rename(` → `vim.lsp.buf.rename`; telescope's
/// and LazyVim's generated pickers with their string upvalue → `telescope.builtin.files`.
fn qualified(cb: &Callback) -> Vec<String> {
    let mut out = Vec::new();
    let Some(src) = cb.source.as_deref() else {
        return out;
    };
    let src = src.replace('\\', "/");
    let module = src
        .rsplit_once("/lua/")
        .map(|(_, m)| m.trim_end_matches(".lua").trim_end_matches("/init"))
        .map(|m| m.replace('/', "."));
    let first_up = cb.upvalues.first().map(String::as_str);
    if let Some(m) = &module {
        if m == "telescope.builtin"
            && let Some(u) = first_up
        {
            out.push(format!("telescope.builtin.{u}"));
            out.push(format!("builtin.{u}"));
        }
        if m == "lazyvim.util.pick"
            && let Some(u) = first_up
        {
            out.push(format!("lazyvim.pick.{u}"));
        }
        let first = cb
            .body
            .as_deref()
            .and_then(|b| b.lines().next())
            .unwrap_or("");
        // `function M.rename(`, `function M:toggle(`, `M.rename = function(`.
        let name = first
            .trim()
            .strip_prefix("function ")
            .and_then(|f| f.split('(').next())
            .and_then(|f| f.rsplit(['.', ':']).next())
            .or_else(|| {
                first
                    .trim()
                    .split_once('=')
                    .filter(|(_, r)| r.trim_start().starts_with("function"))
                    .and_then(|(l, _)| l.trim().rsplit('.').next())
            })
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_'));
        out.push(m.clone());
        if let Some(n) = name {
            out.push(format!("{m}.{n}"));
            if let Some(top) = m.split('.').next() {
                out.push(format!("{top}.{n}"));
            }
        }
    }
    out
}

/// The single Ex command a right-hand side runs: `<Cmd>Telescope find_files<CR>`,
/// `:Git<CR>`, `:<C-U>Gitsigns select_hunk<CR>`, `<Cmd>w<CR><Esc>`.
fn single_command(rhs: &str) -> Option<String> {
    let lower = rhs.to_ascii_lowercase();
    let body = if lower.starts_with("<cmd>") {
        &rhs[5..]
    } else {
        let r = rhs.strip_prefix(':')?;
        r.strip_prefix("<C-U>")
            .or_else(|| r.strip_prefix("<c-u>"))
            .or_else(|| r.strip_prefix("<C-u>"))
            .unwrap_or(r)
    };
    let lb = body.to_ascii_lowercase();
    let end = lb.find("<cr>")?;
    let tail = &lb[end + 4..];
    if !(tail.is_empty() || tail == "<esc>") {
        return None;
    }
    let cmd = body[..end].trim().trim_start_matches(':').trim();
    (!cmd.is_empty()).then(|| cmd.to_owned())
}

/// The Ex commands inside keys: each `<Cmd>…<CR>` and `:…<CR>`.
fn commands_in(rhs: &str) -> Vec<String> {
    let mut out = Vec::new();
    let toks = notation::tokens(rhs);
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let starts = t.name().as_deref() == Some("cmd") || (!t.named && t.text == ":");
        if starts {
            let mut cmd = String::new();
            let mut j = i + 1;
            while j < toks.len() && toks[j].name().as_deref() != Some("cr") {
                if toks[j].name().as_deref() != Some("c-u") {
                    cmd.push_str(&toks[j].text);
                }
                j += 1;
            }
            out.push(cmd.trim().trim_start_matches(':').trim().to_owned());
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

fn first_word(cmd: &str) -> &str {
    cmd.split(|c: char| c.is_whitespace() || c == '!' || c == '|')
        .next()
        .unwrap_or("")
}

/// Vim script and Lua inside an Ex command: never run by Iridis.
fn scripted(cmd: &str) -> Option<&'static str> {
    let w = first_word(cmd).to_ascii_lowercase();
    match w.as_str() {
        "lua" | "luado" | "luafile" => Some("Lua"),
        "call" | "execute" | "exe" | "exec" | "normal" | "norm" | "if" | "let" | "silent"
        | "sil" | "lockmarks" | "keepjumps" | "eval" => Some("Vim script"),
        _ => None,
    }
}

fn clean_desc(d: &str) -> String {
    d.chars()
        .filter(|c| *c != '[' && *c != ']')
        .collect::<String>()
        .to_lowercase()
}

/// The facts of one mapping, for the table.
fn facts(e: &Entry) -> Facts {
    let mut code = String::new();
    let mut cmd = None;
    if let Some(rhs) = &e.rhs {
        if let Some(c) = single_command(rhs) {
            code.push_str(&squash(&c));
            code.push(' ');
            cmd = Some(
                c.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase(),
            );
        } else {
            code.push_str(&squash(rhs));
        }
    }
    if let Some(cb) = &e.callback {
        for q in qualified(cb) {
            code.push(' ');
            code.push_str(&squash(&q));
        }
        if let Some(b) = &cb.body {
            code.push(' ');
            code.push_str(&squash(b));
        }
    }
    Facts {
        cmd,
        code,
        desc: e.desc.as_deref().map(clean_desc).unwrap_or_default(),
    }
}

/// Whether a callback is lazy.nvim's lazy-loading stub (the real one is in the key spec).
fn is_lazy_stub(cb: &Callback) -> bool {
    cb.source
        .as_deref()
        .is_some_and(|s| s.replace('\\', "/").ends_with("lazy/core/handler/keys.lua"))
}

/// A key spec's keys in Neovim's notation, the leader in place (to match `nvim_get_keymap`).
fn spec_lhs(k: &KeySpec, leader_raw: &str) -> String {
    let mut s = k.lhs.clone();
    for w in ["<leader>", "<Leader>", "<LEADER>"] {
        s = s.replace(w, leader_raw);
    }
    s
}

/// Translates a dump. `static_read`: it came from the static reader (no Neovim).
pub fn translate(dump: &Dump, target: &dyn Target) -> Report {
    let leader_raw = dump.leader.clone().unwrap_or_else(|| "\\".to_owned());
    let leader = notation::leader_key(Some(&leader_raw));
    let mut report = Report {
        source: source_label(dump),
        ..Report::default()
    };
    report.rows.push(leader_row(dump, &leader_raw));
    let (options, at_default) = option_rows(dump);
    report.rows.extend(options);
    report.hidden.options = at_default;

    // Key specs by (mode letter, keys normalized), for lazy-loading stubs.
    let mut specs: BTreeMap<(Mode, String), &KeySpec> = BTreeMap::new();
    for k in &dump.keys {
        let lhs = notation::normalize(&spec_lhs(k, &leader_raw));
        for m in modes_of(k.mode.as_deref().unwrap_or("n")) {
            specs.insert((m, lhs.clone()), k);
        }
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut seen: std::collections::HashSet<(Mode, String)> = Default::default();
    let mut all_lhs: Vec<String> = Vec::new();
    for m in &dump.maps {
        all_lhs.push(notation::normalize(&m.lhs));
    }
    for m in &dump.maps {
        if let Some(e) = entry(m, &specs, &all_lhs, &mut report.hidden) {
            for mode in modes_of(&e.mode) {
                seen.insert((mode, notation::normalize(&e.lhs)));
            }
            entries.push(e);
        }
    }
    // LazyVim's LSP keys apply when a server attaches: add the ones nothing else maps.
    for k in &dump.lsp_keys {
        let lhs = spec_lhs(k, &leader_raw);
        let norm = notation::normalize(&lhs);
        let mode = k.mode.clone().unwrap_or_else(|| "n".to_owned());
        if modes_of(&mode)
            .iter()
            .any(|m| seen.contains(&(*m, norm.clone())))
        {
            continue;
        }
        for m in modes_of(&mode) {
            seen.insert((m, norm.clone()));
        }
        entries.push(Entry {
            mode,
            lhs,
            rhs: k.rhs.clone(),
            desc: k.desc.clone(),
            noremap: true,
            expr: false,
            callback: k.callback.clone(),
            from: format!(
                "{} (LSP)",
                k.callback
                    .as_ref()
                    .and_then(|c| c.source.as_deref())
                    .map(|s| origin(s, None))
                    .unwrap_or_else(|| "LazyVim".to_owned())
            ),
        });
    }

    // Group the same mapping across modes.
    let mut groups: BTreeMap<(String, String), (Vec<Mode>, Entry)> = BTreeMap::new();
    for e in entries {
        let modes = modes_of(&e.mode);
        if modes.is_empty() {
            report.hidden.other_modes += 1;
            continue;
        }
        let sig = format!(
            "{:?}|{:?}|{:?}|{}|{}|{:?}",
            e.rhs,
            e.desc,
            e.callback.as_ref().map(|c| (&c.source, c.line)),
            e.noremap,
            e.expr,
            e.from
        );
        let key = (notation::normalize(&e.lhs), sig);
        match groups.get_mut(&key) {
            Some((ms, _)) => {
                for m in modes {
                    if !ms.contains(&m) {
                        ms.push(m);
                    }
                }
            }
            None => {
                groups.insert(key, (modes, e));
            }
        }
    }
    let mut rows: Vec<Row> = Vec::new();
    for (_, (mut modes, e)) in groups {
        modes.sort();
        rows.push(classify(&e, modes, &leader, &all_lhs, target));
    }
    resolve_remaps(&mut rows, &leader);
    for r in &mut rows {
        annotate(r, target);
        render(r);
    }
    rows.sort_by(|a, b| (sort_key(&a.lhs), &a.modes).cmp(&(sort_key(&b.lhs), &b.modes)));
    report.rows.extend(rows);
    for r in &mut report.rows {
        if r.kind != Kind::Mapping {
            render(r);
        }
    }
    report
        .notes
        .extend(dump.notes.iter().map(|n| format!("Neovim: {n}")));
    if let Some(e) = &dump.error {
        report.notes.push(format!("The dump failed: {e}"));
    }
    report
}

/// Leader mappings first, then the rest, each alphabetically.
fn sort_key(lhs: &str) -> (bool, String) {
    (!lhs.starts_with("<leader>"), lhs.to_owned())
}

fn source_label(d: &Dump) -> String {
    let mut parts = vec![format!("Neovim {}", d.nvim)];
    if let Some(m) = &d.manager {
        parts.push(m.clone());
    }
    if !d.plugins.is_empty() {
        parts.push(format!("{} plugins", d.plugins.len()));
    }
    parts.join(" · ")
}

/// One mapping of the dump, or `None` when it is hidden (and counted).
fn entry(
    m: &RawMap,
    specs: &BTreeMap<(Mode, String), &KeySpec>,
    all_lhs: &[String],
    hidden: &mut Hidden,
) -> Option<Entry> {
    let lhs_low = m.lhs.to_ascii_lowercase();
    if lhs_low.contains("<plug>") || lhs_low.contains("<snr>") {
        hidden.internal += 1;
        return None;
    }
    let script_runtime = m
        .script
        .as_deref()
        .is_some_and(|s| s.starts_with("$VIMRUNTIME"));
    let rhs_low = m.rhs.as_deref().unwrap_or("").to_ascii_lowercase();
    let bundled = rhs_low.contains("<plug>(matchit")
        || rhs_low.contains("<plug>netrw")
        || rhs_low.contains("netrw#");
    if m.default || script_runtime || bundled {
        hidden.defaults += 1;
        return None;
    }
    if m.rhs.is_none() && m.callback.is_none() {
        // A which-key group label (`+git`, or keys that only start other mappings).
        let norm = notation::normalize(&m.lhs);
        let prefix = all_lhs
            .iter()
            .any(|l| l.len() > norm.len() && l.starts_with(&norm));
        if m.desc.as_deref().is_some_and(|d| d.starts_with('+')) || (m.desc.is_some() && prefix) {
            hidden.groups += 1;
            return None;
        }
    }
    let mut callback = m.callback.clone();
    let mut rhs = m.rhs.clone();
    let mut from = match (&m.callback, &m.script) {
        (Some(cb), _) => cb
            .source
            .as_deref()
            .map(|s| origin(s, cb.line))
            .unwrap_or_else(|| "Lua".to_owned()),
        (None, Some(s)) => origin(s, m.lnum.map(i64::from)),
        (None, None) => match m.scope.as_str() {
            "git" => "gitsigns (when a file opens)".to_owned(),
            "lsp" => "LSP (when a server attaches)".to_owned(),
            _ => "your config".to_owned(),
        },
    };
    let mut expr = m.expr;
    if let Some(cb) = &m.callback
        && is_lazy_stub(cb)
    {
        // lazy.nvim's stub is an <expr> map so it can replay the keys; the real one is not.
        expr = false;
        let norm = notation::normalize(&m.lhs);
        if let Some(spec) = modes_of(&m.mode)
            .into_iter()
            .find_map(|md| specs.get(&(md, norm.clone())))
        {
            rhs = spec.rhs.clone();
            callback = spec.callback.clone();
            from = spec
                .plugin
                .clone()
                .unwrap_or_else(|| "lazy.nvim".to_owned());
            if let Some(cb) = &spec.callback
                && let Some(s) = &cb.source
            {
                let o = origin(s, cb.line);
                if o != from {
                    from = format!("{from} ({o})");
                }
            }
        }
    }
    Some(Entry {
        mode: m.mode.clone(),
        lhs: m.lhs.clone(),
        rhs,
        desc: m.desc.clone(),
        noremap: m.noremap,
        expr,
        callback,
        from,
    })
}

fn skipped(e: &Entry, lhs: String, modes: Vec<Mode>, why: impl Into<String>) -> Row {
    Row {
        kind: Kind::Mapping,
        modes,
        lhs,
        desc: e.desc.clone(),
        from: e.from.clone(),
        outcome: Outcome::Skipped(why.into()),
        notes: Vec::new(),
        lines: Vec::new(),
        on: false,
    }
}

/// One mapping's row.
fn classify(
    e: &Entry,
    modes: Vec<Mode>,
    leader: &str,
    all_lhs: &[String],
    target: &dyn Target,
) -> Row {
    let lhs = match notation::lhs(&e.lhs, leader) {
        Ok(l) => l,
        Err(why) => return skipped(e, notation::normalize(&e.lhs), modes, why),
    };
    if let Err(why) = target.keys_ok(&lhs) {
        return skipped(e, lhs, modes, why);
    }
    if lhs == "<Esc>" {
        return skipped(
            e,
            lhs,
            modes,
            "Esc stays Iridis's: it leaves insert mode and closes popups (Vim mode's :noh clears the search highlight)",
        );
    }
    let f = facts(e);
    let rule = f.rule();
    let rhs = e.rhs.as_deref().unwrap_or("");
    if e.expr && rule.is_none_or(|r| !matches!(r.to, To::Missing(_))) {
        let why = if rhs.contains("gj") || rhs.contains("gk") {
            "moves by screen line when lines wrap; Iridis does not wrap lines, so j and k already do this"
                .to_owned()
        } else if rhs.contains("searchforward") {
            "keeps n and N in one direction with Vim script; Iridis's n and N work as in Vim"
                .to_owned()
        } else {
            "an <expr> mapping computes its keys in Vim script or Lua, which Iridis does not run"
                .to_owned()
        };
        return skipped(e, lhs, modes, why);
    }
    if let Some(rule) = rule {
        match rule.to {
            To::Missing(why) => return skipped(e, lhs, modes, why),
            To::Keys(k) => {
                let normal: Vec<Mode> = modes.into_iter().filter(|m| *m == Mode::Normal).collect();
                if normal.is_empty() {
                    return skipped(
                        e,
                        lhs,
                        Vec::new(),
                        "only in a mode this command does not run in",
                    );
                }
                return Row {
                    kind: Kind::Mapping,
                    modes: normal,
                    lhs,
                    desc: e.desc.clone(),
                    from: e.from.clone(),
                    outcome: Outcome::Keys {
                        keys: k.to_owned(),
                        noremap: true,
                    },
                    notes: Vec::new(),
                    lines: Vec::new(),
                    on: true,
                };
            }
            To::Action {
                action,
                visual,
                approx,
            } => {
                if !target.is_action(action) || visual.is_some_and(|v| !target.is_action(v)) {
                    return skipped(
                        e,
                        lhs,
                        modes,
                        format!("would run {action}, which this build of Iridis does not have"),
                    );
                }
                let kept: Vec<Mode> = modes
                    .iter()
                    .copied()
                    .filter(|m| matches!(m, Mode::Normal | Mode::Visual | Mode::Insert))
                    .collect();
                if kept.is_empty() {
                    return skipped(
                        e,
                        lhs,
                        modes,
                        "an action cannot run in operator-pending or command-line mode",
                    );
                }
                let mut notes = Vec::new();
                if let Some(why) = approx {
                    notes.push(format!("≈ {why}"));
                }
                return Row {
                    kind: Kind::Mapping,
                    modes: kept,
                    lhs,
                    desc: e.desc.clone(),
                    from: e.from.clone(),
                    outcome: Outcome::Action {
                        action: action.to_owned(),
                        visual: visual.map(str::to_owned),
                        approx: approx.map(str::to_owned),
                    },
                    notes,
                    lines: Vec::new(),
                    on: true,
                };
            }
        }
    }
    if e.callback.is_some() && e.rhs.is_none() {
        return skipped(
            e,
            lhs,
            modes,
            format!(
                "runs Lua code from {} that Iridis has no equivalent for",
                e.from
            ),
        );
    }
    if e.rhs.is_none() {
        // `<Nop>`: turns the keys off. When a plugin did it to free them for its own longer
        // mappings (mini.surround's `s`), those did not come over: leave the key alone.
        let longer = all_lhs
            .iter()
            .any(|l| l.len() > e.lhs.len() && l.starts_with(&notation::normalize(&e.lhs)));
        if longer {
            return skipped(
                e,
                lhs,
                modes,
                "turns the key off for a plugin's longer mappings, which did not come over",
            );
        }
        return Row {
            kind: Kind::Mapping,
            modes,
            lhs,
            desc: e.desc.clone(),
            from: e.from.clone(),
            outcome: Outcome::Keys {
                keys: "<Nop>".to_owned(),
                noremap: true,
            },
            notes: Vec::new(),
            lines: Vec::new(),
            on: true,
        };
    }
    let low = rhs.to_ascii_lowercase();
    if low.contains("<plug>") {
        let name = rhs
            .split("<Plug>")
            .nth(1)
            .map(|s| s.split('<').next().unwrap_or(s))
            .unwrap_or("");
        return skipped(e, lhs, modes, format!("calls a plugin's <Plug>{name}"));
    }
    if low.contains("<c-g>u") {
        return skipped(
            e,
            lhs,
            modes,
            "adds an undo break point; Iridis's undo already groups typing",
        );
    }
    if low.starts_with("v:lua.") || low.contains("<sid>") || low.contains("<snr>") {
        return skipped(
            e,
            lhs,
            modes,
            "calls a script function, which Iridis does not run",
        );
    }
    let cmds = commands_in(rhs);
    let mut modes = modes;
    let mut notes = Vec::new();
    for c in &cmds {
        if let Some(lang) = scripted(c) {
            return skipped(
                e,
                lhs,
                modes,
                format!("runs {lang} (:{c}), which Iridis does not run"),
            );
        }
        if !target.ex(c) {
            return skipped(
                e,
                lhs,
                modes,
                format!("runs :{}, which Iridis does not have", first_word(c)),
            );
        }
    }
    let mut keys = notation::normalize(rhs);
    if keys.contains("<Cmd>") || keys.contains("<cmd>") {
        // `<Cmd>x<CR>` runs without leaving the mode; `:x<CR>` is the same in normal mode
        // only.
        let before = modes.len();
        let all = modes.clone();
        modes.retain(|m| *m == Mode::Normal);
        if modes.is_empty() {
            return skipped(
                e,
                lhs,
                all,
                "uses <Cmd> outside normal mode, which Iridis does not support",
            );
        }
        if modes.len() < before {
            notes.push("normal mode only (<Cmd> in other modes is not supported)".to_owned());
        }
        keys = keys.replace("<Cmd>", ":").replace("<cmd>", ":");
    }
    keys = window_keys(&keys);
    // A window command is an editor-group action (B-08; ADR 0782), in normal mode.
    if let Some((action, approx)) = crate::table::window_action(&keys)
        && target.is_action(action)
        && modes.iter().all(|m| *m == Mode::Normal)
    {
        if let Some(why) = approx {
            notes.push(format!("≈ {why}"));
        }
        return Row {
            kind: Kind::Mapping,
            modes,
            lhs,
            desc: e.desc.clone(),
            from: e.from.clone(),
            outcome: Outcome::Action {
                action: action.to_owned(),
                visual: None,
                approx: approx.map(str::to_owned),
            },
            notes,
            lines: Vec::new(),
            on: true,
        };
    }
    if let Err(why) = target.keys_ok(&keys) {
        return skipped(e, lhs, modes, why);
    }
    Row {
        kind: Kind::Mapping,
        modes,
        lhs,
        desc: e.desc.clone(),
        from: e.from.clone(),
        outcome: Outcome::Keys {
            keys,
            noremap: e.noremap,
        },
        notes,
        lines: Vec::new(),
        on: true,
    }
}

/// `<C-w><C-h>` as `<C-w>h`: Vim takes both, and Iridis's window commands are letters.
fn window_keys(keys: &str) -> String {
    let toks = notation::tokens(keys);
    let mut out = String::new();
    let mut i = 0;
    while i < toks.len() {
        let t = notation::normalize_tok(&toks[i]);
        out.push_str(&t);
        if t == "<C-w>"
            && let Some(next) = toks.get(i + 1)
        {
            let n = notation::normalize_tok(next);
            if let Some(c) = n.strip_prefix("<C-").and_then(|r| r.strip_suffix('>'))
                && c.len() == 1
                && c.chars().all(|c| c.is_ascii_lowercase())
            {
                out.push_str(c);
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// A recursive mapping to another mapping's keys runs what that one runs
/// (`<leader>e` → `<leader>fE` → Toggle Navigator).
fn resolve_remaps(rows: &mut [Row], leader: &str) {
    let targets: Vec<(Mode, String, Outcome, String)> = rows
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Action { .. }))
        .flat_map(|r| {
            r.modes
                .iter()
                .map(|m| (*m, r.lhs.clone(), r.outcome.clone(), r.lhs.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    for r in rows.iter_mut() {
        let Outcome::Keys {
            keys,
            noremap: false,
        } = &r.outcome
        else {
            continue;
        };
        let as_lhs = notation::lhs(keys, leader).unwrap_or_else(|_| keys.clone());
        if let Some((_, _, o, via)) = targets
            .iter()
            .find(|(m, l, _, _)| r.modes.contains(m) && *l == as_lhs)
        {
            r.outcome = o.clone();
            r.notes.push(format!("through {via}"));
            r.modes
                .retain(|m| matches!(m, Mode::Normal | Mode::Visual | Mode::Insert));
        }
    }
}

/// Conflicts: Iridis's defaults, the IDE's keys, the user's own keymap lines.
fn annotate(r: &mut Row, target: &dyn Target) {
    if !r.outcome.imports() {
        return;
    }
    let mut notes = Vec::new();
    for &m in &r.modes {
        let mine = match &r.outcome {
            Outcome::Action { action, visual, .. } => Some(match (m, visual) {
                (Mode::Visual, Some(v)) => v.clone(),
                _ => action.clone(),
            }),
            _ => None,
        };
        if let Some(d) = target.default_mapping(m, &r.lhs) {
            let n = if mine.as_deref() == Some(d.as_str()) {
                "same as Iridis's default".to_owned()
            } else {
                format!("replaces Iridis's default {d}")
            };
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
        if let Some((action, k)) = target.ide_key(m, &r.lhs)
            && mine.as_deref() != Some(action.as_str())
        {
            let n = format!("takes these keys from the IDE's {k}");
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
        if let Some(line) = target.user_line(m, &r.lhs) {
            let n = format!("your own keymap.txt line {line} maps these keys too, and wins");
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
    }
    r.notes.extend(notes);
}

/// The leader as a `let` line V-01 reads: one key, quoted.
fn leader_line(raw: &str) -> Option<String> {
    let mut it = raw.chars();
    let c = it.next()?;
    if it.next().is_some() {
        return None;
    }
    Some(match c {
        '\'' => "let mapleader = \"'\"".to_owned(),
        c if c.is_control() => return None,
        c => format!("let mapleader = '{c}'"),
    })
}

fn leader_row(d: &Dump, raw: &str) -> Row {
    let shown = match raw {
        " " => "Space".to_owned(),
        r => r.to_owned(),
    };
    let (outcome, notes) = match leader_line(raw) {
        Some(_) if raw == " " => (
            Outcome::Keys {
                keys: "<Space>".to_owned(),
                noremap: true,
            },
            vec!["same as Iridis's default".to_owned()],
        ),
        Some(_) => (
            Outcome::Keys {
                keys: notation::leader_key(Some(raw)),
                noremap: true,
            },
            vec![
                "Iridis's default is Space; its <leader> mappings move to this key too".to_owned(),
            ],
        ),
        None => (
            Outcome::Skipped(format!("the leader {raw:?} is not one key")),
            Vec::new(),
        ),
    };
    let mut notes = notes;
    if let Some(ll) = &d.localleader
        && ll != raw
    {
        notes.push(format!(
            "Iridis has no local leader: mappings that use it ({}) are written with that key",
            match ll.as_str() {
                " " => "Space",
                l => l,
            }
        ));
    }
    Row {
        kind: Kind::Leader,
        modes: Vec::new(),
        lhs: "mapleader".to_owned(),
        desc: Some(shown),
        from: if d.leader.is_some() {
            "g:mapleader".to_owned()
        } else {
            "Vim's default (not set)".to_owned()
        },
        on: outcome.imports(),
        outcome,
        notes,
        lines: Vec::new(),
    }
}

/// The options Iridis reads (V-01's `:set` options, ADR 0744), and the ones it does not
/// have, said so.
/// Neovim's defaults for the options the import reads (unchanged since 0.5; `:h vim-differences`).
const NVIM_DEFAULTS: &[(&str, &str)] = &[
    ("ignorecase", "false"),
    ("smartcase", "false"),
    ("hlsearch", "true"),
    ("incsearch", "true"),
    ("wrapscan", "true"),
    ("shiftwidth", "8"),
    ("tabstop", "8"),
    ("expandtab", "false"),
    ("clipboard", "\"\""),
    ("timeoutlen", "1000"),
    ("number", "false"),
    ("relativenumber", "false"),
    ("wrap", "true"),
    ("cursorline", "false"),
    ("scrolloff", "0"),
];

/// The option rows, and how many options were left at Neovim's default. A running
/// Neovim reports every option, so one at Neovim's default is not the config's choice and
/// is left out; the static reader only sees options the config sets.
fn option_rows(d: &Dump) -> (Vec<Row>, usize) {
    let mut chosen = d.clone();
    if !d.nvim.is_empty() {
        chosen.options.retain(|k, v| {
            !NVIM_DEFAULTS
                .iter()
                .any(|(n, def)| n == k && serde_json::to_string(v).is_ok_and(|s| s == *def))
        });
    }
    let at_default = d.options.len() - chosen.options.len();
    let d = &chosen;
    let mut rows = Vec::new();
    let row = |name: &str, value: String, outcome: Outcome| Row {
        kind: Kind::Option,
        modes: Vec::new(),
        lhs: name.to_owned(),
        desc: Some(value),
        from: "options".to_owned(),
        on: outcome.imports(),
        outcome,
        notes: Vec::new(),
        lines: Vec::new(),
    };
    let set = |line: String| Outcome::Keys {
        keys: line,
        noremap: true,
    };
    // Boolean options V-01 has, with Iridis's defaults (ADR 0673).
    for (name, default) in [
        ("ignorecase", true),
        ("smartcase", true),
        ("hlsearch", true),
        ("incsearch", true),
        ("wrapscan", true),
    ] {
        if let Some(v) = d.bool_option(name) {
            let o = if v == default {
                Outcome::Same("same as Iridis's default".to_owned())
            } else {
                set(format!("set {}{name}", if v { "" } else { "no" }))
            };
            rows.push(row(name, v.to_string(), o));
        }
    }
    if let Some(sw) = d.int_option("shiftwidth") {
        let ts = d.int_option("tabstop").unwrap_or(8);
        // `shiftwidth=0` means "use tabstop".
        let eff = if sw == 0 { ts } else { sw };
        let o = if eff == 2 {
            Outcome::Same("same as Iridis's default (Elixir's 2)".to_owned())
        } else if (1..=16).contains(&eff) {
            set(format!("set shiftwidth={eff}"))
        } else {
            Outcome::Skipped("out of range".to_owned())
        };
        let mut r = row("shiftwidth", sw.to_string(), o);
        if eff != 2 && r.outcome.imports() {
            r.notes
                .push("for >> and <<; mix format still indents Elixir by 2".to_owned());
        }
        rows.push(r);
    }
    if let Some(cb) = d.str_option("clipboard") {
        let plus = cb.split(',').any(|x| x == "unnamedplus" || x == "unnamed");
        let o = if plus {
            Outcome::Same("same as Iridis's default (yanks go to the system clipboard)".to_owned())
        } else {
            set("set clipboard=".to_owned())
        };
        let mut r = row("clipboard", format!("{cb:?}"), o);
        if !plus {
            r.notes.push(
                "yanks stay in Vim's registers; \"+y copies to the system clipboard".to_owned(),
            );
        }
        rows.push(r);
    }
    if let Some(t) = d.int_option("timeoutlen") {
        let o = if t == 300 {
            Outcome::Same("same as Iridis's default".to_owned())
        } else {
            set(format!("set timeoutlen={}", t.clamp(0, 10_000)))
        };
        rows.push(row("timeoutlen", t.to_string(), o));
    }
    // Options Iridis has no setting for: shown, never written.
    let flag = |name: &str, on_same: bool, why: &str, rows: &mut Vec<Row>| {
        if let Some(v) = d.bool_option(name) {
            let o = if v == on_same {
                Outcome::Same(why.to_owned())
            } else {
                Outcome::Skipped(why.to_owned())
            };
            rows.push(row(name, v.to_string(), o));
        }
    };
    flag(
        "number",
        true,
        "Iridis always shows line numbers",
        &mut rows,
    );
    flag(
        "relativenumber",
        false,
        "Iridis has no relative line numbers yet",
        &mut rows,
    );
    flag(
        "wrap",
        false,
        "Iridis does not wrap lines (ADR 0150)",
        &mut rows,
    );
    flag(
        "expandtab",
        true,
        "Iridis indents with spaces; Elixir files follow mix format",
        &mut rows,
    );
    flag(
        "cursorline",
        true,
        "Iridis highlights the current line",
        &mut rows,
    );
    if let Some(ts) = d.int_option("tabstop") {
        let o = if ts == 2 {
            Outcome::Same("same as Elixir's 2".to_owned())
        } else {
            Outcome::Skipped(
                "Iridis shows tabs as 2 columns; Elixir files follow mix format".to_owned(),
            )
        };
        rows.push(row("tabstop", ts.to_string(), o));
    }
    if let Some(so) = d.int_option("scrolloff")
        && so > 0
    {
        rows.push(row(
            "scrolloff",
            so.to_string(),
            Outcome::Skipped("Iridis has no scroll margin setting yet".to_owned()),
        ));
    }
    (rows, at_default)
}

/// A row's keymap lines (none when it imports nothing).
fn render(r: &mut Row) {
    r.lines.clear();
    match (&r.kind, &r.outcome) {
        (Kind::Leader, Outcome::Keys { .. }) => {
            if let Some(raw) = match r.desc.as_deref() {
                Some("Space") => Some(" ".to_owned()),
                Some(s) => Some(s.to_owned()),
                None => None,
            } && let Some(l) = leader_line(&raw)
            {
                r.lines.push(l);
            }
        }
        (Kind::Option, Outcome::Keys { keys, .. }) => r.lines.push(keys.clone()),
        (Kind::Mapping, Outcome::Action { action, visual, .. }) => {
            for &m in &r.modes {
                let a = match (m, visual) {
                    (Mode::Visual, Some(v)) => v,
                    _ => action,
                };
                r.lines.push(format!("{}map {} {a}", m.letter(), r.lhs));
            }
        }
        (Kind::Mapping, Outcome::Keys { keys, noremap }) => {
            let nore = if *noremap { "noremap" } else { "map" };
            let all3 = [Mode::Normal, Mode::Visual, Mode::OpPending];
            if r.modes == all3 {
                r.lines.push(format!("{nore} {} {keys}", r.lhs));
            } else {
                for &m in &r.modes {
                    r.lines
                        .push(format!("{}{nore} {} {keys}", m.letter(), r.lhs));
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_origins() {
        assert_eq!(
            single_command("<Cmd>Telescope find_files<CR>").as_deref(),
            Some("Telescope find_files")
        );
        assert_eq!(single_command(":Git<CR>").as_deref(), Some("Git"));
        assert_eq!(single_command("<cmd>w<cr><esc>").as_deref(), Some("w"));
        assert_eq!(
            single_command(":<C-U>Gitsigns select_hunk<CR>").as_deref(),
            Some("Gitsigns select_hunk")
        );
        assert_eq!(single_command(":w<CR>x"), None);
        assert_eq!(commands_in(":m .+1<CR>=="), vec!["m .+1"]);
        assert_eq!(
            commands_in("o<Esc>Vcx<Esc><Cmd>normal gcc<CR>fxa<BS>"),
            vec!["normal gcc"]
        );
        assert_eq!(
            origin("@$DATA/lazy/snacks.nvim/lua/snacks/x.lua", Some(3)),
            "snacks.nvim"
        );
        assert_eq!(
            origin("@$DATA/site/pack/core/opt/telescope.nvim/lua/t.lua", None),
            "telescope.nvim"
        );
        assert_eq!(origin("@$CONFIG/init.lua", Some(186)), "init.lua:186");
        assert_eq!(origin("@$VIMRUNTIME/lua/vim/lsp/buf.lua", None), "Neovim");
        assert_eq!(window_keys("<C-W><C-H>"), "<C-w>h");
        assert_eq!(window_keys("<C-W>c"), "<C-w>c");
    }

    #[test]
    fn qualified_names() {
        let cb = Callback {
            source: Some("@$VIMRUNTIME/lua/vim/lsp/buf.lua".into()),
            body: Some("function M.rename(new_name, opts)".into()),
            ..Callback::default()
        };
        assert!(qualified(&cb).contains(&"vim.lsp.buf.rename".to_owned()));
        let cb = Callback {
            source: Some("@$DATA/lazy/telescope.nvim/lua/telescope/builtin/init.lua".into()),
            body: Some("    mod[k] = function(opts)".into()),
            upvalues: vec!["find_files".into()],
            ..Callback::default()
        };
        assert!(qualified(&cb).contains(&"builtin.find_files".to_owned()));
        assert_eq!(leader_line(" ").as_deref(), Some("let mapleader = ' '"));
        assert_eq!(leader_line("\\").as_deref(), Some("let mapleader = '\\'"));
        assert_eq!(leader_line("ab"), None);
    }
}
