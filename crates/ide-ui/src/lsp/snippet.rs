//! LSP snippets (`deposit(${1:account}, ${2:amount})`) as plain text plus where to put the
//! selection (ADR 0244): the editor component inserts completion text verbatim, so the
//! completion provider expands the snippet first, and the editor selects the first
//! placeholder after the insertion. Later tab stops are not navigable (no snippet session).
//!
//! A multi-line completion is indented like the line it goes into ([`reindent`], ADR 0590):
//! the server writes `do\n  $0\nend` from column 0, so without it `end` lands at column 0
//! instead of under the line that holds the `do`.

/// An expanded snippet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expanded {
    /// The text to insert.
    pub text: String,
    /// Byte range in `text` to select after inserting: the first tab stop's placeholder
    /// (`$1` before `$2`…, `$0` last), or `None` to leave the cursor at the end.
    pub select: Option<std::ops::Range<usize>>,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    out: String,
    /// (tab stop number, range in `out`).
    stops: Vec<(u32, std::ops::Range<usize>)>,
}

impl Parser<'_> {
    fn number(&mut self) -> Option<u32> {
        let start = self.i;
        while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }

    fn name(&mut self) -> bool {
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || self.s[self.i] == b'_')
        {
            self.i += 1;
        }
        self.i > start
    }

    /// Text until `stop` (a `}` closing a placeholder) or the end.
    fn text(&mut self, in_placeholder: bool) {
        while self.i < self.s.len() {
            let c = self.s[self.i];
            match c {
                b'\\'
                    if self.i + 1 < self.s.len()
                        && matches!(self.s[self.i + 1], b'$' | b'}' | b'\\' | b',' | b'|') =>
                {
                    self.out.push(self.s[self.i + 1] as char);
                    self.i += 2;
                }
                b'}' if in_placeholder => return,
                b'$' => self.dollar(),
                _ => {
                    // Copy one UTF-8 character.
                    let len = utf8_len(c);
                    let end = (self.i + len).min(self.s.len());
                    self.out
                        .push_str(std::str::from_utf8(&self.s[self.i..end]).unwrap_or(""));
                    self.i = end;
                }
            }
        }
    }

    fn dollar(&mut self) {
        self.i += 1; // '$'
        if self.i >= self.s.len() {
            self.out.push('$');
            return;
        }
        if self.s[self.i].is_ascii_digit() {
            let at = self.out.len();
            let n = self.number().unwrap_or(0);
            self.stops.push((n, at..at));
            return;
        }
        if self.s[self.i] != b'{' {
            if !self.name() {
                self.out.push('$');
            }
            return; // a variable: no value known
        }
        self.i += 1; // '{'
        let at = self.out.len();
        if self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
            let n = self.number().unwrap_or(0);
            match self.s.get(self.i) {
                Some(b':') => {
                    self.i += 1;
                    self.text(true);
                }
                Some(b'|') => {
                    // Choice: insert the first option.
                    self.i += 1;
                    let start = self.i;
                    while self.i < self.s.len() && !matches!(self.s[self.i], b',' | b'|') {
                        self.i += 1;
                    }
                    self.out
                        .push_str(std::str::from_utf8(&self.s[start..self.i]).unwrap_or(""));
                    while self.i < self.s.len() && self.s[self.i] != b'}' {
                        self.i += 1;
                    }
                }
                _ => {}
            }
            self.stops.push((n, at..self.out.len()));
        } else {
            self.name();
            if self.s.get(self.i) == Some(&b':') {
                self.i += 1;
                self.text(true); // variable default
            } else {
                while self.i < self.s.len() && self.s[self.i] != b'}' {
                    self.i += 1;
                }
            }
        }
        if self.s.get(self.i) == Some(&b'}') {
            self.i += 1;
        }
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// Expands `snippet` (see the module docs).
pub fn expand(snippet: &str) -> Expanded {
    let mut p = Parser {
        s: snippet.as_bytes(),
        i: 0,
        out: String::with_capacity(snippet.len()),
        stops: Vec::new(),
    };
    p.text(false);
    let first = p
        .stops
        .iter()
        .filter(|(n, _)| *n > 0)
        .min_by_key(|(n, r)| (*n, r.start))
        .or_else(|| p.stops.iter().find(|(n, _)| *n == 0))
        .map(|(_, r)| r.clone());
    // A bare `$0` at the very end is where the cursor goes anyway.
    let select = first.filter(|r| !(r.is_empty() && r.start == p.out.len()));
    Expanded {
        text: p.out,
        select,
    }
}

/// One level of indent in the languages the completions come from (Elixir, HEEx).
pub const INDENT_UNIT: &str = "  ";

