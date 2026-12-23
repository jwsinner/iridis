# Iridis design system

How views get their sizes, type and colours, and the rules a new view follows. The
decisions behind it are ADRs 0450 (research), 0451 (tokens, palettes, tests), 0452 (fonts
and settings), 0453 (the shell and the primary-action rule) and 0454 (keys). The code is
`crates/ide-ui/src/design/`.

## In one minute

```rust
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

let p = design::colors(cx);          // the active palette (Copy)
div()
    .h(size::ROW)                     // 22 px at the default UI size
    .px(space::S2)                    // 8 px
    .gap(space::S1)                   // 4 px
    .rounded(radius::SM)              // 4 px
    .text_ui()                        // 13/18, the default
    .text_color(p.text_muted)
    .hover(|s| s.bg(p.hover))
    .child(Icon::new(IconName::Folder).size(icon::SM))
```

gpui-kit's widgets (Button, Input, Checkbox, menus, dialogs, lists) already draw from the
palette, because `Palette::apply` fills every gpui-kit theme colour from it. Prefer them.

## Tokens

| Module | Values (px at the default 13 px UI text) | Unit |
|---|---|---|
| `space` | `S0_5` 2, `S1` 4, `S1_5` 6, `S2` 8, `S3` 12, `S4` 16, `S5` 20, `S6` 24, `S8` 32 | rem |
| `size` | `TOOLBAR` 40, `TAB_STRIP` 36 (also every panel header), `STATUS_BAR` 26, `ROW` 22, `ICON_BUTTON` 26, `ICON_BUTTON_SM` 18, `PALETTE_WIDTH` 680, `PALETTE_TOP` 72, `DOT` 8 | rem |
| `size` | `DIALOG` 640, `DIALOG_SM` 560, `SIDEBAR` 300, `DOCK` 220 (and their ranges), `INDICATOR` 2 | px |
| `icon` | `XS` 12, `SM` 14 (rows), `MD` 16 (bars), `LG` 24, `XL` 40 (empty states) | rem |
| `radius` | `XS` 3 (chips), `SM` 4 (rows, small buttons), `MD` 6 (buttons, inputs), `LG` 8 (cards, popovers, dialogs), `FULL` (pills) | px |
| `opacity` | `DISABLED` 0.45 | — |

GPUI's `p_1`, `gap_2`, `px_3` … are the same 4 px grid and are fine to use. Rem values
scale with the UI font size setting; radii and hairlines stay in pixels.

## Type

| Method | Size / line | For |
|---|---|---|
| `text_caption()` | 11 / 14 | counts, badges, timings |
| `text_small()` | 12 / 16 | status bar, hints, details beside a label |
| `text_ui()` | 13 / 18 | everything else (set on the workspace root) |
| `text_title()` | 15 / 20, semibold | panel and dialog titles |
| `text_heading()` | 20 / 26, semibold | page headings (toolchain doctor, welcome) |
| `text_label()` | 12 / 16, semibold | section labels (Title Case, never upper case) |

Fonts are the OS's (ADR 0452). Do not set a family in a view; code views use
`theme.mono_font_family`.

## Colour roles

Read them from `design::colors(cx)`.

| Group | Roles |
|---|---|
| Surfaces | `editor` (documents), `panel` (sidebar, dock, tab strip), `chrome` (toolbar, status bar), `raised` (popovers, dialogs), `inset` (fields) |
| Lines | `border` (hairlines), `border_strong` (control outlines) |
| Text | `text`, `text_muted` (secondary), `text_subtle` (placeholders, disabled), `text_on_accent`, `link` |
| Accent | `accent`, `accent_hover`, `accent_active`, `focus` |
| Interaction | `hover`, `pressed` (translucent overlays), `selected` (focused selection), `selected_inactive` |
| Status | `success`, `warning`, `danger`, `info`, each with a `*_tint` (10 %) |
| Other | `chip` (kbd and badge backgrounds) |

Every text role passes WCAG AA (4.5:1) on every surface it can sit on, in both themes, and
the focus ring and control borders pass 3:1; `design/contrast.rs` tests it. Status colours
are readable as text, so use them for text and icons alike. Use a tint for a background,
never the full colour. To put a translucent colour on a surface for a test or a composite,
`Palette::over(top, under)`.

