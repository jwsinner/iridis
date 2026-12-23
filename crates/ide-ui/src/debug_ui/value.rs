//! Variable values as a lazy tree in Elixir syntax (DBG-10; ADR 0553).
//!
//! The engine sends each variable as an Elixir `inspect` preview (≤ 480 bytes, `limit: 20`;
//! `docs/debug-protocol.md`). This module reads those previews as Elixir terms — structs,
//! maps, keyword lists, lists, tuples, bitstrings, opaque `#Name<…>` values — one level at a
//! time: a node's children are scanned only when it is expanded, so opening a large value
//! costs one pass over its own text and nothing is parsed ahead of the user.
//!
//! [`VarTree`] keeps the nodes in an arena and the visible rows as a flat list of node
//! indices, rebuilt only on expand and collapse; the panel draws it with a `uniform_list`, so
//! a value with 10,000 elements lays out only the rows on screen. When the engine can page
//! a frame's variables itself, a node's children would come from the engine instead
//! ([`Children::Remote`]) and the tree, rows and drawing stay the same. Console results and
//! watch values do not come through here: their answers carry a term, which opens as the
//! inspector's lazy tree ([`super::result_tree`], DBG-13; ADR 0652).

use std::ops::Range;
use std::sync::Arc;

/// What a value is, from its preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `%Plug.Conn{…}`: the struct's module.
    Struct(Box<str>),
    /// `%{…}`.
    Map,
    /// `[a: 1, b: 2]`.
    Keyword,
    /// `[…]`.
    List,
    /// `{…}`.
    Tuple,
    /// `<<1, 2>>`.
    Bitstring,
    /// `#PID<0.1.2>`, `#MapSet<[…]>`, `#Function<…>`: the name.
    Opaque(Box<str>),
    /// `"…"`.
    String,
    /// `~c"…"`, `'…'`.
    Charlist,
    /// `~U[…]`, `~r/…/`.
    Sigil,
    /// `42`, `-1.5e3`.
    Number,
    /// `:ok`, `true`, `nil`, `Shop.Catalog`.
    Atom,
    /// `...`: the preview's limit cut the rest.
    Elided,
    /// Anything else (`<large term, 120000 words>`, `*****`).
    Other,
}

impl Kind {
    /// Whether the value has children to open.
    pub fn is_container(&self) -> bool {
        matches!(
            self,
            Kind::Struct(_)
                | Kind::Map
                | Kind::Keyword
                | Kind::List
                | Kind::Tuple
                | Kind::Bitstring
                | Kind::Opaque(_)
        )
    }
}

/// One entry of a container: `key: value`, `key => value`, or a bare element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The key's text (keyword and struct fields without the colon), if any.
    pub key: Option<Range<usize>>,
    /// The key was written `k => v` (a map key of any type).
    pub arrow: bool,
    /// The value's text.
    pub value: Range<usize>,
}

/// The inner text of a container (between its brackets) and whether its closing bracket is
/// missing (the preview was cut inside it).
fn inner(text: &str, r: Range<usize>, kind: &Kind) -> (Range<usize>, bool) {
    let s = &text[r.clone()];
    let open = match kind {
        Kind::Struct(name) => 2 + name.len(),
        Kind::Map => 2,
        Kind::Keyword | Kind::List | Kind::Tuple => 1,
        Kind::Bitstring => 2,
        Kind::Opaque(name) => 2 + name.len(),
        _ => return (r.start..r.start, false),
    };
    let close = match kind {
        Kind::Bitstring => ">>",
        Kind::Opaque(_) => ">",
        Kind::Keyword | Kind::List => "]",
        _ => "}",
    };
    let body = s.get(open.min(s.len())..).unwrap_or("");
    let start = r.start + open.min(s.len());
    let (len, cut) = match body.strip_suffix(close) {
        Some(stripped) => (stripped.len(), false),
        None => (body.len(), true),
    };
    if matches!(kind, Kind::Opaque(_)) {
        // `#MapSet<[1, 2]>`: the opaque value's list is its content; `#PID<0.1.2>` has none.
        let b = &body[..len];
        return match b.strip_prefix('[') {
            Some(rest) => match rest.strip_suffix(']') {
                Some(x) => (start + 1..start + 1 + x.len(), cut),
                None => (start + 1..start + len, true),
            },
            None => (start..start, false),
        };
    }
    (start..start + len, cut)
}

