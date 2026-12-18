//! Outline adapter: the only place the Application view gets its facts from.
//!
//! The view depends on [`OutlineSource`] and the plain data types below, never on a parser.
//! The source is [`IndexSource`], backed by `ide-index` (A-10): a per-thread
//! `ide_index::FileIndexer` parses each file and its `FileSymbols` (modules, grouped
//! functions, clauses) are mapped to the view's plain types here. Nothing else in `ide-ui`
//! knows about the index.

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
    /// Highest arity (with default arguments the function spans `arity_min..=arity`).
    pub arity: u32,
    /// Lowest arity.
    pub arity_min: u32,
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
    std::sync::Arc::new(IndexSource)
}

/// Outline via `ide-index` (structural index, ST-01).
pub struct IndexSource;

thread_local! {
    static INDEXER: std::cell::RefCell<Option<ide_index::FileIndexer>> =
        const { std::cell::RefCell::new(None) };
}

fn map_kind(k: ide_index::DefKind) -> DefKind {
    use ide_index::DefKind as K;
    match k {
        K::Def => DefKind::Def,
        K::Defp => DefKind::Defp,
        K::Defmacro => DefKind::Defmacro,
        K::Defmacrop => DefKind::Defmacrop,
        K::Defguard => DefKind::Defguard,
        K::Defguardp => DefKind::Defguardp,
        K::Defdelegate => DefKind::Defdelegate,
    }
}

impl OutlineSource for IndexSource {
    fn name(&self) -> &'static str {
        "ide-index (tree-sitter, syntactic)"
    }

    fn outline(&self, _path: &Path, text: &str) -> FileOutline {
        INDEXER.with(|cell| {
            let mut cell = cell.borrow_mut();
            let indexer = cell.get_or_insert_with(ide_index::FileIndexer::new);
            let syms = indexer.index(text.as_bytes());
            from_symbols(syms, text)
        })
    }
}

/// Outline of an open document's current parse (symbols must be fresh).
pub fn outline_of(parsed: &ide_index::ParsedFile) -> FileOutline {
    from_symbols(parsed.symbols(), parsed.text())
}

/// Full names of every module of `syms`, index-aligned with `syms.modules`: nested modules
/// are prefixed by their parent's name; `defimpl P, for: T` is `P.T`.
pub fn module_names(syms: &ide_index::FileSymbols, text: &str) -> Vec<String> {
    let slice = |sp: ide_index::Span| text.get(sp.bytes()).unwrap_or("");
    // Parents precede children, so a parent's full name is already built.
    let mut full_names: Vec<String> = Vec::with_capacity(syms.modules.len());
    for m in &syms.modules {
        let written = slice(m.name);
        let mut name = match (m.kind, full_names.get(m.parent as usize)) {
            (ide_index::ModuleKind::Impl, _) => written.to_owned(),
            (_, Some(parent)) if m.parent != ide_index::NONE => {
                [parent.as_str(), ".", written].concat()
            }
            _ => written.to_owned(),
        };
        if m.kind == ide_index::ModuleKind::Impl {
            // `defimpl Proto, for: Type` defines `Proto.Type`; without `for:` the type is the
            // enclosing module.
            let target = m
                .impl_for
                .map(slice)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .or_else(|| full_names.get(m.parent as usize).cloned());
            match target {
                Some(t) => {
                    name.push('.');
                    name.push_str(&t);
                }
                None => name.push_str(" (impl)"),
            }
        }
        full_names.push(name);
    }
    full_names
}

/// Where the cursor is, for the breadcrumb bar (C0: enclosing function and clause).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Crumbs {
    /// Full name of the innermost module.
    pub module: Option<String>,
    /// `describe` and `test` names (test files).
    pub tests: Vec<String>,
    /// `name/arity` of the innermost function and its kind.
    pub function: Option<(String, DefKind)>,
    /// The clause: 1-based number, the function's clause count, and its head.
    pub clause: Option<(u32, u32, String)>,
}

