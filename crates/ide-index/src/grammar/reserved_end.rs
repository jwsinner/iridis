//! Load-time lexer patch for tree-sitter-elixir 0.3.5: `end` is a reserved word (ADR 0200).
//!
//! The grammar lexes context-aware: in a parse state where the `end` keyword is not a valid
//! lookahead but an identifier is, the text `end` comes back as an identifier. Elixir
//! reserves `end` everywhere (after a `.` too, where the grammar accepts the keyword token
//! itself, aliased as an identifier). The grammar's `[$.body]` conflict (after
//! `pattern -> expr` and a newline, the next line either continues the body or starts the
//! next clause) forks a GLR stack version for "next clause" at every newline in a stab
//! clause body. Because that version reads the closing `end` as an identifier, it never
//! fails: it swallows the rest of the file as nested calls without parentheses and dies only
//! at EOF. While it lives, tree-sitter marks every node it reduces *fragile*
//! (`has_competitors` in `ts_parser__reduce`), and fragile nodes are never reused by an
//! incremental reparse. So one `case` near the top of a file makes every later keystroke a
//! reparse to EOF, and the cold parse does up to six times the work (plus a quadratic
//! tear-down of the phantom stack at EOF).
//!
//! The patch wraps the grammar's generated `lex_fn`: when the DFA returns the identifier
//! token and the token's text is exactly `end`, it returns the `end` keyword instead. Where
//! `end` is valid the DFA already returns the keyword, so valid code parses to the same tree;
//! in a phantom "next clause" version the keyword is a syntax error and that version is
//! dropped at the `end`, before it reduces anything outside the clause block.
//!
//! Mechanics: a copy of the grammar's `TSLanguage` (ABI 14 layout, `tree_sitter/parser.h`)
//! with `lex_fn` replaced. The wrapper hands the generated lexer a proxy `TSLexer` that
//! forwards every call to tree-sitter's lexer and remembers the first characters of the
//! token. The generated lexer only uses `lookahead`, `result_symbol`, `advance`, `mark_end`
//! and `eof` (checked in the grammar's `parser.h` macros). If the grammar's layout or symbol
//! names are not the expected ones, [`patch`] returns `None` and the unpatched grammar is
//! used (a test fails so an upgrade notices).

use std::ffi::c_void;
use std::sync::OnceLock;

use tree_sitter::Language;

/// `struct TSLexer` (tree-sitter `parser.h`, stable across ABI 14 and 15).
#[repr(C)]
struct TsLexer {
    lookahead: i32,
    result_symbol: u16,
    advance: unsafe extern "C" fn(*mut TsLexer, bool),
    mark_end: unsafe extern "C" fn(*mut TsLexer),
    get_column: unsafe extern "C" fn(*mut TsLexer) -> u32,
    is_at_included_range_start: unsafe extern "C" fn(*const TsLexer) -> bool,
    eof: unsafe extern "C" fn(*const TsLexer) -> bool,
    // Variadic `log(const TSLexer *, const char *, ...)`; generated lexers never call it.
    log: *const c_void,
}

type LexFn = unsafe extern "C" fn(*mut TsLexer, u16) -> bool;

/// `struct TSLanguage` as generated for ABI 14 (tree-sitter-elixir 0.3.5's
/// `src/tree_sitter/parser.h`).
#[repr(C)]
#[derive(Clone, Copy)]
struct TsLanguage14 {
    version: u32,
    symbol_count: u32,
    alias_count: u32,
    token_count: u32,
    external_token_count: u32,
    state_count: u32,
    large_state_count: u32,
    production_id_count: u32,
    field_count: u32,
    max_alias_sequence_length: u16,
    parse_table: *const c_void,
    small_parse_table: *const c_void,
    small_parse_table_map: *const c_void,
    parse_actions: *const c_void,
    symbol_names: *const *const std::ffi::c_char,
    field_names: *const c_void,
    field_map_slices: *const c_void,
    field_map_entries: *const c_void,
    symbol_metadata: *const c_void,
    public_symbol_map: *const c_void,
    alias_map: *const c_void,
    alias_sequences: *const c_void,
    lex_modes: *const c_void,
    lex_fn: Option<LexFn>,
    keyword_lex_fn: Option<LexFn>,
    keyword_capture_token: u16,
    external_states: *const c_void,
    external_symbol_map: *const c_void,
    external_create: *const c_void,
    external_destroy: *const c_void,
    external_scan: *const c_void,
    external_serialize: *const c_void,
    external_deserialize: *const c_void,
    primary_state_ids: *const c_void,
}

/// What the wrapper needs, fixed once the patched language is built.
struct Patch {
    language: TsLanguage14,
    inner_lex: LexFn,
    identifier: u16,
    end: u16,
}

// SAFETY: the pointers refer to the grammar's immutable static tables.
unsafe impl Send for Patch {}
// SAFETY: as above; nothing is mutated after construction.
unsafe impl Sync for Patch {}

static PATCH: OnceLock<Option<Patch>> = OnceLock::new();

/// The proxy handed to the generated lexer. `api` must stay the first field: the lexer's
/// callbacks receive `&mut api` and cast it back.
#[repr(C)]
struct Proxy {
    api: TsLexer,
    inner: *mut TsLexer,
    /// Characters consumed (not skipped) since the token started, saturating at 4.
    len: u8,
    /// The first characters so far are a prefix of `end`.
    prefix: bool,
    /// At the last `mark_end`: the token so far is exactly `end`.
    is_end: bool,
}

