//! Small helpers over tree-sitter-elixir trees (node kinds as the grammar names them).

use std::ops::Range;

use tree_sitter::{Node, Parser, Tree};

/// Parses Elixir source (tree-sitter-elixir with the reserved-`end` patch, ADR 0200).
pub fn parse(src: &str) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&ide_index::elixir_language()).ok()?;
    p.parse(src, None)
}

/// The source text of `n`.
pub fn text<'a>(n: Node, src: &'a str) -> &'a str {
    src.get(n.byte_range()).unwrap_or("")
}

/// The operator of a unary or binary operator node (`|>`, `=`, `&`, `@`, `^`, `when`, …).
pub fn op<'a>(n: Node, src: &'a str) -> &'a str {
    n.child_by_field_name("operator")
        .map_or("", |o| text(o, src))
}

/// `left` / `right` / `operand` / `target` fields.
pub fn field<'t>(n: Node<'t>, name: &str) -> Option<Node<'t>> {
    n.child_by_field_name(name)
}

/// The first child of kind `kind`.
pub fn child_of_kind<'t>(n: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut c = n.walk();
    n.children(&mut c).find(|ch| ch.kind() == kind)
}

/// Named children that are not comments.
pub fn named<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c)
        .filter(|ch| ch.kind() != "comment")
        .collect()
}

/// A call's `arguments` node.
pub fn call_args<'t>(call: Node<'t>) -> Option<Node<'t>> {
    child_of_kind(call, "arguments")
}

/// A call's `do_block`.
pub fn do_block<'t>(call: Node<'t>) -> Option<Node<'t>> {
    child_of_kind(call, "do_block")
}

/// The arguments of a call, without the do-block.
pub fn args<'t>(call: Node<'t>) -> Vec<Node<'t>> {
    call_args(call).map(named).unwrap_or_default()
}

/// Whether the call's arguments are in parentheses (`f(a)`, not `f a`).
pub fn has_parens(call: Node) -> bool {
    call_args(call).is_some_and(|a| a.child(0).is_some_and(|c| c.kind() == "("))
}

/// The local name a call's target is (`f` of `f(x)`), if the target is an identifier.
pub fn local_target<'t>(call: Node<'t>) -> Option<Node<'t>> {
    let t = field(call, "target")?;
    (t.kind() == "identifier").then_some(t)
}

/// The identifier name of a call (`def`, `alias`, `f`), or "".
pub fn call_name<'a>(call: Node, src: &'a str) -> &'a str {
    if call.kind() != "call" {
        return "";
    }
    local_target(call).map_or("", |t| text(t, src))
}

/// The number of arguments as Elixir counts them: a trailing keyword list is one argument,
/// a do-block another.
pub fn arity(call: Node) -> usize {
    args(call).len() + usize::from(do_block(call).is_some())
}

/// Whether `n` is the right-hand side of a `|>`.
pub fn is_piped_into(n: Node, src: &str) -> bool {
    n.parent().is_some_and(|p| {
        p.kind() == "binary_operator"
            && op(p, src) == "|>"
            && field(p, "right").is_some_and(|r| r.id() == n.id())
    })
}

/// The smallest named node covering `range` exactly or containing it.
pub fn node_at(tree: &Tree, range: Range<usize>) -> Node<'_> {
    tree.root_node()
        .named_descendant_for_byte_range(range.start, range.end)
        .unwrap_or(tree.root_node())
}

/// The identifier, alias or atom token at `offset` (or ending at it: a cursor after a name).
pub fn token_at(tree: &Tree, offset: usize) -> Option<Node<'_>> {
    let root = tree.root_node();
    let try_at = |o: usize| {
        let n = root.descendant_for_byte_range(o, o)?;
        matches!(n.kind(), "identifier" | "alias" | "atom" | "keyword")
            .then_some(n)
            .filter(|n| n.start_byte() <= o && o <= n.end_byte())
    };
    try_at(offset).or_else(|| offset.checked_sub(1).and_then(try_at))
}

/// The 0-based line and the byte column of `offset`.
pub fn line_col(src: &str, offset: usize) -> (u32, u32) {
    let before = &src.as_bytes()[..offset.min(src.len())];
    let line = memchr::memchr_iter(b'\n', before).count();
    let col = before.iter().rev().take_while(|&&b| b != b'\n').count();
    (line as u32, col as u32)
}

