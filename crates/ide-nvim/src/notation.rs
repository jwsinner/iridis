//! Key notation: Neovim's (`" ff"`, `<C-H>`, `<C-W><NL>`) to the one Iridis's keymap reads
//! (`<leader>ff`, `<C-h>`, `<C-w><C-j>`), ADR 0678's format.

/// One key in notation: a `<…>` name or one character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tok {
    /// The text as written (`<C-H>`, `f`, ` `).
    pub text: String,
    /// A `<…>` name.
    pub named: bool,
}

impl Tok {
    /// The name inside `<…>`, lower case (`c-h`, `cmd`, `plug`).
    pub fn name(&self) -> Option<String> {
        self.named
            .then(|| self.text[1..self.text.len() - 1].to_ascii_lowercase())
    }
}

/// Whether `<name>` can be a key name: letters, digits, `-` and one trailing character
/// after a modifier (`<C-/>`, `<C-\>`, `<M-]>`).
fn is_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 24 {
        return false;
    }
    let b = name.as_bytes();
    // Modifier prefixes, then a name or one character.
    let mut i = 0;
    while i + 2 <= b.len() && b[i + 1] == b'-' && b[i].is_ascii_alphabetic() && i + 2 < b.len() {
        i += 2;
    }
    let rest = &name[i..];
    if i > 0 && rest.chars().count() == 1 {
        return true;
    }
    rest.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

