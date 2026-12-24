# Upstream issues worth filing

None of these has been filed. Filing is outward-facing, so it is the founder's call (ADR 0711, the hardening rules). Each entry links to where it was found. Where Iridis works around the problem, the ADR says how.

Write-ups ready to file:
- [otp-28-beam-debug-info-literal-abort.md](otp-28-beam-debug-info-literal-abort.md): an OTP 28 crash, with a standalone reproducer.
- [tree-sitter-elixir-reparse.md](tree-sitter-elixir-reparse.md).

## Expert (expert-lsp/expert)
Found in hardening batch I, ADRs 1080–1086.
- The engine's spawn doesn't scrub `ERL_ROOTDIR`. A toolchain switch can leave the engine on the wrong OTP.
- A stable release that includes PR 1067.
- A setting to turn off the engine's network work (`deps.get`, Hex). Iridis gives Expert a hosts-only resolver (`ERL_INETRC`) so it can't change the user's `mix.lock`.
- Two Experts building their engine in the same `~/.cache/expert` at once race: one build fails ("could not read file stats …/consolidated/Elixir.Enumerable.beam"), the status still says ready, and that project runs without the engine until it is reopened. Found by the whole-IDE soak (batch P, ADR 1171); the soak's second IDE uses its own `XDG_CACHE_HOME`. Since batch V (ADR 1232) Iridis's own windows take turns on a cache folder and a failed engine shows as "Expert: engine failed. Restart?"; an Expert started by another editor is still not covered. Worth filing: a lock around `build_engine.exs` and the engine node's boot (or build into a temporary folder and rename), and a failed build that the client can see (the "Starting engine node" progress ends with "Engine node started" after a failure).

## git
Found in hardening batch L, ADR 1120.
- `git hash-object --path` ignores the "safer autocrlf" check that `git add` applies. It normalises files that `git add` would leave alone.

## gix (GitoxideLabs/gitoxide)
- The collapsed dirwalk doesn't fold a folder that holds only a nested repository, as `git status -unormal` does (batch L).
- `convert_to_git` doesn't apply git's rule that leaves files unconverted when their index copy has a CR, if only `core.autocrlf` is set. It does apply the rule for `text=auto` (batch K2, ADR 1138, which works around it).

## Elixir
- With stdout and stderr both closed, the CLI halts with `erl_crash.dump` ("Runtime terminating during boot", from printing an error to a closed `standard_error`) instead of exiting non-zero. Found by batch S (ADR 1200); Iridis's tool VMs run with `ERL_CRASH_DUMP_SECONDS=0`.

## Dialyxir and OTP's dialyzer
Found in hardening batch L, ADR 1128.
- The PLT is written in place, not to a temporary file and then renamed, so two builds can race.
- Dialyxir prints a misleading second line after "PLT is not writable".

## gpui-kit (gpui-base, gpui-component)
Found in hardening batch K1, ADRs 1112 and 1114.
- gpui-base re-indexes the whole of a long line on every edit to it, so a keystroke costs time in proportion to the line's length. The budget `edit.input` on `long-line-1mb` holds the cost under 1.5 frames.
- gpui-component's `Diff` shapes its widest lines whole to size the columns, at about 0.85 ms per KB on the UI thread. Iridis shortens long lines in the view.
- gpui-base has no input-transform hook and no public undo-transaction API, and Enter always inserts `\n`. Iridis keeps CRLF by undoing the edit and redoing it converted.
- gpui-base's `accepts_text_input` and `prefers_ime_for_printable_keys` follow focus only, with no per-mode hook (batch K2, ADR 1133).

## GPUI (zed-industries/zed, the `gpui` crate)
Iridis uses GPUI through gpui-kit. Filing is about the issue text only: no Zed code is used.
- An input handler can't turn the input method (or the X11 compose state) off for a non-text mode. On Windows and Linux, an input method still composes in Vim normal mode (batch K2, ADR 1133).
- Keybinding matching uses the keystroke, not `key_char`.
  - On Windows, a `ctrl-alt-<key>` binding catches an AltGr character before Vim or the terminal sees it.
  - On macOS, an Option binding catches the composed character.
  - Found in batch K2, ADR 1132.
- On X11, the refresh loop wakes the UI thread at the display rate (about 60 times a second) even when nothing has changed (batch N, ADR 1158).
- On X11, the clipboard read is synchronous on the UI thread and can block for up to 4 s. Iridis reads the clipboard only on an explicit paste (batch N).
- On X11 with several monitors, GPUI reports one display for the whole root window, so a window can only be clamped to that rectangle (batch N, ADR 1157).
- On Linux, the fallback prompt (used when no portal dialog is available) has no accessible labels or keyboard answers, so neither a screen reader nor a test driver can answer it (batch Q, ADR 1180).
- On Windows, Alt+Shift+8 arrives as key `8` with Shift and `key_char` `*`, the same shape as an AltGr character, so a client can only tell Meta from a composed character by knowing the platform (batch R, ADR 1197).
- GPUI's X11 window draws black under Mesa's software Vulkan (lavapipe) of Mesa 22.3 and 23.2 on Xvfb (Debian 12, Ubuntu 22.04); Mesa 25 draws it. Not yet reproduced on a real X server (LX-01, ADR 1213). Could be GPUI's or Mesa's.
