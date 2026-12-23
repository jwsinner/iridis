//! Small readers over tree-sitter-elixir nodes for the framework rules (ADR 0891).
//!
//! These are the shapes the DSL rules match: a call's name and arguments, its `do` block, a
//! keyword list, and the literals a router or a schema writes (strings, atoms, aliases,
//! lists). They run on a handful of files per project, never on the cold index's path, so
//! they compare node kinds by name rather than through the cold path's kind table.

use tree_sitter::Node;

use crate::span::Pos;

/// Position of a node's start.
pub(crate) fn pos(n: Node<'_>) -> Pos {
    Pos::from_point(n.start_position())
}

/// The node's text (empty when not UTF-8).
pub(crate) fn text<'s>(n: Node<'_>, src: &'s [u8]) -> &'s str {
    std::str::from_utf8(&src[n.start_byte()..n.end_byte()]).unwrap_or("")
}

/// Named children, comments skipped.
pub(crate) fn named(n: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let c = n.named_child_count() as u32;
    (0..c)
        .filter_map(move |i| n.named_child(i))
        .filter(|c| c.kind() != "comment")
}

/// The local name a `call` node calls (`get "/", …` → `get`), or `None` for remote calls
/// (`Mix.env()`) and non-calls.
pub(crate) fn call_name<'s>(n: Node<'_>, src: &'s [u8]) -> Option<&'s str> {
    if n.kind() != "call" {
        return None;
    }
    let t = n.child_by_field_name("target")?;
    (t.kind() == "identifier").then(|| text(t, src))
}

/// The variable an anonymous call calls (`attr.(:name, :string)` → `attr`): how
/// `Phoenix.Component` declares its own components' attributes before its macros exist.
pub(crate) fn anon_call_name<'s>(n: Node<'_>, src: &'s [u8]) -> Option<&'s str> {
    if n.kind() != "call" {
        return None;
    }
    let t = n.child_by_field_name("target")?;
    if t.kind() != "dot" || t.child_by_field_name("right").is_some() {
        return None;
    }
    let l = t.child_by_field_name("left")?;
    (l.kind() == "identifier").then(|| text(l, src))
}

/// `Remote.name` of a remote call (`Mix.env()` → `("Mix", "env")`).
pub(crate) fn remote_call<'s>(n: Node<'_>, src: &'s [u8]) -> Option<(&'s str, &'s str)> {
    if n.kind() != "call" {
        return None;
    }
    let t = n.child_by_field_name("target")?;
    if t.kind() != "dot" {
        return None;
    }
    let l = t.child_by_field_name("left")?;
    let r = t.child_by_field_name("right")?;
    Some((text(l, src), text(r, src)))
}

/// A call's arguments: the positional ones, and the trailing keyword list if written
/// without brackets (`get "/", C, :a, as: :x`).
pub(crate) struct Args<'t> {
    pub pos: Vec<Node<'t>>,
    pub kw: Option<Node<'t>>,
}

pub(crate) fn args<'t>(call: Node<'t>) -> Args<'t> {
    let mut out = Args {
        pos: Vec::new(),
        kw: None,
    };
    let c = call.named_child_count() as u32;
    let Some(a) = (0..c)
        .filter_map(|i| call.named_child(i))
        .find(|c| c.kind() == "arguments")
    else {
        return out;
    };
    for x in named(a) {
        if x.kind() == "keywords" {
            out.kw = Some(x);
        } else {
            out.pos.push(x);
        }
    }
    out
}