/// Reads the kind of the value in `text[r]` (trimmed).
pub fn kind_of(text: &str, r: Range<usize>) -> Kind {
    let s = text[r].trim();
    let b = s.as_bytes();
    match b.first() {
        None => Kind::Other,
        Some(b'%') if b.get(1) == Some(&b'{') => Kind::Map,
        Some(b'%') => match s.find('{') {
            Some(i) if i > 1 && is_alias(&s[1..i]) => Kind::Struct(s[1..i].into()),
            _ => Kind::Other,
        },
        Some(b'[') => {
            if first_is_keyword(s) {
                Kind::Keyword
            } else {
                Kind::List
            }
        }
        Some(b'{') => Kind::Tuple,
        Some(b'<') if s.starts_with("<<") => Kind::Bitstring,
        Some(b'#') => match s.find('<') {
            Some(i) if i > 1 => Kind::Opaque(s[1..i].into()),
            _ => Kind::Other,
        },
        Some(b'"') => Kind::String,
        Some(b'\'') => Kind::Charlist,
        Some(b'~') if s.starts_with("~c") => Kind::Charlist,
        Some(b'~') => Kind::Sigil,
        Some(b'.') if s == "..." => Kind::Elided,
        Some(c) if c.is_ascii_digit() => Kind::Number,
        Some(b'-') if b.get(1).is_some_and(u8::is_ascii_digit) => Kind::Number,
        Some(b':') => Kind::Atom,
        _ if matches!(s, "true" | "false" | "nil") || is_alias(s) => Kind::Atom,
        _ => Kind::Other,
    }
}

fn is_alias(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|p| {
            p.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

/// `[a: 1]`, `["a b": 1]`: the first element is `key: value`.
fn first_is_keyword(s: &str) -> bool {
    let body = &s[1..];
    let body = body.trim_start();
    let b = body.as_bytes();
    if b.first() == Some(&b'"') {
        return skip_string(b, 0).is_some_and(|e| b.get(e) == Some(&b':'));
    }
    let n = b
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'?' | b'!'))
        .count();
    n > 0 && b.get(n) == Some(&b':') && b.get(n + 1) == Some(&b' ')
}

/// The end (exclusive) of the string or charlist starting at `i` (its quote), or `None` if
/// it is not closed.
fn skip_string(b: &[u8], i: usize) -> Option<usize> {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// The entries of the container `text[r]` of kind `kind`, at most `max` (the rest are
/// counted in the second value). One pass over the container's text.
pub fn entries(text: &str, r: Range<usize>, kind: &Kind, max: usize) -> (Vec<Entry>, usize) {
    let (body, _cut) = inner(text, r, kind);
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut extra = 0usize;
    let mut depth = 0i32;
    let mut start = body.start;
    let mut key_end: Option<(usize, usize, bool)> = None; // (key end, value start, arrow)
    let mut i = body.start;
    let mut push = |s: usize, e: usize, key: Option<(usize, usize, bool)>, out: &mut Vec<Entry>| {
        let (s, e) = trim(b, s, e);
        if s >= e {
            return;
        }
        if out.len() >= max {
            extra += 1;
            return;
        }
        let entry = match key {
            Some((ke, vs, arrow)) if ke > s && vs <= e => {
                let (ks, ke) = trim(b, s, ke);
                let (vs, ve) = trim(b, vs, e);
                Entry {
                    key: Some(ks..ke),
                    arrow,
                    value: vs..ve,
                }
            }
            _ => Entry {
                key: None,
                arrow: false,
                value: s..e,
            },
        };
        out.push(entry);
    };
    while i < body.end {
        match b[i] {
            b'"' | b'\'' => {
                i = skip_string(b, i).unwrap_or(body.end).min(body.end);
                continue;
            }
            b'{' | b'[' | b'(' => depth += 1,
            b'<' if b.get(i + 1) == Some(&b'<') => {
                depth += 1;
                i += 2;
                continue;
            }
            b'>' if b.get(i + 1) == Some(&b'>') && depth > 0 => {
                depth -= 1;
                i += 2;
                continue;
            }
            // `#PID<0.1.2>`: the opaque value's brackets.
            b'<' if i > 0 && is_opaque_open(b, i) => depth += 1,
            b'>' if depth > 0 && opaque_close(b, i) => depth -= 1,
            b'}' | b']' | b')' => depth -= 1,
            b',' if depth == 0 => {
                push(start, i, key_end.take(), &mut out);
                start = i + 1;
            }
            b'=' if depth == 0 && b.get(i + 1) == Some(&b'>') && key_end.is_none() => {
                key_end = Some((i, i + 2, true));
                i += 2;
                continue;
            }
            b':' if depth == 0
                && key_end.is_none()
                && b.get(i + 1) == Some(&b' ')
                && i > start
                && is_key_char(b[i - 1]) =>
            {
                key_end = Some((i, i + 1, false));
            }
            _ => {}
        }
        i += 1;
    }
    push(start, body.end, key_end.take(), &mut out);
    (out, extra)
}

fn is_key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'?' | b'!' | b'"')
}

