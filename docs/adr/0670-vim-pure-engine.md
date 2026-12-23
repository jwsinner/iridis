# 0670 — Vim mode is a pure Rust engine that turns keys into effects, with a thin GPUI adapter

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0671, 0672

## Context
V-01 asks for a Vim mode that a Neovim user can live in, tested by a scripted suite of 150+
cases. GPUI views need a window to test, and the ide-ui tests run only in the Linux build
container. Zed's `vim` crate is GPL and off-limits, and nothing may be ported from Vim,
Neovim or IdeaVim; `:help` is a behavioural spec only.

## Decision
1. **The engine is plain Rust** (`crates/ide-ui/src/vim/`, about 9k lines): `Vim::feed(key)`
   queues a key; `Vim::step(&Ctx)` runs one queued key and returns `Vec<Effect>`. `Ctx`
   carries the rope, the caret, the visible lines, an optional syntax tree, a clipboard
   reader, the buffer id, the dirty flag and a path completer.
2. **Effects** are what the editor must do, in order: `Edit`, `Cursor`, `Select`,
   `Collapse`, `Undo`/`Redo`, `Action(name)`, `Ex(..)`, `Scroll`, `Clipboard`, `Message`,
   `Highlight`, `Native(key)`, `Completion`, `DismissOverlays`. The caller applies them and
   steps again with the new text, so every key sees the text the previous one left.
3. **The adapter** (`editor/vim_keys.rs`) is the only GPUI code: it intercepts keystrokes,
   builds the `Ctx`, applies effects to `EditorState`, and draws the block cursor, search
   matches, the status badge and the command-line strip.
4. **The suite** (`vim/tests.rs`) drives the engine through a simulated editor with an
   undo stack that behaves as the editor's (typing coalesces; every other edit is a step).
   It lives in the module, so it runs with ide-ui's tests, and it also builds outside the
   GUI image for fast iteration.

## Alternatives considered
- **Write Vim directly against `EditorState`.** Rejected: every test needs a window; and
  motions mixed with GPUI calls are harder to reason about.
- **A Vim crate from crates.io.** The maintained ones are GPL (Zed's) or tied to a
  terminal UI's buffer type; none takes a rope and returns edits.
- **A separate workspace crate.** Considered; kept as a module because it needs nothing
  outside `ide-doc`'s rope, `ide-index`'s parse and `regex`, and a crate adds a hot-crate
  boundary for no gain. It can move out unchanged if V-02 wants it.

## Consequences
- The engine is tested without a window (the suite runs in well under a second).
- The adapter must keep the engine's caret belief in step with the editor's caret
  (`Vim::expects`, `Vim::sync`, ADR 0671).