const END: [i32; 3] = ['e' as i32, 'n' as i32, 'd' as i32];

unsafe extern "C" fn proxy_advance(l: *mut TsLexer, skip: bool) {
    // SAFETY: `l` is the `api` field of a live `Proxy` (only `wrapped_lex` hands it out).
    let p = unsafe { &mut *l.cast::<Proxy>() };
    if skip {
        // tree-sitter starts the token after a skipped character.
        p.len = 0;
        p.prefix = true;
    } else if p.len < 4 {
        p.prefix = p.prefix && END.get(p.len as usize) == Some(&p.api.lookahead);
        p.len += 1;
    }
    // SAFETY: `inner` is tree-sitter's lexer for the duration of the `lex_fn` call.
    unsafe {
        ((*p.inner).advance)(p.inner, skip);
        p.api.lookahead = (*p.inner).lookahead;
    }
}

unsafe extern "C" fn proxy_mark_end(l: *mut TsLexer) {
    // SAFETY: see `proxy_advance`.
    let p = unsafe { &mut *l.cast::<Proxy>() };
    p.is_end = p.prefix && p.len == 3;
    // SAFETY: see `proxy_advance`.
    unsafe { ((*p.inner).mark_end)(p.inner) }
}

unsafe extern "C" fn proxy_get_column(l: *mut TsLexer) -> u32 {
    // SAFETY: see `proxy_advance`.
    unsafe {
        let p = &*l.cast::<Proxy>();
        ((*p.inner).get_column)(p.inner)
    }
}

unsafe extern "C" fn proxy_at_range_start(l: *const TsLexer) -> bool {
    // SAFETY: see `proxy_advance`.
    unsafe {
        let p = &*l.cast::<Proxy>();
        ((*p.inner).is_at_included_range_start)(p.inner)
    }
}

unsafe extern "C" fn proxy_eof(l: *const TsLexer) -> bool {
    // SAFETY: see `proxy_advance`.
    unsafe {
        let p = &*l.cast::<Proxy>();
        ((*p.inner).eof)(p.inner)
    }
}

unsafe extern "C" fn wrapped_lex(lexer: *mut TsLexer, state: u16) -> bool {
    let Some(Some(patch)) = PATCH.get() else {
        // Unreachable: the patched language exists only after `PATCH` is set.
        return false;
    };
    // SAFETY: tree-sitter passes its live lexer; the proxy outlives the inner call and the
    // generated lexer does not keep the pointer.
    unsafe {
        let mut proxy = Proxy {
            api: TsLexer {
                lookahead: (*lexer).lookahead,
                result_symbol: (*lexer).result_symbol,
                advance: proxy_advance,
                mark_end: proxy_mark_end,
                get_column: proxy_get_column,
                is_at_included_range_start: proxy_at_range_start,
                eof: proxy_eof,
                log: (*lexer).log,
            },
            inner: lexer,
            len: 0,
            prefix: true,
            is_end: false,
        };
        let found = (patch.inner_lex)(&mut proxy.api, state);
        let mut sym = proxy.api.result_symbol;
        if found && sym == patch.identifier && proxy.is_end {
            sym = patch.end;
        }
        (*lexer).result_symbol = sym;
        found
    }
}

unsafe extern "C" fn patched_language() -> *const () {
    match PATCH.get() {
        Some(Some(p)) => (&raw const p.language).cast(),
        _ => std::ptr::null(),
    }
}

/// The patched Elixir language, or `None` if `original` is not the layout this patch was
/// written for (then use `original` unchanged).
pub(crate) fn patch(original: &Language) -> Option<Language> {
    let built = PATCH.get_or_init(|| build(original));
    built.as_ref()?;
    // SAFETY: `patched_language` returns a pointer to a `TSLanguage` that lives in a static
    // for the rest of the process.
    Some(Language::new(unsafe {
        tree_sitter_language::LanguageFn::from_raw(patched_language)
    }))
}

fn build(original: &Language) -> Option<Patch> {
    if original.abi_version() != 14 {
        return None;
    }
    let find = |name: &str, named: bool| {
        (0..original.node_kind_count() as u16).find(|&id| {
            original.node_kind_for_id(id) == Some(name) && original.node_kind_is_named(id) == named
        })
    };
    // The identifier regex (`identifier` is `choice(/regex/, "...")`) and the `end` keyword.
    let identifier = find("identifier_token1", false)?;
    let end = find("end", false)?;
    // SAFETY: `original` is a static ABI-14 language (checked above), whose generated struct
    // is `TsLanguage14`; it is only read.
    let lang = unsafe { *(original.clone().into_raw().cast::<TsLanguage14>()) };
    // Cross-check the layout against what the API reports.
    let tokens = original.node_kind_count() as u32 == lang.symbol_count + lang.alias_count
        && original.parse_state_count() as u32 == lang.state_count
        && original.field_count() as u32 == lang.field_count
        && u32::from(identifier) < lang.token_count
        && u32::from(end) < lang.token_count
        && lang.keyword_capture_token == 0;
    let inner_lex = lang.lex_fn?;
    if !tokens {
        return None;
    }
    let mut language = lang;
    language.lex_fn = Some(wrapped_lex);
    Some(Patch {
        language,
        inner_lex,
        identifier,
        end,
    })
}
