//! Bounded, Elixir-syntax text for decoded terms (RT-03 summaries, child IDs in RT-02).
//!
//! Writes into a caller's `String` (reused across rows: no allocation per row once it has
//! grown) and stops at a character budget with `…`, so a huge term costs at most the
//! budget, never a walk of the whole tree. Never calls anything user-defined: the text is
//! derived from the term's structure only (spec §8.8.2: no custom inspection). Helper
//! markers are rendered as what they mean (`… 900 more`, `**masked**`), never as tuples.

use std::fmt::Write as _;

use super::term::{CutReason, NodeId, Term, TermTree};

/// Characters a one-line summary may use by default.
pub const SUMMARY_CHARS: usize = 160;

/// Text written so far exceeds the budget.
struct Full;

struct Out<'a> {
    s: &'a mut String,
    limit: usize,
}

impl Out<'_> {
    fn put(&mut self, t: &str) -> Result<(), Full> {
        if self.s.len() + t.len() > self.limit {
            // Cut at a character boundary within the budget.
            let room = self.limit.saturating_sub(self.s.len());
            let mut end = room.min(t.len());
            while end > 0 && !t.is_char_boundary(end) {
                end -= 1;
            }
            self.s.push_str(&t[..end]);
            self.s.push('…');
            return Err(Full);
        }
        self.s.push_str(t);
        Ok(())
    }

    fn fmt(&mut self, args: std::fmt::Arguments<'_>) -> Result<(), Full> {
        let start = self.s.len();
        let _ = self.s.write_fmt(args);
        if self.s.len() > self.limit {
            let mut end = self.limit.max(start);
            while end > start && !self.s.is_char_boundary(end) {
                end -= 1;
            }
            self.s.truncate(end);
            self.s.push('…');
            return Err(Full);
        }
        Ok(())
    }
}

/// Appends a bounded rendering of `node` to `out`, using at most about `max_chars` more
/// bytes (then `…`). Depth beyond 32 renders as `…`.
pub fn write_term(tree: &TermTree, node: NodeId, out: &mut String, max_chars: usize) {
    let limit = out.len() + max_chars;
    let mut o = Out { s: out, limit };
    let _ = term(tree, node, &mut o, 0);
}

/// Appends an atom the way Elixir prints it: `nil`, `true`, `false` bare, `Elixir.Foo` as
/// `Foo`, others as `:name` (quoted when not a plain identifier).
pub fn write_atom(text: &str, out: &mut String) {
    if matches!(text, "nil" | "true" | "false") {
        out.push_str(text);
    } else if let Some(alias) = text.strip_prefix("Elixir.") {
        out.push_str(alias);
    } else if is_plain_atom(text) {
        out.push(':');
        out.push_str(text);
    } else {
        out.push_str(":\"");
        escape_into(text, out);
        out.push('"');
    }
}

/// A key that Elixir prints in `key: value` form.
fn is_plain_atom(text: &str) -> bool {
    let mut cs = text.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '@')
        || matches!(text.strip_suffix(['?', '!']), Some(t) if !t.is_empty() && is_plain_atom(t))
}

fn escape_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
}

fn atom_text<'t>(tree: &'t TermTree, node: NodeId) -> Option<&'t str> {
    tree.as_atom(node)
}

/// `%Mod{}` struct name, if `pairs` has a `__struct__` key with an atom value.
pub(crate) fn struct_name<'t>(tree: &'t TermTree, pairs: &[NodeId]) -> Option<&'t str> {
    pairs
        .as_chunks::<2>()
        .0
        .iter()
        .find(|kv| atom_text(tree, kv[0]) == Some("__struct__"))
        .and_then(|kv| atom_text(tree, kv[1]))
}

/// Whether every element is a `{atom, value}` pair (an Elixir keyword list).
pub(crate) fn is_keyword(tree: &TermTree, elems: &[NodeId]) -> bool {
    !elems.is_empty()
        && elems.iter().all(|e| match tree.get(*e) {
            Term::Tuple { elems, omitted: 0 } if elems.len() == 2 => {
                atom_text(tree, elems[0]).is_some_and(is_plain_atom)
            }
            _ => false,
        })
}

fn binary(bytes: &[u8], total: u64, o: &mut Out<'_>) -> Result<(), Full> {
    match std::str::from_utf8(bytes) {
        Ok(text)
            if !text
                .chars()
                .any(|c| c.is_control() && !"\n\t\r".contains(c)) =>
        {
            o.put("\"")?;
            let mut esc = String::with_capacity(text.len().min(256));
            for c in text.chars() {
                esc.clear();
                escape_into(c.encode_utf8(&mut [0; 4]), &mut esc);
                o.put(&esc)?;
            }
            o.put("\"")?;
        }
        _ => {
            o.put("<<")?;
            for (i, b) in bytes.iter().enumerate() {
                if i > 0 {
                    o.put(", ")?;
                }
                o.fmt(format_args!("{b}"))?;
            }
            o.put(">>")?;
        }
    }
    if (bytes.len() as u64) < total {
        o.fmt(format_args!(" (first {} of {} bytes)", bytes.len(), total))?;
    }
    Ok(())
}

fn more(omitted: u64, first: bool, o: &mut Out<'_>) -> Result<(), Full> {
    if omitted > 0 {
        if !first {
            o.put(", ")?;
        }
        o.fmt(format_args!("… {omitted} more"))?;
    }
    Ok(())
}

