//! Variables of one file and what each use refers to (ADR 0542).
//!
//! Elixir's rules, as the compiler applies them:
//! - a clause (`def` head, `fn`/`case`/`receive`/`with … else`/`rescue` clause) binds the
//!   variables of its pattern for its guard and body; `=` and `<-` bind their left side;
//! - a binding takes effect after the match it is in (`x = x + 1` reads the old `x`);
//! - blocks (`do … end` of `if`, `case`, `for`, …, `quote`) and clauses are scopes: what
//!   they bind stays inside; a pinned `^x` is a use; the default of `x \\ 1`, a guard, a
//!   `cond` condition and a `receive … after` timeout are expressions, not patterns.
//!
//! Each use resolves to the latest binding of its name that is in effect, innermost scope
//! first. Two occurrences are the same variable when they are bindings of one scope or
//! uses resolving to those bindings (rebinding keeps the variable, as IntelliJ treats it).

use std::ops::Range;

use tree_sitter::{Node, Tree};

use crate::syntax::{self, field, op, text};

/// One occurrence of a variable.
#[derive(Clone, Debug)]
pub(crate) struct VarOcc {
    pub range: Range<usize>,
    /// In a pattern (it binds), not a use.
    pub binding: bool,
    /// Bindings: where they take effect (the end of their match).
    pub effect: usize,
    /// The innermost scope.
    pub scope: u32,
}

/// A scope: a clause, a block, a `for`/`with`, a `quote`, the file.
#[derive(Clone, Debug)]
pub(crate) struct Scope {
    pub range: Range<usize>,
    pub parent: Option<u32>,
}

/// The variables of a file.
#[derive(Debug, Default)]
pub(crate) struct Vars {
    pub occ: Vec<VarOcc>,
    pub scopes: Vec<Scope>,
}

/// Whether `n` (an `identifier`) is a variable, not a function, attribute or field name.
pub(crate) fn is_variable(n: Node, src: &str) -> bool {
    if n.kind() != "identifier" {
        return false;
    }
    let t = text(n, src);
    if t == "_" || t.starts_with("__") || !syntax::is_variable_name(t) {
        return false;
    }
    let Some(p) = n.parent() else {
        return true;
    };
    let is = |f: &str| field(p, f).is_some_and(|x| x.id() == n.id());
    match p.kind() {
        "call" => !is("target"),
        "dot" => !is("right"),
        "unary_operator" => op(p, src) != "@",
        "binary_operator" if op(p, src) == "/" => {
            // `&f/2` names a function.
            !(is("left")
                && p.parent()
                    .is_some_and(|g| g.kind() == "unary_operator" && op(g, src) == "&"))
        }
        "arguments" => {
            // `def f` (no parentheses): the name is the first argument of `def`.
            let call = p.parent();
            let def = call.is_some_and(|c| {
                matches!(
                    syntax::call_name(c, src),
                    "def"
                        | "defp"
                        | "defmacro"
                        | "defmacrop"
                        | "defguard"
                        | "defguardp"
                        | "defdelegate"
                )
            });
            !(def && p.named_child(0).is_some_and(|f| f.id() == n.id()))
        }
        _ => true,
    }
}

fn def_kind(name: &str) -> bool {
    matches!(
        name,
        "def" | "defp" | "defmacro" | "defmacrop" | "defguard" | "defguardp" | "defn" | "defnp"
    )
}

struct Walk<'s> {
    src: &'s str,
    out: Vars,
    scope: u32,
}

impl Vars {
    /// Collects the variables of `tree`.
    pub fn collect(tree: &Tree, src: &str) -> Vars {
        let root = tree.root_node();
        let mut w = Walk {
            src,
            out: Vars::default(),
            scope: 0,
        };
        w.out.scopes.push(Scope {
            range: root.byte_range(),
            parent: None,
        });
        w.visit(root, None);
        w.out
    }

    /// The occurrence covering `offset` (or ending at it).
    pub fn at(&self, offset: usize) -> Option<usize> {
        self.occ
            .iter()
            .position(|o| o.range.start <= offset && offset < o.range.end)
            .or_else(|| self.occ.iter().position(|o| o.range.end == offset))
    }

    /// Whether scope `a` is `b` or encloses it.
    pub fn encloses(&self, a: u32, mut b: u32) -> bool {
        loop {
            if a == b {
                return true;
            }
            match self.scopes[b as usize].parent {
                Some(p) => b = p,
                None => return false,
            }
        }
    }

