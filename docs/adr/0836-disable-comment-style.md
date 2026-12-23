# 0836 — "Disable for this line" writes Credo's comment in the project's own style

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0694, 0697

## Context
Credo understands several disable comments:

- `# credo:disable-for-next-line [Check]` above the line;
- `# credo:disable-for-previous-line [Check]` below it;
- `disable-for-lines:N` and `disable-for-this-file`.

Each can name a check or not. Projects pick one style. N-01's `Fix` record
(`find`/`replace` on the reported line, applied as one editor edit by Apply Suggested Fix)
is the shape O-02 will reuse.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Always `# credo:disable-for-next-line Check` | — | can clash with a project that writes `previous-line` or bare comments | — | — |
| B. Learn the style from the project's existing comments (majority of next-line vs previous-line, named vs bare), defaulting to A; emit a `Fix` | one pass over the sources that contain `credo:disable`, once per folder, off the UI thread | matches the code around it | the fix label names the check ("Disable IoInspect for This Line") | — |
| C. `disable-for-this-file` | — | hides future issues of the whole file | — | — |

## Decision
B.

- **Learning:** `disable::CommentStyle::detect` reads the texts of `lib/`, `test/`, `apps/`
  and `config/` sources that contain `credo:disable`. At most 4,000 files are walked, in
  the background task that parses the first Credo result. The style is kept for the folder.
- **The fix:** `disable::disable_fix` builds a `Fix` whose `find` is the trimmed line and
  whose `replace` puts the comment on its own line at the same indent, above or below. The
  file's line ending (LF or CRLF) is kept.
- **Applying it:** Alt+Enter (Apply Suggested Fix) on the line, or the fix button in the
  Problems details. It is one editor edit, so Undo removes it. The tool's own fixes come
  before N-01's in the suggestion order.
