//! Refactoring engine (ticket C-19; ADRs 0540–0547).
//!
//! UI-independent: every refactoring is planned off the UI thread from the project's files
//! (unsaved editor text included) into a [`Plan`]: each file's text before and after, the
//! file moves, what "may also be affected" (macro-generated or dynamic uses, reported and
//! never edited), and the conflicts that refuse or warn. The preview shows the plan;
//! [`Plan::change_set`] is what Apply writes, through the C-17 change set, so one undo
//! restores every file and moves files back.
//!
//! - Rename: [`ModuleRename`] (with file moves and the test module), [`FunctionRename`]
//!   (all clauses, calls, captures, specs, imports, delegates, HEEx components),
//!   [`VariableRename`] (within its scope).
//! - Restructure: [`PipeToCall`], [`CallToPipe`], [`ExtractFunction`],
//!   [`InlineVariable`], [`ExtractAttribute`], [`IntroduceAlias`].
//!
//! The engine is our own, on tree-sitter-elixir and the workspace index: Expert 0.2.6 has
//! no rename (ADR 0540).

mod facts;
mod plan;
mod project;
mod rename_function;
mod rename_module;
mod restructure;
#[cfg(test)]
mod round_trip;
mod scope;
pub mod syntax;
#[cfg(test)]
mod testutil;
mod uses;

pub use plan::{Conflict, FileEdit, Focus, Note, Plan, Severity, Stats, Usage, UsageKind};
pub use project::{EXTENSIONS, Project, ScanStats, Source, is_elixir};
pub use rename_function::{FunctionRename, is_kernel};
pub use rename_module::{ModuleRename, conventional_move};
pub use restructure::{
    CallToPipe, ExtractAttribute, ExtractFunction, InlineVariable, IntroduceAlias, LINE_LENGTH,
    PipeToCall, VariableRename,
};

use std::ops::Range;

use ide_index::SymbolTable;

/// A refactoring to plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Rename a module.
    RenameModule(ModuleRename),
    /// Rename a function.
    RenameFunction(FunctionRename),
    /// Rename a variable.
    RenameVariable(VariableRename),
    /// Pipeline → nested calls.
    PipeToCall(PipeToCall),
    /// Nested calls → pipeline.
    CallToPipe(CallToPipe),
    /// Extract a function.
    ExtractFunction(ExtractFunction),
    /// Inline a variable.
    InlineVariable(InlineVariable),
    /// Extract a module attribute.
    ExtractAttribute(ExtractAttribute),
    /// Introduce an alias.
    IntroduceAlias(IntroduceAlias),
}

/// Plans `req` (blocking: run it on a worker). `table` is the workspace index, for names
/// taken in dependencies and for messages.
pub fn plan(req: &Request, project: &Project, table: Option<&SymbolTable>) -> Plan {
    match req {
        Request::RenameModule(r) => rename_module::plan(r, project, table),
        Request::RenameFunction(r) => rename_function::plan(r, project, table),
        Request::RenameVariable(r) => restructure::rename_variable(r, project),
        Request::PipeToCall(r) => restructure::pipe_to_call(r, project),
        Request::CallToPipe(r) => restructure::call_to_pipe(r, project),
        Request::ExtractFunction(r) => restructure::extract_function(r, project),
        Request::InlineVariable(r) => restructure::inline_variable(r, project),
        Request::ExtractAttribute(r) => restructure::extract_attribute(r, project),
        Request::IntroduceAlias(r) => restructure::introduce_alias(r, project),
    }
}

/// What a rename at the cursor would rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A module (its full name).
    Module(String),
    /// A function of a module, at one of its arities.
    Function {
        /// The defining module.
        module: String,
        /// The name.
        name: String,
        /// The arity at the cursor.
        arity: usize,
    },
    /// A variable.
    Variable {
        /// Its name.
        name: String,
        /// The occurrence at the cursor.
        range: Range<usize>,
    },
}

impl Target {
    /// The name to edit (`Accounts` of a module: the whole name is edited).
    pub fn name(&self) -> &str {
        match self {
            Target::Module(m) => m,
            Target::Function { name, .. } | Target::Variable { name, .. } => name,
        }
    }
}