fn term(t: &TermTree, n: NodeId, o: &mut Out<'_>, depth: u32) -> Result<(), Full> {
    if depth > 32 {
        return o.put("…");
    }
    match t.get(n) {
        Term::Int(i) => o.fmt(format_args!("{i}")),
        Term::BigInt {
            negative,
            magnitude,
        } => o.fmt(format_args!(
            "{}<integer of {} bytes>",
            if negative { "-" } else { "" },
            magnitude.len()
        )),
        Term::Float(f) => o.fmt(format_args!("{f:?}")),
        Term::Atom(a) => {
            let mut s = String::with_capacity(16);
            write_atom(t.atom(a), &mut s);
            o.put(&s)
        }
        Term::Binary { bytes, total } => binary(bytes, total, o),
        Term::Bitstring {
            bytes, total_bits, ..
        } => o.fmt(format_args!(
            "<<{} bytes of {total_bits} bits>>",
            bytes.len()
        )),
        Term::Tuple { elems, omitted } => {
            o.put("{")?;
            for (i, e) in elems.iter().enumerate() {
                if i > 0 {
                    o.put(", ")?;
                }
                term(t, *e, o, depth + 1)?;
            }
            more(omitted, elems.is_empty(), o)?;
            o.put("}")
        }
        Term::List {
            elems,
            improper,
            omitted,
        } => {
            o.put("[")?;
            let (body, tail) = if improper {
                (&elems[..elems.len() - 1], elems.last())
            } else {
                (elems, None)
            };
            let kw = tail.is_none() && is_keyword(t, body);
            for (i, e) in body.iter().enumerate() {
                if i > 0 {
                    o.put(", ")?;
                }
                if kw {
                    let kv = t.tuple(*e);
                    o.put(atom_text(t, kv[0]).unwrap_or("?"))?;
                    o.put(": ")?;
                    term(t, kv[1], o, depth + 1)?;
                } else {
                    term(t, *e, o, depth + 1)?;
                }
            }
            if let Some(tail) = tail {
                o.put(" | ")?;
                term(t, *tail, o, depth + 1)?;
            }
            more(omitted, body.is_empty(), o)?;
            o.put("]")
        }
        Term::Map { pairs, omitted } => {
            let name = struct_name(t, pairs);
            match name {
                Some(s) => {
                    let mut h = String::with_capacity(s.len() + 2);
                    h.push('%');
                    h.push_str(s.strip_prefix("Elixir.").unwrap_or(s));
                    h.push('{');
                    o.put(&h)?;
                }
                None => o.put("%{")?,
            }
            let mut first = true;
            for kv in pairs.as_chunks::<2>().0 {
                if name.is_some() && atom_text(t, kv[0]) == Some("__struct__") {
                    continue;
                }
                if !first {
                    o.put(", ")?;
                }
                first = false;
                match atom_text(t, kv[0]).filter(|a| is_plain_atom(a)) {
                    Some(a) => {
                        o.put(a)?;
                        o.put(": ")?;
                    }
                    None => {
                        term(t, kv[0], o, depth + 1)?;
                        o.put(" => ")?;
                    }
                }
                term(t, kv[1], o, depth + 1)?;
            }
            more(omitted, first, o)?;
            o.put("}")
        }
        Term::Pid(p) => o.fmt(format_args!("#PID<0.{}.{}>", p.id, p.serial)),
        Term::Port(p) => o.fmt(format_args!("#Port<0.{}>", p.id)),
        Term::Ref { .. } => o.put("#Reference<…>"),
        Term::Fun {
            module,
            name,
            arity,
        } => {
            let mut s = String::with_capacity(32);
            s.push('&');
            let m = t.atom(module);
            s.push_str(m.strip_prefix("Elixir.").unwrap_or(m));
            s.push('.');
            s.push_str(t.atom(name));
            let _ = write!(s, "/{arity}");
            o.put(&s)
        }
        Term::Cut { reason, kind, size } => {
            let why = match reason {
                CutReason::Depth => "depth limit",
                CutReason::Budget => "size limit",
            };
            if size > 1 {
                o.fmt(format_args!("⋯ ({} of {size}, {why})", kind.name()))
            } else {
                o.fmt(format_args!("⋯ ({}, {why})", kind.name()))
            }
        }
        Term::BigIntOmitted { bytes } => o.fmt(format_args!("<integer of {bytes} bytes>")),
        Term::Masked { .. } => o.put("**masked**"),
        Term::MaskedUrl { bytes } => binary(bytes, bytes.len() as u64, o),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::term::EtfWriter;

    fn render(f: impl FnOnce(&mut EtfWriter), max: usize) -> String {
        let mut w = EtfWriter::new();
        f(&mut w);
        let t = TermTree::decode(&w.finish()).unwrap();
        let mut s = String::new();
        write_term(&t, t.root(), &mut s, max);
        s
    }

    #[test]
    fn elixir_syntax() {
        let s = render(
            |w| {
                w.map(3);
                w.atom("__struct__").atom("Elixir.MyApp.User");
                w.atom("name").binary(b"Ann \"A\"");
                w.atom("tags").list(2);
                w.tuple(2).atom("admin").atom("true");
                w.tuple(2).atom("level").int(3);
                w.nil();
            },
            200,
        );
        assert_eq!(
            s,
            r#"%MyApp.User{name: "Ann \"A\"", tags: [admin: true, level: 3]}"#
        );
        let s = render(
            |w| {
                w.tuple(3).atom("ok").binary(&[0, 255]).pid("n@h", 12, 0, 1);
            },
            200,
        );
        assert_eq!(s, "{:ok, <<0, 255>>, #PID<0.12.0>}");
        assert_eq!(
            render(
                |w| {
                    w.atom("weird name");
                },
                50
            ),
            r#":"weird name""#
        );
    }

    #[test]
    fn stops_at_the_budget() {
        let s = render(
            |w| {
                w.list(1000);
                for i in 0..1000 {
                    w.int(i);
                }
                w.nil();
            },
            40,
        );
        assert!(s.ends_with('…') && s.len() <= 44, "{s}");
    }
}
