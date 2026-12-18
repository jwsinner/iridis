# ide-search

Quick-open and the command palette (B-04), project search and replace (B-05).
UI-independent (tickets §4); a hot crate (§3.4): steady-state quick-open keystrokes
allocate nothing.

Decisions: [ADR 0160](../../docs/adr/0160-quick-open-matcher-and-candidate-layout.md)
(matcher, candidate layout, narrowing, ranking),
[0161](../../docs/adr/0161-project-search-engine.md) (search engine, filters, overlays),
[0162](../../docs/adr/0162-replace-preview-and-conflicts.md) (replace preview and conflicts);
[0034](../../docs/adr/0034-demo-domain-slices-fs-search-toolchain.md) (the A-04 slice).
Performance: [docs/perf/b-04-quickopen.md](../../docs/perf/b-04-quickopen.md),
[docs/perf/b-05-search.md](../../docs/perf/b-05-search.md).

## Quick-open

```rust
use ide_search::{CandidateKind, Candidates, QuickOpen};

// Once per source (rebuild or push when the file list / symbol table changes):
let mut files = Candidates::with_capacity(paths.len(), total_bytes);
for p in &paths { files.push(CandidateKind::Path, p); }          // "lib/a/account.ex"
let mut symbols = Candidates::new();
for c in table.candidates() {                                     // ide_index::SymbolTable
    symbols.push_with(CandidateKind::Symbol, |s| table.label_into(c, s)); // no alloc each
}
files.set_bias(open_file_index, 50);                              // optional: open/recent first

// One QuickOpen per picker; call update on every keystroke:
let mut qo = QuickOpen::new(200);
for m in qo.update(&files, "accnt") {                             // &[Match], best first
    let text = files.get(m.index);                                // index into `files`
}
qo.total_matches();                                               // "123 of 50,000"
let mut pos = Vec::new();
qo.positions(&files, m.index, &mut pos);                          // matched byte offsets (visible rows)
```

- Case-insensitive (ASCII), `\` = `/`, spaces in the query ignored.
- Ranking: exact basename/stem (`account` = `account.ex`, `deposit` = `Mod.deposit/2`)
  first; then the optimal fzf-v2-style alignment (word starts, camelCase, path and module
  separators, consecutive runs), basename preferred; ties by shorter text, then index.
  Deterministic: typing, backspace and pasting give the same ranking as a fresh query.
- Typing narrows the previous result set; backspace reuses a kept level (no scoring).
  Pushing to or clearing the set (or `set_bias`) resets the levels automatically.

Command palette:

```rust
use ide_search::CommandPalette;
let mut p = CommandPalette::new();
let iex = p.add("Open IEx", &["repl", "console", "iex shell"]);
for m in p.update("repl", 50) {          // &[PaletteMatch]
    p.title(m.command);                  // "Open IEx"
    m.alias.map(|_| p.matched_text(m));  // Some("repl"): show as a hint
}
p.set_bias(iex, 10);                     // recently used first
```

## Project search

```rust
use ide_search::*;

let q = SearchQuery::regex(r"def (\w+)").case(Case::Smart).whole_word(false).compile()?;
let filter = PathFilter::new("lib/**, test", "*.eex")?.with_deps(user_ticked_deps);
let overlays: Vec<Overlay> = dirty_docs.iter()             // ide-doc snapshots, O(1)
    .map(|(file_index, doc)| Overlay::from_snapshot(*file_index, &doc.snapshot()))
    .collect();
let cancel = CancelToken::new();                            // cancel.cancel() from the UI
let summary = ProjectSearch::new(&q, &file_list)            // &[impl AsRef<Path>], from ide-fs
    .root(&project_root)
    .filter(&filter)
    .overlays(&overlays)
    .run(&cancel, |batch| {                                 // on this thread, as they arrive
        for f in &batch.files {                             // f.file = index into file_list
            for l in batch.lines_of(f) {                    // l.line (0-based), l.offset
                let preview = String::from_utf8_lossy(batch.preview_of(l));
                for m in batch.submatches_of(l) { /* m.start..m.end, byte offsets */ }
            }
        }
    });