/// What is at `offset` of `src`, for Rename. `table` resolves local calls to imported
/// modules. `Err`: why there is nothing to rename.
pub fn target_at(src: &str, offset: usize, table: Option<&SymbolTable>) -> Result<Target, String> {
    let tree = syntax::parse(src).ok_or("the file could not be parsed")?;
    if let Some(r) = restructure::variable_at(&tree, src, offset) {
        return Ok(Target::Variable {
            name: src[r.clone()].to_owned(),
            range: r,
        });
    }
    let tok = syntax::token_at(&tree, offset).ok_or("Place the cursor on a name")?;
    match tok.kind() {
        "alias" => {
            let f = facts::collect(&tree, src, &facts::Want::default());
            let r = f
                .refs
                .iter()
                .find(|r| r.range.start <= offset && offset <= r.range.end)
                .ok_or("Place the cursor on a module name")?;
            // On a segment of `Foo.Bar.Baz`: the module up to that segment.
            let seg_end = src[offset..r.range.end]
                .find('.')
                .map_or(r.range.end, |i| offset + i);
            let written = &src[r.range.start..seg_end];
            let cut = r.written.len() - written.len();
            let full = &r.full[..r.full.len() - cut];
            Ok(Target::Module(full.to_owned()))
        }
        "identifier" => {
            let name = syntax::text(tok, src);
            let f = facts::collect(
                &tree,
                src,
                &facts::Want {
                    function: Some(name.to_owned()),
                    ..Default::default()
                },
            );
            let hit = |r: &Range<usize>| r.start <= offset && offset <= r.end;
            if let Some(d) = f.defs.iter().find(|d| hit(&d.name_range)) {
                let module = f
                    .module_name(d.module)
                    .ok_or("The function is not inside a module")?;
                return Ok(Target::Function {
                    module: module.to_owned(),
                    name: name.to_owned(),
                    arity: d.arity,
                });
            }
            if let Some(s) = f.specs.iter().find(|s| hit(&s.name_range)) {
                let module = f.module_name(s.module).ok_or("Not inside a module")?;
                return Ok(Target::Function {
                    module: module.to_owned(),
                    name: name.to_owned(),
                    arity: s.arity,
                });
            }
            let c = f
                .calls
                .iter()
                .find(|c| hit(&c.name_range))
                .ok_or("Place the cursor on a module, function or variable name")?;
            if let Some(m) = &c.remote {
                return Ok(Target::Function {
                    module: m.clone(),
                    name: name.to_owned(),
                    arity: c.arity,
                });
            }
            let here = f.module_name(c.module);
            if let Some(m) = here
                && f.defs.iter().any(|d| {
                    d.name == name && f.module_name(d.module) == Some(m) && d.defines(c.arity)
                })
            {
                return Ok(Target::Function {
                    module: m.to_owned(),
                    name: name.to_owned(),
                    arity: c.arity,
                });
            }
            // Through an import in scope.
            for &i in c.imports.iter().rev() {
                let m = &f.imports[i as usize].module;
                let defined = table.is_none_or(|t| !t.lookup(m, name, c.arity as u8).is_empty());
                if defined {
                    return Ok(Target::Function {
                        module: m.clone(),
                        name: name.to_owned(),
                        arity: c.arity,
                    });
                }
            }
            Err(format!(
                "Cannot tell which module's {name}/{} this calls (an import a macro adds?): rename it at its definition",
                c.arity
            ))
        }
        _ => Err("Place the cursor on a module, function or variable name".into()),
    }
}

/// A refactoring offered at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Rename (module, function or variable).
    Rename,
    /// Pipeline → nested calls.
    PipeToCall,
    /// Nested calls → pipeline.
    CallToPipe,
    /// Extract a function.
    ExtractFunction,
    /// Inline a variable.
    InlineVariable,
    /// Extract a module attribute.
    ExtractAttribute,
    /// Introduce an alias.
    IntroduceAlias,
}

impl Kind {
    /// Every kind, in menu order.
    pub const ALL: [Kind; 7] = [
        Kind::Rename,
        Kind::ExtractFunction,
        Kind::ExtractAttribute,
        Kind::InlineVariable,
        Kind::IntroduceAlias,
        Kind::PipeToCall,
        Kind::CallToPipe,
    ];

