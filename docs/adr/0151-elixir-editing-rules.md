# 0151 — Elixir editing rules: own language provider, rules from the parse

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-02 (C0, ED-02)

## Context
C0 asks for bracket matching, `#` comment toggle, auto-pairing, indentation for common
Elixir structures and folding of modules/functions, using what gpui-kit supports cheaply.
gpui-kit reads editing rules (brackets, auto-closing pairs with "not in string/comment"
contexts, increase/decrease indentation regexes) from one global `LanguageProvider`.
gpui-component installs its own provider, which has no Elixir rules and answers the
auto-pair context by reparsing the whole file (up to 5 ms per call) whenever it changed.

## Research
- gpui-base 1.0.0 `input/editor/language_config.rs` (`LanguageConfig`, `IndentationRules`,
  `AutoClosingPair::not_in`), `base/state.rs` Enter handling: one extra level when the text
  before the caret matches *increase*; one level less when it doesn't and the text after
  matches *decrease*; Enter between an adjacent bracket pair splits it onto three lines.
- No built-in comment toggle or bracket-match highlight; `RangeDecorationCollection` with
  `RangeDecorationStyle::Frame` draws frames; `replace` on a selected range is one undo step.
- `do`→`end` insertion on Enter is C1.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep gpui-component's provider (no Elixir rules) | 5 ms context reparses | Nothing to write | No Elixir indentation or pairing rules | — |
| **B. Own provider: Elixir rules, context from the tab's parse** | Context lookup is a tree walk on the existing parse | ~150 lines, unit-tested regexes | Elixir indentation/pairs | Other languages keep gpui-component's rules, but lose its syntax context |
| C. Upstream Elixir rules to gpui-component | Same as A until released | External dependency | Same as B later | Timeline |

## Decision
B. `editor::elixir::Languages` replaces the global provider at startup:
- Elixir: brackets `() [] {} <<>>`; auto-close `( [ { " '` except in strings and comments;
  indent after a trailing `do`, `fn`, `->`, `else`/`after`/`rescue`/`catch` or an opening
  bracket (not keyword `do:`); dedent when the text after the caret starts with `end`, a
  continuation keyword or a closing bracket.
- The string/comment context comes from the focused tab's parse
  (`ParsedFile::context_at`), so auto-pairing needs no extra parse.
- Bracket matching: `ParsedFile::matching_pair` (`( [ { <<` and `do`/`fn`…`end`, from tree
  siblings) at the cursor, drawn as two frames; recomputed only when the cursor or the parse
  version changes.
- Comment toggle (Ctrl+/): `ide_index::toggle_line_comments` (add `# ` at the lines' common
  indent, or remove one `#` and a space when all are commented), applied as one undoable
  replace.
- Folding: `ParsedFile::folds_into` (do-blocks, `fn`, multi-line strings/sigils/collections);
  Fold All / Unfold All in the palette.

## Reasoning
1. **Performance.** The rules are regexes compiled once; the context and brackets reuse the
   parse ADR 0150 keeps current.
2. **Developer experience.** The Elixir rules are in one small file with tests; the syntax
   facts are in ide-index next to the parser.
3. **UI polish.** Familiar VS Code-style behavior for the common cases.

## Consequences
Gaps: no dedent when typing `end`; no `do`→`end` insertion (C1); Enter in `[1,|]` (opener
earlier on the same line) dedents the closing bracket; HEEx/JSON/plain text have no syntax
context for auto-pairing (pairs close inside strings too). Written against gpui-base's
public API (Apache-2.0); not derived from any GPL source.

## How to overrule
Remove `editor::elixir::init` from `main.rs`: gpui-component's provider returns.
