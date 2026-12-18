# 0124 — Encoding, line endings, disk stamps and saving in ide-doc

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-01, under spec §13.0 (lead agent reviews) · **Tickets:** B-01, B-02, B-06

## Context
B-01: CRLF/LF/mixed and BOM files round-trip byte-identical; non-UTF-8 files open
read-only (the demo's behaviour, ADR 0031); external-change detection hooks for B-06
(disk stamp: mtime, size, content hash at load and save). The demo saves through
`ide_fs::write_text_checked`, whose stamp hash is `DefaultHasher` (SipHash, ~1.5 GB/s,
not stable across Rust releases) and which takes a `&str`.

## Research
- Byte-identical round trip is trivial if the text is kept verbatim: only the BOM is
  outside the text (U+FEFF is valid UTF-8, but keeping it out of the text keeps column 0
  and the editor's first character honest).
- gpui-base and ide-index count lines by `\n` only; LSP also accepts `\r` and `\r\n`.
  Keeping `\n` as the only line terminator in positions makes the store, editor and index
  agree; the `\r` of CRLF is the last byte of its line's content.
- Hashing 1 MB: SipHash ~0.7 ms, xxh3 ~0.04 ms (on the `edit.open` path).
- Streaming the rope's chunks through a 256 KiB buffer writes a 1 MB file in ~4 calls
  without materializing a `String`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Verbatim text, BOM as a flag, line endings detected (not normalized), `\n`-only line model; own load/save in ide-doc with an xxh3 `DiskStamp`; atomic temp + fsync + rename, in-place fallback (Windows sharing violations)** | One read, one validation, one hash at open (~0.04 ms hash per MB); save streams the rope | Encoding lives with the document; `disk_state()` / `Document::check_disk()` for B-06; stamps stable across builds | Mixed files stay exactly as they were | Duplicates ~40 lines of ide-fs's atomic write |
| B. Normalize to LF in memory, restore on save | Same | Positions differ from the file (LSP, external tools) | Mixed files silently rewritten | Not byte-identical for mixed files |
| C. Save through `ide_fs::write_text_checked` | SipHash on open; `&str` requires materializing the rope (1 copy per save) | Reuse | — | Unstable hash for session-restore stamps |

## Decision
Option A.
- `LoadedFile::read`: one `fs::read` + `stat`; BOM stripped (`Encoding::Utf8Bom`);
  `LineEndings { lf, crlf, cr }` counted (vectorized `\n` count + `memchr` for `\r`);
  invalid UTF-8 → lossy text, `is_lossy()`, the document is read-only and every save
  path returns `SaveError::ReadOnly`.
- `Document::newline()` = dominant terminator (CRLF only when CRLF pairs are the
  majority) for the editor's Enter (ADR 0121 step 10).
- `DiskStamp { len, modified, hash: xxh3 }` of the exact file bytes; `disk_state()`
  compares `stat` first and hashes only when length or mtime differ, returning
  `Unchanged | Touched | Modified | Deleted`.
- Saves refuse to overwrite a file that changed since load/save (`Conflict`) unless
  `SaveJob::force()`; save-as onto another existing file is a conflict unless forced.
  `SaveJob` is an O(1) snapshot that runs on any thread.

## Reasoning
1. **Performance.** The open path's passes are each tens of µs per MB; the hash is ~20×
   cheaper than SipHash; saves never build a `String`.
2. **Developer experience.** One crate owns "what is this file and how do I write it
   back"; B-06 gets `check_disk()` and stable stamps.
3. **UI polish.** No silent rewrites of line endings or BOMs.

## Consequences
- `ide_fs::stamp` stays for the demo until B-02 lands; afterwards it can be deleted or
  reimplemented on `ide_doc::disk_state` (follow-up for B-03/B-06 owners).
- New lines typed into CRLF files are LF until B-02 maps Enter (ADR 0121).
- Encodings other than UTF-8 remain read-only (a later ticket can add transcoding).

## How to overrule
Normalization (B) would be a load/save option on `LoadedFile`/`SaveJob`; using ide-fs (C)
means adding a chunked writer and an xxh3 stamp to ide-fs first.