summary.truncated;   // the 20,000-match cap was hit (SearchOptions::max_matches)
```

- Run it on a background thread/executor; the closure gets batches as workers produce them
  (first hit at once). Batches arrive in any file order: group by `f.file`.
- Offsets are bytes into the file's text without a UTF-8 BOM (ide-doc coordinates).
- `PathFilter::default()` excludes `deps/`, `_build/` (first component) and `.git`.
  Without a filter every listed file is searched.
- Binary files (NUL in the first 8 KiB) and files over 32 MiB are skipped and counted.

## Replace

```rust
let targets: Vec<ReplaceTarget> = batches.iter()
    .flat_map(|b| b.files.iter().map(|f| ReplaceTarget { file: f.file, source: f.source }))
    .collect();
let mut plan = ReplacePlan::new(&q, "defp ${1}_impl", &file_list, &targets, &overlays);
plan.conflicts;                       // changed since the search: not planned, show them
let mut pv = Preview::default();
for fp in &mut plan.files {
    fp.preview_into(&mut pv);         // before/after per changed line, with ranges
    fp.set_enabled(0, false);         // user unticked a match
}
for fp in &plan.files {
    if open_in_editor(fp.file) {
        fp.check_buffer(doc.version().get(), doc_text)?;           // refuse if typed since
        // one editor transaction (one undo group): enabled edits in reverse order
        for e in fp.edits().iter().rev().filter(|e| e.enabled) {
            editor_replace(e.range.start..e.range.end, fp.replacement_str(e).unwrap());
        }
    } else {
        let (len, hash) = fp.apply_to_disk(&file_list[fp.file as usize])?; // re-checks disk
    }
}
```

## For the GUI (ide-ui)

Nothing has to change: `FuzzyMatcher` (the A-04 slice: `default`, `set_query`, `filter`,
`match_positions`, `score`, `Match`) is unchanged. To get B-04's ranking, narrowing and
zero-allocation keystrokes, `picker.rs` should:

1. Build a `Candidates` when the picker's items are created (instead of keeping only
   `Rc<[PickerItem]>` search strings): `CandidateKind::Path` for files, `Symbol` for
   module/function/test labels (`push_with` + `label_into`), `Plain` for anything else.
   Keep `PickerItem` for payloads; candidate index = item index.
2. Replace `FuzzyMatcher` + `Vec<Match>` with one `QuickOpen::new(LIMIT)`; on
   `InputEvent::Change` call `quick.update(&cands, &q)` and use the returned `&[Match]`
   (same `Match { index, score, len }` type).
3. For highlights call `quick.positions(&cands, m.index, &mut self.positions)` for visible
   rows (byte offsets into the candidate text, as before).
4. The command palette: `CommandPalette::add(title, aliases)` per command (aliases from the
   command registry: e.g. IEx → "repl", "console"), show `matched_text` as a hint when
   `alias` is `Some`.

## Tests, benchmarks

- `cargo test -p ide-search`: unit tests, `tests/quickopen.rs` (ranking expectations,
  property tests against a naive subsequence matcher, narrowing = fresh),
  `tests/allocs.rs` (0 allocations per keystroke on 50k candidates), `tests/search.rs`
  (options, filters, BOM, dirty buffers, parallel = serial, cap, cancellation, replace
  preview = applied result, conflicts).
- `cargo xtask bench instr --package ide-search`: `benches/instr_quickopen.rs`,
  `benches/instr_search.rs`. `cargo xtask bench wall`: `benches/wall_search.rs`.
- `cargo run --release -p ide-search --example search_report -- quickopen DIR...` and
  `-- project --rg PATH DIR...`: the wall-clock and ripgrep tables in docs/perf.
