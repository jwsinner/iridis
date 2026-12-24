//! The `:` command line (ADR 0679): ranges, the commands Iridis runs, `:s` and the names
//! for completion.
//!
//! Ranges: `N`, `.`, `$`, `%`, `'a` (marks, `'<` `'>` from visual mode), `+N`/`-N`
//! offsets, and `a,b`. Commands: `:w :q :wq :x :wa :qa :e :<line> :noh :s :& :d :y :m :t
//! :> :< :j :set :reg :marks :bn :bp :bd`, `:sp`/`:vsp` (no splits yet: says so).

use regex::Regex;

/// A line address before it is resolved against the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addr {
    /// A 1-based line number.
    Line(usize),
    Current,
    Last,
    Mark(char),
}

/// An address and its offset (`.+3`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub addr: Addr,
    pub offset: isize,
}

/// A range: none (the command's default), one address, two, or `%`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum LineRange {
    #[default]
    None,
    One(Spec),
    Two(Spec, Spec),
    All,
}

/// A parsed command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Write {
        all: bool,
    },
    Quit {
        force: bool,
        all: bool,
    },
    WriteQuit {
        all: bool,
        if_changed: bool,
    },
    Edit {
        path: Option<String>,
        force: bool,
    },
    /// A range with no command: go to its last line.
    Goto,
    NoHighlight,
    /// `:sp`/`:new` (`vertical` false) and `:vsp`/`:vnew`, with an optional file.
    Split {
        vertical: bool,
        path: Option<String>,
    },
    Substitute {
        pattern: Option<String>,
        replacement: Option<String>,
        flags: String,
    },
    RepeatSubstitute,
    Delete {
        reg: Option<char>,
    },
    Yank {
        reg: Option<char>,
    },
    Move {
        dest: Spec,
    },
    Copy {
        dest: Spec,
    },
    Shift {
        right: bool,
        times: usize,
    },
    Join,
    Set(String),
    Registers,
    Marks,
    NextTab,
    PrevTab,
    CloseTab {
        force: bool,
    },
    Help,
}

/// A command line: its range and command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub range: LineRange,
    pub cmd: Cmd,
}

/// The command names `:` completes.
pub const NAMES: &[&str] = &[
    "write",
    "quit",
    "wq",
    "xit",
    "wall",
    "qall",
    "wqall",
    "xall",
    "edit",
    "nohlsearch",
    "split",
    "vsplit",
    "substitute",
    "delete",
    "yank",
    "move",
    "copy",
    "join",
    "set",
    "registers",
    "marks",
    "bnext",
    "bprevious",
    "bdelete",
    "help",
];

fn parse_spec(s: &str) -> Option<(Option<Addr>, &str)> {
    let mut chars = s.char_indices();
    match chars.next() {
        Some((_, '.')) => Some((Some(Addr::Current), &s[1..])),
        Some((_, '$')) => Some((Some(Addr::Last), &s[1..])),
        Some((_, '\'')) => {
            let (i, c) = chars.next()?;
            Some((Some(Addr::Mark(c)), &s[i + c.len_utf8()..]))
        }
        Some((_, c)) if c.is_ascii_digit() => {
            let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            Some((Some(Addr::Line(s[..end].parse().ok()?)), &s[end..]))
        }
        _ => Some((None, s)),
    }
}

/// An address with its offsets; `None` when there is none.
fn spec(s: &str) -> Option<(Option<Spec>, &str)> {
    let (addr, mut rest) = parse_spec(s)?;
    let mut offset = 0isize;
    let mut any = addr.is_some();
    while let Some(c) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
        let after = &rest[1..];
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        let n: isize = if end == 0 {
            1
        } else {
            after[..end].parse().ok()?
        };
        offset += if c == '+' { n } else { -n };
        rest = &after[end..];
        any = true;
    }
    if !any {
        return Some((None, s));
    }
    Some((
        Some(Spec {
            addr: addr.unwrap_or(Addr::Current),
            offset,
        }),
        rest,
    ))
}

