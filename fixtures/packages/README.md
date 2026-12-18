# Package-edit fixtures

Spec §11.1 item 8 (ticket A-03), for the dependency edit planner (C-12). Each directory is
one `mix.exs` shape; the planner's expected behaviour is in the right column. Removal
(C-15) uses every directory: see `crates/ide-hex/tests/remove.rs`. Nothing here
is fetched or compiled.

| Directory | Shape | Expected |
|---|---|---|
| `simple/` | `defp deps do [ … ] end`, formatted | style-matching insertion |
| `empty_deps/` | `[]` | insertion into the empty list |
| `comments/` | comments between entries, a commented-out dep, a comment after the last entry | insertion keeps comments; the commented dep is not "declared" |
| `trailing_comma/` | trailing comma after the last entry (not `mix format`ted, on purpose) | insertion keeps the trailing-comma style |
| `one_line/` | `deps: [ … ]` inline in `project/0`, one line (not formatted, on purpose) | insertion in the inline list |
| `declared/` | `:jason` with `only:`, a requirement with `and`, `override:`, `path:` and `git:` deps | adding `:jason` routes to the declaration |
| `conditional/` | `if … do [ … ] else [ … ] end` | non-literal: copyable tuple + candidate locations, no edit |
| `concatenated/` | `base_deps() ++ dev_deps()` | non-literal: candidates `base_deps/0`, `dev_deps/0` |
| `helper_built/` | `Enum.map(@attr, …) ++ [dep(:jason)]` | non-literal, no edit |
| `conflicting/` | `plug ~> 1.16` with `plug_cowboy ~> 1.0` | resolution fails with a conflict (needs Hex) |
| `retired/` | a package that doesn't exist, a version that doesn't exist | missing release / package errors (needs Hex) |
| `umbrella/` | umbrella root with tooling deps; `apps/core`, `apps/web` (`in_umbrella`) | a runtime package targets the chosen child app |
| `multiline_tuple/` | a tuple split over two lines (`github:`, `branch:`, `override:`), a comment line before an entry with `only:`/`runtime:` (C-15) | removing any entry deletes exactly its lines or its element; the comment line stays |

Also relevant: `fixtures/parse/mix_not_literal.exs`. Recorded Hex metadata, a fixture
server, network failure, external edits during fetch, lock changes and cancellation are
part of C-11/C-13's own tests, not files here.
