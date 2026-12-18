# ide-doc

The canonical text of every open document (spec ED-01, §8.2, UX-02): rope, versions, undo
groups, change log for consumers, encoding and line endings, disk stamps, conflict-checked
saves, recovery snapshots. UI-independent (tickets §4); a hot crate (§3.4): steady-state
keystrokes allocate nothing.

Decisions: [ADR 0120](../../docs/adr/0120-ide-doc-rope.md) (rope: ropey 2, the editor's
type), [0121](../../docs/adr/0121-ide-doc-and-the-editor-buffer.md) (store canonical,
editor is a view, editor owns undo; **the B-02 checklist**),
[0122](../../docs/adr/0122-ide-doc-versions-history-and-change-log.md) (versions, undo,
change log), [0123](../../docs/adr/0123-ide-doc-recovery-snapshots.md) (recovery),
[0124](../../docs/adr/0124-ide-doc-encoding-line-endings-and-saving.md) (encoding, line
endings, saving). Performance: [docs/perf/b-01-doc.md](../../docs/perf/b-01-doc.md).

## Model

- `DocStore` owns the open documents (one thread, no locks), at most one per path (pass
  canonical paths). `DocId` = slot + generation: stale ids find nothing.
- `Document`: `rope()` (`ide_doc::Rope` = `ropey::Rope` 2.0.0-beta.1), `version()`
  (`u64` from 1, +1 per change, never reused; `.lsp()` for LSP's `i32`), path, encoding,
  line endings, disk stamp, dirty flag.
- Byte offsets everywhere. Lines end at `\n`; the `\r` of CRLF is content. Columns:
  `pos()` UTF-8 bytes (ide-index's `Pos`), `pos_utf16()` (LSP), `pos_chars()` (gpui-base's
  `Position`), each with its inverse (`byte_of`, `byte_of_utf16`, `byte_of_chars`).
- Two ways text changes, never both for one document:
  - **with a view** (the GUI editor): `sync_from_view` adopts the editor's rope after
    each change; the editor's undo is authoritative; transactions are refused
    (`EditError::ViewAttached`);
  - **headless**: transactions, `undo`, `redo` here.

## In the GUI (B-02)

The full checklist is in ADR 0121; the core of it:

```rust
use ide_doc::{DocStore, LoadedFile, ViewEdit, Cursor, Changes};

let mut store = DocStore::with_recovery(data_dir.join("recovery"))?;   // once

// Open: the editor builds its rope, the store adopts it (no second copy).
let file = LoadedFile::read(&path)?;
if file.is_lossy() { state.set_readonly(true, cx); }      // non-UTF-8: read-only
state.set_value(file.text(), window, cx);
let opened = store.open_viewed(file, state.text())?;      // checks the editor kept the bytes
let parsed = ide_index::ParsedFile::new(opened.text);     // the decoded String, moved
let mut index_cursor = Cursor::new(store.get(opened.id).unwrap());

// Every editor change (subscribe to gpui-kit's InputEditsEvent):
let doc = store.get_mut(id).unwrap();
if doc.sync_from_view(ev.edits().iter().map(|(e, after)| ViewEdit {
    start: e.start_byte, old_end: e.old_end_byte, new_end: e.new_end_byte, after,
})).is_err() {
    doc.resync_from_view(state.read(cx).text())?;        // a bug; logged
}

// Timer (1 s): recovery snapshots off the input path.
store.tick();

// Save on a background executor:
let job = store.get(id).unwrap().save_job()?;            // O(1) snapshot
let done = job.run()?;                                   // conflict check, atomic, fsync
store.get_mut(id).unwrap().finish_save(done);
```

Edits that do not come from typing (format, code actions, replace in an open file) go
through the editor (`apply_lsp_edits` with `doc.pos_chars(..)` positions, or
`set_selected_range` + `replace`); they come back through `sync_from_view`.

## Formatting: one minimal edit (C-07, ADR 0361)

`reformat::Reformat::plan(old, formatted, keep)` (pure, off the UI thread) turns a
formatter's whole-file answer into one edit: the byte range from the first change to the
last and its replacement, from a histogram line diff (imara-diff). With `keep` (a selection)
only the hunks touching those lines are applied (Format Selection). `map(old, offset)`
moves a cursor with the code it was on; `pieces(old)` lists the changed regions inside the
edit, for consumers whose cost grows with an edit's size (the GUI's highlighter reparses
only those, ADR 0361); `with_line_ending` turns LF output into CRLF for CRLF documents.

```rust
use ide_doc::Reformat;
let old = "defmodule A do\ndef f(  x ),do: x\nend\n";
let new = "defmodule A do\n  def f(x), do: x\nend\n";
let plan = Reformat::plan(old, new, None).unwrap();
assert_eq!(plan.apply(old), new);
let cursor = old.find("x )").unwrap();                 // on the `x`
assert_eq!(&new[plan.map(old, cursor)..][..1], "x");
```

