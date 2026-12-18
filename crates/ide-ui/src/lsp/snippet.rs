//! LSP snippets (`deposit(${1:account}, ${2:amount})`) as plain text plus where to put the
//! selection (ADR 0244): the editor component inserts completion text verbatim, so the
//! completion provider expands the snippet first, and the editor selects the first
//! placeholder after the insertion. Later tab stops are not navigable (no snippet session).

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
}
