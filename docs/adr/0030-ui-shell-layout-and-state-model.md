# 0030 — UI shell layout and state model: one Workspace entity, child entities, typed events

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-04

## Context
A-04 is the GPUI spike shell, and per ADR 0007 it is also the Windows demo. It needs:

- a file tree
- tabbed editors
- three pickers (files, commands, symbols)
- a status bar
- the Application (outline) view

These must stay responsive on projects with tens of thousands of files. Whatever shape we
pick here becomes the shape of `ide-ui`, so it is worth recording.

## Research
- gpui-kit 1.0 / gpui-component 1.0 ship a `Dock`/`DockArea` panel system, a `Tree`, a
  `List` with a delegate, and `h_resizable` splits. I read their sources in
  `~/.cargo/registry/src/*/gpui-component-1.0.0/src/`.
- `Tree` and `List` keep per-item `ListItem` state. Our trees are flat pre-order arenas
  (`ide_fs::ProjectTree`), which map directly onto `uniform_list` over a `Vec<u32>` of
  visible rows. That list renders only the visible range and allocates nothing per row
  outside it.
- `DockArea` persists layouts and supports tabs-in-panels. It also brings a serialization
  format and a lot of chrome we don't need yet.
- Measured on Linux on `fixtures/library` (Xvfb with the lavapipe software renderer, debug
  build, two runs). These numbers come from the About / Performance dialog and the log;
  times are from `main()`:

  | Marker | Time |
  |---|---|
  | window opened | 106 ms |
  | first frame | 110 ms |
  | project visible | 318 ms |
  | outline ready | 314–324 ms |
  | project walk (22 files) | 0.2–0.9 ms |
  | outline (16–17 files, including reads) | 3.7–8.8 ms |
  | RSS, idle with one file open | 196 MiB |

  The RSS is a debug build with software rendering, so it doesn't measure the 150 MiB target.
  A release build on a real GPU (Windows) is the number that counts.

  The ~200 ms between the first frame and the walk starting is the main thread busy with the
  first frames under the software renderer. The walk itself is queued earlier, and
  publishing the tree needs the main thread anyway, so starting the walk earlier would not
  help.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `Workspace` entity owning child entities (`FileTree`, `Editors`, `OutlineView`, `StatusBar`, `Picker`), which talk through typed `EventEmitter` events; our own flat `uniform_list` rows; `h_resizable` split | Visible-range rendering; one notify per child; no per-item entities | Each view is a plain struct with a `Render`; events are greppable enums | Custom-drawn rows we fully control | We own keyboard navigation and scrolling code (~150 lines per list) |
| B. gpui-component `DockArea` + `Tree` + `List` delegates | Per-item state in `Tree`; fine at hundreds of rows, unmeasured at 50k | Less code; layout persistence for free | Polished panel chrome | Pulls the dock's layout format and focus model in before we need them |
| C. One big entity with all state | Every change re-renders everything | Easy at first, then turns into a god object | Same as A | Doesn't scale past the spike |

## Decision
Option A.

- `Workspace` owns the project root, the `ProjectTree` (`Arc`) and the picker item lists
  (`Rc<[PickerItem]>`, built once per walk), and it routes events.
- Children emit `FileTreeEvent`, `EditorsEvent` and `PickerEvent`, and the workspace
  subscribes to them.
- Long work (walk, outline, file reads, the Elixir probe) runs on the background executor.
  Its results come back through `spawn_in` + `update_in`.
- Navigation is `h_resizable` (300 px default, 180–640 px), with Files and Application tabs.

## Reasoning
1. Performance: everything the user scrolls is a `uniform_list` over indices into shared
   arenas, so cost scales with the viewport, not the project size. A child's `cx.notify()`
   re-renders only that child.
2. Developer experience: each panel is testable alone, and the event enums document the
   data flow. Nothing uses global state except the theme and perf markers.
3. UI polish: our own rows let the tree, outline and pickers share one look (badges,
   match highlighting, dirty dots).

## Consequences
- Each list owns its keyboard navigation. A shared `ListNav` helper is a follow-up once a
  fourth list appears.
- Splits, session restore and panel persistence are not done. Revisit `DockArea` when
  they're needed (B-series).

## How to overrule
Swap the navigation column for a `DockArea` with panels wrapping the existing entities. The
event model stays, so the cost is about a day of layout work.
