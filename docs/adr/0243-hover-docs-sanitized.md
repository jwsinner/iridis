# 0243 — Hover and completion documentation: rendered natively as Markdown after ide-hex's sanitizer (ADR 0234), capped at 24 KiB

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (part 4)

## Context
Hover must be sanitized Markdown with no webview. Expert's hover text comes from
`@doc`/`@moduledoc` of the project **and its dependencies**, which anyone can publish.
gpui-base's hover popover renders Markdown with gpui-component's text view, which also
renders HTML (html5ever) and opens a clicked link with the OS.

## Research
- ADR 0234 (C-11) already sanitizes installed-dependency docs: GFM is parsed with
  `markdown` 1.0.0 (MIT, already linked by gpui-base), only safe block and inline kinds
  are kept, raw HTML is dropped, images become labelled links (never fetched), link
  targets are kept only for `http`/`https`, and `to_markdown()` re-serializes with every
  Markdown/HTML-significant character escaped. A test there re-parses the output and
  finds no HTML.
- ide-hex's dependencies (ureq, markdown, serde, ide-index, ide-mix, ide-proc, ide-doc)
  are all already in the GUI's dependency tree, so depending on it adds no crate.
- Expert hovers are small: a signature as fenced code plus the doc, typically under
  4 KB. Some moduledocs run to tens of KB.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ide_hex::docs::sanitize(md, None).to_markdown()`, input cut at a line break past 24 KiB** | One parse per hover (sub-millisecond for typical hovers); the cap bounds the worst case | One sanitizer for all docs in the GUI | Headings, code, lists, tables and links render natively | — |
| B. A filter of our own (regex: drop tags, rewrite links) | Cheaper | A second sanitizer to keep correct | Same | Regex filters miss Markdown/HTML corner cases (C-04's first draft was one) |
| C. Plain text only | Cheapest | Simple | Loses code blocks and structure | — |

## Decision
Option A, in `crate::lsp::markdown::sanitize`, used for hover contents and completion
documentation. Relative links become text (no base URL is known for Expert's docs).
Text past 24 KiB is cut at a line break with "*(documentation truncated)*".

## Consequences
- **Deviation:** none. This reuses ADR 0234's rules. The C-04 regex filter that came
  before it was replaced before merge.
- Licences: `markdown` (MIT) through ide-hex; gpui-component's Markdown view (Apache-2.0).
