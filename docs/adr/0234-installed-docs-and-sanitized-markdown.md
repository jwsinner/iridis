# 0234 — Installed-dependency docs: `Code.fetch_docs` on `.beam` paths through the `TrustedProject` token; Markdown reduced to sanitized data; HexDocs URLs built as hexpm does

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 (lead agent reviews) · **Tickets:** C-11 (PK-01 docs, PK-03 installed docs)

## Context
C-11 acceptance: version-specific HexDocs open in the system browser (native frontend: the
GUI's job; the core builds the URL); installed-dependency docs from `Code.fetch_docs`
rendered as sanitized Markdown. PK-03: offline docs from compiled modules when built,
otherwise HexDocs online. G15: package docs have no IPC or filesystem access. The native
GUI has no webview, so docs must be data it can render. Spec §9.2/G9: nothing runs
untrusted.

## Research
- `Code.fetch_docs/1` accepts a module **or a `.beam` path** and reads the EEP-48 `Docs`
  chunk without loading the module (checked on Elixir 1.20.5). `elixir -e` (not `mix`) does
  not evaluate `mix.exs`. Output: `{:docs_v1, anno, lang, format, moduledoc, meta, docs}`;
  Erlang modules use `application/erlang+html` (terms, not Markdown). `JSON` is in Elixir
  ≥ 1.18 (window: 1.19, 1.20).
- Measured: one request over a two-module ebin takes ~0.23 s (VM boot dominates).
- `markdown` 1.0.0 (wooorm/markdown-rs, MIT) is already linked by the GUI's component
  library (gpui-base), which also renders Markdown — and HTML through html5ever, so text
  passed to it must not contain live HTML.
- hexpm's `Hexpm.Utils.docs_html_url/3` (Apache-2.0, fixture commit `3403e0a`): public
  packages are served from `<name with _→->.hexdocs.pm/<version>/`, except names in
  `api assets docs preview search staging stats static` or not matching
  `^[a-z][a-z0-9_]*$`, which use `hexdocs.pm/<name>/<version>/` (the apex also 301s to the
  subdomain). Live release answers carry the same `docs_html_url`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `elixir -e` script, one process per request over the dep's `ebin` dirs, spawned through `TrustedProject::spawn`; JSON to a temp file; Markdown → sanitized blocks/inlines + escaped Markdown** | ~0.2–0.5 s per package, cached by the GUI per version | Ticket's API (`Code.fetch_docs`); same spawn rules as the probe | Native rendering, no webview; links to HexDocs work | Trusted only |
| B. Read the `Docs` chunk in Rust (IFF + zlib + ETF) | ~1 ms, no process | ETF decoder and bounds to maintain | Works untrusted too | Parsing untrusted binary terms |
| C. Download the HexDocs tarball and render HTML | Network | HTML sanitizer, CSS | Needs a webview | — |
| D. Pass raw Markdown to the GUI's Markdown view | — | No model | Same look | Raw HTML from a dependency reaches html5ever |

## Decision
Option A for the ticket; option B recorded as the follow-up if untrusted offline docs are
wanted (it removes the process and the trust requirement).

- `fetch_installed_docs(sup, &TrustedProject, &Toolchain, &InstalledDocsRequest)`: refuses
  (`DocsError::Untrusted`, nothing spawned) unless `toolchain.trusted_for(root)` is this
  token and every `ebin` dir is inside the project; `Toolchain::command(Elixir)` (absent
  untrusted); `project.spawn` (refused after revocation, recorded for `Revocation`);
  stdin/stdout null, stderr captured (1 MiB); deadline (default 30 s) then the tree is
  stopped; output ≤ 64 MiB; schema 1. `ebin_dir(model, app, env)` uses the probe's
  `build_path`.
- Result: `ModuleDocs { module, language, moduledoc, entries: [DocEntry { kind, name, arity,
  signature, doc, deprecated, since }] }`, `DocText::{Markdown(SanitizedDoc), Hidden, None,
  Unsupported}`; modules without a chunk in `missing`.
- Sanitizing (`docs::sanitize(md, base)`): GFM parse; output only headings, paragraphs,
  code, lists, quotes, rules, tables; inline text, code, emphasis, strong, strike, links,
  breaks. Raw HTML dropped (counted); images become links labelled `[image: alt]` (never
  fetched); link targets kept only for `http`/`https`, relative targets resolved against
  the version's HexDocs URL (no `..`, no absolute paths, no `//host`), everything else
  (`javascript:`, `data:`, `file:`, `mailto:`) kept as text. `to_markdown()` re-serializes
  with every Markdown/HTML-significant character backslash-escaped and URLs in `<…>`; a
  test re-parses it and finds no HTML.
- `docs::hexdocs_url(package, version)` mirrors hexpm; `release_docs_url` returns `None`
  for releases without docs (UI: "no docs published for this version");
  `module_docs_url(root, module, Anchor)` builds ExDoc anchors (`#f/1`, `#t:t/0`, `#c:x/1`).
  Opening is the GUI's job (system browser).

## Reasoning
1. Performance: one VM boot per package version, off the UI thread, then cached by the GUI;
   sanitizing is a single pass. 2. Developer experience: the ticket's mechanism with the
   probe's spawn pattern and the trust token; a plain data model the GUI walks; tests on the
   script output and, gated, on a real compiled module. 3. UI polish: docs render natively
   and consistently with the rest of the IDE, links open the exact version on HexDocs, and
   no dependency content can execute or load remote resources (G15).

## Consequences
- Untrusted projects show installed packages with HexDocs links (online) but not offline
  docs, until option B.
- Erlang-format docs show "open HexDocs" (`Unsupported`).

## How to overrule
Option B replaces the body of `fetch_installed_docs` with a chunk reader and drops the
token requirement; the data model stays.