/// Parses a command line (without the `:`).
pub fn parse(line: &str) -> Result<Parsed, String> {
    let line = line.trim_start_matches([' ', ':']);
    let (range, rest) = if let Some(r) = line.strip_prefix('%') {
        (LineRange::All, r)
    } else {
        let (a, rest) = spec(line).ok_or("E14: Invalid address")?;
        match a {
            None => (LineRange::None, rest),
            Some(a) => match rest.strip_prefix([',', ';']) {
                Some(r2) => {
                    let (b, rest) = spec(r2).ok_or("E14: Invalid address")?;
                    match b {
                        Some(b) => (LineRange::Two(a, b), rest),
                        None => (LineRange::Two(a.clone(), a), rest),
                    }
                }
                None => (LineRange::One(a), rest),
            },
        }
    };
    let rest = rest.trim_start();
    if rest.is_empty() {
        return match range {
            LineRange::None => Err(String::new()),
            r => Ok(Parsed {
                range: r,
                cmd: Cmd::Goto,
            }),
        };
    }
    // `:s/a/b/` takes any punctuation as the delimiter right after the name.
    let name_end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let (name, mut args) = rest.split_at(name_end);
    let bang = args.starts_with('!');
    if bang {
        args = &args[1..];
    }
    let args = args.trim();
    let is = |full: &str, min: usize| name.len() >= min && full.starts_with(name);
    let reg = || {
        args.chars()
            .next()
            .filter(|c| super::register::Registers::valid(*c))
    };
    let cmd = if name.is_empty() {
        match rest.chars().next() {
            Some('&') => Cmd::RepeatSubstitute,
            Some(c @ ('>' | '<')) => Cmd::Shift {
                right: c == '>',
                times: rest.chars().take_while(|x| *x == c).count(),
            },
            _ => return Err(format!("E492: Not an editor command: {rest}")),
        }
    } else if name == "s" || is("substitute", 2) {
        let (pattern, replacement, flags) = split_substitute(rest[name.len()..].trim_start());
        Cmd::Substitute {
            pattern,
            replacement,
            flags,
        }
    } else if name == "w" || is("write", 2) {
        Cmd::Write { all: false }
    } else if is("wall", 2) && name != "w" {
        Cmd::Write { all: true }
    } else if name == "wq" {
        Cmd::WriteQuit {
            all: false,
            if_changed: false,
        }
    } else if name == "x" || is("xit", 2) || is("exit", 3) {
        Cmd::WriteQuit {
            all: false,
            if_changed: true,
        }
    } else if name == "wqa" || is("wqall", 4) || name == "xa" || is("xall", 3) {
        Cmd::WriteQuit {
            all: true,
            if_changed: true,
        }
    } else if name == "q" || is("quit", 2) || is("close", 3) {
        Cmd::Quit {
            force: bang,
            all: false,
        }
    } else if name == "qa" || is("qall", 2) || is("quitall", 5) {
        Cmd::Quit {
            force: bang,
            all: true,
        }
    } else if name == "e" || is("edit", 2) {
        Cmd::Edit {
            path: (!args.is_empty()).then(|| args.to_owned()),
            force: bang,
        }
    } else if is("nohlsearch", 3) {
        Cmd::NoHighlight
    } else if name == "sp" || is("split", 2) || is("new", 3) {
        Cmd::Split {
            vertical: false,
            path: (!args.is_empty()).then(|| args.to_owned()),
        }
    } else if is("vsplit", 2) || name == "vs" || is("vnew", 3) {
        Cmd::Split {
            vertical: true,
            path: (!args.is_empty()).then(|| args.to_owned()),
        }
    } else if name == "d" || is("delete", 1) {
        Cmd::Delete { reg: reg() }
    } else if name == "y" || is("yank", 1) {
        Cmd::Yank { reg: reg() }
    } else if name == "m" || is("move", 1) {
        let (d, _) = spec(args).ok_or("E14: Invalid address")?;
        Cmd::Move {
            dest: d.ok_or("E14: Invalid address")?,
        }
    } else if name == "t" || is("copy", 2) {
        let (d, _) = spec(args).ok_or("E14: Invalid address")?;
        Cmd::Copy {
            dest: d.ok_or("E14: Invalid address")?,
        }
    } else if name == "j" || is("join", 1) {
        Cmd::Join
    } else if is("set", 2) {
        Cmd::Set(args.to_owned())
    } else if is("registers", 3) || is("display", 2) {
        Cmd::Registers
    } else if is("marks", 4) {
        Cmd::Marks
    } else if is("bnext", 2) || is("tabnext", 4) {
        Cmd::NextTab
    } else if is("bprevious", 2) || is("bNext", 2) || is("tabprevious", 4) {
        Cmd::PrevTab
    } else if is("bdelete", 2) || is("bwipeout", 2) || is("tabclose", 4) {
        Cmd::CloseTab { force: bang }
    } else if name == "h" || is("help", 1) {
        Cmd::Help
    } else {
        return Err(format!("E492: Not an editor command: {rest}"));
    };
    Ok(Parsed { range, cmd })
}

