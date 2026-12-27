# 1431 — RUSTSEC-2026-0724 in zbus 5 is accepted until GPUI's Linux crates move to zbus 6

**Status:** accepted
**Date:** 2026-12-27 · **Decided by:** lead, under spec §13.0 · **Tickets:** — · **Related:** ADR 1430 (found by its `cargo deny` run)

## Context
`cargo deny check advisories` started failing on 2026-12-27 with RUSTSEC-2026-0724
([advisory](https://rustsec.org/advisories/RUSTSEC-2026-0724)). It hits two zbus versions
in the lock file:
- **What the flaw does:** zbus stops reading a D-Bus connection at a message whose header has
  an unknown field (versions before 6.0 also stop at an unknown flag). One message from any
  peer can therefore cut the program off from the bus.
- **The fix:** zbus 6.9.0 ignores such fields. There is no fixed 5.x release; 5.19.0 is
  the newest.
- **zbus 6.7.0** comes in through `oo7` → `ashpd` 0.14, used by `gpui_platform_linux` for the
  secret store.
- **zbus 5.19.0** comes in through `accesskit_unix` 0.22 and `atspi` 0.13 (AT-SPI
  accessibility) and `ashpd` 0.13 (XDG portals: file dialogs, open URI), all from GPUI 0.3.0
  and gpui-base. They require `zbus ^5`.

## Options considered
1. **Update both:** zbus 6 is a major version, and the 5.x users are inside GPUI's crates,
   which we don't fork (no patches to gpui crates in this workspace).
2. **Update 6.x and accept 5.x, with a narrow ignore** (chosen).
3. **Leave `cargo deny` failing:** that would hide the next advisory.

## Decision
- **zbus 6:** `cargo update -p zbus@6.7.0` moves it to 6.9.0, with `zbus_macros` 6.9.0 and
  a new MIT crate, `zoter` 0.3.0, from zbus's own maintainers.
- **zbus 5:** `deny.toml` ignores RUSTSEC-2026-0724 by id, with the reason.
- **Why accepting it is reasonable:**
  - Iridis is a client of the user's session and accessibility buses, never a system
    service. A peer that can send it a message is a process of the same user's session,
    which can already do far more harm.
  - The worst case is that screen-reader support or a portal file dialog stops answering
    until Iridis restarts.
  - No memory safety is involved, and no text is lost: saving doesn't use D-Bus.

## Consequences
- **Remove the ignore** when GPUI's Linux crates move to zbus 6. After any gpui pin
  change, run `cargo deny check advisories` without the entry.
- Because the ignore is by advisory id, it also covers zbus 6. That is safe while zbus 6 is
  at 6.9.0 or later, and `Cargo.lock` holds 6.9.0.
- **Upstream item (not filed; GitHub is read-only here):** gpui (`gpui_platform_linux`) and
  gpui-base could move `accesskit_unix`, `atspi` and `ashpd` to their zbus 6 releases.