## Building blocks (`design::ui`)

- `panel_header(cx)`: a 36 px header for a sidebar or dock panel; add the title and icon
  buttons, push trailing ones with `spacer()`.
- `icon_button(id, icon, tooltip, cx)`: a 26 px square ghost button with a tooltip.
- `footer(cx)`: the sticky action bar (below).
- `banner(tone, icon, cx)`: a tinted full-width banner (trust, toolchain).
- `kbd(label, cx)`: a shortcut chip; `badge(label, tone, cx)`: a count or tag pill.
- `empty_state(icon, title, body, cx)`: a centred icon, title and one line of help.
- `dock_empty_state(icon, title, body, action, cx)`: the same for a dock panel (it fits the
  220 px dock), with the next action as a button and its key in the help (ADR 1043).
- `section_label(text, cx)`.
- `Tone::{Success, Warning, Danger}`: `fg(cx)` and `tint(cx)`.

## Rules

1. **No literal colours or sizes in views.** `rgb(…)`, `hsla(…)`, `px(12.)` outside a named
   `const`, `text_sm()`, `rounded_md()`, `.opacity(0.5)` fail `design::lint`'s test. A
   view's own layout dimension (a column width) goes in a named `const` once. Older files
   are in the lint's `ALLOWED` list; the list only shrinks (the test fails if a file drops
   below its count too, so lower the count when you clean one up).
2. **Primary actions are always visible.** If a view's content can scroll, its actions go
   in `ui::footer`, after the content, which sits in a `flex_1().min_h_0()` scroll area.
   The primary button is last (trailing), Cancel before it. An irreversible action (install,
   replace in project, delete) gets a confirm step whose footer says what will happen.
3. **Flat panels, raised popovers.** Panels are separated by hairlines (`border`), never
   shadows. Only floating surfaces (palette, menus, dialogs) are raised: `raised`, a border
   and `shadow_lg()`. No blur.
4. **Selections are inset and rounded** (`radius::SM`), `selected` when the list has focus
   and `selected_inactive` when not — that is the list's visible focus.
5. **Titles in Title Case**, section labels in `text_label`, never upper case (see Wording).
6. **Every control is reachable by keyboard**: a toolbar or panel button dispatches an
   action that is in the command palette or bound (the reachability test checks), and its
   tooltip shows the shortcut via `actions::shortcut_label`. Every icon-only control has a
   tooltip (ADR 1045). A Show command, or a click on a sidebar icon or a dock tab, moves the
   keyboard into the panel; Escape returns it (ADRs 1044, 1020).
7. **Nothing allocates per frame for styling.** Tooltip strings are built when shown, or
   once (`OnceLock`); colours and tokens are `Copy`.
8. **Cut whole fields, not words**: a header with many values puts them in priority order
   and drops the last whole, with a "…" and the full text in a tooltip (ADR 1040).

## Wording (ADR 1022)

- **Names of things are in Title Case**: views, tabs, commands, buttons, dialog titles,
  empty-state titles and modes ("Restricted Mode"). Articles, conjunctions and short
  prepositions stay lower case inside a name ("Keys for This View", "Go to File").
- **Prose is in sentence case**: descriptions, notices, tooltips' explanations, table
  and row labels ("Window opened", "First test runnable").
- **Name a view as the window shows it**: "the Run dock", "Packages", "the Runtime
  view". Never in upper case ("PROCESSES"), even for emphasis.
- **Say what to do, then why**: "Open a folder first", "Trust this folder to run
  tests". A disabled control's tooltip gives the reason.
- **Units and counts are captions**, not part of the name: "Processes  412".

## Settings and keys for users

`settings.txt`: `ui.theme system|light|dark`, `ui.font_family`, `ui.font_size`,
`editor.font_family`, `editor.font_size` (applied on save); the file ends with a
commented list of every other key, its default and its palette command (ADR 1023). `keymap.txt`:
`<keys> <action> [context]`, `none` to unbind (applied at startup). See the demo READMEs.
