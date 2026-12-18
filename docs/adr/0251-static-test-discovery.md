# 0251 — Static test discovery: the cold scanner plus a read-only ExUnit declaration pass

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-01

## Context
TE-01 asks for the test tree (app/file/module/describe/test) from ST-01 before any run, in
untrusted projects too. ST-01 (`ide-index`) already extracts `describe`/`test` blocks with
names, spans and an `interpolated` flag, through two engines with identical facts on valid
code: tree-sitter for open buffers and the purpose-built cold scanner (ADR 0070–0072, ~48×
faster). W2 also shows tags, and `mix test --only tag` needs them, but neither engine
records `@tag`, `@describetag`, `@moduletag`, `doctest` or `use ExUnit.Case, async:`.
This lane may add read-only helpers to `ide-index` but not touch `src/grammar/` or the
reparse path.

## Research
- ExUnit 1.19.7/1.20.5 `ExUnit.Case` (Apache-2.0; read for behaviour, no code copied):
  `register_test/6` builds the name as `"#{test_type} #{describe} #{name}"` (or without the
  describe), hashes names over 255 bytes (`build_test_name/1`, md5 suffix); tags are
  `tags ++ @tag ++ @describetag ++ @moduletag`, each accumulated newest first, normalized so
  the first occurrence of a key wins; `@tag` is deleted after each test; `@moduletag` and
  `@describetag` apply to tests defined *after* them; `test "name"` without a body is tagged
  `:not_implemented`. `doctest` registers one test per example at compile time.
- The scanner keeps its token array after `scan_into` (strings, heredocs, sigils and
  comments are single tokens or absent), so a second linear walk over those tokens finds
  the declarations without re-tokenizing and without false hits inside strings or comments.
- tree-sitter for discovery: correct, but ~48× slower on cold trees and needs a tree per file;
  test directories are cold (most test files are not open).
- A regex/line scan: cheap, but matches `@tag` inside heredocs, `@moduledoc` text and
  strings, and cannot tell where a call without parentheses ends.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Scanner facts + `Scanner::exunit_decls_into` (new read-only method over the last scan's tokens); ExUnit's rules applied in `ide-exunit`** | One tokenization per file; the extra pass touches only tokens; 0 allocations once buffers are warm | `ide-index` change is additive (one new file, one `mod` line); rules live with the ExUnit code | Tags, async, doctests in the tree before any run | Scanner and tree-sitter differ on invalid code (ADR 0071): discovery of a file mid-edit can differ from its outline |
| B. Extend `FileSymbols` with tags | Same | Changes both engines, the golden files and the differential tests; touches extraction on the reparse path | Same | Out of this lane's scope |
| C. tree-sitter per file | ~48× slower cold | Tree walking code for attributes | Same | — |
| D. Line regexes | Fastest | Wrong inside strings and heredocs | Phantom tags | — |

## Decision
Option A. `ide_index::Scanner::exunit_decls_into(src, &mut Vec<ExUnitDecl>)` reports
`Tag`/`DescribeTag`/`ModuleTag`/`Doctest`/`Use` with the expression and argument spans; an
argument expression ends at the end of its line unless the line ends with `,` or a binary
operator, or the next line starts with one. `ide_exunit::Discoverer::discover(src)`
produces modules (full nested names, case module, literal `async:`), describes and tests
with 1-based lines and effective tags (ExUnit's precedence), and flags what the text
cannot name: `Generated` (interpolated names), `Doctest`, `Inexact` (undecoded `\x`/`\u`
escapes, names over 255 bytes), `NotImplemented`. Declarations inside function or test
bodies are ignored. Open buffers use the same path (the scanner on the buffer text), so one
engine decides the test tree.

## Reasoning
1. **Performance.** Discovery is a cold path over whole test trees; the scanner is the
   fastest engine the project has, and the declaration pass reuses its tokens, so the cost
   over the existing scan is one walk over a `Vec` of 16-byte tokens. The scanner's and
   discoverer's buffers are reused across files. Numbers (`docs/perf/d-exunit.md`): 5,857
   tests in hexpm's and its deps' 337 test files in 16.6 ms cold, 19.2 ms with the reads;
   unchanged files are skipped by content hash.
2. **Developer experience.** No change to extraction, the grammar or the reparse path; the
   ExUnit-specific rules (names, tag precedence) sit next to the code that reconciles them
   with runtime events, and are unit-tested against ExUnit's documented behaviour, then
   checked against real runs (no static test is `missing_at_runtime` on the fixtures).
3. **UI polish.** The tree shows tags, async and doctests before the first run, and
   generated tests as one honest "generated" entry instead of a wrong guess.

## Consequences
- Tests defined by other macros (`property` from StreamData, Wallaby's `feature`, case
  template helpers) are not seen statically; they appear as runtime-discovered after a run.
- If the scanner and tree-sitter ever disagree on valid code, `tests/scan_diff.rs` in
  `ide-index` catches it before discovery does.

## How to overrule
Move discovery to tree-sitter by feeding `ParsedFile::symbols()` and a tree walk for the
attributes into the same `FileTests` shape; `Catalog` is unchanged.