    /// The menu label.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Rename => "Rename…",
            Kind::PipeToCall => "Convert Pipe to Nested Calls",
            Kind::CallToPipe => "Convert to Pipe",
            Kind::ExtractFunction => "Extract Function…",
            Kind::InlineVariable => "Inline Variable",
            Kind::ExtractAttribute => "Extract Module Attribute…",
            Kind::IntroduceAlias => "Introduce Alias",
        }
    }
}

/// Which refactorings apply at `selection` (a cursor when empty) of `src`, each with why
/// not when it does not (for disabled menu rows). Syntactic and quick (one parse).
pub fn available(src: &str, selection: Range<usize>) -> Vec<(Kind, Option<&'static str>)> {
    let Some(tree) = syntax::parse(src) else {
        return Kind::ALL
            .iter()
            .map(|k| (*k, Some("The file could not be parsed")))
            .collect();
    };
    let at = selection.start;
    let has_sel = !src[selection.clone()].trim().is_empty();
    let mut out = Vec::new();
    for k in Kind::ALL {
        let why: Option<&'static str> = match k {
            Kind::Rename => syntax::token_at(&tree, at)
                .filter(|t| matches!(t.kind(), "alias" | "identifier"))
                .is_none()
                .then_some("Place the cursor on a name"),
            Kind::PipeToCall => restructure::pipeline_at(&tree, src, at)
                .is_none()
                .then_some("No pipeline (|>) here"),
            Kind::CallToPipe => restructure::nested_call_at(&tree, src, at)
                .is_none()
                .then_some("No call with arguments here"),
            Kind::ExtractFunction => (!has_sel
                || restructure::selected(&tree, src, selection.clone()).is_none())
            .then_some("Select statements or an expression"),
            Kind::ExtractAttribute => {
                let r = selection.clone();
                let ok = has_sel
                    && restructure::selected(&tree, src, r).is_some_and(|s| match s {
                        restructure::Selected::Expression(e) => restructure::is_constant(e, src),
                        restructure::Selected::Statements(k) => {
                            k.len() == 1 && restructure::is_constant(k[0], src)
                        }
                    });
                (!ok).then_some("Select a literal")
            }
            Kind::InlineVariable => restructure::variable_at(&tree, src, at)
                .is_none()
                .then_some("Place the cursor on a variable"),
            Kind::IntroduceAlias => syntax::token_at(&tree, at)
                .filter(|t| t.kind() == "alias" && syntax::text(*t, src).contains('.'))
                .is_none()
                .then_some("Place the cursor on a qualified module name"),
        };
        out.push((k, why));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let src = "defmodule A.B do\n  import C\n  def f(x), do: g(x) |> A.B.f() |> h()\n  def h(y), do: y\nend\n";
        let at = |s: &str| src.find(s).unwrap();
        assert_eq!(
            target_at(src, at("B do"), None),
            Ok(Target::Module("A.B".into()))
        );
        assert_eq!(
            target_at(src, at("A.B do"), None),
            Ok(Target::Module("A".into()))
        );
        assert_eq!(
            target_at(src, at("f(x)"), None),
            Ok(Target::Function {
                module: "A.B".into(),
                name: "f".into(),
                arity: 1
            })
        );
        assert_eq!(
            target_at(src, at("h()"), None),
            Ok(Target::Function {
                module: "A.B".into(),
                name: "h".into(),
                arity: 1
            })
        );
        assert_eq!(
            target_at(src, at("g(x)"), None),
            Ok(Target::Function {
                module: "C".into(),
                name: "g".into(),
                arity: 1
            })
        );
        assert!(matches!(
            target_at(src, at("x), do"), None),
            Ok(Target::Variable { .. })
        ));
    }

    #[test]
    fn availability() {
        let src = "defmodule A do\n  def f(x), do: x |> g()\nend\n";
        let at = src.find("|>").unwrap();
        let a = available(src, at..at);
        assert!(a.contains(&(Kind::PipeToCall, None)));
        assert!(
            a.iter()
                .any(|(k, w)| *k == Kind::ExtractFunction && w.is_some())
        );
    }
}