/// The call's `do … end` block.
pub(crate) fn do_block(call: Node<'_>) -> Option<Node<'_>> {
    let c = call.named_child_count() as u32;
    (0..c)
        .filter_map(|i| call.named_child(i))
        .find(|c| c.kind() == "do_block")
}

/// The expressions of a `do` block (its `else` part excluded).
pub(crate) fn body(block: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    named(block).filter(|c| !matches!(c.kind(), "else_block" | "after_block" | "rescue_block"))
}

/// A keyword key without its colon (`only: ` → `only`).
pub(crate) fn key_name<'s>(k: Node<'_>, src: &'s [u8]) -> &'s str {
    text(k, src).trim_end().trim_end_matches(':')
}

/// The value of `key` in a keyword node (`keywords`, or a `list` of pairs).
pub(crate) fn kw_get<'t>(kw: Option<Node<'t>>, src: &[u8], key: &str) -> Option<Node<'t>> {
    let kw = kw?;
    named(kw).find_map(|pair| {
        if pair.kind() != "pair" {
            return None;
        }
        let k = pair.child_by_field_name("key")?;
        (key_name(k, src) == key)
            .then(|| pair.child_by_field_name("value"))
            .flatten()
    })
}

/// A keyword list written as the last positional argument in brackets (`[only: [:a]]`):
/// the `keywords` node inside it.
pub(crate) fn bracket_kw(n: Node<'_>) -> Option<Node<'_>> {
    if n.kind() != "list" {
        return None;
    }
    named(n).find(|c| c.kind() == "keywords")
}

/// A plain string literal's content (`"/products"`), `None` if interpolated.
pub(crate) fn string_lit(n: Node<'_>, src: &[u8]) -> Option<String> {
    if n.kind() != "string" {
        return None;
    }
    let mut out = String::new();
    for c in named(n) {
        match c.kind() {
            "quoted_content" => out.push_str(text(c, src)),
            "escape_sequence" => out.push_str(unescape(text(c, src))),
            _ => return None,
        }
    }
    Some(out)
}

fn unescape(s: &str) -> &str {
    match s {
        "\\\"" => "\"",
        "\\\\" => "\\",
        "\\n" => "\n",
        "\\t" => "\t",
        _ => s.get(1..).unwrap_or(""),
    }
}

/// An atom literal's name (`:index` → `index`, `:"a b"` → `a b`).
pub(crate) fn atom_lit<'s>(n: Node<'_>, src: &'s [u8]) -> Option<&'s str> {
    match n.kind() {
        "atom" => Some(text(n, src).trim_start_matches(':')),
        "quoted_atom" => {
            let t = text(n, src);
            Some(t.get(2..t.len().saturating_sub(1)).unwrap_or(""))
        }
        _ => None,
    }
}

/// An alias as written (`ShopWeb.ProductController`), `None` for anything else.
pub(crate) fn alias_lit<'s>(n: Node<'_>, src: &'s [u8]) -> Option<&'s str> {
    (n.kind() == "alias").then(|| text(n, src))
}

/// `true`/`false` literals.
pub(crate) fn bool_lit(n: Node<'_>, src: &[u8]) -> Option<bool> {
    (n.kind() == "boolean").then(|| text(n, src) == "true")
}

/// A list of atoms (`[:index, :show]`), `None` if anything else is in it.
pub(crate) fn atom_list(n: Node<'_>, src: &[u8]) -> Option<Vec<String>> {
    if n.kind() != "list" {
        return None;
    }
    named(n)
        .map(|c| atom_lit(c, src).map(str::to_owned))
        .collect()
}

/// A list of atoms or a `~w(a b)` word sigil, as words.
pub(crate) fn words(n: Node<'_>, src: &[u8]) -> Option<Vec<String>> {
    if n.kind() == "sigil" {
        let name = named(n).find(|c| c.kind() == "sigil_name")?;
        if text(name, src) != "w" {
            return None;
        }
        let content = named(n).find(|c| c.kind() == "quoted_content")?;
        return Some(
            text(content, src)
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect(),
        );
    }
    if n.kind() == "list" {
        return named(n)
            .map(|c| {
                atom_lit(c, src)
                    .map(str::to_owned)
                    .or_else(|| string_lit(c, src))
            })
            .collect();
    }
    None
}

/// Joins an alias onto a base with a dot (`ShopWeb` + `ProductController`).
pub(crate) fn concat(base: &str, name: &str) -> String {
    let mut s = String::with_capacity(base.len() + name.len() + 1);
    if !base.is_empty() {
        s.push_str(base);
        if !name.is_empty() {
            s.push('.');
        }
    }
    s.push_str(name);
    s
}

/// An alias table, as written in one module: `alias A.B` (as `B`), `alias A.B, as: C`,
/// `alias A.{B, C}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Aliases {
    /// (short name, full name), in definition order; later entries win.
    pub pairs: Vec<(String, String)>,
}

