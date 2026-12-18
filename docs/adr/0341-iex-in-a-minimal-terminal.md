# 0341 — Run in IEx gets a minimal terminal (vt100 crate) in the CONSOLE tab instead of waiting for C-06

**Status:** accepted; the vt100 screen is superseded by ADR 0410 (C-06: IEx runs in the `ide-term` terminal)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-01 GUI ("Run in IEx … in a terminal tab"), C-06 (terminal, not started)

## Context
GUI checklist step 1 asks for "Run in IEx" with `Stdio::Pty` in a terminal tab. The
terminal ticket C-06 has not started, so there is no terminal in the app. IEx needs a
real PTY: it checks for a tty, uses line editing, and asks for the cursor position
(`ESC [6n`) at startup. With pipes, IEx falls back to a dumb mode that shows no prompt
until a line arrives. `ide-proc` already has `PtyProcess` (ConPTY on Windows).

Licensing rules out Zed's terminal crates (GPL) and anything GPL, LGPL, AGPL or SSPL.

## Research

| Crate | Licence | What it is | Fit |
|---|---|---|---|
| **vt100 0.18.1** | MIT | VT100/xterm parser and screen: cells with colours and attributes, scrollback, cursor, modes (application cursor, bracketed paste), callbacks for replies | Small, no rendering, `default-features = false` pulls only `vte` + `itoa` + `unicode-width`. Used by several TUI test harnesses |
| alacritty_terminal | Apache-2.0 | Alacritty's full terminal model and its event loop | Larger API; owns the PTY loop, which duplicates ide-proc |
| wezterm-term | MIT | WezTerm's model | Not published on crates.io as a stable crate |
| Own parser on `vte` | MIT/Apache | Write the grid ourselves | More code to get right (wrapping, scroll regions, wide chars) |

I checked vt100's behaviour in the unit tests: the DSR reply (`ESC [2;1R` after
`ESC [6n`), styled runs, scrollback and resizing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A minimal terminal in the CONSOLE tab: vt100 screen behind a mutex, fed by the PTY reader thread, which also writes the terminal's replies; the view copies only the visible rows into styled lines; keys are encoded xterm-style and sent to a writer thread** | Reader and writer threads; the UI copies at most rows×cols cells per frame (about 100 µs for 40×200). Wakes only on output | ~600 lines (term.rs, console.rs) with unit tests; C-06 can replace or grow it | IEx prompt, colours, history keys, Ctrl+C, paste, scrollback, resize | Not a full terminal: no mouse reporting, no selection-copy yet (Copy of the inspector exists) |
| B. Defer Run in IEx until C-06; IEx disabled with a note | — | Nothing to build now | A spec'd action missing in the demo | The runtime view still works with Run |
| C. IEx over pipes in the output log | Cheapest | Trivial | No prompt or line editing; `IEx` dumb mode | Users would think IEx hangs |
| D. alacritty_terminal | Fast, complete | Bigger dependency, its own event loop next to ide-proc's | Complete | API churn between versions |

## Decision
Option A. `runtime_ui/term.rs` wraps `vt100::Parser` (1,000 lines of scrollback) and
answers DSR and DA requests through vt100's callbacks. It also encodes keys: arrows (in
application-cursor mode too), Home/End, PageUp/PageDown, Delete, F1–F12, Ctrl+letter, and
Alt as an ESC prefix. Pastes use bracketed-paste markers when the app asked for them. The
console view (`runtime_ui/console.rs`) is focusable (key context `Terminal`). It sends
Ctrl+Shift+V or Cmd+V as a paste, scrolls the history with the wheel, and resizes the PTY
to its cell grid as the panel changes size. vt100's `default-features = false` keeps the
dependency to `vte`, `itoa` and `unicode-width`, all MIT or MIT/Apache.

## Consequences
- Run in IEx works now on Linux and macOS, and on Windows through ConPTY (`PtyProcess`).
  The Windows build is checked by `cargo xwin clippy`. The terminal was not run on Windows.
- C-06 still owns a real terminal: selection, links, many tabs and shell sessions. It can
  keep this module as the IEx console or replace it.
- `cargo xtask notices` lists the three new crates.
