//! Per-module facts the HEEx rules resolve against (C-23; ADR 0894): aliases, imports and
//! `use`s, what each function's `quote` injects, function components with their `attr` and
//! `slot` declarations, and `embed_templates`.

use tree_sitter::Node;

use super::syntax::{
    Aliases, alias_lit, anon_call_name, args, atom_lit, bool_lit, call_name, do_block, kw_get,
    named, pos, string_lit, text, words,
};
use crate::span::Pos;

/// One `attr` declaration of a function component (or of a slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    /// Attribute name (`rows`).
    pub name: String,
    /// Type as written (`:list`, `Phoenix.HTML.FormField`, `:global`).
    pub ty: String,
    /// `required: true`.
    pub required: bool,
    /// Has a `default:`.
    pub default: Option<String>,
    /// `values:` as written.
    pub values: Option<String>,
    /// First line of `doc:`.
    pub doc: Option<String>,
    /// `include:` names of a `:global` attribute.
    pub include: Vec<String>,
    /// Where it is declared.
    pub at: Pos,
}

impl Attr {
    /// True for the `:global` catch-all (`attr :rest, :global`).
    pub fn is_global(&self) -> bool {
        self.ty == ":global"
    }
}

/// One `slot` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// Slot name (`inner_block`, `col`).
    pub name: String,
    /// `required: true`.
    pub required: bool,
    /// First line of `doc:`.
    pub doc: Option<String>,
    /// The slot's own attributes (`slot :col do attr :label, :string end`).
    pub attrs: Vec<Attr>,
    /// Where it is declared.
    pub at: Pos,
}

/// A function component: a one-argument function, with the declarations above it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Function name.
    pub name: String,
    /// `defp`.
    pub private: bool,
    /// Where the function's name is.
    pub at: Pos,
    /// Declared attributes, in order.
    pub attrs: Vec<Attr>,
    /// Declared slots, in order.
    pub slots: Vec<Slot>,
}

impl Component {
    /// True if Phoenix checks calls to it (it declares an attribute or a slot).
    pub fn declared(&self) -> bool {
        !self.attrs.is_empty() || !self.slots.is_empty()
    }

    /// The `:global` attribute, if declared.
    pub fn global(&self) -> Option<&Attr> {
        self.attrs.iter().find(|a| a.is_global())
    }
}

/// What a `use`d module's `quote` brings into the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Injects {
    /// `import X` inside the quote (aliases as written in the defining module, expanded).
    pub imports: Vec<String>,
    /// `alias X` inside the quote (short, full).
    pub aliases: Vec<(String, String)>,
    /// `use X[, :which]` inside the quote.
    pub uses: Vec<(String, Option<String>)>,
    /// `unquote(name())` calls: other functions of this module whose quotes are spliced in.
    pub splices: Vec<String>,
}

/// One module's facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleFacts {
    /// Full module name.
    pub name: String,
    /// Where `defmodule` names it.
    pub at: Pos,
    /// Lines the module spans (0-based, inclusive).
    pub lines: (u32, u32),
    /// The module's own aliases.
    pub aliases: Aliases,
    /// `import X` at module level.
    pub imports: Vec<String>,
    /// `use X[, :which]` at module level.
    pub uses: Vec<(String, Option<String>)>,
    /// Per function (by name): what a `quote` in it injects. `__using__` is listed as such.
    pub quotes: Vec<(String, Injects)>,
    /// `__using__` dispatches on its argument (`apply(__MODULE__, which, [])`), the shape
    /// `use MyAppWeb, :html` relies on.
    pub using_dispatch: bool,
    /// One-argument functions (components), with their declarations.
    pub components: Vec<Component>,
    /// Every function name defined (sorted, deduplicated), for changeset links.
    pub functions: Vec<(String, Pos)>,
    /// `embed_templates "pattern"` (pattern as written).
    pub templates: Vec<String>,
}