    /// The binding a use refers to (a binding refers to itself); `None`: unbound.
    pub fn resolve(&self, i: usize, src: &str) -> Option<usize> {
        let o = &self.occ[i];
        if o.binding {
            return Some(i);
        }
        let name = &src[o.range.clone()];
        self.binding_of(name, o.scope, o.range.start, src)
    }

    /// The binding of `name` in effect at `at` from scope `scope`.
    pub fn binding_of(&self, name: &str, scope: u32, at: usize, src: &str) -> Option<usize> {
        let mut s = Some(scope);
        while let Some(sc) = s {
            let best = self
                .occ
                .iter()
                .enumerate()
                .filter(|(_, b)| {
                    b.binding && b.scope == sc && b.effect <= at && &src[b.range.clone()] == name
                })
                .max_by_key(|(_, b)| b.effect)
                .map(|(j, _)| j);
            if best.is_some() {
                return best;
            }
            s = self.scopes[sc as usize].parent;
        }
        None
    }

    /// Every occurrence of the variable occurrence `i` is (see the module docs).
    pub fn same_variable(&self, i: usize, src: &str) -> Vec<usize> {
        let Some(b) = self.resolve(i, src) else {
            return Vec::new();
        };
        let scope = self.occ[b].scope;
        let name = &src[self.occ[i].range.clone()];
        (0..self.occ.len())
            .filter(|&j| {
                let o = &self.occ[j];
                if &src[o.range.clone()] != name {
                    return false;
                }
                if o.binding {
                    o.scope == scope
                } else {
                    self.resolve(j, src)
                        .is_some_and(|r| self.occ[r].scope == scope)
                }
            })
            .collect()
    }
}

impl<'s> Walk<'s> {
    fn push_scope(&mut self, n: Node) -> u32 {
        self.out.scopes.push(Scope {
            range: n.byte_range(),
            parent: Some(self.scope),
        });
        let id = (self.out.scopes.len() - 1) as u32;
        std::mem::replace(&mut self.scope, id)
    }

    fn children(&mut self, n: Node, pat: Option<usize>) {
        let mut c = n.walk();
        let kids: Vec<Node> = n.children(&mut c).collect();
        for k in kids {
            self.visit(k, pat);
        }
    }

    /// `pat`: inside a pattern whose bindings take effect at that offset.
    fn visit(&mut self, n: Node, pat: Option<usize>) {
        let src = self.src;
        match n.kind() {
            "identifier" => {
                if is_variable(n, src) {
                    self.out.occ.push(VarOcc {
                        range: n.byte_range(),
                        binding: pat.is_some(),
                        effect: pat.unwrap_or(0),
                        scope: self.scope,
                    });
                }
            }
            "unary_operator" if op(n, src) == "^" => {
                if let Some(o) = field(n, "operand") {
                    self.visit(o, None);
                }
            }
            "unary_operator" if op(n, src) == "@" => {
                // `@attr value`: the value is an expression.
                if let Some(o) = field(n, "operand")
                    && o.kind() == "call"
                {
                    for a in syntax::args(o) {
                        self.visit(a, None);
                    }
                }
            }
            "binary_operator" => self.binop(n, pat),
            "stab_clause" => self.stab(n),
            "call" => self.call(n, pat),
            "do_block" | "else_block" | "rescue_block" | "catch_block" | "after_block" => {
                let prev = self.push_scope(n);
                self.children(n, None);
                self.scope = prev;
            }
            // Keys are not variables; strings hold none (interpolations do).
            "keyword" | "quoted_keyword" | "comment" => {}
            _ => self.children(n, pat),
        }
    }

    fn binop(&mut self, n: Node, pat: Option<usize>) {
        let src = self.src;
        let (l, r) = (field(n, "left"), field(n, "right"));
        match op(n, src) {
            "=" if pat.is_none() => {
                let eff = n.end_byte();
                if let Some(r) = r {
                    self.visit(r, None);
                }
                if let Some(l) = l {
                    self.visit(l, Some(eff));
                }
            }
            "<-" if pat.is_none() => {
                let eff = n.end_byte();
                if let Some(r) = r {
                    self.visit(r, None);
                }
                if let Some(l) = l {
                    self.visit(l, Some(eff));
                }
            }
            "when" if pat.is_some() => {
                if let Some(l) = l {
                    self.visit(l, pat);
                }
                if let Some(r) = r {
                    self.visit(r, None);
                }
            }
            "\\\\" if pat.is_some() => {
                if let Some(l) = l {
                    self.visit(l, pat);
                }
                if let Some(r) = r {
                    self.visit(r, None);
                }
            }
            _ => self.children(n, pat),
        }
    }