/// Splits notation into keys.
pub fn tokens(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some(end) = rest[1..].find('>')
        {
            // `<C->>` is Ctrl and `>`.
            let mut end = end + 1;
            if rest[1..end].ends_with('-') && rest[end + 1..].starts_with('>') {
                end += 1;
            }
            let name = &rest[1..end];
            if is_name(name) {
                out.push(Tok {
                    text: rest[..=end].to_owned(),
                    named: true,
                });
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push(Tok {
            text: c.to_string(),
            named: false,
        });
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Names Iridis's Vim mode does not know as keys: mouse, keypad and internal names. A
/// mapping on them cannot come over.
fn unsupported(name: &str) -> bool {
    let base = name.rsplit('-').next().unwrap_or(name);
    base.contains("mouse")
        || base.contains("scrollwheel")
        || base.contains("drag")
        || base.contains("release")
        || (base.starts_with('k') && base.len() > 1 && base != "kill")
        || matches!(
            base,
            "plug" | "snr" | "sid" | "cmd" | "nop" | "ignore" | "char" | "help" | "undo" | "xf1"
        )
}

/// One key in Iridis's notation: `<C-H>` → `<C-h>` (Ctrl with a letter ignores case in
/// Vim), `<NL>` → `<C-j>`, a space → `<Space>`.
pub fn normalize_tok(t: &Tok) -> String {
    if !t.named {
        return match t.text.as_str() {
            " " => "<Space>".to_owned(),
            "<" => "<lt>".to_owned(),
            s => s.to_owned(),
        };
    }
    let inner = &t.text[1..t.text.len() - 1];
    match inner.to_ascii_lowercase().as_str() {
        "nl" => return "<C-j>".to_owned(),
        "space" => return "<Space>".to_owned(),
        "esc" => return "<Esc>".to_owned(),
        "cr" | "return" | "enter" => return "<CR>".to_owned(),
        "tab" => return "<Tab>".to_owned(),
        "bs" => return "<BS>".to_owned(),
        "lt" => return "<lt>".to_owned(),
        "leader" => return "<leader>".to_owned(),
        _ => {}
    }
    // Modifiers upper case, a single letter after Ctrl alone in lower case.
    let mut mods = String::new();
    let mut rest = inner;
    while rest.len() > 2 && rest.as_bytes()[1] == b'-' {
        // Alt is Meta in Neovim (`<A-j>` is `<M-j>`).
        let m = match rest.as_bytes()[0].to_ascii_uppercase() {
            b'A' => 'M',
            c => c as char,
        };
        mods.push(m);
        mods.push('-');
        rest = &rest[2..];
    }
    if mods.is_empty() {
        return t.text.clone();
    }
    let key = if rest.chars().count() == 1 {
        let c = rest.chars().next().unwrap_or(' ');
        if mods == "C-" && c.is_ascii_alphabetic() {
            c.to_ascii_lowercase().to_string()
        } else {
            c.to_string()
        }
    } else {
        // `<C-Space>`, `<S-Tab>`, `<M-CR>`.
        let lower = rest.to_ascii_lowercase();
        match lower.as_str() {
            "cr" | "return" | "enter" => "CR".to_owned(),
            "space" => "Space".to_owned(),
            "tab" => "Tab".to_owned(),
            "esc" => "Esc".to_owned(),
            "bs" => "BS".to_owned(),
            _ => rest.to_owned(),
        }
    };
    format!("<{mods}{key}>")
}

/// Keys in Iridis's notation.
pub fn normalize(s: &str) -> String {
    tokens(s).iter().map(normalize_tok).collect()
}

/// The leader as one key in Iridis's notation (`None`: Vim's default, backslash).
pub fn leader_key(leader: Option<&str>) -> String {
    match leader {
        None | Some("") => "\\".to_owned(),
        Some(l) => tokens(l).first().map(normalize_tok).unwrap_or_default(),
    }
}

/// A mapping's keys for keymap.txt: the leader written as `<leader>` when the keys start
/// with it. `Err` names a key Iridis cannot map (mouse, keypad, `<Plug>`).
pub fn lhs(lhs: &str, leader: &str) -> Result<String, String> {
    let leader = normalize(leader);
    let toks = tokens(lhs);
    if toks.is_empty() {
        return Err("no keys".to_owned());
    }
    for t in &toks {
        if let Some(n) = t.name()
            && unsupported(&n)
        {
            return Err(format!("{} is not a key Iridis can map", t.text));
        }
    }
    let mut out = String::new();
    for (i, t) in toks.iter().enumerate() {
        let k = normalize_tok(t);
        if i == 0 && k == leader && toks.len() > 1 {
            out.push_str("<leader>");
        } else {
            out.push_str(&k);
        }
    }
    Ok(out)
}

/// Whether keys (Iridis notation) name a single Ctrl chord (`<C-h>`), for the report's
/// "takes Ctrl+H from the IDE" note.
pub fn ctrl_chord(keys: &str) -> Option<char> {
    let t = tokens(keys);
    match t.as_slice() {
        [t] => {
            let n = t.name()?;
            let c = n.strip_prefix("c-")?;
            let mut it = c.chars();
            let ch = it.next()?;
            it.next().is_none().then_some(ch)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_names() {
        let t = tokens("<C-W><NL>x<lt>< ");
        let texts: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["<C-W>", "<NL>", "x", "<lt>", "<", " "]);
        assert_eq!(normalize("<C-W><NL>"), "<C-w><C-j>");
        assert_eq!(normalize("<C-H>"), "<C-h>");
        assert_eq!(normalize("<A-j>"), "<M-j>");
        assert_eq!(normalize("<C-S-h>"), "<C-S-h>");
        assert_eq!(normalize("<M-j>"), "<M-j>");
        assert_eq!(normalize("<c-space>"), "<C-Space>");
        assert_eq!(normalize("<C-/>"), "<C-/>");
        assert_eq!(normalize("<C->>"), "<C->>");
        assert_eq!(normalize("a <b"), "a<Space><lt>b");
        assert_eq!(normalize("<Cmd>w<CR>"), "<Cmd>w<CR>");
    }

    #[test]
    fn leader_and_unsupported_keys() {
        assert_eq!(lhs(" ff", " ").unwrap(), "<leader>ff");
        assert_eq!(lhs("<Space>ff", " ").unwrap(), "<leader>ff");
        assert_eq!(lhs(",w", ",").unwrap(), "<leader>w");
        assert_eq!(lhs(" ", " ").unwrap(), "<Space>");
        assert_eq!(lhs("\\t", ",").unwrap(), "\\t");
        assert_eq!(lhs("<C-H>", " ").unwrap(), "<C-h>");
        assert!(lhs("<LeftMouse>", " ").is_err());
        assert!(lhs("<Plug>(foo)", " ").is_err());
        assert!(lhs("", " ").is_err());
        assert_eq!(leader_key(Some(" ")), "<Space>");
        assert_eq!(leader_key(None), "\\");
        assert_eq!(ctrl_chord("<C-h>"), Some('h'));
        assert_eq!(ctrl_chord("<leader>h"), None);
    }
}