/// Collects a module body's facts (`block` is the `do_block` of its `defmodule`).
pub(crate) fn module_facts(
    name: String,
    at: Pos,
    def: Node<'_>,
    block: Node<'_>,
    src: &[u8],
) -> ModuleFacts {
    let mut m = ModuleFacts {
        name,
        at,
        lines: (
            def.start_position().row as u32,
            def.end_position().row as u32,
        ),
        ..ModuleFacts::default()
    };
    let mut pending_attrs: Vec<Attr> = Vec::new();
    let mut pending_slots: Vec<Slot> = Vec::new();
    for n in named(block) {
        let call = call_name(n, src)
            .or_else(|| anon_call_name(n, src).filter(|c| *c == "attr" || *c == "slot"));
        let Some(call) = call else {
            continue;
        };
        match call {
            "alias" => m.aliases.add_call(n, src),
            "import" => {
                if let Some(x) = args(n).pos.first().and_then(|x| alias_lit(*x, src)) {
                    let full = m.aliases.expand(x);
                    m.imports.push(full);
                }
            }
            "use" => {
                let a = args(n);
                if let Some(x) = a.pos.first().and_then(|x| alias_lit(*x, src)) {
                    let which = a
                        .pos
                        .get(1)
                        .and_then(|w| atom_lit(*w, src))
                        .map(str::to_owned);
                    m.uses.push((m.aliases.expand(x), which));
                }
            }
            "attr" => {
                if let Some(a) = attr(n, src) {
                    pending_attrs.push(a);
                }
            }
            "slot" => {
                if let Some(s) = slot(n, src) {
                    pending_slots.push(s);
                }
            }
            "embed_templates" => {
                if let Some(p) = args(n).pos.first().and_then(|p| string_lit(*p, src)) {
                    m.templates.push(p);
                }
            }
            "def" | "defp" | "defmacro" | "defmacrop" => {
                let Some((fname, fpos, arity)) = head(n, src) else {
                    continue;
                };
                if call != "defmacro" && call != "defmacrop" && arity == 1 {
                    let attrs = std::mem::take(&mut pending_attrs);
                    let slots = std::mem::take(&mut pending_slots);
                    match m.components.iter_mut().find(|c| c.name == fname) {
                        // A later clause: declarations belong to the first.
                        Some(c) => {
                            c.attrs.extend(attrs);
                            c.slots.extend(slots);
                        }
                        None => m.components.push(Component {
                            name: fname.clone(),
                            private: call == "defp",
                            at: fpos,
                            attrs,
                            slots,
                        }),
                    }
                } else {
                    pending_attrs.clear();
                    pending_slots.clear();
                }
                if fname == "__using__" && contains_apply_module(n, src) {
                    m.using_dispatch = true;
                }
                let mut inj = Injects::default();
                if let Some(b) = do_block(n).or_else(|| do_keyword(n, src)) {
                    collect_quotes(b, src, &m.aliases, &mut inj, false, 0);
                }
                if !(inj.imports.is_empty()
                    && inj.aliases.is_empty()
                    && inj.uses.is_empty()
                    && inj.splices.is_empty())
                {
                    m.quotes.push((fname.clone(), inj));
                }
                m.functions.push((fname, fpos));
            }
            _ => {}
        }
    }
    m.functions.sort();
    m.functions.dedup_by(|a, b| a.0 == b.0);
    m
}

/// `def name(args)` → (name, position of the name, arity).
fn head(def: Node<'_>, src: &[u8]) -> Option<(String, Pos, usize)> {
    let a = args(def);
    let mut h = *a.pos.first()?;
    // `def f(x) when …`
    if h.kind() == "binary_operator" {
        h = h.child_by_field_name("left")?;
    }
    match h.kind() {
        "call" => {
            let t = h.child_by_field_name("target")?;
            let arity = args(h).pos.len() + usize::from(args(h).kw.is_some());
            Some((text(t, src).to_owned(), pos(t), arity))
        }
        "identifier" => Some((text(h, src).to_owned(), pos(h), 0)),
        _ => None,
    }
}

/// The body of `def f(x), do: expr`.
fn do_keyword<'t>(def: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let a = args(def);
    kw_get(a.kw, src, "do")
}

fn contains_apply_module(n: Node<'_>, src: &[u8]) -> bool {
    let t = text(n, src);
    t.contains("apply(__MODULE__") || t.contains("apply __MODULE__")
}

