//! Outline adapter: the only place the Application view gets its facts from.
//!
//! The view depends on [`OutlineSource`] and the plain data types below, never on a parser.
//! Today the source is [`StubSource`], a minimal tree-sitter-elixir walk kept inside this file.
//! When A-10 (`ide-index`) lands on main, [`default_source`] switches to an `ide-index`-backed
//! source and the stub is deleted; the view does not change.

use std::path::Path;

/// Label shown on every entry: these facts come from parsing, not compilation (spec §3.2).
pub const ORIGIN_LABEL: &str = "syntactic";

/// Kind of definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefKind {
    /// `def`
    Def,
    /// `defp`
    Defp,
    /// `defmacro`
    Defmacro,
    /// `defmacrop`
    Defmacrop,
    /// `defguard`
    Defguard,
    /// `defguardp`
    Defguardp,
    /// `defdelegate`
    Defdelegate,
}

impl DefKind {
    fn from_keyword(s: &str) -> Option<Self> {
        Some(match s {
            "def" => Self::Def,
            "defp" => Self::Defp,
            "defmacro" => Self::Defmacro,
            "defmacrop" => Self::Defmacrop,
            "defguard" => Self::Defguard,
            "defguardp" => Self::Defguardp,
            "defdelegate" => Self::Defdelegate,
            _ => return None,
        })
    }

    /// Keyword as written in source.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Def => "def",
            Self::Defp => "defp",
            Self::Defmacro => "defmacro",
            Self::Defmacrop => "defmacrop",
            Self::Defguard => "defguard",
            Self::Defguardp => "defguardp",
            Self::Defdelegate => "defdelegate",
        }
    }

    /// Whether the definition is private.
    pub fn is_private(self) -> bool {
        matches!(self, Self::Defp | Self::Defmacrop | Self::Defguardp)
    }
}

/// One clause of a function: where it starts and its head as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseItem {
    /// 0-based line of the clause.
    pub line: u32,
    /// The clause head (source text of the line, trimmed, without a trailing `do`).
    pub head: String,
}

/// A function, macro or guard with a fixed arity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionItem {
    /// Name.
    pub name: String,
    /// Arity.
    pub arity: u32,
    /// Definition kind (of the first clause).
    pub kind: DefKind,
    /// Clauses in source order.
    pub clauses: Vec<ClauseItem>,
}

/// A module (`defmodule`, `defprotocol`, `defimpl`) as parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleItem {
    /// Full name (nested modules are prefixed by their parent's name).
    pub name: String,
    /// 0-based line of the `defmodule`.
    pub line: u32,
    /// Functions in order of first appearance.
    pub functions: Vec<FunctionItem>,
}

/// Outline of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileOutline {
    /// Modules in source order (nested modules after their parent).
    pub modules: Vec<ModuleItem>,
}

/// Something that can outline Elixir source.
pub trait OutlineSource: Send + Sync + 'static {
    /// Short name for logs and the About panel.
    fn name(&self) -> &'static str;
    /// Outline one file's text.
    fn outline(&self, path: &Path, text: &str) -> FileOutline;
}

/// The source the app uses.
pub fn default_source() -> std::sync::Arc<dyn OutlineSource> {
    std::sync::Arc::new(StubSource)
}

/// Minimal tree-sitter-elixir walk (stub until `ide-index`).
pub struct StubSource;

thread_local! {
    static PARSER: std::cell::RefCell<Option<tree_sitter::Parser>> = const { std::cell::RefCell::new(None) };
}

impl OutlineSource for StubSource {
    fn name(&self) -> &'static str {
        "tree-sitter stub (pre-ide-index)"
    }

    fn outline(&self, _path: &Path, text: &str) -> FileOutline {
        let tree = PARSER.with(|p| {
            let mut p = p.borrow_mut();
            let parser = p.get_or_insert_with(|| {
                let mut parser = tree_sitter::Parser::new();
                parser
                    .set_language(&tree_sitter_elixir::LANGUAGE.into())
                    .expect("tree-sitter-elixir is ABI compatible");
                parser
            });
            parser.parse(text, None)
        });
        let mut out = FileOutline::default();
        if let Some(tree) = tree {
            let mut stack = Vec::new();
            walk(tree.root_node(), text.as_bytes(), &mut stack, &mut out);
        }
        out
    }
}

fn node_text<'a>(n: tree_sitter::Node<'_>, src: &'a [u8]) -> &'a str {
    std::str::from_utf8(&src[n.byte_range()]).unwrap_or("")
}

/// `stack` holds indices into `out.modules` of the enclosing modules.
fn walk(node: tree_sitter::Node<'_>, src: &[u8], stack: &mut Vec<usize>, out: &mut FileOutline) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "call"
            && let Some(target) = child.child_by_field_name("target")
            && target.kind() == "identifier"
        {
            let kw = node_text(target, src);
            match kw {
                "defmodule" | "defprotocol" | "defimpl" => {
                    if let Some(name) = first_arg(child).map(|a| node_text(a, src)) {
                        let parent = stack.last().map(|&p| out.modules[p].name.as_str());
                        let mut full = match parent {
                            Some(p) if kw != "defimpl" => [p, ".", name].concat(),
                            _ => name.to_owned(),
                        };
                        if kw == "defimpl" {
                            // `defimpl Proto, for: Type` defines `Proto.Type`; without `for:`
                            // the type is the enclosing module.
                            match impl_for(child, src).or(parent) {
                                Some(t) => {
                                    full.push('.');
                                    full.push_str(t);
                                }
                                None => full.push_str(" (impl)"),
                            }
                        }
                        out.modules.push(ModuleItem {
                            name: full,
                            line: child.start_position().row as u32,
                            functions: Vec::new(),
                        });
                        stack.push(out.modules.len() - 1);
                        if let Some(body) = do_block(child) {
                            walk(body, src, stack, out);
                        }
                        stack.pop();
                    }
                    continue;
                }
                _ => {
                    if let (Some(kind), Some(&m)) = (DefKind::from_keyword(kw), stack.last()) {
                        if let Some((name, arity)) =
                            first_arg(child).and_then(|h| head_name(h, src))
                        {
                            add_clause(&mut out.modules[m], kind, name, arity, child, src);
                        }
                        continue;
                    }
                }
            }
        }
        // Descend into blocks that can contain definitions (quote, if, etc. are skipped
        // unless they're inside a module body; good enough for a stub).
        if matches!(child.kind(), "do_block" | "block") {
            walk(child, src, stack, out);
        }
    }
}