## Formatting: one minimal edit (C-07, ADR 0361)

`reformat::Reformat::plan(old, formatted, keep)` (pure, off the UI thread) turns a
formatter's whole-file answer into one edit: the byte range from the first change to the
last and its replacement, from a histogram line diff (imara-diff). With `keep` (a selection)
only the hunks touching those lines are applied (Format Selection). `map(old, offset)`
moves a cursor with the code it was on; `pieces(old)` lists the changed regions inside the
edit, for consumers whose cost grows with an edit's size (the GUI's highlighter reparses
only those, ADR 0361); `with_line_ending` turns LF output into CRLF for CRLF documents.

```rust
use ide_doc::Reformat;
let old = "defmodule A do\ndef f(  x ),do: x\nend\n";
let new = "defmodule A do\n  def f(x), do: x\nend\n";
let plan = Reformat::plan(old, new, None).unwrap();
assert_eq!(plan.apply(old), new);
let cursor = old.find("x )").unwrap(); // on the `x`
assert_eq!(&new[plan.map(old, cursor)..][..1], "x");
```

## For consumers (index, LSP, search)

Keep a `Cursor` per document and poll it when notified (or on a debounce):

```rust
match cursor.poll(doc) {
    Changes::UpToDate => {}
    Changes::Edits(edits) => {
        // edits.old_version() -> edits.new_version(); apply in order
        for e in edits {                                   // Edit { start, old_end, text: &str }
            parsed.edit_deferred(e.start, e.old_end, e.text);
        }
    }
    Changes::Resync { .. } => parsed.set_text(&doc.text_string()),
}
```

LSP: collect the edits since the last `didChange` into `TextChange`s and send them with
`doc.version().lsp()`; `Resync` → one full-text change. Polling allocates nothing; the
log keeps the last 4 MiB / 64k edits (`set_log_limits`), a consumer further behind gets
`Resync`.

## Headless editing

```rust
let mut store = DocStore::new();
let id = store.open("lib/app.ex")?;            // or store.create("text") for an untitled buffer
let doc = store.get_mut(id).unwrap();
doc.insert(0, "# hi\n")?;                      // one change: version +1, one undo group
let mut tx = doc.transaction()?;               // several edits, one version, one group
tx.replace(10..12, "x")?;
tx.delete(0..2)?;                              // coordinates after the previous edit
tx.commit();                                   // drop without commit = revert
doc.undo()?; doc.redo()?;                      // new versions; typing and backspace runs coalesce
doc.break_undo_group();                        // explicit boundary
doc.save()?;                                   // conflict-checked; BOM + text written back verbatim
```

## Files, encodings, external changes

- UTF-8 with or without BOM; text kept verbatim (LF, CRLF, mixed, CR): saving an
  unchanged document rewrites the identical bytes. `doc.newline()` is the dominant
  terminator for new lines.
- Non-UTF-8 files decode lossily and are **read-only**: every save path returns
  `SaveError::ReadOnly`.
- `doc.check_disk()` → `Some(Unchanged | Touched(stamp) | Modified(stamp) | Deleted)`, `None`
  for untitled (stat first,
  xxh3 only if length or mtime changed): the hook for B-06's watcher. Saves refuse with
  `SaveError::Conflict` when the file changed since load/save; `save_job()?.force()` to
  overwrite. `doc.reload(file)` / `reload_from_view(file, rope)` for "reload from disk".

## Recovery

`DocStore::with_recovery(dir)` starts one writer thread. `tick()` snapshots each dirty
document unchanged for one tick (or dirty for ten), at most one job in flight per
document; clean or closed documents lose their snapshot. After a crash:

```rust
for (file, r) in ide_doc::recovery::scan(&dir)? {
    let rec = r?;                       // verified: length + xxh3 of the text
    if rec.disk_changed()? { /* offer compare / keep */ }
    let id = store.restore(&rec)?;      // headless; the GUI applies rec.text via the editor
}
```

Format: plain files `<key>.snap`, a short text header then the text (see `recovery.rs`).

## Tests and benchmarks

```sh
cargo test -p ide-doc                          # unit, behaviour, round trips, crash recovery
cargo test -p ide-doc --test allocs            # zero allocations per keystroke
PROPTEST_CASES=20000 cargo test --release -p ide-doc --test props
cargo xtask bench instr --package ide-doc      # instruction counts (benches/instr_doc.rs)
cargo bench -p ide-doc --bench wall_doc        # wall clock: open, save, snapshot, floors
```

The 50k-line fixture is generated (`tests/common/fixture.rs`); nothing large is committed.