/// `/pat/rep/flags` with any delimiter; a missing part is `None` (`:s` alone repeats).
fn split_substitute(s: &str) -> (Option<String>, Option<String>, String) {
    let mut chars = s.chars();
    let Some(delim) = chars.next() else {
        return (None, None, String::new());
    };
    if delim.is_alphanumeric() || delim == ' ' {
        return (None, None, s.to_owned());
    }
    let mut parts: Vec<String> = vec![String::new()];
    let mut escaped = false;
    for c in chars {
        if escaped {
            if let Some(p) = parts.last_mut() {
                if c != delim {
                    p.push('\\');
                }
                p.push(c);
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delim && parts.len() < 3 {
            parts.push(String::new());
        } else if let Some(p) = parts.last_mut() {
            p.push(c);
        }
    }
    if escaped && let Some(p) = parts.last_mut() {
        p.push('\\');
    }
    let mut it = parts.into_iter();
    let pat = it.next();
    let rep = it.next();
    let flags = it.next().unwrap_or_default();
    (pat, rep, flags.trim().to_owned())
}

/// Expands a `:s` replacement for one match: `&` and `\0` the match, `\1`–`\9` groups,
/// `\n`/`\r` a line break, `\t` a tab, `\u \l` the next character's case, `\U \L … \e \E`
/// a run's case.
pub fn expand_replacement(rep: &str, caps: &regex::Captures<'_>) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Case {
        None,
        Upper,
        Lower,
    }
    let mut out = String::new();
    let mut one = Case::None;
    let mut run = Case::None;
    let push = |out: &mut String, s: &str, one: &mut Case, run: Case| {
        for c in s.chars() {
            let c2: String = match (*one, run) {
                (Case::Upper, _) => c.to_uppercase().collect(),
                (Case::Lower, _) => c.to_lowercase().collect(),
                (_, Case::Upper) => c.to_uppercase().collect(),
                (_, Case::Lower) => c.to_lowercase().collect(),
                _ => c.to_string(),
            };
            *one = Case::None;
            out.push_str(&c2);
        }
    };
    let mut chars = rep.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => push(
                &mut out,
                caps.get(0).map_or("", |m| m.as_str()),
                &mut one,
                run,
            ),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => {
                    let i = (d as u8 - b'0') as usize;
                    push(
                        &mut out,
                        caps.get(i).map_or("", |m| m.as_str()),
                        &mut one,
                        run,
                    );
                }
                Some('n') | Some('r') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => one = Case::Upper,
                Some('l') => one = Case::Lower,
                Some('U') => run = Case::Upper,
                Some('L') => run = Case::Lower,
                Some('e') | Some('E') => run = Case::None,
                Some(o) => push(&mut out, &o.to_string(), &mut one, run),
                None => out.push('\\'),
            },
            _ => push(&mut out, &c.to_string(), &mut one, run),
        }
    }
    out
}

