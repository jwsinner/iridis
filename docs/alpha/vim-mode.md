# Vim mode (alpha)

Iridis has a built-in Vim mode (V-01). It is off by default.

## Turning it on

- On the first-run sheet, switch on **Use Vim keys?**
- Or open the Command Palette (Ctrl+Shift+P, ⇧⌘P on macOS) and run **Toggle Vim Mode**.
- Or put `editor.vim on` in `settings.txt` in the app-data folder.

The choice is saved, and it applies at once: there is no restart. The status bar's left
end shows the mode (NORMAL, INSERT, VISUAL, V-LINE, V-BLOCK, REPLACE, COMMAND). In normal
mode the cursor is a block.

## What works

- **Modes:** normal, insert, replace, and visual (charwise, linewise and block). `Esc` and
  `Ctrl-[` leave insert mode. In replace mode Backspace, `Ctrl-w` and `Ctrl-u` put back
  what you replaced; after an arrow key, a click or `Ctrl-o` they only move over the text
  before it.
- **Motions:**
  - `h j k l`, `w b e ge W B E gE`, `0 ^ $ g_ |`, `gg G`, `{ }`, `%`;
  - `f t F T ; ,`, `H M L`, `Ctrl-d/u/f/b/e/y`, `zz zt zb`;
  - all with counts.
- **Operators:** `d c y > < = gU gu g~ gc`, with `p P x X r R J gJ ~ s S C D Y`,
  `Ctrl-a`/`Ctrl-x`, `.`, `u` and `Ctrl-r`. One Vim change is one step in the editor's
  undo, so Edit → Undo agrees with `u`.
- **Text objects:**
  - `iw aw iW aW ip ap`;
  - brackets `( [ { <` and `b B`, quotes `" ' \``, and tags `it at`;
  - in Elixir, `ie`/`ae` for the enclosing `do … end` or `fn … end`, from the syntax tree.
    `dae` on a `def` deletes the function, `cie` empties its body, and `2ae` takes the
    block around it.
- **Search:**
  - `/ ? n N * # g* g#`, highlighted as you type;
  - `:noh` clears the highlight;
  - case is ignored unless the pattern has a capital (smartcase);
  - `:s` and `:%s` with flags `g i I n &`. While you type, the matches in the range are
    highlighted and counted.
- **Registers:**
  - the unnamed register, `"a`–`"z` (`"A` appends), `"0`–`"9`, `"-`, `"_`, `"+`, and the
    read-only `".`, `"/` and `":`;
  - yanks and deletes also go to the system clipboard (`clipboard=unnamedplus`, as in
    LazyVim);
  - `:reg` lists the registers.
- **Macros and marks:** `q{a-z}` … `q`, `@a`, `@@`; `m{a-z}`, `'a`, `` `a ``, `''`, and
  `Ctrl-o`/`Ctrl-i` for jumps. A macro run is one undo step and stops at the first
  command that fails (a search with no match, `j` on the last line). One with no failing
  command, such as `qaqqar-@aq@a`, stops after 200,000 steps and says so; Esc or Ctrl-C
  stops a running macro, and so does a click anywhere in the window. A long run goes on
  between frames, so the window paints; keys you type and text an input method commits
  meanwhile wait until it ends, and a key mapped to an IDE action that moves the cursor
  (`]d`, a keymap.txt `nmap`) does not stop it. A replay puts in what the recorded insert
  put in, auto-pairs and accepted completions included. `.` repeats what you typed,
  Backspace past where the insert began included; a format or reload that lands while you
  type is not part of it.
- **Keyboards:** characters typed with Option (macOS) or AltGr (Windows) are characters:
  `f{` and `r@` work on German, French, Swiss and Polish layouts. Alt with any other key,
  Shift included, is Meta on Windows and Linux (Alt+Shift+8 is `<M-*>`). Dead keys and
  input methods don't type into the file outside insert mode.
- **Characters and line breaks:** a letter with its accents, an emoji with its skin tone,
  a ZWJ sequence and a flag are one character for motions, `x`, `r`, `~`, `p` and Replace
  mode (also when an input method or the emoji picker puts one in, and for an accent typed
  after a letter), and the cursor never rests inside one, except in Replace mode just after
  a flag's first half that joined the character after it. In a CRLF file, `\r\n` is one
  line break.
- **Ex commands:**
  - files and tabs: `:w :q :q! :wq :x :wa :qa :e <file> :e! :bn :bp :bd`;
  - `:<line>`, `:noh`, `:set`;
  - editing: `:d :y :m :t :> :< :j :s :&`, with ranges (`%`, `.`, `$`, `'a`,
    `'<,'>`, `+N`);
  - Tab completes commands, `:e` paths and `:set` options. Up and Down go through the
    history.
- **IDE keys (LazyVim habits, Space is the leader):**
  - `gd` definition, `gr` references, `K` hover;
  - `]d`/`[d` next and previous problem, `]h`/`[h` next and previous change, `gt`/`gT`
    tabs;
  - `<leader><Space>` or `<leader>ff` files, `<leader>/` or `<leader>sg` search,
    `<leader>e` file tree;
  - `<leader>ca` code actions, `<leader>cr` rename, `<leader>cf` format;
  - `<leader>bd` close tab, `<leader>gg` changes;
  - `<leader>tt` test file, `<leader>tr` test at cursor;
  - `<leader>db` breakpoint, `<leader>dc` continue.