/// Walks a function body for `quote do … end` and records what it injects.
fn collect_quotes(
    n: Node<'_>,
    src: &[u8],
    aliases: &Aliases,
    out: &mut Injects,
    inside: bool,
    depth: u32,
) {
    if depth > 12 {
        return;
    }
    if let Some(name) = call_name(n, src) {
        if name == "quote" {
            if let Some(b) = do_block(n) {
                for x in named(b) {
                    collect_quotes(x, src, aliases, out, true, depth + 1);
                }
            }
            return;
        }
        if inside {
            match name {
                "import" => {
                    if let Some(x) = args(n).pos.first().and_then(|x| alias_lit(*x, src)) {
                        out.imports.push(aliases.expand(x));
                    }
                    return;
                }
                "alias" => {
                    let mut local = Aliases::default();
                    local.pairs.clone_from(&aliases.pairs);
                    let before = local.pairs.len();
                    local.add_call(n, src);
                    out.aliases.extend(local.pairs.drain(before..));
                    return;
                }
                "use" => {
                    let a = args(n);
                    if let Some(x) = a.pos.first().and_then(|x| alias_lit(*x, src)) {
                        let which = a
                            .pos
                            .get(1)
                            .and_then(|w| atom_lit(*w, src))
                            .map(str::to_owned);
                        out.uses.push((aliases.expand(x), which));
                    }
                    return;
                }
                "unquote" => {
                    if let Some(f) = args(n).pos.first()
                        && f.kind() == "call"
                        && let Some(fname) = call_name(*f, src)
                    {
                        out.splices.push(fname.to_owned());
                    }
                    return;
                }
                _ => {}
            }
        }
    }
    for c in named(n) {
        collect_quotes(c, src, aliases, out, inside, depth + 1);
    }
}

fn attr_common<'t>(n: Node<'t>, src: &[u8]) -> Option<(String, Option<Node<'t>>, Vec<Node<'t>>)> {
    let a = args(n);
    let name = a.pos.first().and_then(|x| atom_lit(*x, src))?.to_owned();
    Some((name, a.kw, a.pos))
}

fn doc_line(v: Option<Node<'_>>, src: &[u8]) -> Option<String> {
    let v = v?;
    let s = string_lit(v, src).unwrap_or_else(|| {
        // Heredocs and sigils: their text without the delimiters.
        text(v, src)
            .trim_matches(|c| c == '"' || c == '~' || c == 'S' || c == 's')
            .to_owned()
    });
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// `attr :name, :type, opts`.
pub(crate) fn attr(n: Node<'_>, src: &[u8]) -> Option<Attr> {
    let (name, kw, pos_args) = attr_common(n, src)?;
    let ty = pos_args
        .get(1)
        .map(|t| text(*t, src).to_owned())
        .unwrap_or_default();
    Some(Attr {
        name,
        ty,
        required: kw_get(kw, src, "required").and_then(|v| bool_lit(v, src)) == Some(true),
        default: kw_get(kw, src, "default").map(|v| text(v, src).to_owned()),
        values: kw_get(kw, src, "values").map(|v| text(v, src).to_owned()),
        doc: doc_line(kw_get(kw, src, "doc"), src),
        include: kw_get(kw, src, "include")
            .and_then(|v| words(v, src))
            .unwrap_or_default(),
        at: pos(n),
    })
}

/// `slot :name, opts [do attr … end]`.
pub(crate) fn slot(n: Node<'_>, src: &[u8]) -> Option<Slot> {
    let (name, kw, _) = attr_common(n, src)?;
    let mut attrs = Vec::new();
    if let Some(b) = do_block(n) {
        for x in named(b) {
            if call_name(x, src) == Some("attr")
                && let Some(a) = attr(x, src)
            {
                attrs.push(a);
            }
        }
    }
    Some(Slot {
        name,
        required: kw_get(kw, src, "required").and_then(|v| bool_lit(v, src)) == Some(true),
        doc: doc_line(kw_get(kw, src, "doc"), src),
        attrs,
        at: pos(n),
    })
}