    fn stab(&mut self, n: Node) {
        let src = self.src;
        // `cond` conditions and `after` timeouts are expressions.
        let expr_left = n.parent().is_some_and(|p| {
            p.kind() == "after_block"
                || (p.kind() == "do_block"
                    && p.parent()
                        .is_some_and(|c| syntax::call_name(c, src) == "cond"))
        });
        let prev = self.push_scope(n);
        if let Some(l) = field(n, "left") {
            let eff = l.end_byte();
            self.visit(l, (!expr_left).then_some(eff));
        }
        if let Some(r) = field(n, "right") {
            self.visit(r, None);
        }
        self.scope = prev;
    }

    fn call(&mut self, n: Node, pat: Option<usize>) {
        let src = self.src;
        let name = syntax::call_name(n, src);
        if def_kind(name) {
            let prev = self.push_scope(n);
            let a = syntax::args(n);
            if let Some(&first) = a.first() {
                let (head, guard) = if first.kind() == "binary_operator" && op(first, src) == "when"
                {
                    (field(first, "left"), field(first, "right"))
                } else {
                    (Some(first), None)
                };
                if let Some(h) = head {
                    let eff = h.end_byte();
                    if h.kind() == "call" {
                        for x in syntax::args(h) {
                            self.visit(x, Some(eff));
                        }
                    }
                }
                if let Some(g) = guard {
                    self.visit(g, None);
                }
            }
            for k in a.iter().skip(1) {
                self.visit(*k, None);
            }
            // The body is the clause's scope: a rebinding there is the same variable.
            if let Some(b) = syntax::do_block(n) {
                self.children(b, None);
            }
            self.scope = prev;
            return;
        }
        match name {
            "for" | "with" | "quote" => {
                let prev = self.push_scope(n);
                for a in syntax::args(n) {
                    self.visit(a, None);
                }
                if let Some(b) = syntax::do_block(n) {
                    self.children(b, None);
                }
                self.scope = prev;
            }
            _ => self.children(n, pat),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(src: &str, at: &str, nth: usize) -> Vec<&'static str> {
        let tree = syntax::parse(src).unwrap();
        let v = Vars::collect(&tree, src);
        let off = src.match_indices(at).nth(nth).unwrap().0;
        let i = v.at(off).unwrap();
        let mut out: Vec<&'static str> = Vec::new();
        for j in v.same_variable(i, src) {
            let (l, c) = syntax::line_col(src, v.occ[j].range.start);
            out.push(Box::leak(format!("{}:{}", l + 1, c + 1).into_boxed_str()));
        }
        out
    }

    #[test]
    fn rebinding_shadowing_pins_and_guards() {
        let src = "defmodule M do
  def f(x, y \\\\ 1) when x > 0 do
    x = x + 1
    g = fn x -> x end
    case y do
      ^x -> x
      {x, _} -> x
    end
    for x <- [x], do: x
    g.(x)
  end
end
";
        // `x` of the head: its uses, the rebinding and the uses after it; not the `fn`'s
        // or the case clause's or the comprehension's own `x`.
        let mut got = same(src, "x", 0);
        got.sort_by_key(|p| {
            let (l, c) = p.split_once(':').unwrap();
            (l.parse::<u32>().unwrap(), c.parse::<u32>().unwrap())
        });
        assert_eq!(
            got,
            ["2:9", "2:25", "3:5", "3:9", "6:8", "6:13", "9:15", "10:8"]
        );
        // The `fn`'s parameter.
        let off = src.find("fn x").unwrap() + 3;
        let tree = syntax::parse(src).unwrap();
        let v = Vars::collect(&tree, src);
        let i = v.at(off).unwrap();
        assert_eq!(v.same_variable(i, src).len(), 2);
    }

    #[test]
    fn names_that_are_not_variables() {
        let src = "defmodule M do\n  @a 1\n  def f, do: {@a, &f/0, x.y, g(1)}\nend\n";
        let tree = syntax::parse(src).unwrap();
        let v = Vars::collect(&tree, src);
        let names: Vec<&str> = v.occ.iter().map(|o| &src[o.range.clone()]).collect();
        assert_eq!(names, ["x"]);
    }
}
