//! Elixir indentation for `=`, `o` and `O` (ADR 0676): a small block-structure indenter.
//!
//! `do`, `fn`, a clause head (`… ->`) and an unclosed bracket open a level; `end` and a
//! closing bracket close one; `else`, `rescue`, `catch` and `after` line up with their
//! `do`; the next clause head lines up with the previous one. It starts at the nearest
//! top-level line above, so `==` on one line costs a few lines of work, not the file.

use super::text::Text;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Open {
    Do,
    Clause,
    Bracket,
}

/// The code of a line without its trailing comment (a `#` outside strings).
fn code_of(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev = '\0';
    for (i, c) in line.char_indices() {
        match quote {
            Some(q) if c == q && prev != '\\' => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' => return line[..i].trim_end(),
            None => {}
        }
        prev = c;
    }
    line.trim_end()
}

fn starts_kw(s: &str, kw: &str) -> bool {
    s.strip_prefix(kw).is_some_and(|r| {
        r.is_empty() || !r.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == ':')
    })
}

fn ends_kw(s: &str, kw: &str) -> bool {
    s.strip_suffix(kw).is_some_and(|r| {
        r.is_empty()
            || r.ends_with(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == ':'))
    })
}

/// Net brackets of a line: (opened and not closed on it, closed without an opener on it).
fn brackets(code: &str) -> (usize, usize) {
    let mut open = 0usize;
    let mut stray = 0usize;
    let mut quote: Option<char> = None;
    let mut prev = '\0';
    for c in code.chars() {
        match quote {
            Some(q) if c == q && prev != '\\' => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '[' | '{' => open += 1,
                ')' | ']' | '}' => {
                    if open > 0 {
                        open -= 1;
                    } else {
                        stray += 1;
                    }
                }
                _ => {}
            },
        }
        prev = c;
    }
    (open, stray)
}

/// Whether a line's code opens a block (`do`, `fn`, `->`, an unclosed bracket).
pub fn opens(line: &str) -> bool {
    let c = code_of(line.trim());
    ends_kw(c, "do") || ends_kw(c, "fn") || c.ends_with("->") || brackets(c).0 > 0
}

/// The indentation for a new line after line `l` (`o`).
pub fn after_line(t: &Text, l: usize, sw: usize) -> String {
    let text = t.line_text(l);
    let indent = text.len() - text.trim_start().len();
    let extra = if opens(&text) { sw } else { 0 };
    " ".repeat(indent + extra)
}

/// New text for lines `first..=last` (each without its line break), reindented.
pub fn reindent(t: &Text, first: usize, last: usize, sw: usize) -> Vec<String> {
    // Start at the nearest line above that is not indented (a top-level definition).
    let mut start = first;
    while start > 0 {
        let s = t.line_text(start - 1);
        start -= 1;
        if !s.trim().is_empty() && !s.starts_with([' ', '\t']) {
            break;
        }
    }
    let mut stack: Vec<(Open, usize)> = Vec::new();
    let mut out = Vec::new();
    for l in start..=last {
        let raw = t.line_text(l);
        let s = raw.trim();
        let code = code_of(s);
        let body = |stack: &Vec<(Open, usize)>| stack.last().map_or(0, |(_, i)| i + sw);
        let closer = code.starts_with([')', ']', '}']);
        let mut indent = if starts_kw(code, "end") || closer {
            while matches!(stack.last(), Some((Open::Clause, _))) {
                stack.pop();
            }
            let want = if closer { Open::Bracket } else { Open::Do };
            match stack.last() {
                Some((k, i)) if *k == want => {
                    let i = *i;
                    stack.pop();
                    i
                }
                _ => body(&stack).saturating_sub(sw),
            }
        } else if ["else", "rescue", "catch", "after"]
            .iter()
            .any(|k| starts_kw(code, k))
        {
            while matches!(stack.last(), Some((Open::Clause, _))) {
                stack.pop();
            }
            stack.last().map_or(0, |(_, i)| *i)
        } else if code.ends_with("->") && matches!(stack.last(), Some((Open::Clause, _))) {
            stack.pop();
            body(&stack)
        } else {
            body(&stack)
        };
        if l < first && !s.is_empty() {
            // Lines before the range keep their indentation; the structure follows them.
            indent = raw.len() - raw.trim_start().len();
        }
        if l >= first {
            out.push(if s.is_empty() {
                String::new()
            } else {
                let mut line = " ".repeat(indent);
                line.push_str(s);
                line
            });
        }
        if s.is_empty() {
            continue;
        }
        let (open, stray) = brackets(code);
        // A leading closer already closed one level above.
        let extra_closers = if closer {
            stray.saturating_sub(1)
        } else {
            stray
        };
        for _ in 0..extra_closers {
            if matches!(stack.last(), Some((Open::Bracket, _))) {
                stack.pop();
            }
        }
        if ends_kw(code, "do") || ends_kw(code, "fn") {
            stack.push((Open::Do, indent));
        } else if code.ends_with("->") {
            stack.push((Open::Clause, indent));
        }
        if open > 0 {
            stack.push((Open::Bracket, indent));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{after_line, reindent};
    use crate::vim::text::Text;
    use ide_doc::Rope;

    #[test]
    fn reindents_elixir_blocks() {
        let src = "defmodule A do\ndef f(x) do\ncase x do\n:a ->\n1\n:b ->\n2\nend\nend\nend\n";
        let r = Rope::from_str(src);
        let t = Text::new(&r);
        let out = reindent(&t, 0, t.last_line(), 2).join("\n");
        assert_eq!(
            out,
            "defmodule A do\n  def f(x) do\n    case x do\n      :a ->\n        1\n      :b ->\n        2\n    end\n  end\nend"
        );
        assert_eq!(after_line(&t, 0, 2), "  ");
    }

    #[test]
    fn brackets_and_else() {
        let src = "if a do\nfoo(\nb,\nc\n)\nelse\nd\nend\n";
        let r = Rope::from_str(src);
        let t = Text::new(&r);
        let out = reindent(&t, 0, t.last_line(), 2).join("\n");
        assert_eq!(out, "if a do\n  foo(\n    b,\n    c\n  )\nelse\n  d\nend");
    }
}