/// The text of the line holding `offset`, trimmed (for usage lists).
pub fn line_text(src: &str, offset: usize) -> &str {
    let o = offset.min(src.len());
    let start = src[..o].rfind('\n').map_or(0, |i| i + 1);
    let end = src[o..].find('\n').map_or(src.len(), |i| o + i);
    src[start..end].trim()
}

/// The indentation (spaces and tabs) of the line holding `offset`.
pub fn indent_of(src: &str, offset: usize) -> &str {
    let o = offset.min(src.len());
    let start = src[..o].rfind('\n').map_or(0, |i| i + 1);
    let line = &src[start..];
    let n = line.len() - line.trim_start_matches([' ', '\t']).len();
    &line[..n]
}

/// The start of the line holding `offset`.
pub fn line_start(src: &str, offset: usize) -> usize {
    src[..offset.min(src.len())]
        .rfind('\n')
        .map_or(0, |i| i + 1)
}

/// The end of the line holding `offset`, after its newline (or the end of the text).
pub fn line_end_incl(src: &str, offset: usize) -> usize {
    src[offset.min(src.len())..]
        .find('\n')
        .map_or(src.len(), |i| offset + i + 1)
}

/// Whether `s` is a valid Elixir identifier for a function or variable (`snake_case`, an
/// optional trailing `?` or `!`), and not a reserved word.
pub fn is_identifier(s: &str) -> bool {
    let core = s.strip_suffix(['?', '!']).unwrap_or(s);
    let mut chars = core.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_lowercase())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric());
    ok && !RESERVED.contains(&s)
}

/// Whether `s` is a variable name (no `?`/`!`).
pub fn is_variable_name(s: &str) -> bool {
    is_identifier(s) && !s.ends_with(['?', '!'])
}

/// Reserved words that cannot name a function or variable.
pub const RESERVED: &[&str] = &[
    "do",
    "end",
    "fn",
    "when",
    "and",
    "or",
    "not",
    "in",
    "true",
    "false",
    "nil",
    "catch",
    "rescue",
    "after",
    "else",
    "__MODULE__",
    "__ENV__",
    "__DIR__",
    "__CALLER__",
    "__STACKTRACE__",
];

/// Whether `s` is a module name: `Segment(.Segment)*`, each segment `[A-Z][A-Za-z0-9_]*`.
pub fn is_module_name(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|seg| {
            let mut c = seg.chars();
            c.next().is_some_and(|f| f.is_ascii_uppercase())
                && c.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
        })
}

/// `Foo.BarBaz` → `foo/bar_baz` (Mix's `Macro.underscore` for module paths).
pub fn underscore_path(module: &str) -> String {
    let mut out = String::with_capacity(module.len() + 8);
    for (i, seg) in module.split('.').enumerate() {
        if i > 0 {
            out.push('/');
        }
        underscore_into(seg, &mut out);
    }
    out
}

/// `Macro.underscore/1` for one segment: `HTTPClient` → `http_client`, `FooBar` →
/// `foo_bar`, `V2Api` → `v2_api`.
pub fn underscore_into(seg: &str, out: &mut String) {
    let b: Vec<char> = seg.chars().collect();
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|j| b[j]);
            let next = b.get(i + 1).copied();
            let boundary = i > 0
                && (prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                    || (prev.is_some_and(|p| p.is_ascii_uppercase())
                        && next.is_some_and(|n| n.is_ascii_lowercase())));
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
}

/// The last segment of a dotted module name.
pub fn last_segment(module: &str) -> &str {
    module.rsplit('.').next().unwrap_or(module)
}

/// The module name without its last segment (`""` for one segment).
pub fn parent_module(module: &str) -> &str {
    module.rsplit_once('.').map_or("", |(p, _)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underscore_matches_macro_underscore() {
        for (m, p) in [
            ("Hexpm.Accounts.User", "hexpm/accounts/user"),
            ("HexpmWeb.API.KeyController", "hexpm_web/api/key_controller"),
            ("MyApp.HTTPClient", "my_app/http_client"),
            ("V2Api", "v2_api"),
            ("SampleBank", "sample_bank"),
        ] {
            assert_eq!(underscore_path(m), p, "{m}");
        }
    }

    #[test]
    fn names() {
        assert!(is_identifier("valid?"));
        assert!(is_identifier("_x1"));
        assert!(!is_identifier("Upper"));
        assert!(!is_identifier("end"));
        assert!(!is_identifier("a-b"));
        assert!(is_module_name("A.B2_c"));
        assert!(!is_module_name("A..B"));
        assert!(!is_module_name("a.B"));
    }
}