/// `#Name<` at `i` (the `<`).
fn is_opaque_open(b: &[u8], i: usize) -> bool {
    let mut j = i;
    while j > 0 && (b[j - 1].is_ascii_alphanumeric() || matches!(b[j - 1], b'.' | b'_')) {
        j -= 1;
    }
    j > 0 && b[j - 1] == b'#' && j < i
}

/// A `>` that closes an opaque value (not part of `=>` or `->`).
fn opaque_close(b: &[u8], i: usize) -> bool {
    i == 0 || !matches!(b[i - 1], b'=' | b'-')
}

fn trim(b: &[u8], mut s: usize, mut e: usize) -> (usize, usize) {
    while s < e && b[s].is_ascii_whitespace() {
        s += 1;
    }
    while e > s && b[e - 1].is_ascii_whitespace() {
        e -= 1;
    }
    (s, e)
}

/// Whether the preview was cut by the engine's byte bound (ends in `...` outside a string).
pub fn is_cut(text: &str) -> bool {
    text.ends_with("...") && !text.ends_with("\"...")
}

// ---------------------------------------------------------------------------------------
// The tree

/// Where a node's children come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Children {
    /// A leaf.
    None,
    /// Read from the preview's text when expanded.
    Parsed,
    /// Asked from the engine by path when expanded (not sent by the current engine for a
    /// frame's variables; results and watches use [`super::result_tree`], ADR 0652).
    #[expect(dead_code, reason = "the engine does not page a frame's variables yet")]
    Remote,
}

/// One node of the tree.
#[derive(Clone, Debug)]
pub struct Node {
    /// Parent node (`u32::MAX`: a variable).
    pub parent: u32,
    /// Depth (0: a variable).
    pub depth: u16,
    /// The name (variables), the key (fields, map keys), or `None` (list elements).
    pub key: Option<Arc<str>>,
    /// The position of a list or tuple element (shown as `[3]`).
    pub index: Option<u32>,
    /// The value's text in [`VarTree::text`].
    pub value: Range<usize>,
    /// What it is.
    pub kind: Kind,
    /// Where its children come from.
    pub children: Children,
    /// The nodes of its children once expanded.
    pub kids: Option<Range<u32>>,
    /// Children beyond what the preview held (counted, not shown).
    pub more: u32,
    /// Expanded.
    pub open: bool,
    /// Rebound count (variables).
    pub rebound: u32,
    /// What the engine says about a variable beyond its value (DBG-05).
    pub about: Option<Box<VarAbout>>,
}

/// A variable's macro and earlier values (DBG-05; ADR 0575).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VarAbout {
    /// A hygienic variable a macro bound (not the user's variable of the same name).
    pub from_macro: Option<Box<str>>,
    /// Previews of earlier versions of the name, newest first.
    pub history: Vec<Box<str>>,
    /// A pipeline stage's value (DBG-06), not a variable of the source.
    pub stage: Option<StageAbout>,
}

/// Which value of a pipeline a row is (DBG-06; ADR 0880).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageAbout {
    /// 0: the pipeline's first value; 1..=`count`: what each stage returned.
    pub index: u16,
    /// The pipeline's stages.
    pub count: u16,
    /// The stage's line.
    pub line: Option<u32>,
    /// The pipeline's first line.
    pub head: Option<u32>,
    /// The stage's function (`Enum.map`, `fn`, `case`).
    pub label: Box<str>,
    /// The first row of its pipeline in the panel (drawn with a rule above).
    pub first: bool,
}

