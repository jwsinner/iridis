//! Ecto rules (C-23; ADR 0895): schemas (fields, associations, embeds, timestamps) and
//! migrations (the tables each one creates, alters or drops).

use tree_sitter::Node;

use super::syntax::{
    Aliases, alias_lit, args, atom_lit, bracket_kw, call_name, concat, do_block, kw_get, named,
    pos, string_lit, text,
};
use crate::span::Pos;

/// A schema field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// Field name.
    pub name: String,
    /// Type as written (`:string`, `Ecto.Enum`, `{:array, :string}`).
    pub ty: String,
    /// Options as written (`default: :draft`), if any.
    pub opts: Option<String>,
    /// Where it is declared.
    pub at: Pos,
    /// Added by an association or `timestamps()` rather than written as a field.
    pub implied: bool,
}

/// Association kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssocKind {
    /// `belongs_to`.
    BelongsTo,
    /// `has_one`.
    HasOne,
    /// `has_many`.
    HasMany,
    /// `many_to_many`.
    ManyToMany,
}

impl AssocKind {
    /// The macro's name.
    pub fn label(self) -> &'static str {
        match self {
            AssocKind::BelongsTo => "belongs_to",
            AssocKind::HasOne => "has_one",
            AssocKind::HasMany => "has_many",
            AssocKind::ManyToMany => "many_to_many",
        }
    }
}

/// An association.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assoc {
    /// Which macro declared it.
    pub kind: AssocKind,
    /// Association name.
    pub name: String,
    /// The related schema module (aliases expanded).
    pub related: String,
    /// Options as written (`foreign_key: :written_by_id`), if any.
    pub opts: Option<String>,
    /// Where it is declared.
    pub at: Pos,
}

/// An embed (`embeds_one`/`embeds_many`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Embed {
    /// `embeds_many`.
    pub many: bool,
    /// Embed name.
    pub name: String,
    /// The embedded schema module; for an inline embed (`embeds_many :photos, Photo do …`)
    /// it is nested in the parent (`Parent.Photo`).
    pub module: String,
    /// Declared inline, with its own fields.
    pub inline: Vec<Field>,
    /// Where it is declared.
    pub at: Pos,
}

/// An Ecto schema module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schema {
    /// Module name.
    pub module: String,
    /// Where `defmodule` names it.
    pub at: Pos,
    /// Source table, or `None` for an `embedded_schema`.
    pub source: Option<String>,
    /// `@primary_key` as written, if set.
    pub primary_key: Option<String>,
    /// Fields, written and implied (foreign keys, timestamps), in order.
    pub fields: Vec<Field>,
    /// Associations.
    pub assocs: Vec<Assoc>,
    /// Embeds.
    pub embeds: Vec<Embed>,
    /// Functions whose name contains `changeset`, with where they are.
    pub changesets: Vec<(String, Pos)>,
}

/// What a migration does to one table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableOp {
    /// `create`, `create_if_not_exists`, `alter`, `drop`, `drop_if_exists`, `rename`,
    /// `index` (an index on the table), `execute`.
    pub op: String,
    /// Table name.
    pub table: String,
    /// Where the operation is written.
    pub at: Pos,
}

/// A migration file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Migration {
    /// Version (the file name's leading digits).
    pub version: u64,
    /// Name (the file name after the version, without `.exs`).
    pub name: String,
    /// The repo directory under `priv/` (`repo`).
    pub repo_dir: String,
    /// Module name, if a `defmodule` was found.
    pub module: Option<String>,
    /// Tables it touches, in order.
    pub ops: Vec<TableOp>,
}

/// True if a module body uses `Ecto.Schema` or defines a schema.
pub(crate) fn is_schema(block: Node<'_>, src: &[u8]) -> bool {
    named(block).any(|n| match call_name(n, src) {
        Some("use") => args(n)
            .pos
            .first()
            .and_then(|m| alias_lit(*m, src))
            .is_some_and(|m| m == "Ecto.Schema"),
        Some("schema" | "embedded_schema") => do_block(n).is_some(),
        _ => false,
    })
}