impl Aliases {
    /// Expands the first segment of `written` if it is aliased; otherwise returns it as
    /// written. A leading `Elixir.` is dropped.
    pub fn expand(&self, written: &str) -> String {
        let written = written.strip_prefix("Elixir.").unwrap_or(written);
        let (head, rest) = match written.find('.') {
            Some(i) => (&written[..i], &written[i..]),
            None => (written, ""),
        };
        match self.pairs.iter().rev().find(|(s, _)| s == head) {
            Some((_, full)) => {
                let mut s = full.clone();
                s.push_str(rest);
                s
            }
            None => written.to_owned(),
        }
    }

    /// Records an `alias` call's effect (`call` is the `alias …` node).
    pub(crate) fn add_call(&mut self, call: Node<'_>, src: &[u8]) {
        let a = args(call);
        let Some(first) = a.pos.first().copied() else {
            return;
        };
        let as_name = kw_get(a.kw, src, "as").and_then(|v| alias_lit(v, src));
        match first.kind() {
            "alias" => {
                let full = self.expand(text(first, src));
                let short = as_name
                    .map(str::to_owned)
                    .unwrap_or_else(|| last_segment(&full).to_owned());
                self.pairs.push((short, full));
            }
            // alias A.{B, C}: a dot whose right side is a tuple of aliases.
            "dot" => {
                let (Some(l), Some(r)) = (
                    first.child_by_field_name("left"),
                    first.child_by_field_name("right"),
                ) else {
                    return;
                };
                if r.kind() != "tuple" {
                    return;
                }
                let base = self.expand(text(l, src));
                for m in named(r) {
                    if let Some(name) = alias_lit(m, src) {
                        let full = concat(&base, name);
                        self.pairs.push((last_segment(&full).to_owned(), full));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The last dotted segment (`A.B.C` → `C`).
pub fn last_segment(s: &str) -> &str {
    s.rsplit('.').next().unwrap_or(s)
}

/// Snake case of a module segment (`ProductController` → `product_controller`), as
/// `Phoenix.Naming.underscore/1` and `Macro.underscore/1` do for plain names.
pub fn underscore(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower = i > 0 && (b[i - 1].is_ascii_lowercase() || b[i - 1].is_ascii_digit());
            let next_lower = b.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let prev_upper = i > 0 && b[i - 1].is_ascii_uppercase();
            if i > 0 && (prev_lower || (prev_upper && next_lower)) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase() as char);
        } else {
            out.push(c as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underscores_like_phoenix() {
        assert_eq!(underscore("ProductController"), "product_controller");
        assert_eq!(underscore("Product"), "product");
        assert_eq!(underscore("APIKey"), "api_key");
        assert_eq!(underscore("OAuth2Client"), "o_auth2_client");
    }

    #[test]
    fn aliases_expand_the_first_segment() {
        let mut a = Aliases::default();
        a.pairs.push(("Admin".into(), "ShopWeb.Admin".into()));
        assert_eq!(
            a.expand("Admin.ReviewController"),
            "ShopWeb.Admin.ReviewController"
        );
        assert_eq!(a.expand("Other.X"), "Other.X");
        assert_eq!(a.expand("Elixir.Admin"), "ShopWeb.Admin");
    }
}