fn first_arg(call: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    let mut c = call.walk();
    let args = call
        .named_children(&mut c)
        .find(|n| n.kind() == "arguments")?;
    let mut c2 = args.walk();
    args.named_children(&mut c2).next()
}

/// The `for:` type of a `defimpl`, from its keyword arguments.
fn impl_for<'a>(call: tree_sitter::Node<'_>, src: &'a [u8]) -> Option<&'a str> {
    let mut c = call.walk();
    let args = call
        .named_children(&mut c)
        .find(|n| n.kind() == "arguments")?;
    let mut c2 = args.walk();
    let kw = args
        .named_children(&mut c2)
        .find(|n| n.kind() == "keywords")?;
    let mut c3 = kw.walk();
    for pair in kw.named_children(&mut c3) {
        let key = pair.child_by_field_name("key")?;
        if node_text(key, src).trim_end().trim_end_matches(':') == "for" {
            return pair.child_by_field_name("value").map(|v| node_text(v, src));
        }
    }
    None
}

fn do_block(call: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    let mut c = call.walk();
    call.named_children(&mut c).find(|n| n.kind() == "do_block")
}

/// Name and arity of a clause head: `name(args)`, `name`, `name(args) when guard`.
fn head_name<'a>(head: tree_sitter::Node<'_>, src: &'a [u8]) -> Option<(&'a str, u32)> {
    match head.kind() {
        "binary_operator" => {
            let left = head.child_by_field_name("left")?;
            head_name(left, src)
        }
        "identifier" => Some((node_text(head, src), 0)),
        "call" => {
            let target = head.child_by_field_name("target")?;
            if target.kind() != "identifier" {
                return None;
            }
            let mut c = head.walk();
            let arity = head
                .named_children(&mut c)
                .find(|n| n.kind() == "arguments")
                .map_or(0, |a| a.named_child_count() as u32);
            Some((node_text(target, src), arity))
        }
        _ => None,
    }
}

fn add_clause(
    m: &mut ModuleItem,
    kind: DefKind,
    name: &str,
    arity: u32,
    node: tree_sitter::Node<'_>,
    src: &[u8],
) {
    let line = node.start_position().row as u32;
    let head = clause_head(node, src);
    let clause = ClauseItem { line, head };
    if let Some(f) = m
        .functions
        .iter_mut()
        .find(|f| f.name == name && f.arity == arity)
    {
        f.clauses.push(clause);
    } else {
        m.functions.push(FunctionItem {
            name: name.to_owned(),
            arity,
            kind,
            clauses: vec![clause],
        });
    }
}

fn clause_head(node: tree_sitter::Node<'_>, src: &[u8]) -> String {
    let start = node.start_byte();
    let rest = &src[start..];
    let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
    let line = std::str::from_utf8(&rest[..end]).unwrap_or("").trim_end();
    let line = line.strip_suffix(" do").unwrap_or(line);
    let mut s: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        s.push('…');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_modules_functions_and_clauses() {
        let src = r#"
defmodule SampleBank.Account do
  @moduledoc "x"
  def deposit(%{} = acc, amount) when amount > 0 do
    acc
  end

  def deposit(_acc, _amount), do: {:error, :invalid}

  defp log(msg), do: msg
  def balance, do: 0

  defmodule Inner do
    defmacro m(a), do: a
  end

  defimpl String.Chars do
    def to_string(_), do: "acc"
  end
end

defimpl Enumerable, for: SampleBank.Ledger do
  def count(_), do: {:ok, 0}
end
"#;
        let o = StubSource.outline(Path::new("a.ex"), src);
        assert_eq!(o.modules.len(), 4);
        let m = &o.modules[0];
        assert_eq!(m.name, "SampleBank.Account");
        assert_eq!(m.line, 1);
        let names: Vec<_> = m
            .functions
            .iter()
            .map(|f| (f.name.as_str(), f.arity, f.clauses.len()))
            .collect();
        assert_eq!(names, [("deposit", 2, 2), ("log", 1, 1), ("balance", 0, 1)]);
        assert_eq!(
            m.functions[0].clauses[0].head,
            "def deposit(%{} = acc, amount) when amount > 0"
        );
        assert!(m.functions[1].kind.is_private());
        assert_eq!(o.modules[1].name, "SampleBank.Account.Inner");
        assert_eq!(o.modules[1].functions[0].kind, DefKind::Defmacro);
        assert_eq!(o.modules[2].name, "String.Chars.SampleBank.Account");
        assert_eq!(o.modules[3].name, "Enumerable.SampleBank.Ledger");
    }
}