- **Keys for This View:** `Space ?` (or `Space s k`) lists Vim's keys and your IDE
  mappings first. `?` itself is search backward, as in Vim.
- **The IDE's own keys still work.** Alt+Enter (⌥↩) applies a suggested fix in every mode. Ctrl+S, Ctrl+P, Ctrl+Shift+P, F-keys, Cmd chords on
  macOS and the completion menu keep their keys. With the menu open in insert mode,
  `Ctrl-n`/`Ctrl-p` move through it.

## Your own mappings

Add Vim lines to `keymap.txt` (Settings → Open Keymap File). They apply when Vim mode is
turned on, or at the next launch:

```text
iridis-keymap 1
let mapleader = " "
nmap <leader>ff QuickOpen
imap jk <Esc>
nnoremap <C-h> <C-w>h
nnoremap <leader>w :w<CR>
```

The right-hand side is either an Iridis action by name (the file's comments list them) or
keys. Keys are remapped with `map`/`nmap`/`imap`, and not remapped with the `noremap`
forms. `unmap` removes a mapping. A line that does not parse is skipped and logged.

## Not there yet

- **Windows:** `:sp`, `:vsp`, `:q`, `:close` and `Ctrl-w s/v/h/j/k/l/w/W/p/t/b/q/c/o/=` work on
  editor groups. Resizing by count (`Ctrl-w +`, `-`, `<`, `>`, `_`, `|`) and moving a window
  (`Ctrl-w H/J/K/L`) do not; drag a divider or use Move Tab to Group.
- **`:s`:** the live preview highlights and counts the matches, but does not show the
  replaced text. The `c` (confirm) flag is ignored.
- **Search:**
  - no search offsets (`/foo/e`);
  - no `\zs`, `\ze` or `\%V`;
  - no back-references inside the pattern.
- **Commands:** no `:normal`, `:g` or `:sort`.
- **Folds:** `zR` and `zM` work. `za`, `zc` and `zo` do not.
- **Command line:** you cannot move the cursor in it with Left and Right.
- **Insert mode:**
  - after an arrow key or `Ctrl-o` in Replace mode, `.` replaces as `R` does; Vim's inserts;
  - `Ctrl-o .` repeats the text typed before `Ctrl-o`; Vim's repeats the change before the
    insert.
- **Undo:** after a change that ends as it began (typing, then Backspace over all of it),
  `u` takes back the change before it; in Vim the first `u` takes back the empty change.
  `Ctrl-r` right after such a change can bring back its first step. After `u` the cursor
  is at the start of the text taken back; when the change began elsewhere on the line,
  Vim's goes back to where it was before the change. Edit → Undo from the menu in the
  middle of an insert can leave that insert as more than one step for `u`.
- **Read-only files:** a change is refused with `E21` and nothing moves (marks, the cursor,
  the mode), as in Vim with `nomodifiable`; but a refused `d`, `c` or `x` still copies the
  text to the register.
- **Marks:** after a counted insert of text with accented or other non-ASCII characters
  (`2iaé`), `'.` can be one character from where Vim puts it.
- **Block cursor:** it does not show on an empty line. The mode badge still says NORMAL.
- **Ctrl keys:** these stay the IDE's: `Ctrl-q`, `Ctrl-p`, `Ctrl-n`, `Ctrl-s`, `Ctrl-c`,
  `Ctrl-z`, the other Ctrl chords Vim mode does not take, and any Ctrl key you bind to an
  action in keymap.txt (`ctrl-w CloseTab`), unless a Vim mapping takes it.
- **Option on macOS** types the layout's character, as Vim's `macmeta` off does, so
  `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta yet.
- **Input methods on Windows and Linux:** in normal mode the composition window can still
  open. What it commits is taken as keys, not typed into the file.
- **Input methods on the command line:** the text being composed for `/` or `:` is not
  drawn until it is committed, and on macOS Enter during the composition runs the command.
- **Line numbers:** no relative numbers. An imported `relativenumber` is shown but not
  applied.
- **Configs:** no vimrc, no Lua, no plugins, no `:terminal`. To bring your Neovim
  mappings, leader and options, run **Import from Neovim…** (see
  [neovim.md](neovim.md#importing-your-neovim-config)). Lua callbacks, `<expr>` maps and
  plugin commands come over only where Iridis has the same action.
- **Neovim import:**
  - the run blocks downloads through proxy settings, so a plugin that opens its own
    network connection is not stopped or listed;
  - a plugin that defines its keys later than LazyVim's VeryLazy event is missed;
  - mappings to features Iridis lacks are skipped, with the reason (on a stock LazyVim,
    85 of 162 leader keys).

Found something that behaves differently from Vim? Please report it with the keys you
pressed (see [Reporting issues](release-notes.md#reporting-issues)).