/// The variables of one frame as a lazily expanded tree, with its visible rows.
#[derive(Clone, Debug, Default)]
pub struct VarTree {
    /// All previews, concatenated.
    pub text: String,
    /// The arena.
    pub nodes: Vec<Node>,
    /// The variables' nodes (roots), in order.
    roots: Vec<u32>,
    /// Visible rows: node indices in tree order.
    pub rows: Vec<u32>,
    /// Most children read from one container (the rest are counted in `more`).
    pub max_children: usize,
}

/// A stage's label as a row shows it: the module's last alias and the function
/// (`Ecto.Changeset.cast` → `Changeset.cast`); Erlang modules and locals as they are.
pub fn stage_label(label: &str) -> &str {
    if label.starts_with(':') {
        return label;
    }
    match label.rsplit_once('.') {
        Some((module, _)) => match module.rfind('.') {
            Some(i) => &label[i + 1..],
            None => label,
        },
        None => label,
    }
}

/// A variable as the tree takes it.
pub struct VarIn<'a> {
    /// The Elixir name.
    pub name: &'a str,
    /// The preview.
    pub value: &'a str,
    /// Earlier versions of the name.
    pub rebound: u32,
    /// Its macro and earlier values, if any.
    pub about: Option<Box<VarAbout>>,
}

/// Default bound on the children read from one container.
pub const MAX_CHILDREN: usize = 100_000;

