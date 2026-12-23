# 0775 — Session: views in group order (a file twice when in two groups) and an `editor-groups` layout line; restore installs the layout before the files load

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0323 (B-06 session), 0770

## Context
Restore after a restart must reproduce the groups, their tabs and their sizes; `ttw.s1`
must not change with a restored split. B-06's session (`ide_fs::session::Session`) holds
`documents` (path, view string, disk stamp), an `active` index and opaque `layout` lines
that unknown builds ignore.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. A new session field for groups | — | changes ide-fs's format and its tests | — | older builds reject it |
| B. Documents in group reading order (a file in two groups listed twice, each with its view), and one layout line `editor-groups 1 <focused leaf> <tree>`, the tree as `h|v <n> (<fraction> <node>)*` and leaves as `g <tabs> <active> <pinned>` | one line; parsed in microseconds | `Layout::encode`/`decode` are pure and round-trip tested; malformed lines give one group | — | an older build reading a split session opens each file once (it dedups by path) in one group: acceptable |

## Decision
B. The line is written only with more than one group or a pinned tab, so a one-group
session is byte-for-byte what B-06 wrote.

Restore: `set_restore_groups` decodes the line before the files load; a line whose tab
counts do not match the documents is ignored (one group). The groups exist from the first
frame (empty), the active file loads first into the focused group as before, so `ttw.s1`
waits for one file as before. When the rest have loaded, `apply_restore_plan` places each
saved tab (the first view of a file is the owner, later ones mirrors), applies each view's
cursor and scroll, restores pins and active tabs, and drops groups left empty by files that
no longer exist.

## Reasoning
1. Performance: the restore still reads files off the UI thread in one batch; the plan is a
   few vector operations.
2. Developer experience: ide-fs is untouched.
3. UI polish: the split appears in the first frame, with the saved proportions.

## Consequences
- The `active` index points at the focused group's active view.