/// Reads a schema module body.
pub(crate) fn schema(
    module: &str,
    at: Pos,
    block: Node<'_>,
    src: &[u8],
    aliases: &Aliases,
    functions: &[(String, Pos)],
) -> Option<Schema> {
    let mut s = Schema {
        module: module.to_owned(),
        at,
        source: None,
        primary_key: None,
        fields: Vec::new(),
        assocs: Vec::new(),
        embeds: Vec::new(),
        changesets: functions
            .iter()
            .filter(|(n, _)| n.contains("changeset"))
            .cloned()
            .collect(),
    };
    let mut found = false;
    for n in named(block) {
        if n.kind() == "unary_operator" {
            // @primary_key {...}
            let t = text(n, src);
            if let Some(rest) = t.strip_prefix("@primary_key") {
                s.primary_key = Some(rest.trim().to_owned());
            }
            continue;
        }
        match call_name(n, src) {
            Some("schema") => {
                found = true;
                s.source = args(n).pos.first().and_then(|t| string_lit(*t, src));
                if let Some(b) = do_block(n) {
                    body(&mut s, b, src, aliases, module);
                }
            }
            Some("embedded_schema") => {
                found = true;
                if let Some(b) = do_block(n) {
                    body(&mut s, b, src, aliases, module);
                }
            }
            _ => {}
        }
    }
    found.then_some(s)
}

fn opts_text(kw: Option<Node<'_>>, src: &[u8]) -> Option<String> {
    kw.map(|k| text(k, src).to_owned())
}

fn body(s: &mut Schema, b: Node<'_>, src: &[u8], aliases: &Aliases, module: &str) {
    for n in named(b) {
        let Some(name) = call_name(n, src) else {
            continue;
        };
        let a = args(n);
        let first = a
            .pos
            .first()
            .and_then(|x| atom_lit(*x, src))
            .map(str::to_owned);
        match name {
            "field" => {
                let Some(f) = first else { continue };
                s.fields.push(Field {
                    name: f,
                    ty: a
                        .pos
                        .get(1)
                        .map(|t| text(*t, src).to_owned())
                        .unwrap_or_else(|| ":string".to_owned()),
                    opts: opts_text(a.kw, src),
                    at: pos(n),
                    implied: false,
                });
            }
            "timestamps" => {
                let kw = a.kw.or_else(|| a.pos.first().and_then(|l| bracket_kw(*l)));
                let ty = kw_get(kw, src, "type")
                    .map(|t| text(t, src).to_owned())
                    .unwrap_or_else(|| ":naive_datetime".to_owned());
                for f in ["inserted_at", "updated_at"] {
                    s.fields.push(Field {
                        name: f.to_owned(),
                        ty: ty.clone(),
                        opts: None,
                        at: pos(n),
                        implied: true,
                    });
                }
            }
            "belongs_to" | "has_one" | "has_many" | "many_to_many" => {
                let (Some(f), Some(rel)) = (first, a.pos.get(1).and_then(|m| alias_lit(*m, src)))
                else {
                    continue;
                };
                let kind = match name {
                    "belongs_to" => AssocKind::BelongsTo,
                    "has_one" => AssocKind::HasOne,
                    "has_many" => AssocKind::HasMany,
                    _ => AssocKind::ManyToMany,
                };
                if kind == AssocKind::BelongsTo {
                    let fk = kw_get(a.kw, src, "foreign_key")
                        .and_then(|v| atom_lit(v, src))
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            let mut k = f.clone();
                            k.push_str("_id");
                            k
                        });
                    let define =
                        kw_get(a.kw, src, "define_field").is_none_or(|v| text(v, src) != "false");
                    if define {
                        s.fields.push(Field {
                            name: fk,
                            ty: kw_get(a.kw, src, "type")
                                .map(|t| text(t, src).to_owned())
                                .unwrap_or_else(|| ":id".to_owned()),
                            opts: None,
                            at: pos(n),
                            implied: true,
                        });
                    }
                }
                s.assocs.push(Assoc {
                    kind,
                    name: f,
                    related: aliases.expand(rel),
                    opts: opts_text(a.kw, src),
                    at: pos(n),
                });
            }
            "embeds_one" | "embeds_many" => {
                let (Some(f), Some(m)) = (first, a.pos.get(1).and_then(|m| alias_lit(*m, src)))
                else {
                    continue;
                };
                let mut inline = Vec::new();
                let module_name = if let Some(eb) = do_block(n) {
                    for x in named(eb) {
                        if call_name(x, src) == Some("field") {
                            let fa = args(x);
                            if let Some(fname) = fa.pos.first().and_then(|y| atom_lit(*y, src)) {
                                inline.push(Field {
                                    name: fname.to_owned(),
                                    ty: fa
                                        .pos
                                        .get(1)
                                        .map(|t| text(*t, src).to_owned())
                                        .unwrap_or_else(|| ":string".to_owned()),
                                    opts: opts_text(fa.kw, src),
                                    at: pos(x),
                                    implied: false,
                                });
                            }
                        }
                    }
                    concat(module, m)
                } else {
                    aliases.expand(m)
                };
                s.embeds.push(Embed {
                    many: name == "embeds_many",
                    name: f,
                    module: module_name,
                    inline,
                    at: pos(n),
                });
            }
            _ => {}
        }
    }
}