impl VarTree {
    /// A tree of `vars`, collapsed.
    pub fn new<'a>(vars: impl IntoIterator<Item = VarIn<'a>>) -> VarTree {
        let mut t = VarTree {
            max_children: MAX_CHILDREN,
            ..VarTree::default()
        };
        for v in vars {
            let s = t.text.len();
            t.text.push_str(v.value);
            let r = s..t.text.len();
            let kind = kind_of(&t.text, r.clone());
            let id = t.nodes.len() as u32;
            t.nodes.push(Node {
                parent: u32::MAX,
                depth: 0,
                key: Some(v.name.into()),
                index: None,
                children: if kind.is_container() {
                    Children::Parsed
                } else {
                    Children::None
                },
                kind,
                value: r,
                kids: None,
                more: 0,
                open: false,
                rebound: v.rebound,
                about: v.about,
            });
            t.roots.push(id);
        }
        t.rows = t.roots.clone();
        t
    }

    /// The value text of node `n`.
    pub fn value(&self, n: u32) -> &str {
        &self.text[self.nodes[n as usize].value.clone()]
    }

    /// Whether node `n` can be expanded.
    pub fn expandable(&self, n: u32) -> bool {
        let node = &self.nodes[n as usize];
        node.children != Children::None && !self.is_empty_container(n)
    }

    fn is_empty_container(&self, n: u32) -> bool {
        let node = &self.nodes[n as usize];
        if node.children != Children::Parsed {
            return false;
        }
        let (body, cut) = inner(&self.text, node.value.clone(), &node.kind);
        !cut && self.text[body].trim().is_empty()
    }

    /// Expands or collapses node `n` and rebuilds the rows. Reading the children of a
    /// container happens once, on its first expand.
    pub fn toggle(&mut self, n: u32) {
        if !self.expandable(n) {
            return;
        }
        let open = !self.nodes[n as usize].open;
        if open && self.nodes[n as usize].kids.is_none() {
            self.read_children(n);
        }
        self.nodes[n as usize].open = open;
        self.rebuild_rows();
    }

    /// The paths (names, keys and indices from the variable down) of the open nodes, so a
    /// new stop of the same process opens the same values again.
    pub fn open_paths(&self) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !n.open {
                continue;
            }
            let mut path = Vec::new();
            let mut at = i as u32;
            while at != u32::MAX {
                path.push(self.label(at));
                at = self.nodes[at as usize].parent;
            }
            path.reverse();
            out.push(path);
        }
        out.sort_by_key(Vec::len);
        out
    }

    fn label(&self, n: u32) -> String {
        let node = &self.nodes[n as usize];
        match (&node.key, node.index) {
            (Some(k), _) => k.to_string(),
            (None, Some(i)) => format!("[{i}]"),
            _ => String::new(),
        }
    }

    /// Opens the nodes at `paths` that still exist (shorter paths first).
    pub fn reopen(&mut self, paths: &[Vec<String>]) {
        if paths.is_empty() {
            return;
        }
        for path in paths {
            let mut level: Vec<u32> = self.roots.clone();
            let mut found = None;
            for (d, part) in path.iter().enumerate() {
                let Some(&n) = level.iter().find(|&&n| self.label(n) == *part) else {
                    found = None;
                    break;
                };
                found = Some(n);
                if d + 1 < path.len() {
                    if !self.nodes[n as usize].open {
                        break;
                    }
                    level = self.nodes[n as usize]
                        .kids
                        .clone()
                        .map(|r| r.collect())
                        .unwrap_or_default();
                }
            }
            if let Some(n) = found
                && !self.nodes[n as usize].open
                && self.expandable(n)
            {
                if self.nodes[n as usize].kids.is_none() {
                    self.read_children(n);
                }
                self.nodes[n as usize].open = true;
            }
        }
        self.rebuild_rows();
    }

    fn read_children(&mut self, n: u32) {
        let node = self.nodes[n as usize].clone();
        if node.children != Children::Parsed {
            return;
        }
        let (entries, extra) = entries(
            &self.text,
            node.value.clone(),
            &node.kind,
            self.max_children,
        );
        let first = self.nodes.len() as u32;
        let indexed = matches!(node.kind, Kind::List | Kind::Tuple | Kind::Bitstring)
            || matches!(node.kind, Kind::Opaque(_));
        let mut more = extra as u32;
        let mut ix = 0u32;
        for e in entries {
            let kind = kind_of(&self.text, e.value.clone());
            if kind == Kind::Elided {
                more += 1;
                continue;
            }
            let key = e.key.map(|k| {
                let s = &self.text[k];
                // `"my key": 1` reads as the key's text; a map key (`"id" => 7`) as written.
                let s = match e.arrow {
                    false => s
                        .strip_prefix('"')
                        .and_then(|x| x.strip_suffix('"'))
                        .unwrap_or(s),
                    true => s,
                };
                Arc::<str>::from(s)
            });
            self.nodes.push(Node {
                parent: n,
                depth: node.depth + 1,
                index: (indexed && key.is_none()).then_some(ix),
                key,
                children: if kind.is_container() {
                    Children::Parsed
                } else {
                    Children::None
                },
                kind,
                value: e.value,
                kids: None,
                more: 0,
                open: false,
                rebound: 0,
                about: None,
            });
            ix += 1;
        }
        let last = self.nodes.len() as u32;
        let node = &mut self.nodes[n as usize];
        node.kids = Some(first..last);
        node.more = more;
    }

    fn rebuild_rows(&mut self) {
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut stack: Vec<u32> = self.roots.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            rows.push(n);
            let node = &self.nodes[n as usize];
            if node.open
                && let Some(k) = node.kids.clone()
            {
                stack.extend(k.rev());
            }
        }
        self.rows = rows;
    }

    /// A short summary of node `n` for its row: `%Plug.Conn{}`, `list, 3 items`.
    pub fn summary(&self, n: u32) -> Option<String> {
        let node = &self.nodes[n as usize];
        let count = |t: &VarTree| {
            let (e, extra) = entries(&t.text, node.value.clone(), &node.kind, usize::MAX);
            let shown = e
                .iter()
                .filter(|x| kind_of(&t.text, x.value.clone()) != Kind::Elided)
                .count();
            let elided = e.len() - shown + extra;
            (
                shown,
                elided > 0 || inner(&t.text, node.value.clone(), &node.kind).1,
            )
        };
        let items = |what: &str, t: &VarTree| {
            if t.is_empty_container(n) {
                return format!("{what}, empty");
            }
            let (k, more) = count(t);
            let plus = if more { "+" } else { "" };
            let noun = if k == 1 && !more { "item" } else { "items" };
            format!("{what}, {k}{plus} {noun}")
        };
        Some(match &node.kind {
            Kind::Struct(m) => format!("%{m}{{}}"),
            Kind::Map => items("map", self),
            Kind::Keyword => items("keyword", self),
            Kind::List => items("list", self),
            Kind::Tuple => items("tuple", self),
            Kind::Bitstring => "bitstring".to_owned(),
            Kind::Opaque(m) => format!("#{m}"),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stage_labels_keep_the_last_alias() {
        assert_eq!(stage_label("Ecto.Changeset.cast"), "Changeset.cast");
        assert_eq!(
            stage_label("Shop.Catalog.Product.changeset"),
            "Product.changeset"
        );
        assert_eq!(stage_label("Enum.map"), "Enum.map");
        assert_eq!(stage_label(":lists.reverse"), ":lists.reverse");
        assert_eq!(stage_label("normalize"), "normalize");
        assert_eq!(stage_label("fn"), "fn");
    }

    use super::*;

    fn tree(vars: &[(&str, &str)]) -> VarTree {
        VarTree::new(vars.iter().map(|(n, v)| VarIn {
            name: n,
            value: v,
            rebound: 0,
            about: None,
        }))
    }

    fn row_texts(t: &VarTree) -> Vec<String> {
        t.rows
            .iter()
            .map(|&n| {
                let node = &t.nodes[n as usize];
                let k = match (&node.key, node.index) {
                    (Some(k), _) => k.to_string(),
                    (None, Some(i)) => format!("[{i}]"),
                    _ => String::new(),
                };
                format!("{}{k} = {}", "  ".repeat(node.depth as usize), t.value(n))
            })
            .collect()
    }

    #[test]
    fn kinds() {
        let k = |s: &str| kind_of(s, 0..s.len());
        assert_eq!(k("%Plug.Conn{a: 1}"), Kind::Struct("Plug.Conn".into()));
        assert_eq!(k("%{\"a\" => 1}"), Kind::Map);
        assert_eq!(k("[a: 1, b: 2]"), Kind::Keyword);
        assert_eq!(k("[1, 2]"), Kind::List);
        assert_eq!(k("[]"), Kind::List);
        assert_eq!(k("{:ok, 1}"), Kind::Tuple);
        assert_eq!(k("<<1, 2>>"), Kind::Bitstring);
        assert_eq!(k("#PID<0.512.0>"), Kind::Opaque("PID".into()));
        assert_eq!(k("\"hi\""), Kind::String);
        assert_eq!(k("~c\"hi\""), Kind::Charlist);
        assert_eq!(k("~U[2026-12-19 02:00:00Z]"), Kind::Sigil);
        assert_eq!(k("-12.5"), Kind::Number);
        assert_eq!(k(":ok"), Kind::Atom);
        assert_eq!(k("nil"), Kind::Atom);
        assert_eq!(k("Shop.Catalog"), Kind::Atom);
        assert_eq!(k("..."), Kind::Elided);
        assert_eq!(k("<large term, 9000 words>"), Kind::Other);
    }

    #[test]
    fn a_struct_opens_one_level_at_a_time() {
        let conn = "%Plug.Conn{adapter: {Plug.Cowboy.Conn, :...}, assigns: %{}, \
                    params: %{\"id\" => \"7\", \"q\" => [1, 2]}, path_info: [\"products\"], \
                    owner: #PID<0.512.0>, private: %{phoenix_action: :index}}";
        let mut t = tree(&[("conn", conn), ("_params", "%{}")]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.summary(0).as_deref(), Some("%Plug.Conn{}"));
        assert!(!t.expandable(1), "an empty map does not open");
        assert_eq!(t.summary(1).as_deref(), Some("map, empty"));
        t.toggle(0);
        assert_eq!(
            row_texts(&t),
            [
                format!("conn = {conn}"),
                "  adapter = {Plug.Cowboy.Conn, :...}".into(),
                "  assigns = %{}".into(),
                "  params = %{\"id\" => \"7\", \"q\" => [1, 2]}".into(),
                "  path_info = [\"products\"]".into(),
                "  owner = #PID<0.512.0>".into(),
                "  private = %{phoenix_action: :index}".into(),
                "_params = %{}".into(),
            ]
        );
        // Open params, then its list.
        let params = t.rows[3];
        t.toggle(params);
        let q = t.rows[5];
        assert_eq!(t.nodes[q as usize].key.as_deref(), Some("\"q\""));
        t.toggle(q);
        assert_eq!(
            row_texts(&t)[3..8],
            [
                "  params = %{\"id\" => \"7\", \"q\" => [1, 2]}".to_owned(),
                "    \"id\" = \"7\"".into(),
                "    \"q\" = [1, 2]".into(),
                "      [0] = 1".into(),
                "      [1] = 2".into(),
            ]
        );
        // Collapsing the struct hides the whole subtree; opening it again shows it as left.
        t.toggle(0);
        assert_eq!(t.rows.len(), 2);
        t.toggle(0);
        assert_eq!(t.rows.len(), 12);
    }

    #[test]
    fn open_values_stay_open_on_the_next_stop() {
        let mut t = tree(&[(
            "conn",
            "%Plug.Conn{params: %{\"id\" => \"7\"}, halted: false}",
        )]);
        t.toggle(0);
        let params = t.rows[1];
        t.toggle(params);
        let paths = t.open_paths();
        assert_eq!(
            paths,
            [
                vec!["conn".to_owned()],
                vec!["conn".to_owned(), "params".into()]
            ]
        );
        let mut next = tree(&[(
            "conn",
            "%Plug.Conn{params: %{\"id\" => \"8\"}, halted: true}",
        )]);
        next.reopen(&paths);
        assert_eq!(row_texts(&next)[2], "    \"id\" = \"8\"");
    }

    #[test]
    fn strings_and_nested_brackets_do_not_split() {
        let v = "[\"a, b\", {1, [2, 3]}, %{k: \"}\"}, <<1, 2>>, #MapSet<[1, 2]>, 'x,y']";
        let (e, extra) = entries(v, 0..v.len(), &Kind::List, usize::MAX);
        let parts: Vec<&str> = e.iter().map(|x| &v[x.value.clone()]).collect();
        assert_eq!(
            parts,
            [
                "\"a, b\"",
                "{1, [2, 3]}",
                "%{k: \"}\"}",
                "<<1, 2>>",
                "#MapSet<[1, 2]>",
                "'x,y'"
            ]
        );
        assert_eq!(extra, 0);
    }

    #[test]
    fn keyword_and_quoted_keys() {
        let v = "[timeout: 5000, \"my key\": :x, on_error?: true]";
        let mut t = tree(&[("opts", v)]);
        assert_eq!(t.nodes[0].kind, Kind::Keyword);
        t.toggle(0);
        let keys: Vec<_> = t.rows[1..]
            .iter()
            .map(|&n| t.nodes[n as usize].key.as_deref().unwrap_or("").to_owned())
            .collect();
        assert_eq!(keys, ["timeout", "my key", "on_error?"]);
    }

    #[test]
    fn limits_and_cuts_are_counted_not_shown() {
        // `inspect(limit: 20)` ends a list with `...`; the byte bound cuts inside a value.
        let v = "[1, 2, 3, ...]";
        let mut t = tree(&[("xs", v)]);
        assert_eq!(t.summary(0).as_deref(), Some("list, 3+ items"));
        t.toggle(0);
        assert_eq!(t.rows.len(), 4);
        assert_eq!(t.nodes[0].more, 1);
        let cut = "%{a: 1, b: [1, 2, 3...";
        assert!(is_cut(cut));
        let mut t = tree(&[("m", cut)]);
        t.toggle(0);
        assert_eq!(
            row_texts(&t)[1..],
            ["  a = 1".to_owned(), "  b = [1, 2, 3...".into()]
        );
        assert_eq!(t.summary(0).as_deref(), Some("map, 2+ items"));
    }

    #[test]
    fn ten_thousand_elements_open_fast_and_draw_lazily() {
        let mut v = String::from("[");
        for i in 0..10_000 {
            if i > 0 {
                v.push_str(", ");
            }
            v.push_str(&format!("%{{id: {i}, name: \"item {i}\"}}"));
        }
        v.push(']');
        let mut t = tree(&[("items", &v)]);
        let t0 = std::time::Instant::now();
        t.toggle(0);
        let open = t0.elapsed();
        assert_eq!(t.rows.len(), 10_001);
        // One pass over ~300 KB and 10,000 nodes; generous for a loaded debug-build machine.
        assert!(open < std::time::Duration::from_millis(250), "{open:?}");
        // Opening one element reads only that element.
        let before = t.nodes.len();
        let row = t.rows[5_000];
        t.toggle(row);
        assert_eq!(t.nodes.len(), before + 2);
        assert_eq!(t.rows.len(), 10_003);
    }
}
