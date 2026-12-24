# Issue-mining catalogue, phase 1: bug classes from Zed and VSCodeVim that could hit Iridis

Repo state judged: main at 57e9064. Nothing in the repo was changed. The probes ran in a scratch copy of the Vim engine and ide-doc, on Linux.

**Sources.** I read issue text and discussion only: no Zed source, diffs or PRs. Every summary below is in my own words.

**Scale**
- **Severity**, worst first: S1 data loss, S2 crash, S3 hang, S4 wrong result, S5 annoyance.
- **Likelihood**: how likely the class is to hit at least one of 5 to 10 alpha testers (one is a Neovim user new to Elixir). H means it probably happens in the first week, M plausible, L unlikely.
- **Ordering**: by score, where score = (6 − S) × (H=3, M=2, L=1). Ties put Exposed before Likely before Unknown before Covered or Immune.

**Verdicts**
- **Exposed**: the code or a probe shows the bug.
- **Likely**: the design makes it probable, but it is not shown.
- **Covered**: a named test guards it.
- **Immune**: the design rules it out.
- **Unknown**: it cannot be judged from code on Linux.

**Test levels**
- unit
- crate integration (crate)
- GUI journey through the stdin driver (journey)
- crash case
- perf
- manual check on Mac, Windows or Linux hardware (manual)

**Probe notation.** Probes are written as `before -> keys -> after`, with `¦` marking the cursor.

---

## ZED-01 External reload moves the cursor to the top and wipes the undo history
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/8200
  - https://github.com/VSCodeVim/Vim/issues/3444
  - https://github.com/zed-industries/zed/issues/66389
- **Symptom:** A tool outside the editor rewrites an open file while the buffer is clean: `mix format` in the terminal, `git checkout` or `git stash`, an AI agent, or a code generator. The view then jumps to line 1, and `u` can no longer step back to the text the user had before the rewrite.
- **Root cause (per the issues):** On reload the editor replaces the buffer wholesale instead of applying a diff, so the cursor, scroll position and undo stack are reset.
- **Iridis area:** `crates/ide-ui/src/editor/mod.rs`, `apply_reload` (around line 1714).
  - It calls `set_value()` on the owner view.
  - gpui-base's `set_value` sets the selection to 0, scrolls to the top and clears undo.
  - Mirror views keep their cursor because `resync_mirrors` and `ViewState` restore it, but they also lose undo.
  - The owner view keeps nothing. Reload is not exercised by any journey; the reload hits in the journeys are all about code reload.
- **Verdict:** Exposed on all platforms (seen in the code).
- **Proposed tests:**
  - (journey) Open `lib/a.ex` and put the cursor on line 40 of 80. Rewrite the file from outside, changing line 10. Expect the cursor still on line 40 (shifted by the diff), the scroll position unchanged, and one `u` restoring the pre-reload text.
  - (unit, in ide-ui) The reload path turns the old and new text into a minimal set of edits and applies them as one undoable transaction.
- **Severity / likelihood:** S1 (undo history lost; the cursor jump itself is S5) / H. Agents and `mix format` in the terminal are everyday workflows.

## ZED-02 Saving replaces symlinks with regular files and breaks hard links
- **Sources:**
  - https://github.com/zed-industries/zed/issues/66903 (related: an open symlinked buffer goes stale when its target is replaced atomically)
  - https://github.com/zed-industries/zed/issues/66948 (related: save path semantics when a symlink is involved)
  - No tracker issue matched this exact class. The probe found it.
- **Symptom:**
  - Through a symlink (dotfiles managed with stow, a shared config symlinked into several apps, a vendored dependency): after Save, the link becomes a plain file holding the new text, and the real target keeps the old text.
  - Through a hard link: the link is split, so one name has the new text and the other the old.
  - Ownership, group, ACLs and extended attributes (macOS tags and quarantine, SELinux labels) are also not carried over. Permissions are.
- **Root cause:** An atomic save writes a temp file and renames it over the path. The rename replaces the directory entry, not the file it pointed to.
- **Iridis area:** `crates/ide-doc/src/io.rs`, `write_atomic` (line 358) and `temp_path`. Paths are not canonicalized on open.
- **Verdict:** Exposed on all platforms (probe confirmed on Linux).
  - Symlink: `b -> a`; save "new" through b. Result: b is a regular file with "new", and a still has "old".
  - Hard link: a and b share an inode; save a. Result: a has "new", b has "old", and nlink is 1.
  - Opening the same file through two paths (a symlink, or `sub/../`) gives two separate documents.
- **Proposed tests:**
  - (crate, ide-doc)
    1. Symlink case: open through a symlink, save, and check that the link is still a link and the target holds the new text.
    2. Hard-link case: save and check that both names hold the new text, or that the user gets a warning before the link is split.
    3. Opening `x` and `./sub/../x` gives one document.
  - (manual, Mac) A Finder tag on the file survives a save.
- **Severity / likelihood:** S1 (edits land somewhere other than the user believes) / M.

## VIM-01 A macro run is not one undo step, and the 1000-transaction cap makes the original unreachable
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/2007
  - https://github.com/VSCodeVim/Vim/issues/928
  - https://github.com/VSCodeVim/Vim/issues/2109
- **Symptom:** In Vim, one `u` after `@a` (or `50@a`) undoes the whole replay. In Iridis, every change inside the replay is its own undo step. After a big run, the user presses `u` and only the last small change goes away. Once there are more than 1000 steps, undo cannot get back to the starting text at all.
- **Root cause:** Undo grouping follows editor transactions, not Vim commands. The VSCodeVim threads describe both "undo does too much" and "undo does too little" as consequences of that.
- **Iridis area:**
  - `crates/ide-ui/src/vim/*`: the replay types the keys itself; `Effect::Collapse` is applied per change, not per replay.
  - gpui-base `InputState`: `MAX_UNDO_TRANSACTIONS` is 1000.
- **Verdict:** Exposed on all platforms (probe).
  - On 1500 lines of `x`, a macro of two changes per line, then `1400@a`, then repeated `u` cannot restore the original.
  - `1500.` (one change repeated) is fine.
- **Proposed tests:**
  - (unit, `vim/tests.rs`) `qaA;<Esc>jq` on 5 lines, then `4@a`, then one `u`: all four appended `;` are gone.
  - (unit) Run `1200@a` where each replay makes 2 changes, then one `u`: the text equals the original.
- **Severity / likelihood:** S1 / M. Macros over a whole file are a core Neovim habit.

## VIM-02 A macro does not stop when a motion or search fails; a recursive macro runs to the step cap
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/3365
  - https://github.com/VSCodeVim/Vim/issues/1309
- **Symptom:**
  - `qqI<p><Esc>A</p>jq` then `100@q` on a 5-line file: Vim stops when `j` fails on the last line. Iridis keeps going and wraps the last line 96 more times.
  - A self-calling macro (`qaqqa…@aq@a`, the classic "run until the end" idiom) never stops in Iridis. It only ends at `MAX_STEPS` (200,000 per keystroke), after inserting thousands of characters.
- **Root cause (per the issues):** In Vim, a failing command (a motion that cannot move, an E486 search miss) aborts the rest of the macro. These implementations ignore the failure.
- **Iridis area:** The engine's replay loop in `crates/ide-ui/src/vim/engine.rs`, and the cap in `crates/ide-ui/src/editor/vim_keys.rs:69`.
- **Verdict:** Exposed on all platforms (probe).
  - `a/b/c` with `qaA!<Esc>jq` then `5@a` gives `c!!!!` on the last line; Vim gives `c!`.
  - An E486 inside a macro does not abort it.
  - A recursive macro ran to the cap.
- **Proposed tests:**
  - (unit) The `100@q` case above: only 5 lines are wrapped.
  - (unit) `/nomatch<CR>x` inside a macro: nothing is deleted.
  - (unit) A recursive macro on a 3-line file stops after 3 lines, in well under 1000 steps.
  - (perf) A recursive macro on the large-file fixture finishes within the keystroke budget.
- **Severity / likelihood:** S3 hang, with S4 wrong edits / H. `100@q` and recursive macros are standard Neovim technique.

## ZED-03 The first window never appears, or the app crashes, on some GPU and driver combinations
- **Sources:**
  - https://github.com/zed-industries/zed/issues/35948
  - https://github.com/zed-industries/zed/issues/13441
  - https://github.com/zed-industries/zed/issues/52944