/// Runs a substitution over `text` (whole lines): the new text and the number of matches
/// replaced and of lines changed. `global`: every match on a line, not just the first.
pub fn substitute(text: &str, re: &Regex, rep: &str, global: bool) -> (String, usize, usize) {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut lines = 0;
    for line in text.split_inclusive('\n') {
        // A CRLF line's `\r` is its line break, not text `$` comes after (VIM-05).
        let (body, nl) = match line.strip_suffix("\r\n") {
            Some(b) => (b, "\r\n"),
            None => match line.strip_suffix('\n') {
                Some(b) => (b, "\n"),
                None => (line, ""),
            },
        };
        let mut last = 0;
        let mut changed = false;
        for caps in re.captures_iter(body) {
            let Some(m) = caps.get(0) else { continue };
            out.push_str(&body[last..m.start()]);
            out.push_str(&expand_replacement(rep, &caps));
            last = m.end();
            count += 1;
            changed = true;
            if !global {
                break;
            }
        }
        out.push_str(&body[last..]);
        out.push_str(nl);
        if changed {
            lines += 1;
        }
    }
    (out, count, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_and_ranges() {
        assert_eq!(parse("w").unwrap().cmd, Cmd::Write { all: false });
        assert_eq!(
            parse("q!").unwrap().cmd,
            Cmd::Quit {
                force: true,
                all: false
            }
        );
        assert_eq!(
            parse("x").unwrap().cmd,
            Cmd::WriteQuit {
                all: false,
                if_changed: true
            }
        );
        let p = parse("42").unwrap();
        assert_eq!(p.cmd, Cmd::Goto);
        assert_eq!(
            p.range,
            LineRange::One(Spec {
                addr: Addr::Line(42),
                offset: 0
            })
        );
        let p = parse("%s/foo/bar/g").unwrap();
        assert_eq!(p.range, LineRange::All);
        assert_eq!(
            p.cmd,
            Cmd::Substitute {
                pattern: Some("foo".into()),
                replacement: Some("bar".into()),
                flags: "g".into()
            }
        );
        let p = parse("'<,'>s#a/b#c#").unwrap();
        assert!(matches!(p.range, LineRange::Two(..)));
        assert!(matches!(p.cmd, Cmd::Substitute { pattern: Some(ref a), .. } if a == "a/b"));
        let p = parse(".,+2d a").unwrap();
        assert_eq!(p.cmd, Cmd::Delete { reg: Some('a') });
        assert!(matches!(
            parse("e lib/a.ex").unwrap().cmd,
            Cmd::Edit { path: Some(_), .. }
        ));
        assert_eq!(
            parse("vsp").unwrap().cmd,
            Cmd::Split {
                vertical: true,
                path: None
            }
        );
        assert_eq!(
            parse("sp lib/a.ex").unwrap().cmd,
            Cmd::Split {
                vertical: false,
                path: Some("lib/a.ex".into())
            }
        );
        assert_eq!(parse("noh").unwrap().cmd, Cmd::NoHighlight);
        assert!(parse("frobnicate").is_err());
        assert_eq!(
            parse("m 0").unwrap().cmd,
            Cmd::Move {
                dest: Spec {
                    addr: Addr::Line(0),
                    offset: 0
                }
            }
        );
    }

    #[test]
    fn substitutes() {
        let re = Regex::new("(o+)").unwrap();
        let (t, n, l) = substitute("foo boo\nzap\n", &re, "<\\1>", true);
        assert_eq!((t.as_str(), n, l), ("f<oo> b<oo>\nzap\n", 2, 1));
        let re = Regex::new("a").unwrap();
        assert_eq!(substitute("aaa", &re, "b", false).0, "baa");
        let re = Regex::new("(\\w+) (\\w+)").unwrap();
        assert_eq!(
            substitute("hello world", &re, "\\u\\2 \\U\\1", false).0,
            "World HELLO"
        );
        let re = Regex::new(",").unwrap();
        assert_eq!(substitute("a,b", &re, "\\r", true).0, "a\nb");
    }
}
