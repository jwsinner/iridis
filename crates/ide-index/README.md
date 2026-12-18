# ide-index

Structural index (ST-01): tree-sitter parsing of Elixir for open documents, a purpose-built
scanner for the cold workspace index, symbol extraction, a workspace symbol table, and syntax
highlighting. UI-independent:
no GUI types cross this API; everything is plain data with byte offsets and 0-based
line/column positions (columns are UTF-8 bytes). Every fact is *syntactic*.

Decisions: [ADR 0008](../../docs/adr/0008-structural-index-parser-stack.md) (parser stack),
[0009](../../docs/adr/0009-highlighting-query-cursor.md) and [0330](../../docs/adr/0330-highlighting-without-query-compile.md) (highlighting),
[0010](../../docs/adr/0010-index-data-layout-and-cold-scan.md) (data layout, cold index),
[0012](../../docs/adr/0012-interim-benchmark-harness.md) (benchmark harness),
[0070](../../docs/adr/0070-cold-scanner-tokenizer.md)–[0072](../../docs/adr/0072-cold-index-pipeline-parallelism.md)
(cold scanner, its scope, the parallel pipeline).
Performance: [docs/perf/a-10-index.md](../../docs/perf/a-10-index.md),
[docs/perf/a-10b-scanner.md](../../docs/perf/a-10b-scanner.md),
[docs/perf/index-reparse.md](../../docs/perf/index-reparse.md) (keystroke cost, ADRs 0200/0201).

## Open documents

```rust
use ide_index::{Highlighter, HighlightSpan, ParsedFile, OutlineItem};

let mut doc = ParsedFile::new(std::fs::read_to_string(path)?); // parse + extract
doc.edit(start_byte, old_end_byte, "new text");                  // incremental, ~0.1 ms @ 3k lines
doc.edit_many(&edits);                                           // several edits, one reparse
doc.set_text(&reloaded);                                         // full reload

doc.text();            // &str, always the parsed text
doc.version();         // bumps on every edit
doc.has_errors();      // the tree is still usable when true
doc.pos(byte);         // Pos { line, col } (0-based, byte column)
doc.lines().line_start(line); // Option<u32> byte offset
```

`ParsedFile` is `Send`: keep it on the UI thread for small files or move it to a worker. Each
call leaves text, tree, line index and symbols consistent.

Keystroke cost (p95, see docs/perf/index-reparse.md): `edit` ~0.1 ms at 3k lines, ~0.3 ms
at 10k, ~2 ms at 50k. Two things keep it there:

- The grammar is loaded with a lexer patch that makes `end` a reserved word (ADR 0200), so a
  reparse reuses the untouched subtrees instead of rebuilding the file.
  `ide_index::elixir_language()` returns the patched language and
  `ide_index::elixir_language_is_patched()` says whether the patch applied (it falls back to
  the stock grammar if the grammar's layout ever changes).
- An edit inside one `do … end` body that holds no symbol facts shifts the existing facts
  instead of re-walking the tree (ADR 0201). Any other edit re-extracts the whole file at
  about 0.3 µs per line.

`doc.edit_deferred(start, old_end, text)` still works as before: it updates the tree (and so
highlighting) and leaves the symbols stale until `doc.refresh_symbols()`. Use it for files
over ~50k lines. `doc.symbols_stale()` tells you which state you are in.

GUI: no change is required. ide-ui may now call `refresh_symbols()` on every keystroke
instead of waiting for a pause, which keeps breadcrumbs live. After a body edit, that call
plus `outline_into` costs ~0.15 ms at 10k lines. Any other edit falls back to a full
extraction (~2 ms at 10k lines).

### Outline and symbols

```rust
let mut rows: Vec<OutlineItem> = Vec::new();
doc.outline_into(&mut rows);             // reuse the Vec between calls; or doc.outline()
for r in &rows {
    let name = doc.slice(r.name);        // name as written
    // r.kind: Module | Protocol | Impl | Function | PrivateFunction | Macro | Type
    //         | Callback | Describe | Test
    // r.depth for indentation; r.arity_min..=r.arity_max for "name/2" or "name/1..3";
    // r.span for folding/reveal, r.name.start for the cursor jump.
}

let s = doc.symbols();                   // &FileSymbols: the raw facts
s.modules;                               // name as written, parent index, span
s.functions;                             // grouped consecutive clauses, arity range, kind
s.clauses_of(&s.functions[0]);           // each clause: span, name span, guard, body?
s.attributes;                            // @spec/@callback/@macrocallback/@type/@typep/@opaque
s.tests;                                 // describe/test, nested via `parent`
s.heex;                                  // ~H regions (content excludes delimiters)
s.deps_decl; s.deps;                     // mix.exs deps: Literal { list } + elements, or NotLiteral
s.function_at(byte); s.module_at(byte);  // breadcrumbs / clause context
```

`doc.dump()` renders all facts as text (the golden-test format; handy when debugging):
`cargo run -p ide-index --example outline -- path/to/file.ex`.

### Highlighting the visible range

```rust
let mut hl = Highlighter::new();          // one per editor view or thread; reuse it
let mut spans: Vec<HighlightSpan> = Vec::new();
let start = doc.lines().line_start(first_visible).unwrap() as usize;
let end = doc.lines().line_start(last_visible + 1).map_or(doc.text().len(), |b| b as usize);
hl.highlight(&doc, start..end, &mut spans);
for s in &spans {
    // s.start..s.end byte range, sorted and non-overlapping; s.kind is a HighlightKind
    // (Keyword, Function, Module, Atom, String, StringEscape, Sigil, Regex, Comment,
    // DocComment, Number, Constant, Operator, Variable, UnusedVariable, Attribute,
    // Property, Punctuation, Interpolation, Tag). Unstyled text has no span.
    // s.kind.name() gives a stable string for theme files.
}
```

~55 µs (0.7 M instructions) for a 60-line window, independent of file size; no
allocations once the `Vec` has grown. `~H` templates get HEEx tags, attributes and components
(cached per document version). No query is compiled (ADR 0330): `highlights.scm` is written
as Rust rules over the tree, and tree-sitter's query engine is a test-only oracle that the
rules must match span for span on every fixture and on phoenix-with-deps. The first highlight
in a process costs ~25 µs of table setup.

### Editing helpers (B-02, ADR 0150/0151)

```rust
ide_index::prepare_highlighting();       // build the kind tables now (~25 µs); optional
doc.edit_many_deferred(&edits);          // several edits, tree only (multi-cursor)
doc.folds_into(0..=u32::MAX, &mut folds);// Fold { start_line, end_line }: do-blocks, fn, multi-line literals
doc.matching_pair(cursor);               // Some((open, close)) for ( [ { << and do/fn…end at the cursor
doc.context_at(byte);                    // TextContext::{Code, String, Comment} (auto-pairing)
doc.symbols().enclosing(byte);           // Enclosing { module, function, clause, describe, test }
ide_index::toggle_line_comments(lines, &mut out); // `# ` toggle at the lines' common indent
```

## Workspace

```rust
use ide_index::{index_workspace, IndexEngine, IndexOptions, SymbolTable};

let w = index_workspace(root, &IndexOptions::default())?; // skips _build, .git, node_modules
let t: &SymbolTable = &w.table;                            // deps/ indexed and flagged
w.stats;                                                   // files, bytes, timings, errors

// The cold index runs the scanner by default (~3.7 ms for the 8.7 MB Elixir stdlib on
// 16 threads, ~48x faster than tree-sitter); tree-sitter stays selectable:
let opts = IndexOptions { engine: IndexEngine::TreeSitter, ..IndexOptions::default() };

t.lookup("MyApp.Accounts", "get_user", 1);   // &[Candidate]: Module.function/arity
t.members("MyApp.Accounts", "get_user");     // every arity
t.module("MyApp.Accounts");                  // module rows + all members
t.with_module_prefix("MyApp.Acc");           // jump-to-module, quick-open pre-filter
for c in t.candidates() {                    // compact rows for quick-open (24 bytes each)
    t.name(c.module); t.name(c.name);        // interned strings
    t.file(c.file).path; c.line; c.col;      // where to jump (0-based)
    let mut label = String::new();
    t.label_into(c, &mut label);             // "MyApp.Accounts.get_user/1"
}
```

To refresh one file: `t.remove_file(id)`,
`t.add_file(path, is_dep, doc.text().as_bytes(), doc.symbols())`,
`t.finish()`.

### Dependency cache (P-01, ADRs 0260–0262)

```rust
use ide_index::{index_workspace_cached, DepCache, IndexOptions};

let cache = DepCache::default();         // <user cache>/iridis/index, 256 MiB LRU cap
let c = index_workspace_cached(root, &IndexOptions::default(), &cache)?;
let w = c.index;                         // identical to index_workspace(root, ..)
c.cache;                                 // DepCacheStats: locked/stat hits, misses, scanned
// The scanned dependencies' entries are written on a background thread; dropping the
// CachedIndex detaches it. Tests and tools call c.wait_for_writes().
```

Hex deps whose `mix.lock` checksum matches the installed `deps/<app>/.hex` marker load from
an entry keyed by the lock entry, without being walked or read. Other deps under `deps/`
use an entry validated by an `lstat` fingerprint of their files. Bump `FACTS_REVISION` with
any change to the scanner's output; `tests/depcache.rs::facts_revision_guard` enforces it.
`DepCache::new(None)` disables the cache.

**Project files (P-03, ADR 0303).** `DepCache::default().with_project_cache(true)` also
keeps one entry per project root: the rows of every project file with its `lstat` fields,
taken before the file was read. Workers `lstat` each project file and take its rows from
the entry when the fields match; changed, new and racy files are scanned. The result is
identical to a fresh scan. `DepCacheStats::{project_hits, project_misses}` report it. It is
off by default; the GUI should turn it on when it adopts the cached index (step 1 below).

GUI checklist (ide-ui is not changed by P-01). **Done by P-06** (ADRs 0351, 0352;
`crates/ide-ui/src/windex.rs`, `workspace_index.rs`):
1. ~~Where the workspace index is built, call `index_workspace_cached(…)` on the same
   background thread.~~ The GUI builds it after `ttw.s1` on its own worker thread
   (`iridis-index`, at most 4 scanner threads), with the project entry on.
2. ~~Keep the `DepCache` in the app state.~~ One app-wide `DepCache` (`windex::cache()`):
   the user cache directory, or `<IRIDIS_DATA_DIR>/cache/index` when that is set.
3. ~~Log `c.cache`.~~ Each build logs its hits, misses and scanned files at info level and
   the About dialog shows the last one; the worker waits for the writes, the UI never does
   (quit waits up to 150 ms so the next session finds them).
4. ~~Rebuild after `mix deps.get` or a `mix.lock` change.~~ Also after any finished
   `mix deps.*` job but `deps.compile`, and when Elixir sources change (the project entry
   makes that cost the changed files). The build is published to the UI as one `Arc` swap
   and marks `index.workspace_ready`.

### Cold scanner

```rust
use ide_index::Scanner;

let mut sc = Scanner::new();           // one per thread; buffers grow to the largest file
let syms = sc.scan(&bytes);            // &FileSymbols, same facts as the tree-sitter path
sc.scan_into(&bytes, &mut my_symbols); // or into your own FileSymbols
```

No syntax tree and no allocation per file once warm. On valid code its `FileSymbols` equal
the tree-sitter extraction exactly (differential-tested on 1,102 corpus files and 5,000
generated programs); on invalid code `error_nodes` counts unclosed/stray delimiters and
unterminated literals, and recovery differs (ADR 0071). Use `ParsedFile` for open buffers.

## Tests, tools, benchmarks

- `cargo test -p ide-index`: unit, golden (`tests/golden/`; regenerate with
  `UPDATE_GOLDEN=1` and review), incremental-vs-fresh differential, allocation counts.
- `tests/reserved_end.rs`: the patched grammar gives the same tree as the stock one on valid
  code (fixtures, generated programs; corpus with `IRIDIS_CORPUS=a:b … -- --ignored`).
- `tests/incremental.rs`: typing in bodies gives the same symbols as a full extraction, and
  valid edits stay on the edit-local path (corpus variant `-- --ignored`).
- Conformance corpus (not committed):
  `IRIDIS_CORPUS=/path/to/elixir-src cargo test -p ide-index --release --test corpus -- --ignored --nocapture`
- `cargo run --release -p ide-index --example bench_index` — reparse, extraction,
  highlighting timings with p50/p95/p99 and budget checks.
- Scanner vs tree-sitter: `tests/scan_diff.rs` (fixtures always; corpus with
  `IRIDIS_CORPUS=a:b … -- --ignored`), `tests/scan_props.rs` (edge cases, generated programs,
  invalid input; `SCAN_PROPS_CASES=n` for more), `tests/workspace_merge.rs` (parallel table
  equals serial, any thread count).
- `cargo xtask bench instr --package ide-index` — instruction counts (`benches/instr_*.rs`;
  reparse on parse-3k, large-file-10k and the case-heavy shape from
  `fixtures/support/elixir_gen.rs`).
- `tests/depcache.rs`: the cached index equals a fresh scan on every committed and fetched
  fixture; lock, marker, facts-version and file changes invalidate; corrupt, partial and
  swapped entries are discarded; pruning keeps the cap.
- `tests/project_cache.rs`: with the project entry, warm opens equal a fresh scan after
  edits, additions and removals made while closed; only changed files are scanned.
- `cargo run --release -p ide-index --example depcache_report -- [runs]`: fresh vs cold vs
  warm (and warm + project entry) `index.cold` on the fetched fixtures, with an equality
  check; `DEPCACHE_REPORT_THREADS` limits the threads.
- `cargo run --release -p ide-index --example corpus -- /path` — floors, both engines, cold
  index vs floor.
- `cargo run -p ide-index --example dump_tree -- file.ex` — the tree-sitter tree (patched
  grammar, as the IDE parses it).