/// The breadcrumb for byte offset `byte` of an open document (symbols must be fresh).
pub fn crumbs(parsed: &ide_index::ParsedFile, byte: usize) -> Crumbs {
    let syms = parsed.symbols();
    let text = parsed.text();
    let e = syms.enclosing(byte as u32);
    let mut out = Crumbs::default();
    if let Some(m) = e.module {
        out.module = module_names(syms, text).into_iter().nth(m as usize);
    }
    for t in [e.describe, e.test].into_iter().flatten() {
        if let Some(t) = syms.tests.get(t as usize) {
            out.tests
                .push(text.get(t.name.bytes()).unwrap_or("").to_owned());
        }
    }
    if let Some(f) = e.function.and_then(|f| syms.functions.get(f as usize)) {
        let name = text.get(f.name.bytes()).unwrap_or("");
        let label = if f.arity_min < f.arity_max {
            [
                name,
                "/",
                &f.arity_min.to_string(),
                "..",
                &f.arity_max.to_string(),
            ]
            .concat()
        } else {
            [name, "/", &f.arity_max.to_string()].concat()
        };
        out.function = Some((label, map_kind(f.kind)));
        if let Some(ci) = e.clause
            && f.clause_count > 1
        {
            let c = &syms.clauses_of(f)[ci as usize];
            out.clause = Some((
                ci + 1,
                f.clause_count,
                clause_head(c.span.start_byte as usize, text),
            ));
        }
    }
    out
}

/// The outline of `syms` over `text` (any thread).
pub fn from_symbols(syms: &ide_index::FileSymbols, text: &str) -> FileOutline {
    let slice = |sp: ide_index::Span| text.get(sp.bytes()).unwrap_or("");
    let mut out = FileOutline::default();
    for (m, name) in syms.modules.iter().zip(module_names(syms, text)) {
        out.modules.push(ModuleItem {
            name,
            line: m.span.start.line,
            functions: Vec::new(),
        });
    }
    for f in &syms.functions {
        let Some(m) = out.modules.get_mut(f.module as usize) else {
            continue;
        };
        let clauses = syms
            .clauses_of(f)
            .iter()
            .map(|c| ClauseItem {
                line: c.span.start.line,
                head: clause_head(c.span.start_byte as usize, text),
            })
            .collect();
        m.functions.push(FunctionItem {
            name: slice(f.name).to_owned(),
            arity_min: u32::from(f.arity_min),
            arity: u32::from(f.arity_max),
            kind: map_kind(f.kind),
            clauses,
        });
    }
    out
}

fn clause_head(start: usize, text: &str) -> String {
    let rest = text.get(start..).unwrap_or("");
    let line = rest.lines().next().unwrap_or("").trim_end();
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
        let o = IndexSource.outline(Path::new("a.ex"), src);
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
        assert_eq!(m.functions[1].kind, DefKind::Defp);
        assert_eq!(o.modules[1].name, "SampleBank.Account.Inner");
        assert_eq!(o.modules[1].functions[0].kind, DefKind::Defmacro);
        assert_eq!(o.modules[2].name, "String.Chars.SampleBank.Account");
        assert_eq!(o.modules[3].name, "Enumerable.SampleBank.Ledger");
    }

    #[test]
    fn crumbs_name_module_function_and_clause() {
        let src = "defmodule Bank.Account do\n  defmodule Inner do\n    def f(0), do: :zero\n    def f(n) when n > 0 do\n      n - 1\n    end\n  end\n\n  defp g(a, b \\\\ 1), do: a + b\nend\n";
        let parsed = ide_index::ParsedFile::new(src);
        let at = |needle: &str| src.find(needle).unwrap();
        let c = crumbs(&parsed, at("n - 1"));
        assert_eq!(c.module.as_deref(), Some("Bank.Account.Inner"));
        assert_eq!(c.function, Some(("f/1".to_owned(), DefKind::Def)));
        let (n, of, head) = c.clause.unwrap();
        assert_eq!((n, of), (2, 2));
        assert!(head.starts_with("def f(n) when n > 0"), "{head}");
        let c = crumbs(&parsed, at("a + b"));
        assert_eq!(c.module.as_deref(), Some("Bank.Account"));
        assert_eq!(c.function, Some(("g/1..2".to_owned(), DefKind::Defp)));
        assert_eq!(c.clause, None);
        let c = crumbs(&parsed, 0);
        assert_eq!(c.module.as_deref(), Some("Bank.Account"));
        assert_eq!(c.function, None);
    }
}
