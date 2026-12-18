//! Human-readable dump of extracted facts: the golden-test format and a debugging aid.
//! Not a hot path (allocates freely).

use std::fmt::Write as _;

use crate::extract::{DepsDecl, FileSymbols, NONE, TestKind};
use crate::span::Span;

fn at(s: Span) -> String {
    // 1-based line:column, as editors display them.
    let mut o = String::new();
    let _ = write!(
        o,
        "{}:{}-{}:{}",
        s.start.line + 1,
        s.start.col + 1,
        s.end.line + 1,
        s.end.col + 1
    );
    o
}

fn text(src: &str, s: Span) -> &str {
    src.get(s.bytes()).unwrap_or("<invalid>")
}

/// Renders `symbols` (extracted from `src`) as indented text. Positions are 1-based
/// `line:column` ranges. Format is stable for golden files; change it only with them.
pub fn dump(src: &str, symbols: &FileSymbols) -> String {
    let mut o = String::new();
    let s = symbols;
    let depth = |mut m: u32| {
        let mut d = 0;
        while m != NONE {
            m = s.modules[m as usize].parent;
            d += 1;
        }
        d
    };
    for (mi, m) in s.modules.iter().enumerate() {
        let ind = "  ".repeat(depth(m.parent));
        let _ = write!(o, "{ind}{:?} {}", m.kind, text(src, m.name));
        if let Some(f) = m.impl_for {
            let _ = write!(o, " for {}", text(src, f));
        }
        let _ = writeln!(o, " @ {}", at(m.span));
        let ind = "  ".repeat(depth(m.parent) + 1);
        for a in s.attributes.iter().filter(|a| a.module == mi as u32) {
            let _ = writeln!(
                o,
                "{ind}@{} {}/{} @ {}",
                a.kind.keyword(),
                text(src, a.name),
                a.arity,
                at(a.span)
            );
        }
        for f in s.functions.iter().filter(|f| f.module == mi as u32) {
            let mut ar = String::new();
            if f.arity_min == f.arity_max {
                let _ = write!(ar, "{}", f.arity_max);
            } else {
                let _ = write!(ar, "{}..{}", f.arity_min, f.arity_max);
            }
            let _ = writeln!(
                o,
                "{ind}{} {}/{} ({:?}) @ {}",
                f.kind.keyword(),
                text(src, f.name),
                ar,
                f.kind.visibility(),
                at(f.span)
            );
            for c in s.clauses_of(f) {
                let mut flags = String::new();
                if c.has_guard {
                    flags.push_str(" guard");
                }
                if !c.has_body {
                    flags.push_str(" bodyless");
                }
                if c.defaults > 0 {
                    let _ = write!(flags, " defaults={}", c.defaults);
                }
                let _ = writeln!(
                    o,
                    "{ind}  clause/{} name@{}{flags} @ {}",
                    c.arity,
                    at(c.name),
                    at(c.span)
                );
            }
        }
    }
    if !s.tests.is_empty() {
        o.push_str("tests:\n");
        for t in &s.tests {
            let ind = if t.parent == NONE { "  " } else { "    " };
            let kind = match t.kind {
                TestKind::Describe => "describe",
                TestKind::Test => "test",
            };
            let mut flags = String::new();
            if t.interpolated {
                flags.push_str(" interpolated");
            }
            if !t.has_body {
                flags.push_str(" pending");
            }
            let module = if t.module == NONE {
                "-"
            } else {
                text(src, s.modules[t.module as usize].name)
            };
            let _ = writeln!(
                o,
                "{ind}{kind} {:?} in {module}{flags} @ {}",
                text(src, t.name),
                at(t.span)
            );
        }
    }
    for h in &s.heex {
        let _ = writeln!(o, "heex @ {} content {}", at(h.span), at(h.content));
    }
    match s.deps_decl {
        DepsDecl::Absent => {}
        DepsDecl::Literal { function, list } => {
            let _ = writeln!(o, "deps literal fn@{} list@{}", at(function), at(list));
            for d in &s.deps {
                let name = d.name.map_or("<not a package tuple>", |n| text(src, n));
                let _ = writeln!(o, "  dep {name} @ {}", at(d.span));
            }
        }
        DepsDecl::NotLiteral { function } => {
            let _ = writeln!(o, "deps not-literal fn@{}", at(function));
        }
    }
    let _ = writeln!(o, "errors={} missing={}", s.error_nodes, s.missing_nodes);
    o
}