- **Symptom:** The app hangs after the first frame (NVIDIA 580 on Wayland), fails with "NoSupportedDeviceFound" or a Vulkan initialisation error, or takes the whole host down (NVIDIA on X11 through EGL).
- **Root cause (per the issues):** Driver bugs, missing Vulkan ICDs, and GPU paths in wgpu or Blade. Fixes were driver updates, choosing a different backend, or falling back.
- **Iridis area:** gpui 0.3 with `gpui_renderer_wgpu` (wgpu 31) on Linux and macOS, D3D11 on Windows.
- **Verdict:** Unknown, Linux (NVIDIA) above all.
  - X11 with llvmpipe and lavapipe is Covered, since the perf runs go through Xvfb.
  - The Wayland llvmpipe transparency bug (https://github.com/zed-industries/zed/issues/52062) is probably Immune because the window is opaque.
- **Proposed tests:**
  - (manual, Linux) Run on NVIDIA proprietary drivers, on Wayland and on X11.
  - (manual, Linux) With `VK_ICD_FILENAMES` set to a missing file: expect a readable error or a fallback, not a hang.
  - (journey) Start with the GPU unavailable. Expect a clear message on stderr and exit code ≠ 0 within 10 s.
- **Severity / likelihood:** S2 / M.

## ZED-04 Crash or freeze after sleep, a screen lock, or monitor power-save
- **Sources:**
  - https://github.com/zed-industries/zed/issues/14225
  - https://github.com/zed-industries/zed/issues/14022
  - https://github.com/zed-industries/zed/issues/7940
- **Symptom:** After resume, the app crashes with a lost Vulkan surface, cannot initialise the GPU again, or stays unresponsive for a long time. On some setups, maximised windows shrink when the display wakes (https://github.com/zed-industries/zed/issues/60788).
- **Root cause (per the issues):** The swapchain or surface is lost and the error is treated as fatal. There are also event-loop stalls on wake.
- **Iridis area:** The gpui wgpu renderer's surface handling, and `window_fit.rs`.
- **Verdict:** Unknown on all platforms.
- **Proposed tests:**
  - (manual, Linux, Mac and Windows) Leave a project open with a terminal running and suspend for 5 minutes. On resume, typing works within 2 s and the window keeps its size.
  - (manual) Turn the monitor off and on with DPMS.
- **Severity / likelihood:** S2 / M. Every tester has a laptop.

## VIM-03 Characters typed with Option (macOS) or AltGr (Windows, Linux) in normal or visual mode are inserted into the buffer
- **Sources:**
  - https://github.com/zed-industries/zed/issues/21200
  - https://github.com/zed-industries/zed/issues/10972
  - https://github.com/zed-industries/zed/issues/10236
- **Symptom:** On German, French, Nordic, Polish or Spanish layouts, `{ } [ ] @ | ~ \` need Option or AltGr. In normal mode, `f{`, `di[`, `ci{`, `@a`, `"|` and `~` do not work as Vim commands. The character is typed into the file instead.
- **Root cause (per the issues):** Key handling looks at the base key and its modifiers, not at the character the layout produced.
- **Iridis area:**
  - `crates/ide-ui/src/vim/keys.rs` `Key::from_gpui`: when ctrl, alt or cmd is held it uses `key`, not `key_char`.
  - `crates/ide-ui/src/vim/engine.rs:656` `wants()`: in normal and visual mode it returns false for any alt key, including when a pending argument (`f`, `t`, `r`, `"`) is waiting for a character.
  - The key then reaches the editor, which accepts text input.
  - GPUI reports macOS Option with `key` as the base letter and `key_char` as the composed character. It reports Windows AltGr as ctrl+alt with `key_char` set.
- **Verdict:** Exposed on macOS and Windows, and on Linux where the AltGr modifier reaches GPUI as alt (seen in the code).
- **Proposed tests:**
  - (unit, runs on Linux) `Key::from_gpui` with key `8`, `key_char` `{` and alt set, and again with ctrl+alt set, gives `Char('{')` with no modifiers, and `wants()` is true. `f` followed by that key moves to `{`.
  - (unit) In normal mode, a printable alt key is never passed through as text.
  - (manual, Mac) With the German layout: `f{`, `di[`, `@a` (where `@` is Option+L).
  - (manual, Windows) The same with AltGr.
- **Severity / likelihood:** S4 (silent edits to the file) / H. European testers are likely.

## VIM-04 Dead keys in normal mode (macOS `^ \` ' " ~`) compose through the IME and insert text
- **Sources:**
  - https://github.com/zed-industries/zed/issues/19738
  - https://github.com/zed-industries/zed/issues/44070
  - https://github.com/zed-industries/zed/issues/13838
- **Symptom:**
  - On QWERTZ, `^` (go to first non-blank) is a dead key. In normal mode it either does nothing until the next key, or the composed character ends up in the buffer.
  - `ci"`, `` ` ``-marks and `~` on US-International or French layouts behave the same way.
- **Root cause (per the issues):** Dead-key composition goes to the platform input method first, and the composed result arrives as text input, not as a keystroke.
- **Iridis area:**
  - gpui-base `InputState::accepts_text_input` (`state.rs:5535`) is true whenever the editor is focused, so GPUI prefers the IME for printable keys.
  - The Vim intercept never sees composed text.
- **Verdict:** Exposed on macOS and on Linux with dead-key layouts (from the code and the platform facts). Windows is Unknown.
- **Proposed tests:**
  - (manual, Mac, German layout) `^`, `` `a ``, `ci"`, `~`.
  - (manual, Linux) `setxkbmap de nodeadkeys` against `de`, using `^`.
  - (unit) Once the fix is in (normal mode not accepting text input), composed text reaching the editor in normal mode is fed to the engine as keys.
- **Severity / likelihood:** S4 / H on a German Mac, otherwise M.

## ZED-05 Terminal: Option and AltGr characters are sent as ESC-prefixed or control sequences, so `{ } [ ] | ~` cannot be typed in IEx
- **Sources:**
  - https://github.com/zed-industries/zed/issues/15964
  - https://github.com/zed-industries/zed/issues/4658
  - https://github.com/zed-industries/zed/issues/22661
- **Symptom:** On a Finnish or French layout, typing `%{a: 1}`, `|>`, `[1, 2]` or `~r//` in IEx or the shell gives garbage or nothing.
- **Root cause (per the issues):** The terminal encoder treats Alt as Meta (an ESC prefix) and ctrl+alt as a control chord, ignoring the character the layout produced.
- **Iridis area:** `crates/ide-term/src/keys.rs` `encode_key`. Alt adds ESC before `key_char`; ctrl plus a character maps `key` to a control code; Cmd sends nothing.
- **Verdict:** Exposed on macOS (Option) and Windows (AltGr), seen in the code.
- **Proposed tests:**
  - (unit, ide-term) On macOS, alt with `key_char` `{` and key `8` sends `{`, or ESC 8 only when a "Option as Meta" setting is on.
  - (unit, ide-term) On Windows, ctrl+alt with `key_char` `@` sends `@`.
  - (manual, Mac and Windows) Type `%{}` in IEx.
- **Severity / likelihood:** S4 / H for non-US testers. Elixir syntax is full of `{ } [ ] |`.

## ZED-06 Comment toggling in HEEx and in `~H` uses `#`, which is wrong in markup
- **Sources:** https://github.com/zed-industries/zed/issues/6197
- **Symptom:** In a `.heex` file or inside a `~H` sigil, toggling a comment should produce `<%!-- … --%>`. Here, `gc` and `gcc` type `# ` into the markup, so `# ` appears in the rendered page. The Toggle Comment action is refused in `.heex`, and inside `~H` it prefixes `#`.
- **Root cause (per the issue):** Only one comment syntax is known per file type, not per embedded language.
- **Iridis area:**
  - `crates/ide-ui/src/editor/mod.rs:1496`: only allowed when `lang.is_elixir()`, that is `.ex` and `.exs`.
  - `crates/ide-ui/src/vim/ops.rs` `gc`: no language check.
  - `crates/ide-index/src/editing.rs:332` `toggle_line_comments`: always `#`.
- **Verdict:** Exposed on all platforms (seen in the code).
- **Proposed tests:**
  - (unit) `gcc` on `<div>x</div>` in a `.heex` buffer gives `<%!-- <div>x</div> --%>`, and a second `gcc` restores it.
  - (unit) Inside `~H"""…"""`, the line gets `<%!-- --%>`, while an Elixir line outside the sigil gets `#`.
  - (journey) Toggle Comment in `.heex` both ways.
- **Severity / likelihood:** S4 / H for Phoenix users.

## ZED-07 Very long single lines and minified files make the editor crawl
- **Sources:**
  - https://github.com/zed-industries/zed/issues/16285
  - https://github.com/zed-industries/zed/issues/44503
  - https://github.com/VSCodeVim/Vim/issues/1726
- **Symptom:** Opening `priv/static/assets/app.js` (minified), a one-line JSON fixture, or a log with 1 MB lines makes scrolling, cursor movement or typing take seconds.
- **Root cause (per the issues):** Shaping, layout and highlighting work is proportional to line length, not to the visible width.
- **Iridis area:** gpui-base `InputState` line layout, `editor/syntax.rs` highlighting, and the perf fixtures (large-file and large-file-10k, both with ordinary line lengths).
- **Verdict:** Unknown on all platforms. There is no test for long lines.
- **Proposed tests:**
  - (perf) Add a fixture with one 2 MB line and one with 10k lines of 5k characters each. Opening, End, typing a character and `$` must each stay within the keystroke budget.
  - (perf) Wrap on and off.
- **Severity / likelihood:** S3 / M. Phoenix projects ship minified assets in `priv/static`.

## ZED-08 Clipboard problems: X11 read stalls, flaky Wayland copies, and Vim deletes overwriting the system clipboard
- **Sources:**
  - https://github.com/zed-industries/zed/issues/51636
  - https://github.com/zed-industries/zed/issues/30523
  - https://github.com/VSCodeVim/Vim/issues/1743
- **Symptom:**
  - Copy sometimes does not reach other apps (KDE Wayland).
  - Pasting from other apps on X11 sometimes fails.
  - In VSCodeVim threads, deleting text silently replaces what the user had copied.
- **Root cause (per the issues):** Selection ownership and timing on X11 and Wayland, and the unnamed register being wired to the system clipboard.
- **Iridis area:**
  - The GPUI X11 clipboard read is synchronous on the UI thread and polls for up to 4 s, with INCR support.
  - The Vim unnamed register is the system clipboard (test `vim/tests.rs::clipboard_is_the_unnamed_register`), so `x`, `dd` and `cw` overwrite the clipboard and fill clipboard-manager history.
- **Verdict:** Likely on Linux. The stall can occur when the selection owner is slow; the clobbering is by design.
- **Proposed tests:**
  - (manual, Linux X11) Copy from a busy app and press `p`: measure the UI stall.
  - (manual, Linux Wayland, KDE and GNOME) Copy and paste 20 times between Iridis and another app.
  - (unit) A `clipboard=unnamed` style option, if adopted: with it off, `x` leaves the system clipboard alone.
- **Severity / likelihood:** S3 for the stall / M. Clobbering is S5 / H.

## ZED-09 Quitting or closing hangs while child processes (LSP, BEAM, terminal) are shutting down
- **Sources:**
  - https://github.com/zed-industries/zed/issues/36227
  - https://github.com/zed-industries/zed/issues/17005
- **Symptom:** Closing the window freezes the app, or closing one window crashes the others.
- **Root cause (per the issues):** Shutdown waits synchronously on language servers or tasks, and teardown order differs between windows.
- **Iridis area:** ide-proc stop options with graceful then forced kill (tests `ide-proc/tests/unix.rs`, `windows.rs`), plus the LSP shutdown and app quit path.
- **Verdict:** Unknown. Process-tree kill is Covered; the UI-side quit with a server that hangs is not.
- **Proposed tests:** (journey) Make Expert ignore `shutdown` (a stub that never answers) and quit. The process must exit within 5 s, and no child processes may remain (compare `ps` before and after).
- **Severity / likelihood:** S3 / M.

## VIM-05 Vim commands corrupt line endings in CRLF files
- **Sources:**
  - https://github.com/zed-industries/zed/issues/5294
  - https://github.com/zed-industries/zed/issues/50909
  - https://github.com/zed-industries/zed/issues/39547
- **Symptom:** In a file with Windows line endings:
  - `o` or `O` adds lines ending in LF only;
  - `J` leaves a stray `\r` in the middle of the joined line;
  - `$x` deletes the `\r`;
  - `A!` appends after the `\r`;
  - the resulting file has mixed endings and diffs that show the whole file changed.
- **Root cause (per the issues):** Line operations assume `\n` and treat `\r` as content.
- **Iridis area:** `crates/ide-ui/src/vim/*` (motions, `ops.rs`), and ide-doc, which keeps line endings exactly as they are.
- **Verdict:** Exposed. All platforms, but it matters on Windows because git `autocrlf=true` checks Elixir files out as CRLF. Probe results:
  - `o`: `a\r\nx\nb\r\n`
  - `J`: `a\r b`
  - `$x` removes the `\r`
  - `A!`: `a\r!\n`
  - `yyp` is fine
- **Proposed tests:**
  - (unit, `vim/tests.rs`) A CRLF matrix: `o`, `O`, `J`, `gJ`, `$`, `A`, `x` at the end of a line, `dd`/`p`, `:s/$/;/`, `>>`, and `cc` on `a\r\nb\r\n`. Expect every line still to end in `\r\n` and no `\r` in mid-line.
  - (manual, Windows) Run the alpha vim-mode journey on an autocrlf checkout.
- **Severity / likelihood:** S4 / M overall, H on Windows.

## ZED-10 Pressing Enter in a CRLF file inserts LF, giving mixed line endings
- **Sources:**
  - https://github.com/zed-industries/zed/issues/50909
  - https://github.com/zed-industries/zed/issues/5294
  - https://github.com/zed-industries/zed/issues/38453
- **Symptom:** After a few edits a CRLF file contains LF lines, and git, `mix format --check-formatted` or CI linters complain. The Zed issues also report the reverse: CRLF added on Linux, and line endings changed on the way to the LSP.
- **Root cause (per the issues):** The newline typed is not taken from the document's line-ending style.
- **Iridis area:** gpui-base `InputState` (Enter always inserts `"\n"`), ide-doc (keeps endings as they are; `newline()` is used only by the formatter), and paste of CRLF text (on Windows the clipboard turns CRLF into LF on read).
- **Verdict:** Exposed on all platforms, mainly Windows (seen in the code).
- **Proposed tests:**
  - (crate or journey) Open a CRLF file, type Enter, paste three lines, and save. Every line ending in the file is `\r\n`.
  - (unit) A pasted LF block in a CRLF document is converted.
- **Severity / likelihood:** S4 / M, H on Windows.

## VIM-06 Mappings that start a longer mapping wait for ever in normal and visual mode (no timeoutlen)
- **Sources:**
  - https://github.com/zed-industries/zed/issues/8885
  - https://github.com/zed-industries/zed/issues/35318
  - https://github.com/VSCodeVim/Vim/issues/4787
- **Symptom:**
  - With `vmap jk <Esc>` (common in Neovim configs that map jk in several modes), pressing `j` in visual mode does nothing until another key arrives.
  - With `nmap xx dd`, a single `x` does nothing.
  - Vim and Neovim run the key on its own after `timeoutlen`.
- **Root cause (per the issues):** Timeout handling is missing, or does not match Vim, for keys that are a prefix of a mapping.
- **Iridis area:** `crates/ide-ui/src/vim/engine.rs:1079` `needs_timeout()`. It is true in insert and cmdline mode; in normal and visual mode only when the pending keys are `Lookup::Exact`. A pure prefix never times out.
- **Verdict:** Exposed on all platforms (probe).
  - `vmap jk <Esc>`, then `vj`: the cursor does not move.
  - `nmap xx dd`, then `x`: nothing happens.
  - `imap jk` does time out.
- **Proposed tests:**
  - (unit) With `vmap jk <Esc>`: `vj` followed by the timeout tick selects 2 lines.
  - (unit) With `nmap xx dd`: `x` followed by the timeout deletes one character.
  - (journey) Import the alpha init.lua with `vim.keymap.set({'i','v'},'jk','<Esc>')` and check that `vj` works.
- **Severity / likelihood:** S4 / M. The Neovim tester's config is imported.

## VIM-07 A macro recorded with editor help (autopairs, auto-indent, accepted completions) replays differently
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/2613
  - https://github.com/VSCodeVim/Vim/issues/1391
  - https://github.com/zed-industries/zed/issues/67588
- **Symptom:**
  - The text a macro produces differs between recording and `@a`.
  - Closing brackets are doubled or missing.
  - Indentation is wrong (`end` not dedented).
  - A completion accepted with Tab or Enter during recording becomes a literal tab or newline on replay.
  - The first character after `cw` is lost.
- **Root cause (per the issues):** Recording captures keys, but during recording those keys were transformed by editor features that replay does not go through, or goes through differently.
- **Iridis area:**
  - Recording captures keys as the user presses them, while insert-mode typing passes through to the editor (gpui-base autopairs, Elixir auto-indent, the completion menu).
  - Replay is typed by the engine itself.
  - The test harness's typing is plain, with no autopairs or indent, so the Sim cannot show this.
- **Verdict:** Likely on all platforms.
- **Proposed tests:** (journey, Vim on, in an `.ex` file) Record `qaodef f(x<Esc>q`, then `@a`. The replayed line equals the recorded line, with matching autopair behaviour. Repeat with `do<CR>` (auto-`end`), and with a completion accepted by Tab.
- **Severity / likelihood:** S4 / M.

## VIM-08 Dot-repeat of an insert that autopairs, auto-indent or completion changed
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/1674
  - https://github.com/zed-industries/zed/issues/48075
- **Symptom:** `.` after `A(foo<Esc>` inserts `(foo` without `)`, or `((foo))`. `.` after an insert that accepted a completion repeats only the typed prefix.
- **Root cause (per the issues):** The repeat stores keystrokes, not the change the editor actually made.
- **Iridis area:** The engine's repeat records the insert session. Native typing went through the editor, but the replay goes through the engine.
- **Verdict:** Likely on all platforms. The Sim's `dot_repeat_matrix` uses plain typing.
- **Proposed tests:** (journey) In an `.ex` file, `A(foo<Esc>j.` gives the same text on both lines. `ofoo do<CR><Esc>j.` gives matching `do`/`end` pairs.
- **Severity / likelihood:** S4 / M.

## VIM-09 A CJK input method in normal mode, and the IME against `imap jk`
- **Sources:**
  - https://github.com/zed-industries/zed/issues/28174
  - https://github.com/zed-industries/zed/issues/36610
  - https://github.com/VSCodeVim/Vim/issues/4815
- **Symptom:**
  - With a Chinese or Japanese IME active, normal-mode keys go into composition and composed text is inserted.
  - With `imap jk`, the IME never receives `j`, or composed text arrives with the `j` missing.
- **Root cause (per the issues):** Keymap processing and IME composition are ordered inconsistently, and normal mode still accepts text input.
- **Iridis area:**
  - gpui-base `accepts_text_input` is always true when focused.
  - `crates/ide-ui/src/vim/engine.rs` holds a pending `j` for the insert-mode timeout.
- **Verdict:** Exposed for normal mode (design). The `jk` against IME case is Likely. All platforms.
- **Proposed tests:**
  - (manual, Mac with Pinyin, Windows with Microsoft IME, Linux with ibus-pinyin) In normal mode, `j` and `k` move the cursor and insert nothing.
  - (manual) In insert mode with `imap jk`, typing `jia` produces the expected candidate.
- **Severity / likelihood:** S4 / L to M (it depends on who the testers are).

## ZED-11 Linux keyboard and IME: no keys on first start, dead keys repeating, Caps Lock, secondary layouts
- **Sources:**
  - https://github.com/zed-industries/zed/issues/29083
  - https://github.com/zed-industries/zed/issues/41280
  - https://github.com/zed-industries/zed/issues/35316
- **Symptom:**
  - No keyboard input at all on the first start on Ubuntu 25.04 X11, until a restart.
  - A dead key followed by a letter types the letter two or four times.
  - Caps Lock state is wrong.
  - Space does not work when an English layout is the second layout (https://github.com/zed-industries/zed/issues/16667).
- **Root cause (per the issues):** xkb modifier and state masks, and the ibus connection handling in the platform layer.
- **Iridis area:** gpui 0.3 X11 and Wayland key handling, with zed-xim (external crates).
- **Verdict:** Unknown on Linux.
- **Proposed tests:**
  - (manual, Linux) Ubuntu X11 with ibus: a fresh login, then the first start.
  - (manual) `setxkbmap -layout us,de` with a toggle, then Space and Caps Lock.
  - (manual) A Slovak or Norwegian layout, typing `´a` and `` ` ``.
- **Severity / likelihood:** S4 / M.

## ZED-12 Windows: open handles lock the project, so folders cannot be renamed and other tools' saves fail
- **Sources:**
  - https://github.com/zed-industries/zed/issues/41823
  - https://github.com/zed-industries/zed/issues/66183
  - https://github.com/zed-industries/zed/issues/67025
- **Symptom:**
  - The project folder cannot be deleted or renamed while it is open, or even after the project is closed.
  - Other programs' atomic saves (ReplaceFileW) fail now and then with error 1175.
- **Root cause (per the issues):** The recursive directory watcher holds directory handles without the right share flags, and handles to files that were read are left open.
- **Iridis area:** ide-fs watching (recursive on the root on Windows, via notify 9), and ide-doc reading.
- **Verdict:** Likely on Windows.
- **Proposed tests:**
  - (manual, Windows) With a project open, rename a subfolder in Explorer, delete `_build`, and run `git checkout` of another branch. All succeed.
  - (manual, Windows) Close the project, then delete its folder.
  - (crate, Windows) A loop of 500 ReplaceFileW saves against a watched directory: zero failures.
- **Severity / likelihood:** S4 / M on Windows.

## ZED-13 Windows terminal (ConPTY): a resize garbles or overwrites output, and Ctrl+C cannot stop a program
- **Sources:**
  - https://github.com/zed-industries/zed/issues/40018
  - https://github.com/zed-industries/zed/issues/39330
- **Symptom:** After resizing the pane, old lines are drawn over. Ctrl+C does not interrupt `mix phx.server` or `iex`.
- **Root cause (per the issues):** Size changes are not passed to ConPTY consistently, and the interrupt is sent the wrong way for console processes.
- **Iridis area:** ide-term with alacritty_terminal 0.26; the ide-proc Windows PTY.
- **Verdict:** Partly Covered: `ide-proc/tests/windows.rs::pty_echo_resize_and_interrupt` and `pty_interrupt_ends_ping`. Reflow inside the terminal view is Unknown.
- **Proposed tests:** (manual, Windows) Run `mix phx.server`, resize the pane narrower then wider, press Ctrl+C twice, then `iex -S mix` and Ctrl+C `a`.
- **Severity / likelihood:** S4 / M on Windows.

## ZED-14 Unsaved work lost after an update or a version change
- **Sources:**
  - https://github.com/zed-industries/zed/issues/16336
  - https://github.com/zed-industries/zed/issues/37473
- **Symptom:** After a restart or an update, unsaved and untitled buffers are gone.
- **Root cause (per the issues):** The session database schema or paths changed between versions, or there was a race between writing state and quitting.
- **Iridis area:** ide-doc recovery: `crates/ide-doc/tests/recovery.rs::crash_then_restore_exact_unsaved_text`, and the crash journeys in `xtask/src/journeys/crash.rs`.
- **Verdict:** Covered for crashes. Recovery across a version change is Unknown.
- **Proposed tests:**
  - (crate) Write a recovery file in the format of the previous release (a fixture checked in), load it with the current code, and get the exact text back.
  - (journey) Quit with an unsaved untitled buffer and relaunch: the buffer is offered back.
- **Severity / likelihood:** S1 / L.

## ZED-15 Memory growth over days of use
- **Sources:**
  - https://github.com/zed-industries/zed/issues/47325
  - https://github.com/zed-industries/zed/issues/58190
  - https://github.com/zed-industries/zed/issues/61034
- **Symptom:**
  - RSS climbs over days, in one case to hundreds of GB before the OOM killer stepped in.
  - Holding an IME composition leaks memory quickly.
  - A terminal flooded with bells leaks (https://github.com/zed-industries/zed/issues/23008).
- **Root cause (per the issues):** Unbounded queues filling while the main thread stalls, per-frame allocations during composition, and buffers per terminal event.
- **Iridis area:** The 2-hour soak (ADRs 1060 and 1061, glibc arenas). Terminal scrollback is bounded at 10,000 rows.
- **Verdict:** Partly Covered on Linux. IME-composition and multi-day growth are Unknown.
- **Proposed tests:**
  - (perf) Extend the soak to 8 hours overnight, with a terminal running `yes $'\a'` for 10 minutes.
  - (manual, Mac) Hold a Pinyin composition for 2 minutes while watching memory.
- **Severity / likelihood:** S2 (OOM) / L.

## ZED-16 Windows window life cycle: crash on minimise, black flashes, Remote Desktop, old Windows builds
- **Sources:**
  - https://github.com/zed-industries/zed/issues/21688
  - https://github.com/zed-industries/zed/issues/33191
  - https://github.com/zed-industries/zed/issues/26692
- **Symptom:**
  - Crash on minimise.
  - The window briefly goes black on Intel graphics.
  - The app does not run in an RDP session.
  - Crash at start on Windows 10 builds without `DCompositionWaitForCompositorClock` (https://github.com/zed-industries/zed/issues/9166).
- **Root cause (per the issues):** Zero-size swapchain on minimise, presentation timing, no hardware GPU under RDP, and binding to newer DComposition APIs.
- **Iridis area:** GPUI's Windows platform with D3D11.
- **Verdict:** Unknown on Windows.
- **Proposed tests:**
  - (manual, Windows) Minimise and restore 20 times.
  - (manual, Windows) Win+D, then Alt+Tab back.
  - (manual, Windows) Start over Remote Desktop.
  - (manual, Windows) Start on the oldest Windows 10 build supported.
- **Severity / likelihood:** S2 / L.

## ZED-17 macOS clipboard privacy prompt (macOS 16) crashes the app or blocks it
- **Sources:** https://github.com/zed-industries/zed/issues/30752
- **Symptom:** With the new pasteboard privacy protection enabled, reading the clipboard crashes the editor.
- **Root cause (per the issue):** A clipboard read that is denied or delayed was not handled.
- **Iridis area:** The GPUI macOS clipboard, and Vim's `p` (the unnamed register is the clipboard, so every `p` reads it).
- **Verdict:** Unknown on macOS.
- **Proposed tests:** (manual, Mac) Turn on "Ask" for pasteboard access, then press `p` and Cmd+V. A denied read leaves the editor working.
- **Severity / likelihood:** S2 / L.

## ZED-18 A bad font setting crashes the app or makes text invisible
- **Sources:**
  - https://github.com/zed-industries/zed/issues/4801
  - https://github.com/zed-industries/zed/issues/21271
- **Symptom:** Setting a font family that does not exist, or a variable font such as Commit Mono, crashes the app or draws no text.
- **Root cause (per the issues):** No fallback when the font fails to resolve, and variable-font axes that were not handled.
- **Iridis area:** The settings font family passed to the GPUI text system.
- **Verdict:** Unknown on all platforms.
- **Proposed tests:**
  - (journey) Set the font to `"NoSuchFont"` through settings. The editor still draws text and shows a notice.
  - (manual) Commit Mono, Recursive and Monaspace, which are variable fonts.
- **Severity / likelihood:** S2 / L.

## ZED-19 A program that crashes or panics in the terminal hangs instead of exiting
- **Sources:**
  - https://github.com/zed-industries/zed/issues/42414
  - https://github.com/zed-industries/zed/issues/46316
- **Symptom:** A binary that segfaults, or a Go program that panics under fish, hangs instead of terminating when run from the IDE terminal.
- **Root cause (per the issues):** Signal dispositions or the signal mask inherited by the child from the IDE process, and how the shell was configured.
- **Iridis area:** The ide-term shell spawn through alacritty_terminal. Rust's std resets SIGPIPE in children it spawns; the signal mask of the process doing the spawn has not been checked.
- **Verdict:** Unknown on Linux and macOS.
- **Proposed tests:**
  - (crate, ide-term) Run `sh -c 'kill -SEGV $$'` in the PTY: it exits within 1 s and reports its status.
  - (crate, ide-term) `cat /proc/self/status | grep Sig` in the PTY shows an empty SigBlk and SigIgn, apart from what the shell itself sets.
- **Severity / likelihood:** S3 / L.

## ZED-20 Window size and position are not remembered
- **Sources:**
  - https://github.com/zed-industries/zed/issues/41246
  - https://github.com/zed-industries/zed/issues/4656
  - https://github.com/zed-industries/zed/issues/9640
- **Symptom:** Every launch opens at the default size and place, and a window that was full screen or maximised is not restored as such.
- **Root cause (per the issues):** State is saved per project or not at all, and restoring onto a display that has gone needs care.
- **Iridis area:** `crates/ide-ui/src/window_fit.rs` (ADR 0660) computes a fresh size every time; nothing is persisted. Restoring onto a vanished monitor is Immune for now.
- **Verdict:** Exposed (a gap) on all platforms.
- **Proposed tests:**
  - (journey) Resize to 1000×700, quit and relaunch: same size.
  - (unit) Restored bounds that fall off every current display are clamped into the visible area.
- **Severity / likelihood:** S5 / H.

## ZED-21 The first window is bigger than the screen, or straddles monitors (Wayland, X11 multi-monitor, high scale)
- **Sources:**
  - https://github.com/zed-industries/zed/issues/40984
  - https://github.com/zed-industries/zed/issues/14537
  - https://github.com/zed-industries/zed/issues/9640
- **Symptom:**
  - On a 1920×1200 laptop at 150 % (a logical 1280×800), the window is 1360×860, so the title bar or the bottom is off-screen.
  - On X11 with two monitors, the window is centred across both, or is taller than the smaller one.
- **Root cause (per the issues):** The available area is not known, or is not used.
- **Iridis area:** `crates/ide-ui/src/window_fit.rs:45`.
  - On Wayland, `primary_display()` is None, so the fixed 1360×860 fallback is used at the origin.
  - On X11, GPUI's display bounds are the whole root window across all monitors with one global scale, and `visible_bounds` equals `bounds` (the panel is not excluded).
  - `main.rs:162` sets the minimum size to 640×400.
- **Verdict:** Exposed on Linux, Wayland and X11 multi-monitor (seen in the code). Windows is Covered by `window_fit` tests (`a_small_screen_gets_a_window_that_fits_frame_included`). Mixed DPI is Unknown.
- **Proposed tests:**
  - (unit) The fit when there is no display, given a screen-size hint, never exceeds 1280×720.
  - (unit) The fit for a 3840×1080 root containing two 1920×1080 monitors uses one monitor.
  - (manual, Linux) A GNOME Wayland laptop at 150 %.
  - (manual, Windows) A 4K and a 1080p monitor side by side.
- **Severity / likelihood:** S5 / H on Wayland laptops.

## ZED-22 Idle CPU, GPU and disk use; battery drain; stopping the Mac from sleeping
- **Sources:**
  - https://github.com/zed-industries/zed/issues/14074
  - https://github.com/zed-industries/zed/issues/32588
  - https://github.com/zed-industries/zed/issues/17305
- **Symptom:**
  - High GPU use with nothing open.
  - The whole window presented again while nothing changed.
  - The cursor blink keeping the GPU busy (https://github.com/zed-industries/zed/issues/29073).
  - Constant writes to disk while idle (https://github.com/zed-industries/zed/issues/16472).
  - The Mac never sleeps.
- **Root cause (per the issues):** Continuous redraw, per-frame presentation, background tasks that wake periodically, and an activity assertion that is never released.
- **Iridis area:** The GPUI frame loop, the blink timer, the watcher and git polling, the recovery writes, and the ide-mix supervisors.
- **Verdict:** Unknown on all platforms. There is no idle test.
- **Proposed tests:**
  - (perf) Open a project, wait 60 s, and measure 60 s of process CPU (budget below 1 %), frames presented (only the blink frames), and bytes written (0 after the first 10 s).
  - (manual, Mac) `pmset -g assertions` while idle shows no Iridis assertion.
- **Severity / likelihood:** S5 / H (laptop testers notice fans and battery).

## VIM-10 Relative line numbers and cursor shape (missing features a Neovim user expects)
- **Sources:**
  - https://github.com/zed-industries/zed/issues/41422
  - https://github.com/zed-industries/zed/issues/22926
- **Symptom:** No `relativenumber`, so counted motions like `5j` are harder to aim. The block cursor on an empty line or on ligatures looks wrong.
- **Root cause (per the issues):** In Zed, numbering was computed for wrapped lines and ligatures were split under the block cursor.
- **Iridis area:** Recorded as a limitation in `docs/progress.md` (around lines 1679 and 1880): gpui-kit draws only absolute numbers, and an imported `relativenumber` is shown but not applied.
- **Verdict:** Exposed (a gap).
- **Proposed tests:**
  - (journey, once built) With `set relativenumber`, the numbers are right with wrapping on and with folds.
  - (manual) A block cursor on `|>` with ligatures turned on.
- **Severity / likelihood:** S5 / H for the Neovim tester.

## ZED-23 Opening a huge tree (`~`, deps, node_modules): watch limits, too many open files, macOS permission prompts
- **Sources:**
  - https://github.com/zed-industries/zed/issues/35780
  - https://github.com/zed-industries/zed/issues/10310
  - https://github.com/zed-industries/zed/issues/20913
- **Symptom:**
  - Opening `~` uses a great deal of CPU and memory.
  - "Too many open files".
  - On macOS a series of prompts asks for access to Contacts, Calendar, Photos and so on.
- **Root cause (per the issues):** The whole tree is walked and watched without limits, and walking into protected folders under `~/Library` triggers the system's privacy prompts.
- **Iridis area:** ide-fs: one non-recursive inotify watch per directory on Linux, with a bounded debounce and a watch-limit message; recursive watching on macOS and Windows; the tree walker.
- **Verdict:** Partly Covered (the watch-limit message on Linux). The macOS prompts and the cost on a huge tree are Unknown.
- **Proposed tests:**
  - (perf) Open a synthetic tree of 300k files: RSS stays under budget and the UI stays responsive.
  - (manual, Mac) Open `~` as the project: there are no privacy prompts, which means `~/Library`, `~/Pictures` and the like must not be descended into.
- **Severity / likelihood:** S3 / L for the hang, S5 / M for the prompts.

## ZED-24 Save stalls on slow or synced file systems, and temp files are left behind
- **Sources:**
  - https://github.com/zed-industries/zed/issues/24250
  - https://github.com/zed-industries/zed/issues/8029
  - https://github.com/zed-industries/zed/issues/5601
- **Symptom:**
  - Saving takes seconds.
  - Files in an iCloud folder were deleted by the editor.
  - Saving now and then segfaults.
- **Root cause (per the issues):** fsync and rename cost on network or synced volumes, cloud sync placeholder files that hold no local data, and races with sync clients.
- **Iridis area:** `crates/ide-doc/src/io.rs` `write_atomic`: a temp file `.<name>.iridis-save-<pid>` next to the target, `sync_all`, then rename, with a fallback that writes in place. Whether the save runs on the UI thread, and whether stray temp files are cleaned up after a crash, have not been checked.
- **Verdict:** Unknown. macOS iCloud and Dropbox are the main concern.
- **Proposed tests:**
  - (crate) Simulate a crash between creating the temp file and the rename: on the next open of the directory, the stray `.x.ex.iridis-save-*` file is removed or ignored, and git does not see it if it is in `.gitignore`.
  - (manual, Mac) Save 50 times in a project inside iCloud Drive.
  - (perf) Save p99 on a FUSE mount with 50 ms added latency does not block typing.
- **Severity / likelihood:** S3 / L.

## ZED-25 External changes go unnoticed: NFD names, symlinked targets outside the project, rename-based saves
- **Sources:**
  - https://github.com/zed-industries/zed/issues/65142
  - https://github.com/zed-industries/zed/issues/66903
  - https://github.com/zed-industries/zed/issues/65270
- **Symptom:** An open buffer stays stale after another tool changes the file:
  - a macOS file name in decomposed (NFD) Unicode;
  - a symlink whose target is replaced atomically;
  - a per-file inotify watch lost after an atomic rename.
- **Root cause (per the issues):** Path comparison without Unicode normalisation; watches attached to the inode instead of the directory; symlink targets outside the watched tree.
- **Iridis area:**
  - ide-fs per-directory watches on Linux, so rename-based saves are seen (Immune).
  - The editor's reload path matches events to open tabs by path, with no normalisation.
  - Save-time conflict detection is the safety net (`ide-doc/tests/files.rs::saves_refuse_to_overwrite_external_changes`).
- **Verdict:** Immune for the rename case on Linux. Likely for a symlink target outside the project and for NFD on macOS. No data loss, thanks to the save-time check.
- **Proposed tests:**
  - (crate, ide-fs) A file inside the project symlinked to `/tmp/outside/x.ex`; rewrite the target: an event is reported for the symlink path, or the gap is documented.
  - (manual, Mac) Open `café.ex` saved as NFD, modify it externally: the tab reloads.
- **Severity / likelihood:** S4 / L.

## ZED-26 Spurious "changed on disk" conflicts
- **Sources:**
  - https://github.com/zed-industries/zed/issues/42253
  - https://github.com/zed-industries/zed/issues/66389
- **Symptom:**
  - After an ordinary save, or after a formatter or `mix compile` touches only the timestamps, the editor claims the file changed and shows a conflict.
  - Or the reverse: external edits are dropped without the user saving anything.
- **Root cause (per the issues):** Comparing modification times instead of content, coarse time resolution, and the editor's own writes being reported back as external changes.
- **Iridis area:**
  - The editor's dirty-buffer conflict banner (`editor/mod.rs` around 1696 to 1900).
  - The ide-fs stamps (`crates/ide-fs/src/stamp.rs`).
  - The Phoenix code reloader and `mix format` touching files.
- **Verdict:** Unknown on all platforms.
- **Proposed tests:**
  - (journey) Edit and leave the buffer dirty; `touch` the file without changing it: no banner.
  - (journey) Save 20 times quickly: no banner.
  - (journey) Run `mix format` on an already formatted file while the buffer is dirty: no banner.
- **Severity / likelihood:** S5 / M.

## ZED-27 Fonts: fallback for CJK, emoji and italics, ligatures, user-installed or symlinked fonts
- **Sources:**
  - https://github.com/zed-industries/zed/issues/43895
  - https://github.com/zed-industries/zed/issues/14324
  - https://github.com/zed-industries/zed/issues/12176
- **Symptom:**
  - CJK italics render wrongly.
  - Some emoji are replaced with substitute characters (https://github.com/zed-industries/zed/issues/16002).
  - Fonts in `~/.local/share/fonts`, or behind symlinks, are not found (https://github.com/zed-industries/zed/issues/18982).
  - Only some ligatures are applied.
  - The fallback font list is ignored on Linux (https://github.com/zed-industries/zed/issues/17254).
- **Root cause (per the issues):** Font discovery and fallback-chain differences between platforms.
- **Iridis area:** The GPUI text system (font-kit and cosmic-text on Linux, CoreText on macOS, DirectWrite on Windows).
- **Verdict:** Unknown.
- **Proposed tests:**
  - (manual, Linux) A font installed in `~/.local/share/fonts` through a symlink.
  - (manual, all) A string containing `"日本語 😀 é ﬁ |> =>"` in normal and italic, with ligatures on.
- **Severity / likelihood:** S5 / M.

## ZED-28 Blurry or wrongly scaled text: LoDPI screens, fractional scaling, HiDPI on X11
- **Sources:**
  - https://github.com/zed-industries/zed/issues/7992
  - https://github.com/zed-industries/zed/issues/25195
  - https://github.com/zed-industries/zed/issues/14537
- **Symptom:**
  - Thin, blurry text on 1080p monitors.
  - Blur on Sway with fractional scaling after a resize.
  - No 2x scaling on a HiDPI X11 desktop.
- **Root cause (per the issues):** Grayscale antialiasing without subpixel or hinting, scale changes not followed on resize, and X11 scale read from the wrong source.
- **Iridis area:** The GPUI renderer and the X11 scale (one global value).
- **Verdict:** Unknown.
- **Proposed tests:**
  - (manual, Linux) A 1080p external monitor.
  - (manual, Linux) Sway at 1.25.
  - (manual, Linux) X11 with `Xft.dpi: 192`.
  - (manual, Windows) 125 %.
- **Severity / likelihood:** S5 / M.

## ZED-29 Terminal freezes or lags: certain output strings, holding keys down, heavy output
- **Sources:**
  - https://github.com/zed-industries/zed/issues/44510
  - https://github.com/zed-industries/zed/issues/50883
  - https://github.com/zed-industries/zed/issues/18263
- **Symptom:**
  - The app beachballs when certain strings, such as URL-like text, appear in the terminal.
  - Holding Backspace builds up a long input delay.
  - Typing in the terminal is slow.
- **Root cause (per the issues):** Pathological regex backtracking when detecting links, and render or input work done for every byte or every key event.
- **Iridis area:** `crates/ide-term/src/links.rs` (a hand-written scanner, no regex); FairMutex with `FEED_SLICE` of 16 KiB; `keys.rs`.
- **Verdict:** Immune for the regex blow-up. Holding keys down is Unknown.
- **Proposed tests:**
  - (unit, ide-term) A 1 MB line of `http://a` + `(` repeated 100k times: the link scan finishes in under 50 ms.
  - (perf) Auto-repeat Backspace at 30 Hz for 5 s in the terminal: the last echo arrives within 1 frame of the last key.
- **Severity / likelihood:** S3 / L.

## ZED-30 Git integration on unusual layouts: project root inside a repo, binaries in uncommitted changes, CPU on large repos
- **Sources:**
  - https://github.com/zed-industries/zed/issues/51758
  - https://github.com/zed-industries/zed/issues/40908
  - https://github.com/zed-industries/zed/issues/43861
- **Symptom:**
  - The diff view is blank when the project is a subfolder of the repo, as with an umbrella app's `apps/foo`.
  - Large binaries in the uncommitted changes use gigabytes of memory.
  - git keeps using CPU while idle.
- **Root cause (per the issues):** Paths joined relative to the wrong root, binary files diffed as text, and status refreshed repeatedly.
- **Iridis area:** ide-git: `tests/discovery.rs` (a project root in a subdirectory, worktrees, submodules), the stat cache, and the uncommitted-changes view.
- **Verdict:** Discovery is Covered (`crates/ide-git/tests/discovery.rs`). Binaries and idle CPU are Unknown.
- **Proposed tests:**
  - (crate) The diff for a file in `repo/apps/foo/lib/a.ex`, with the project root `apps/foo`, is not empty.
  - (crate) An untracked 200 MB binary is listed without being read in full; peak RSS rises by less than 20 MB.
  - (perf) Idle git CPU over 60 s.
- **Severity / likelihood:** S4 / L.

## VIM-11 Vim motions and edits that are not grapheme-aware or display-width-aware
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/6046
  - https://github.com/VSCodeVim/Vim/issues/1125
  - https://github.com/zed-industries/zed/issues/21867
- **Symptom:**
  - `x` on a decomposed `é` deletes only the `e`, leaving a stray combining mark.
  - `j` from column 2 onto a CJK line lands on a different visual column.
  - `~` on `İ` produces two characters.
- **Root cause (per the issues):** Positions are counted in code units or characters, not grapheme clusters or display cells.
- **Iridis area:** `crates/ide-ui/src/vim/*` motions.
- **Verdict:** Exposed but minor, on all platforms (probe).
  - `x` on `e\u0301` deletes the `e`, and `l` stops on the combining mark.
  - `ab¦cd` then `j` onto `漢字ef` lands on `e` (character column), not on `字` (display column).
  - `~` on `İ` gives `i̇`.
  - Fine: emoji with `x` and `r`, block delete over CJK, `f` and `r` with multibyte characters.
- **Proposed tests:**
  - (unit) `x` on a decomposed `é` deletes both code points.
  - (unit) `j`/`k` keep the display column across lines with CJK characters and tabs.
- **Severity / likelihood:** S4 / L.

## VIM-12 Ctrl-key clashes between Vim and IDE or OS shortcuts
- **Sources:**
  - https://github.com/zed-industries/zed/issues/21358
  - https://github.com/zed-industries/zed/issues/10236
- **Symptom:**
  - A user's own shortcut never fires because Vim takes the key first.
  - Ctrl+W, Ctrl+V or Ctrl+R mean one thing to a Vim user and another to someone used to Windows or Linux shortcuts.
- **Root cause (per the issues):** The precedence between the Vim keymap and the user's keymap.
- **Iridis area:** `crates/ide-ui/src/vim/engine.rs:568` `NORMAL_CTRL = "dufbeyrvoiaxwg["`. Vim takes Ctrl+W (window commands, which is also close-tab on Linux and Windows) and Ctrl+V (block visual, which is also paste). Ctrl+S and Ctrl+P go to the IDE. Cmd and Alt always go to the IDE.
- **Verdict:** Designed this way; how user keymaps interact with it is Unknown.
- **Proposed tests:**
  - (unit) A user keymap that binds a Ctrl key in `NORMAL_CTRL` either wins or is reported as shadowed.
  - (journey) In normal mode, Ctrl+W then `v` splits; outside Vim, Ctrl+W closes the tab.
- **Severity / likelihood:** S5 / M.

## VIM-13 Insert-mode undo break points differ from Vim (arrow keys)
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/928
  - https://github.com/VSCodeVim/Vim/issues/4913
- **Symptom:** In Vim, `<Left>` in insert mode starts a new undo step, so `iab<Left>c<Esc>u` removes only `c`. Iridis removes the whole insert.
- **Root cause (per the issues):** Undo grouping of insert sessions.
- **Iridis area:** `Effect::Collapse` in the engine (one edit per insert session).
- **Verdict:** Exposed but minor (probe: `iab<Left>c<Esc>u` gives an empty line). `<C-w>` and `<C-u>` undo correctly.
- **Proposed tests:** (unit) Undo after an insert with arrow keys matches Vim, or the difference is listed in known limitations.
- **Severity / likelihood:** S5 / M.

## ZED-31 Input latency and GPU use while typing or moving the cursor
- **Sources:**
  - https://github.com/zed-industries/zed/issues/26900
  - https://github.com/zed-industries/zed/issues/29073
- **Symptom:** Several frames pass between a key press and the screen updating, and moving the cursor raises GPU use noticeably.
- **Root cause (per the issues):** Pipeline depth and presenting the whole window.
- **Iridis area:** The perf e2e budgets (`xtask/src/perf/*`), and `crates/ide-ui/src/perf_edit.rs`, which includes a Vim-on run (`IRIDIS_PERF_EDIT_VIM=1`).
- **Verdict:** Covered for latency. GPU use while the cursor moves is Unknown.
- **Proposed tests:** (perf) Hold `j` with auto-repeat for 10 s and record GPU time per frame.
- **Severity / likelihood:** S5 / M.

## ZED-32 File names with spaces, brackets, `#` or a `:line` suffix fail to open
- **Sources:**
  - https://github.com/zed-industries/zed/issues/17056
  - https://github.com/zed-industries/zed/issues/16124
- **Symptom:** `test (1).txt` cannot be opened from the command line on macOS. Saving a new file adds the wrong extension.
- **Root cause (per the issues):** `path:line:col` parsing and URL-style escaping.
- **Iridis area:** The CLI and open-path parsing in ide-ui, and the new-file dialog.
- **Verdict:** Unknown.
- **Proposed tests:**
  - (unit) Parsing `test (1).ex`, `a:b.ex` (a real file), `x.ex:12:3`, `C:\p\x.ex:5`, and `café.ex` in NFC and NFD form.
  - (journey) Open each from the command line.
- **Severity / likelihood:** S4 / L.

## ZED-33 Git commit message box keeps a stale message
- **Sources:** https://github.com/zed-industries/zed/issues/29669
- **Symptom:** After several commits, an old commit message keeps coming back in the box.
- **Root cause (per the issue):** The draft message was restored from `.git/COMMIT_EDITMSG` and never cleared.
- **Iridis area:** `crates/ide-ui/src/git_ui/commit_box.rs:86` restores a previous message (`last.trim_end()`).
- **Verdict:** Unknown.
- **Proposed tests:** (journey) Commit A, then type and commit B, then open the box: it is empty. A failed commit keeps the draft.
- **Severity / likelihood:** S5 / L.

## ZED-34 Window resize, full screen and closing feel slow or freeze on Linux
- **Sources:**
  - https://github.com/zed-industries/zed/issues/15311
  - https://github.com/zed-industries/zed/issues/38497
  - https://github.com/zed-industries/zed/issues/14430
- **Symptom:**
  - Resizing is choppy.
  - The UI freezes in full screen.
  - After closing while maximised, the next launch draws nothing.
- **Root cause (per the issues):** A full relayout on every configure event, and maximised state restored before the first frame.
- **Iridis area:** GPUI on X11 and Wayland.
- **Verdict:** Unknown.
- **Proposed tests:**
  - (manual, Linux) Drag-resize for 5 s on GNOME and KDE.
  - (manual, Linux) F11 full screen, then type.
  - (manual, Linux) Quit while maximised, then relaunch.
- **Severity / likelihood:** S5 / L.

## ZED-35 Terminal: combining characters and multi-code-point graphemes
- **Sources:**
  - https://github.com/zed-industries/zed/issues/21867
  - https://github.com/zed-industries/zed/issues/5224
- **Symptom:** Accents are dropped or misplaced, and emoji ZWJ sequences take the wrong width.
- **Root cause (per the issues):** The cell model holds one character per cell.
- **Iridis area:** ide-term rendering on top of the alacritty_terminal grid.
- **Verdict:** Unknown.
- **Proposed tests:** (unit, ide-term) Feed `e\u0301 👩‍💻 漢`: the cells and the rendered text match the input, and the cursor column after them is 1 + 2 + 2.
- **Severity / likelihood:** S5 / L.

## ZED-36 Terminal environment: `$SHLVL` and variables carried over from the login shell
- **Sources:**
  - https://github.com/zed-industries/zed/issues/33958
  - https://github.com/zed-industries/zed/issues/16352
- **Symptom:** `$SHLVL` starts at 2 and rises with every reload. A broken `shell` setting crashes the app at start.
- **Root cause (per the issues):** The environment was captured from a login shell and passed on, and a bad shell path was not handled.
- **Iridis area:**
  - `crates/ide-mix/src/toolchain.rs` around line 1444 takes only PATH from `$SHELL -l -i -c`, with markers and a 10 s cap, from an allowlist of shells, and only for trusted projects.
  - ide-term spawns the shell with the IDE's own environment.
- **Verdict:** Immune for the leak through env capture (only PATH is taken). Behaviour with an invalid shell setting is Unknown.
- **Proposed tests:** (crate, ide-term) With `SHELL=/nonexistent`, the terminal shows an error and falls back to `/bin/sh`; the app does not panic.
- **Severity / likelihood:** S5 / L.

## ZED-37 Neovim config import on Windows and macOS (where nvim lives, init.lua paths)
- **Sources:** https://github.com/VSCodeVim/Vim/issues/4787 (mapping import regressions). There is no direct Zed issue; Zed does not import Neovim configs.
- **Symptom:** Import finds no `nvim`, or picks up the wrong `init.lua` (on Windows it is `%LOCALAPPDATA%\nvim`).
- **Iridis area:** `crates/ide-nvim/src/run.rs` (10 s timeout; kills the process tree).
- **Verdict:** Unknown on Windows and macOS. Linux is Covered by the alpha vim-mode journey.
- **Proposed tests:**
  - (manual, Windows) Scoop- or winget-installed nvim with a config in `%LOCALAPPDATA%\nvim\init.lua`.
  - (manual, Mac) Homebrew nvim when Iridis is launched from Finder.
- **Severity / likelihood:** S4 / L. It is M for the Neovim tester, depending on their OS.

---

## Covered, verified fine, or Immune (kept so phase 2 does not test them again from scratch)

### ZED-38 The PATH from a Finder or GUI launch misses asdf, mise or Homebrew
- **Sources:**
  - https://github.com/zed-industries/zed/issues/9539
  - https://github.com/zed-industries/zed/issues/19779
  - https://github.com/zed-industries/zed/issues/22575
- **Symptom:** ElixirLS or Expert cannot find `elixir` when the app is launched from the Dock.
- **Iridis area:** `crates/ide-mix/src/launch_env.rs` (ADR 0370) and `toolchain.rs`.
- **Verdict:** Covered by `finder_launch_gets_homebrew_paths_d_and_a_locale` and `terminal_launch_changes_nothing`.
- **Proposed test:** (manual, Mac) A mise-only install, launched from the Dock.
- **Severity / likelihood:** S4 / L.

### ZED-39 LSP sync kind and position encoding
- **Sources:**
  - https://github.com/zed-industries/zed/issues/6322
  - https://github.com/zed-industries/zed/issues/38453
- **Symptom:** The server's choice of document sync is ignored, and UTF-16 positions go wrong.
- **Verdict:** Covered by `ide-lsp/src/tests.rs`: `handshake_utf16_definition_and_sync`, `utf8_negotiated_and_full_sync`, `formatting_applies_edits_in_utf16_and_handles_null_and_stale`.
- **Gap:** A CRLF document sent to the server. Proposed (unit): positions after a `\r\n` line on a UTF-16 server.
- **Severity / likelihood:** S4 / L.

### ZED-40 The language server crashes on a request
- **Sources:**
  - https://github.com/zed-industries/zed/issues/12746
  - https://github.com/zed-industries/zed/issues/59332
- **Verdict:** Covered by `crash_mid_request_restarts_and_reopens` and the `kill_expert` crash journey. Rename working across Elixir files is Unknown; proposed (journey) rename a module function used in 3 files.
- **Severity / likelihood:** S2 / L.

### ZED-41 Server or compiler output written into the open file
- **Sources:** https://github.com/zed-industries/zed/issues/4514
- **Verdict:** Immune. The `mix format` fallback (`crates/ide-mix/src/format.rs`) writes its answer to a file, so stdout noise cannot reach the text, and LSP edits are structured.
- **Severity / likelihood:** S1 / L.

### ZED-42 Files that are not UTF-8
- **Sources:**
  - https://github.com/zed-industries/zed/issues/16965
  - https://github.com/zed-industries/zed/issues/55668
- **Verdict:** Immune. They open lossy and read-only and are never written (`ide-doc/tests/files.rs::non_utf8_opens_read_only_and_is_never_written`).
- **Severity / likelihood:** S1 / L.

### ZED-43 Child processes left behind (`mix phx.server` still holding port 4000, Node or BEAM zombies)
- **Sources:**
  - https://github.com/zed-industries/zed/issues/46474
  - https://github.com/zed-industries/zed/issues/47412
- **Verdict:** Covered by ide-proc: `grandchildren_stop_gracefully`, `sigterm_ignoring_tree_is_forced`, `root_exit_with_orphaned_grandchild_is_still_owned`, `windows.rs::drop_kills_the_tree`.
- **Proposed test:** (journey) Close a terminal tab running `mix phx.server`; port 4000 is free within 3 s.
- **Severity / likelihood:** S4 / L.

### ZED-44 A buffer looks dirty after undo brings it back to the saved text
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/565
  - https://github.com/VSCodeVim/Vim/issues/1783
- **Verdict:** Covered by `ide-doc/tests/edits.rs::undo_back_to_saved_text_is_clean_after_refresh`.
- **Severity / likelihood:** S5 / L.

### VIM-14 Insert typing with Vim on is slow in large files
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/2216
  - https://github.com/VSCodeVim/Vim/issues/1992
  - https://github.com/VSCodeVim/Vim/issues/5707
- **Verdict:** Covered. `perf_edit` has a Vim-on run (`IRIDIS_PERF_EDIT_VIM=1`, ADR 0684), and insert mode passes through to the editor.
- **Severity / likelihood:** S3 / L.

### VIM-15 Completion menu or edit predictions against Vim keys (`A`, Esc, Tab)
- **Sources:** https://github.com/zed-industries/zed/issues/48075
- **Verdict:** Covered by `vim/tests.rs::completion_menu_keys`.
- **Severity / likelihood:** S4 / L.

### VIM-16 Visual-mode paste and registers
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/1743
  - https://github.com/VSCodeVim/Vim/issues/3714
- **Verdict:** Verified Vim-correct by probe:
  - visual `p` replaces the register and `P` keeps it;
  - `"ap` pastes the macro text instead of running it.
- **Proposed test:** add both as unit cases.
- **Severity / likelihood:** S4 / L.

### VIM-17 `:s` escapes in the replacement
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/2501
  - https://github.com/VSCodeVim/Vim/issues/1937
  - https://github.com/zed-industries/zed/issues/42292
- **Verdict:** Verified by probe: `\t`, `\/`, `\r`, `\n`, `&`, back-references, `\u&`, `\v`, `\$`, and literal `(`, `+`, `{}`, `\<`. Only `:s`, `g`, `%` and `&` are in `vim/tests.rs`.
- **Proposed test:** (unit) Add the escape matrix.
- **Severity / likelihood:** S4 / L.

### VIM-18 Counted and repeated edits
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/1523
  - https://github.com/zed-industries/zed/issues/14094
- **Verdict:** Verified by probe:
  - `3ifoo<Esc>`, `3oab<Esc>`, `100>>.` and `>>5.` are correct;
  - `999999999dd` does not panic;
  - `.` after indent does not hang.
- **Severity / likelihood:** S3 / L.

### VIM-19 Text objects and motions at buffer edges
- **Sources:**
  - https://github.com/zed-industries/zed/issues/34535
  - https://github.com/zed-industries/zed/issues/38613
  - https://github.com/VSCodeVim/Vim/issues/3713
- **Verdict:** Verified by probe:
  - `dap` and `vap` at the end of the file and in an empty buffer, `cap` on one line;
  - `gg` on the first line;
  - `ddj` and `ddp` on the last line;
  - `x` and `dG` in an empty buffer.
  - No panics, and results match Vim.
- **Proposed test:** add these as unit cases (a crash at the edges would be S2).
- **Severity / likelihood:** S2 / L.

### VIM-20 Search after a failed search; `*` on Elixir names
- **Sources:** https://github.com/VSCodeVim/Vim/issues/4658
- **Verdict:** Verified: `/zzz<CR>/b<CR>` finds `b`; `*` on `Foo.Bar` and `valid?` works.
- **Odd case:** `*` started on `%{` stays on the first `a`. Minor.
- **Severity / likelihood:** S4 / L.

### VIM-21 Undo after `:%s`, after `J`, and after a block insert
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/1589
  - https://github.com/VSCodeVim/Vim/issues/3024
  - https://github.com/zed-industries/zed/issues/32446
- **Verdict:** Verified: one `u` restores the text after `:%s`, `3J` and `<C-v>jIx<Esc>`. The Sim does not model leftover multi-cursors, so (journey) undo after a block change leaves exactly one cursor.
- **Severity / likelihood:** S4 / L.

### VIM-22 Mapping recursion and leader handling
- **Sources:**
  - https://github.com/VSCodeVim/Vim/issues/2234
  - https://github.com/VSCodeVim/Vim/issues/6508
  - https://github.com/VSCodeVim/Vim/issues/5279
- **Verdict:**
  - Verified: E223 on recursive mappings; `noremap` is honoured; counts pass through to a mapping's right-hand side.
  - `<Space>` on its own does not move the cursor (in Vim it moves right). Minor, and many configs map it to nothing anyway.
  - A pending `j` from `imap jk` followed by an arrow key could not be judged, because the Sim's native typing ignores arrow keys. Proposed (journey): `imap jk`, then type `j` and `<Left>`; the `j` is inserted before the cursor moves.
- **Severity / likelihood:** S4 / L.

---

## Classes that only Mac or Windows can check (for the founder)
- **Mac**
  - VIM-03: German layout `f{`, `di[`, `@a` in normal mode.
  - VIM-04: dead-key `^` and `ci"` on the German layout.
  - ZED-05: Option characters in the IEx terminal.
  - VIM-09: Pinyin IME in normal mode.
  - ZED-17: pasteboard privacy "Ask" with `p`.
  - ZED-04: sleep and wake.
  - ZED-22: `pmset -g assertions` while idle, and battery.
  - ZED-23: no privacy prompts when opening `~`.
  - ZED-24: saves inside iCloud Drive.
  - ZED-25: an NFD file name reloads.
  - ZED-02: a Finder tag survives a save.
  - ZED-37: Homebrew nvim import when launched from Finder.
  - ZED-38: mise-only PATH when launched from the Dock.
- **Windows**
  - VIM-03: AltGr `{ [ @` in normal mode.
  - ZED-05: AltGr in the terminal.
  - VIM-05 and ZED-10: an autocrlf checkout, then the vim-mode journey and Enter.
  - ZED-12: rename or delete folders while the project is open; 1175 errors.
  - ZED-13: ConPTY resize and Ctrl+C.
  - ZED-16: minimise and restore, RDP, old Windows 10.
  - ZED-21: mixed-DPI monitors.
  - ZED-37: nvim config in `%LOCALAPPDATA%`.
  - ZED-28: 125 % scaling.
  - VIM-09: Microsoft IME.
