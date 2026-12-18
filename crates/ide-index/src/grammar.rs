//! Grammar handles and node-kind lookup tables, built once per process.

use std::sync::OnceLock;

use tree_sitter::Language;

mod reserved_end;

/// Node kinds the extractor cares about, mapped from tree-sitter kind ids through a table so
/// aliased symbols with the same visible name compare equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum K {
    Other = 0,
    Call,
    Identifier,
    Arguments,
    DoBlock,
    BinaryOperator,
    UnaryOperator,
    Alias,
    Atom,
    String,
    QuotedContent,
    Sigil,
    SigilName,
    List,
    Tuple,
    Keywords,
    Pair,
    Keyword,
    Comment,
    Error,
    // Anonymous tokens.
    OpWhen,
    OpDefault,
    OpType,
    OpAt,
}

pub(crate) struct Grammar {
    /// tree-sitter-elixir with `end` reserved (ADR 0200).
    pub elixir: Language,
    /// The patch applied (false only if the grammar's layout changed).
    pub patched: bool,
    pub heex: Language,
    kinds: Vec<K>,
    pub f_target: u16,
    pub f_left: u16,
    pub f_operator: u16,
    pub f_operand: u16,
    pub f_quoted_start: u16,
    pub f_quoted_end: u16,
    pub f_key: u16,
    pub f_value: u16,
}

impl Grammar {
    pub fn get() -> &'static Grammar {
        static G: OnceLock<Grammar> = OnceLock::new();
        G.get_or_init(Grammar::build)
    }

    fn build() -> Self {
        let raw: Language = tree_sitter_elixir::LANGUAGE.into();
        // ADR 0200: `end` is reserved (the unpatched grammar reparses superlinearly).
        let patched = reserved_end::patch(&raw);
        let is_patched = patched.is_some();
        let elixir = patched.unwrap_or(raw);
        let heex: Language = tree_sitter_heex::LANGUAGE.into();
        let n = elixir.node_kind_count();
        let mut kinds = vec![K::Other; n];
        for (id, slot) in kinds.iter_mut().enumerate() {
            let id16 = id as u16;
            let Some(name) = elixir.node_kind_for_id(id16) else {
                continue;
            };
            let named = elixir.node_kind_is_named(id16);
            *slot = match (named, name) {
                (true, "call") => K::Call,
                (true, "identifier") => K::Identifier,
                (true, "arguments") => K::Arguments,
                (true, "do_block") => K::DoBlock,
                (true, "binary_operator") => K::BinaryOperator,
                (true, "unary_operator") => K::UnaryOperator,
                (true, "alias") => K::Alias,
                (true, "atom") => K::Atom,
                (true, "string") => K::String,
                (true, "quoted_content") => K::QuotedContent,
                (true, "sigil") => K::Sigil,
                (true, "sigil_name") => K::SigilName,
                (true, "list") => K::List,
                (true, "tuple") => K::Tuple,
                (true, "keywords") => K::Keywords,
                (true, "pair") => K::Pair,
                (true, "keyword") => K::Keyword,
                (true, "comment") => K::Comment,
                (true, "ERROR") => K::Error,
                (false, "when") => K::OpWhen,
                (false, "\\\\") => K::OpDefault,
                (false, "::") => K::OpType,
                (false, "@") => K::OpAt,
                _ => K::Other,
            };
        }
        let field = |name: &str| {
            elixir
                .field_id_for_name(name)
                .map(|f| f.get())
                .unwrap_or(u16::MAX)
        };
        Self {
            f_target: field("target"),
            f_left: field("left"),
            f_operator: field("operator"),
            f_operand: field("operand"),
            f_quoted_start: field("quoted_start"),
            f_quoted_end: field("quoted_end"),
            f_key: field("key"),
            f_value: field("value"),
            elixir,
            patched: is_patched,
            heex,
            kinds,
        }
    }

    #[inline]
    pub fn kind(&self, node: tree_sitter::Node<'_>) -> K {
        if node.is_error() {
            return K::Error;
        }
        self.kinds
            .get(node.kind_id() as usize)
            .copied()
            .unwrap_or(K::Other)
    }
}