/// Version and name from a migration file name (`20261201000000_create_products.exs`).
pub fn migration_file_name(file: &str) -> Option<(u64, String)> {
    let stem = file.strip_suffix(".exs")?;
    let (v, name) = stem.split_once('_')?;
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((v.parse().ok()?, name.to_owned()))
}

/// Collects the table operations of a migration module body.
pub(crate) fn migration_ops(block: Node<'_>, src: &[u8], out: &mut Vec<TableOp>, depth: u32) {
    if depth > 16 {
        return;
    }
    for n in named(block) {
        if let Some(name) = call_name(n, src) {
            match name {
                "create" | "create_if_not_exists" | "alter" | "drop" | "drop_if_exists" => {
                    if let Some(first) = args(n).pos.first().copied()
                        && let Some((kind, table)) = table_ref(first, src)
                    {
                        let op = if kind == "table" { name } else { "index" };
                        out.push(TableOp {
                            op: op.to_owned(),
                            table,
                            at: pos(n),
                        });
                    }
                }
                "rename" => {
                    let a = args(n);
                    if let Some((_, table)) = a.pos.first().and_then(|f| table_ref(*f, src)) {
                        out.push(TableOp {
                            op: "rename".to_owned(),
                            table,
                            at: pos(n),
                        });
                    }
                    if let Some((_, to)) = kw_get(a.kw, src, "to").and_then(|t| table_ref(t, src)) {
                        out.push(TableOp {
                            op: "rename".to_owned(),
                            table: to,
                            at: pos(n),
                        });
                    }
                }
                _ => {}
            }
        }
        // Functions (`def change`, `def up`) and blocks nest the calls.
        migration_ops(n, src, out, depth + 1);
    }
}

/// `table(:products)` / `index(:reviews, [...])` / `unique_index(...)` → (kind, table).
fn table_ref(n: Node<'_>, src: &[u8]) -> Option<(&'static str, String)> {
    let name = call_name(n, src)?;
    let kind = match name {
        "table" => "table",
        "index" | "unique_index" | "constraint" => "index",
        _ => return None,
    };
    let first = *args(n).pos.first()?;
    let t = atom_lit(first, src)
        .map(str::to_owned)
        .or_else(|| string_lit(first, src))?;
    Some((kind, t))
}
