# 0779 — Tab commands: Close Other / Left / Right, First / Last, Pin; pinned tabs stay first and survive closing others; one question for many unsaved files

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0750, 0782

## Context
V-02's lead note asks for Close Other Tabs, Close Tabs to the Left/Right, First/Last Tab
and Pin Tab, each in the palette and the tab context menu, with an action id the
translation table can target.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Each closed file asks on its own | — | reuses `close` | a dialog per unsaved file | — |
| B. Clean files close at once; views of files open elsewhere close as views; one dirty file asks as Close Tab does; several ask once: "Save changes to N files?" (Save All, Don't Save, Cancel) | — | `close_views` | one question | none |

## Decision
B. The commands act on the focused group. Pinned tabs sit first in their group, show a pin
in place of the close button (a click unpins), are not closed by Close Other/Left/Right,
and are kept in the session. Pin Tab toggles. The tab context menu: Close, Close Other
Tabs, Close Tabs to the Left/Right, Pin/Unpin Tab, Split Right, Split Down, Copy Path.
Actions: `CloseOtherTabs`, `CloseTabsToLeft`, `CloseTabsToRight`, `FirstTab`, `LastTab`,
`PinTab`.
