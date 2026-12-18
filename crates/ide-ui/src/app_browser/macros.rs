//! Definitions Expert reports that the syntactic index may not have (ADR 0423).
//!
//! Expert 0.2.6 answers `textDocument/documentSymbol` from the source alone (no
//! macro-generated entries), but its `workspace/symbol` store holds what compilation
//! produced: functions made by `unquote` in a `for`, by `use`, by a `defconst`-style
//! macro, `__struct__/0,1` from `defstruct`, and modules a macro defines, each located at
//! the macro call. An empty query lists every definition once the session sets
//! `workspaceSymbols.minQueryLength` to 0 (Expert's default is 2). [`parse`] keeps the
//! project's modules and functions; the model labels those the index does not know.

use std::path::{Path, PathBuf};

/// LSP `SymbolKind::Module`.
const KIND_MODULE: u64 = 2;
/// LSP `SymbolKind::Function`.
const KIND_FUNCTION: u64 = 12;

/// A module Expert knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpertModule {
    /// Full name.
    pub name: String,
    /// Where Expert locates it (for a macro-made module: the macro call).
    pub path: PathBuf,
    /// 0-based line.
    pub line: u32,
}

/// A function or macro Expert knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpertFunction {
    /// Full module name.
    pub module: String,
    /// Function name.
    pub name: String,
    /// Arity.
    pub arity: u8,
    /// Where Expert locates it.
    pub path: PathBuf,
    /// 0-based line.
    pub line: u32,
}

/// The project's definitions as Expert reports them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MacroFacts {
    /// Modules, in Expert's order.
    pub modules: Vec<ExpertModule>,
    /// Functions and macros, in Expert's order.
    pub functions: Vec<ExpertFunction>,
}

/// Parses a `workspace/symbol` answer (`SymbolInformation[]` or `WorkspaceSymbol[]`),
/// keeping entries in files under `root` but outside `deps/` and `_build/`.
pub fn parse(answer: &serde_json::Value, root: &Path) -> MacroFacts {
    let mut out = MacroFacts::default();
    let Some(entries) = answer.as_array() else {
        return out;
    };
    let deps = root.join("deps");
    let build = root.join("_build");
    for e in entries {
        let (Some(name), Some(kind)) = (e["name"].as_str(), e["kind"].as_u64()) else {
            continue;
        };
        if kind != KIND_MODULE && kind != KIND_FUNCTION {
            continue;
        }
        let loc = &e["location"];
        let Some(path) = loc["uri"].as_str().and_then(ide_lsp::uri::uri_to_path) else {
            continue;
        };
        if !path.starts_with(root) || path.starts_with(&deps) || path.starts_with(&build) {
            continue;
        }
        let line = loc["range"]["start"]["line"].as_u64().unwrap_or(0) as u32;
        if kind == KIND_MODULE {
            out.modules.push(ExpertModule {
                name: name.to_owned(),
                path,
                line,
            });
        } else if let Some((module, fun, arity)) = split_function(name) {
            out.functions.push(ExpertFunction {
                module: module.to_owned(),
                name: fun.to_owned(),
                arity,
                path,
                line,
            });
        }
    }
    out
}

/// `Mod.Sub.fun/2` → (`Mod.Sub`, `fun`, 2). Operators (`Kernel.<>/2`, `Mod../2`) split at
/// the last `.` before the name.
fn split_function(full: &str) -> Option<(&str, &str, u8)> {
    let (head, arity) = full.rsplit_once('/')?;
    let arity: u8 = arity.parse().ok()?;
    // The name is after the last `.` that follows a module segment (an uppercase letter
    // or digit before it): `Mod../2` keeps `.` as the name.
    let bytes = head.as_bytes();
    let mut split = None;
    for (i, b) in bytes.iter().enumerate().rev() {
        if *b == b'.' && i > 0 && i + 1 < bytes.len() && bytes[i - 1] != b'.' {
            split = Some(i);
            break;
        }
    }
    let i = split?;
    let (module, name) = (&head[..i], &head[i + 1..]);
    (!module.is_empty() && !name.is_empty()).then_some((module, name, arity))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn splits_names() {
        assert_eq!(
            split_function("SampleBank.GeneratedUser.alpha/0"),
            Some(("SampleBank.GeneratedUser", "alpha", 0))
        );
        assert_eq!(
            split_function("A.B.valid?/1"),
            Some(("A.B", "valid?", 1))
        );
        assert_eq!(split_function("A.<>/2"), Some(("A", "<>", 2)));
        assert_eq!(split_function("nodot/1"), None);
        assert_eq!(split_function("A.f/x"), None);
    }

    #[test]
    fn keeps_project_modules_and_functions() {
        let root = if cfg!(windows) {
            PathBuf::from(r"C:\p")
        } else {
            PathBuf::from("/p")
        };
        let uri = |rel: &str| ide_lsp::uri::path_to_uri(&root.join(rel));
        let answer = json!([
            {"name": "A", "kind": 2, "location": {"uri": uri("lib/a.ex"), "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}},
            {"name": "A.made/0", "kind": 12, "location": {"uri": uri("lib/a.ex"), "range": {"start": {"line": 4, "character": 2}, "end": {"line": 4, "character": 9}}}},
            {"name": "@attr", "kind": 14, "location": {"uri": uri("lib/a.ex"), "range": {"start": {"line": 2, "character": 2}, "end": {"line": 2, "character": 9}}}},
            {"name": "Dep.f/1", "kind": 12, "location": {"uri": uri("deps/dep/lib/dep.ex"), "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}}},
            {"name": "A", "kind": 23, "location": {"uri": uri("lib/a.ex"), "range": {"start": {"line": 3, "character": 2}, "end": {"line": 3, "character": 9}}}}
        ]);
        let f = parse(&answer, &root);
        assert_eq!(f.modules.len(), 1);
        assert_eq!(f.modules[0].name, "A");
        assert_eq!(
            f.functions,
            [ExpertFunction {
                module: "A".into(),
                name: "made".into(),
                arity: 0,
                path: root.join("lib/a.ex"),
                line: 4,
            }]
        );
        assert_eq!(parse(&json!(null), &root), MacroFacts::default());
    }
}