/// Indents a multi-line completion like the line it is inserted into (LSP's
/// `insertTextMode: adjustIndentation`): every line after the first gets `indent` (the
/// current line's leading whitespace) in front, and with `tabs` (a snippet) each leading
/// tab of those lines becomes `unit`, the editor's indent. Lines left empty stay empty, so
/// no trailing whitespace is inserted. `select`, a byte range in `text`, moves with its text.
pub fn reindent(
    text: &str,
    indent: &str,
    unit: &str,
    tabs: bool,
    select: Option<std::ops::Range<usize>>,
) -> (String, Option<std::ops::Range<usize>>) {
    if !text.contains('\n') || (indent.is_empty() && !(tabs && text.contains("\n\t"))) {
        return (text.to_owned(), select);
    }
    let mut out = String::with_capacity(text.len() + indent.len() * 4);
    // Per line: (its start in `text`, where its text starts after the leading tabs, where
    // that text starts in `out`).
    let mut shifts: Vec<(usize, usize, usize)> = Vec::new();
    let mut at = 0;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
            let (lead, rest) = if tabs {
                let k = line.len() - line.trim_start_matches('\t').len();
                (k, &line[k..])
            } else {
                (0, line)
            };
            // An empty line gets an indent only when the selection is on it (`do\n$0\nend`).
            let on_sel = select
                .as_ref()
                .is_some_and(|r| r.start == at && line.is_empty());
            if !line.is_empty() || on_sel {
                out.push_str(indent);
                for _ in 0..lead {
                    out.push_str(unit);
                }
            }
            shifts.push((at, at + lead, out.len()));
            out.push_str(rest);
        } else {
            shifts.push((0, 0, 0));
            out.push_str(line);
        }
        at += line.len() + 1;
    }
    let map = |o: usize| {
        let i = shifts
            .partition_point(|(ls, _, _)| *ls <= o)
            .saturating_sub(1);
        let (_, src, dst) = shifts[i];
        // An offset inside a line's replaced leading tabs goes to that line's text start.
        dst + o.saturating_sub(src)
    };
    let select = select.map(|r| map(r.start)..map(r.end));
    (out, select)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_become_text_and_the_first_is_selected() {
        let e = expand("deposit(${1:account}, ${2:amount})");
        assert_eq!(e.text, "deposit(account, amount)");
        assert_eq!(&e.text[e.select.unwrap()], "account");
        let e = expand("def ${1:name}(${2:args}) do\n  $0\nend");
        assert_eq!(e.text, "def name(args) do\n  \nend");
        assert_eq!(e.select, Some(4..8));
    }

    #[test]
    fn bare_stops_choices_escapes_and_variables() {
        let e = expand("foo($1)$0");
        assert_eq!(e.text, "foo()");
        assert_eq!(e.select, Some(4..4));
        let e = expand("${1|one,two|} \\$x \\} ${TM_SELECTED_TEXT} ${VAR:dflt} $NAME ü");
        assert_eq!(e.text, "one $x }  dflt  ü");
        assert_eq!(e.select, Some(0..3));
        let e = expand("plain");
        assert_eq!(
            e,
            Expanded {
                text: "plain".into(),
                select: None
            }
        );
        let e = expand("${1:outer ${2:inner}}");
        assert_eq!(e.text, "outer inner");
        assert_eq!(e.select, Some(0..11));
        assert_eq!(expand("a$").text, "a$");
    }

    #[test]
    fn multi_line_completions_take_the_line_indent() {
        // `end` under the line that holds the `do`, the body one level in (founder report).
        let e = expand("def ${1:name}(${2:args}) do\n  $0\nend");
        let (t, sel) = reindent(&e.text, "    ", "  ", true, e.select);
        assert_eq!(t, "def name(args) do\n      \n    end");
        assert_eq!(&t[sel.unwrap()], "name");
        // The selection on a later line moves with its text.
        let e = expand("do\n  ${1:body}\nend");
        let (t, sel) = reindent(&e.text, "  ", "  ", true, e.select);
        assert_eq!(t, "do\n    body\n  end");
        assert_eq!(&t[sel.unwrap()], "body");
        // Snippet tabs become the editor's indent; empty lines stay empty.
        let e = expand("case $1 do\n\t$2 ->\n\n\t\t$0\nend");
        let (t, sel) = reindent(&e.text, "  ", "  ", true, e.select);
        assert_eq!(t, "case  do\n     ->\n\n      \n  end");
        assert_eq!(sel, Some(5..5));
        // A cursor on an empty line still gets the indent.
        let (t, sel) = reindent("do\n\nend", "  ", "  ", true, Some(3..3));
        assert_eq!(t, "do\n  \n  end");
        assert_eq!(sel, Some(5..5));
        // Single lines and column 0 are unchanged; plain text keeps its tabs.
        assert_eq!(reindent("foo()", "    ", "  ", true, None).0, "foo()");
        assert_eq!(
            reindent("do\n  x\nend", "", "  ", true, None).0,
            "do\n  x\nend"
        );
        assert_eq!(reindent("a\n\tb", "  ", "  ", false, None).0, "a\n  \tb");
    }
}
