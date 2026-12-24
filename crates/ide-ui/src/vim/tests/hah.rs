//! Hardening batch AH (ADRs 1350-1359): the findings of an independent review of batch AE
//! (insert mode's `CTRL-O` and Replace mode). Each test states the behaviour as Vim documents
//! it, with the `:help` tag; the expected texts are Vim 9.1's for the same keys, run as a
//! program under tmux (`vim -u NONE -N`, `backspace=indent,eol,start`), and the cases are
//! written for Iridis, not taken from any other project's tests. A key list's `=text` part
//! is text an input method commits, and `@text` a click before the first `text`.

use super::hae::{PartsCase, assert_none, parts_failures, run_parts};
use super::*;

// ----- Finding 1: a command after `CTRL-O` that ends at the line's end -----

/// `:help i_CTRL-O`: "If the cursor was beyond the end of the line, it will be put on the
/// last character in the line", and the insert starts again where the command left the
/// cursor. Vim 9.1 lets the command's cursor stay past the last character: after `D`, `dw`
/// or `x` at the line's end, `$`, `~` on the last character, `j`/`k` to a shorter line, and
/// when the cursor came from past the end and the command left it on the last character
/// of that line (`l`, `r`, `X`, `:`), the insert starts after the last character. A put
/// leaves the cursor after the text, as `gp` and `gP` do. On main the insert started on the
/// last character, so `ia<C-o>Db` gave `ba` and `Ra<C-o>Db` wrote `b` over the `a`; `p` and
/// `P` put the text typed next before the last character pasted.
#[test]
fn a_ctrl_o_command_that_ends_at_the_line_end_starts_the_insert_after_it() {
    let cases: &[PartsCase] = &[
        // The reviewer's cases.
        ("D", "¦wxyz", &["ia<C-o>Db<Esc>"], "a¦b"),
        ("dw", "¦wxyz", &["ia<C-o>dwb<Esc>"], "a¦b"),
        ("R then D", "¦wxyz", &["Ra<C-o>Db<Esc>"], "a¦b"),
        ("p", "¦abc def", &["yiwwi<C-o>pX<Esc>"], "abc dabc¦Xef"),
        ("P", "¦abc def", &["yiwwi<C-o>PX<Esc>"], "abc abc¦Xdef"),
        (
            "R then p",
            "¦abc def",
            &["yiwwR<C-o>pX<Esc>"],
            "abc dabc¦Xf",
        ),
        (
            "A then p",
            "¦abc def",
            &["yiwA<C-o>pX<Esc>"],
            "abc defabc¦X",
        ),
        // More of Vim's.
        (
            "A then P",
            "¦abc def",
            &["yiwA<C-o>PX<Esc>"],
            "abc deabcf¦X",
        ),
        ("2p", "¦abc def", &["yiwi<C-o>2pX<Esc>"], "aabcabc¦Xbc def"),
        (
            "x on the last character",
            "wxy¦z",
            &["i<C-o>xX<Esc>"],
            "wxy¦X",
        ),
        (
            "x on an accented last character",
            "wxy¦é",
            &["i<C-o>xX<Esc>"],
            "wxy¦X",
        ),
        ("$", "¦wxyz", &["i<C-o>$X<Esc>"], "wxyz¦X"),
        ("a then $", "¦wxyz", &["ia<C-o>$X<Esc>"], "awxyz¦X"),
        (
            "~ on the last character",
            "wxy¦z",
            &["i<C-o>~X<Esc>"],
            "wxyZ¦X",
        ),
        (
            "de stops before the line end",
            "¦wx yz",
            &["ia<C-o>deb<Esc>"],
            "a¦b yz",
        ),
        // `l` never goes past the last character.
        (
            "l onto the last character",
            "wx¦yz",
            &["i<C-o>lX<Esc>"],
            "wxy¦Xz",
        ),
        (
            "l on the last character",
            "wxy¦z",
            &["i<C-o>lX<Esc>"],
            "wxy¦Xz",
        ),
        // From past the end: on the last character for the command, back after it when the
        // command leaves the cursor on that line's last character.
        ("A then h", "¦wxyz", &["A<C-o>hX<Esc>"], "wx¦Xyz"),
        ("A then h before é", "¦wxyé", &["A<C-o>hX<Esc>"], "wx¦Xyé"),
        ("A then l", "¦wxyz", &["A<C-o>lX<Esc>"], "wxyz¦X"),
        ("A then r", "¦wxyz", &["A<C-o>r-X<Esc>"], "wxy-¦X"),
        ("A then X", "¦wxyz", &["A<C-o>XQ<Esc>"], "wxz¦Q"),
        ("A then x", "¦ab\ncd", &["A<C-o>xX<Esc>"], "a¦X\ncd"),
        ("A then x on é", "¦wxyé", &["A<C-o>xX<Esc>"], "wxy¦X"),
        ("A then 0", "¦wxyz", &["A<C-o>0X<Esc>"], "¦Xwxyz"),
        ("A then dd", "¦wxyz\nab", &["A<C-o>ddX<Esc>"], "¦Xab"),
        ("A then :", "¦wxyz", &["A<C-o>:<CR>X<Esc>"], "wxyz¦X"),
        // `j` and `k` keep the column the insert had, past a shorter line's end too.
        (
            "A then j to a longer line",
            "¦ab\ncdef",
            &["A<C-o>jX<Esc>"],
            "ab\ncd¦Xef",
        ),
        (
            "A then j to a shorter line",
            "¦abcd\nef",
            &["A<C-o>jX<Esc>"],
            "abcd\nef¦X",
        ),
        (
            "j to a shorter line",
            "ab¦cd\nef",
            &["i<C-o>jX<Esc>"],
            "abcd\nef¦X",
        ),
        (
            "A then k on the first line",
            "¦wxyz\nab",
            &["A<C-o>kX<Esc>"],
            "wxyz¦X\nab",
        ),
        // A linewise put already matched.
        (
            "linewise p",
            "¦ab\ncd",
            &["yyi<C-o>pX<Esc>"],
            "ab\n¦Xab\ncd",
        ),
        (
            "linewise P from the end",
            "¦ab\ncd",
            &["yyA<C-o>PX<Esc>"],
            "¦Xab\nab\ncd",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 2: `CTRL-O` then `:` or `/` -----

/// `:help i_CTRL-O`: execute one command, return to Insert mode. A `:` command or a search
/// is one command: when it runs (Enter) or is left (Esc), the insert goes on. On main the
/// engine went back only after a normal-mode key, so after `<C-o>:s…<CR>` it stayed in
/// normal mode with the badge showing `(INSERT)`, and the `x` typed next deleted.
#[test]
fn ctrl_o_then_a_command_line_returns_to_insert_mode() {
    let cases: &[PartsCase] = &[
        (
            ":s",
            "¦abc def",
            &["ia<C-o>:s/d/Q/<CR>x<Esc>"],
            "¦xaabc Qef",
        ),
        ("/", "¦abc def", &["ia<C-o>/def<CR>x<Esc>"], "aabc ¦xdef"),
        (
            ": then Esc",
            "¦abc def",
            &["ia<C-o>:<Esc>x<Esc>"],
            "a¦xabc def",
        ),
        (
            "/ then Esc",
            "¦abc def",
            &["ia<C-o>/de<Esc>x<Esc>"],
            "a¦xabc def",
        ),
        (":w", "¦abc def", &["ia<C-o>:w<CR>x<Esc>"], "a¦xabc def"),
        (
            "R then :s",
            "¦abc def",
            &["Ra<C-o>:s/d/Q/<CR>x<Esc>"],
            "¦xbc Qef",
        ),
        (
            "R then /",
            "¦abc def",
            &["Ra<C-o>/def<CR>x<Esc>"],
            "abc ¦xef",
        ),
        (
            "/ then . repeats what was typed after it",
            "¦abc def\nabc def",
            &["ia<C-o>/def<CR>x<Esc>j0."],
            "aabc xdef\n¦xabc def",
        ),
        // Still in the mode `CTRL-O` left, waiting for more.
        (
            ":s, mode",
            "¦abc def",
            &["ia<C-o>:s/d/Q/<CR>"],
            "¦aabc Qef <INSERT>",
        ),
        (
            "R then :, mode",
            "¦abc def",
            &["Ra<C-o>:<CR>"],
            "a¦bc def <REPLACE>",
        ),
    ];
    assert_none(parts_failures(cases));
    // `:w` still goes to the IDE.
    let mut s = Sim::new("¦abc def");
    s.keys("ia<C-o>:w<CR>");
    assert_eq!(s.vim.mode(), Mode::Insert);
    assert!(
        s.ex.iter().any(|x| matches!(x, ExEffect::Save)),
        "{:?}",
        s.ex
    );
}

// ----- Finding 3: an input method's text right after `CTRL-O`'s command -----

/// `:help ins-special-special`: after `CTRL-O`'s command the insert starts again, and what is
/// typed then is the change `.` repeats, one undo step. An input method's commit is typed
/// text like any other. On main the insert started again only at the next key the engine
/// saw: the app syncs the engine at a run's end only when the caret is inside a cluster
/// (`vim_settle`), and an input method's text goes straight to the editor in insert mode, so
/// `é` committed right after the command was taken into the starting text: `.` put in `a`
/// (the change before `CTRL-O`), then only the `x` typed after it, and `u` left the `é`. The
/// simulator synced at every run's end and hid it; it now syncs only where the app does.
#[test]
fn text_an_input_method_commits_right_after_ctrl_o_is_part_of_the_insert() {
    let cases: &[PartsCase] = &[
        (
            "é, Esc, then j0.",
            "¦xyz\nwv",
            &["ia<C-o>l", "=é", "<Esc>", "j0."],
            "axéyz\n¦éwv",
        ),
        (
            "é, x, Esc, then j0.",
            "¦xyz\nwv",
            &["ia<C-o>l", "=é", "x<Esc>", "j0."],
            "axéxyz\né¦xwv",
        ),
        (
            "é, x, Esc, then \".p",
            "¦xyz\nwv",
            &["ia<C-o>l", "=é", "x<Esc>", "\".p"],
            "axéxé¦xyz\nwv",
        ),
        (
            "é, x, Esc, then u",
            "¦xyz\nwv",
            &["ia<C-o>l", "=é", "x<Esc>", "u"],
            "ax¦yz\nwv",
        ),
        (
            "é, Esc, then u",
            "¦xyz\nwv",
            &["ia<C-o>l", "=é", "<Esc>", "u"],
            "ax¦yz\nwv",
        ),
        (
            "after an undo: é, Esc, then j0.",
            "¦xyz\nwv",
            &["iab<C-o>u", "=é", "<Esc>", "j0."],
            "éxyz\n¦éwv",
        ),
    ];
    assert_none(parts_failures(cases));
    // The simulator's old way, a sync at every run's end, gives the same now.
    for (name, before, parts, after) in cases {
        let mut s = Sim::new(before);
        s.sync_always = true;
        run_parts(&mut s, parts);
        assert_eq!(s.state(), *after, "{name}, syncing at every run's end");
    }
}

// ----- Finding 4: a command after `CTRL-O` that starts an insert of its own -----

/// `:help i_CTRL-O`: "If you then use a command [to] enter Insert mode again it normally
/// doesn't nest. Thus when typing `a<C-O>a` and then <Esc> takes you back to Normal mode".
/// On main the flag that sends the engine back to insert mode after the command stayed set
/// when the command (`o`, `A`, `cw`, `R`, `vc`) started its own insert: after its Esc the
/// badge said `(INSERT)` in normal mode, also after a later `ix<Esc>`, and Esc there was
/// taken from the IDE.
#[test]
fn a_ctrl_o_command_that_starts_its_own_insert_ends_with_its_esc() {
    let cases: &[PartsCase] = &[
        (
            "o",
            "¦abc def\nxy",
            &["ia<C-o>o x<Esc>"],
            "aabc def\n ¦x\nxy",
        ),
        ("A", "¦abc def\nxy", &["ia<C-o>Ax<Esc>"], "aabc def¦x\nxy"),
        ("cw", "¦abc def\nxy", &["ia<C-o>cwx<Esc>"], "a¦x def\nxy"),
        ("R", "¦abc def\nxy", &["ia<C-o>Rxy<Esc>"], "ax¦yc def\nxy"),
        ("vc", "¦abc def", &["ia<C-o>vcx<Esc>"], "a¦xbc def"),
        (
            "o, then i",
            "¦abc def\nxy",
            &["ia<C-o>o x<Esc>ix<Esc>"],
            "aabc def\n ¦xx\nxy",
        ),
    ];
    assert_none(parts_failures(cases));
    for keys in [
        "ia<C-o>o x<Esc>",
        "ia<C-o>Ax<Esc>",
        "ia<C-o>cwx<Esc>",
        "ia<C-o>Rxy<Esc>",
        "ia<C-o>vcx<Esc>",
        "ia<C-o>o x<Esc>ix<Esc>",
    ] {
        for native in [false, true] {
            let mut s = Sim::new("¦abc def\nxy");
            if native {
                s = s.native();
            }
            s.keys(keys);
            let st = s.vim.status();
            assert_eq!(
                (s.vim.mode(), st.mode),
                (Mode::Normal, "NORMAL"),
                "{keys} (native {native})"
            );
            // Nothing to cancel: Esc is the IDE's (its popups close on it).
            assert!(!s.vim.wants(Key::ESC), "{keys} (native {native})");
        }
    }
}

// ----- Finding 5: a count on `R` -----

/// `:help R`: "Enter Replace mode: Each character you type replaces an existing character,
/// starting with the character under the cursor. Repeat the entered text [count]-1 times."
/// The copies replace characters too, and a line break in them is put in, as typed. On main
/// the count was ignored: `3Rab<Esc>` replaced `wx` only, and `.` replaced once.
#[test]
fn a_count_on_r_repeats_the_text_replacing() {
    let cases: &[PartsCase] = &[
        ("3Rab", "¦wxyz", &["3Rab<Esc>"], "ababa¦b"),
        (
            "3Rab, longer line",
            "¦wxyzwxyzwx",
            &["3Rab<Esc>"],
            "ababa¦byzwx",
        ),
        ("3Rabc past the end", "¦wx", &["3Rabc<Esc>"], "abcabcab¦c"),
        (
            "3Rab, a line break",
            "¦wxyzwx",
            &["3Rab<CR>c<Esc>"],
            "ab\ncab\ncab\n¦c",
        ),
        (
            "3Rab then j0.",
            "¦wxyzwxyzwx\nwxyzwxyzwx",
            &["3Rab<Esc>j0."],
            "abababyzwx\nababa¦byzwx",
        ),
        (
            "3Rab then j0. on a shorter line",
            "¦wxyz\nqrstuv",
            &["3Rab<Esc>j0."],
            "ababab\nababa¦b",
        ),
        // `CTRL-O` drops the count (`:help i_CTRL-O`: "a count specified before the i or a
        // command is ignored"); `.` repeats the change before it, count and all.
        (
            "3Rab C-o l, Esc",
            "¦wxyzwxyzwx",
            &["3Rab<C-o>l<Esc>"],
            "ab¦yzwxyzwx",
        ),
        (
            "3Rab C-o l, Esc, then j0.",
            "¦wxyzwxyzwx\nwxyzwxyzwx",
            &["3Rab<C-o>l<Esc>j0."],
            "abyzwxyzwx\nababa¦byzwx",
        ),
        ("2R, BS, b", "¦wxyz", &["ia<Esc>2R<BS>b<Esc>"], "b¦bxyz"),
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 6: an insert after `CTRL-O` or an arrow key that typed nothing -----

/// `:help quote.`: the `".` register holds the last inserted text; `:help '.`: the `'.`
/// mark is where the last change was made. An insert that starts again after `CTRL-O` or an
/// arrow key and types nothing is no change: Vim keeps both. On main `".` became empty and
/// `'.` moved to where the insert stopped. `'.` is the last character the insert put in, as
/// in Vim (on main it was the character after it).
#[test]
fn an_empty_insert_after_ctrl_o_keeps_the_dot_register_and_mark() {
    let cases: &[PartsCase] = &[
        (
            "\".p after C-o 3l",
            "¦abcdef",
            &["iX<C-o>3l<Esc>\".p"],
            "Xabc¦Xdef",
        ),
        (
            "`. after C-o 3l",
            "¦abcdef",
            &["iX<C-o>3l<Esc>`."],
            "¦Xabcdef",
        ),
        (
            "\".p after two Right",
            "¦abcdef",
            &["iX<Right><Right><Esc>\".p"],
            "Xab¦Xcdef",
        ),
        (
            "`. after two Right",
            "¦abcdef",
            &["iX<Right><Right><Esc>`."],
            "¦Xabcdef",
        ),
        (
            "`. after an insert",
            "ab¦cdef",
            &["iXY<Esc>0`."],
            "abX¦Ycdef",
        ),
        (
            "`. after Left",
            "ab¦cdef",
            &["iXY<Left>Z<Esc>0`."],
            "abX¦ZYcdef",
        ),
        (
            "`. after C-o l",
            "ab¦cdef",
            &["iXY<C-o>lZ<Esc>0`."],
            "abXYc¦Zdef",
        ),
        // An insert that typed nothing at all still empties `".`, as Vim's does.
        (
            "\".p after an empty insert",
            "¦wxyz qq",
            &["iab<Esc>i<Esc>\".p"],
            "¦abwxyz qq",
        ),
        (
            "\".p after A C-o 0",
            "¦wxyz qq",
            &["iab<Esc>A<C-o>0<Esc>\".p"],
            "¦abwxyz qq",
        ),
        // `'^` is where insert mode stopped, also when nothing was typed.
        (
            "`^ after C-o 3l",
            "¦abcdef",
            &["iX<C-o>3l<Esc>0`^"],
            "Xabc¦def",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 7: Replace mode's `CTRL-W` and `CTRL-U` and the editor's undo cap -----

/// gpui-base keeps 1000 undo steps. Replace mode's `<C-u>` after 600 characters took them
/// back one edit at a time (ADR 1321), 600 more steps: the change's collapse at Esc could not
/// reach the text before it, and `u` brought back one `x`. One edit over the span keeps the
/// change one undo step (`:help Replace-mode`: the replaced characters are restored).
#[test]
fn ctrl_u_in_replace_mode_after_many_characters_is_one_edit() {
    for native in [false, true] {
        for keys in ["<C-u>", "<C-w>"] {
            let orig = "y".repeat(700);
            let mut s = Sim::new(&format!("¦{orig}"));
            if native {
                s = s.native();
            }
            s.keys("R");
            s.keys(&"x".repeat(600));
            s.keys(keys);
            assert_eq!(s.text.to_string(), orig, "{keys} (native {native})");
            s.keys("<Esc>");
            assert_eq!(s.failed_collapses, 0, "{keys} (native {native})");
            s.keys("u");
            assert_eq!(s.text.to_string(), orig, "{keys} then u (native {native})");
        }
    }
    // The edit is the stack's, so the cases of ADR 1321 still hold: one Backspace's worth at
    // a time, the line break typed and an accent joined to a character from before `R`.
    let cases: &[PartsCase] = &[
        ("C-w", "xx ¦abcd ef", &["RXY<C-w>"], "xx ¦abcd ef <REPLACE>"),
        (
            "C-w takes the last word typed",
            "xx ¦abcd ef",
            &["RX Y<C-w>"],
            "xx X ¦cd ef <REPLACE>",
        ),
        (
            "C-w after an accent joined the e before R",
            "e¦abc",
            &["R", "=\u{301}", "XY<C-w>"],
            "¦eabc <REPLACE>",
        ),
        (
            "C-w over a line break typed",
            "¦ab cd",
            &["RX<CR>Y<C-w><C-w>"],
            "X¦b cd <REPLACE>",
        ),
        // `u` does not bring back what was typed and taken back. Vim's `u` takes back the
        // empty change there and puts the caret on `b`; here the change left no undo step,
        // and `u` would take back the change before it (ADR 1356).
        (
            "C-u then u",
            "xx a¦bcd ef",
            &["RXY<C-u><Esc>u"],
            "xx ¦abcd ef",
        ),
        (
            "typed and taken back, then u",
            "¦ab",
            &["iz<Esc>", "iqq<BS><BS><Esc>", "u"],
            "¦ab",
        ),
        (
            "R typed and taken back, then u",
            "¦ab",
            &["iz<Esc>", "RX<BS><Esc>", "u"],
            "¦ab",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Found while fixing finding 4: `CTRL-O` then `.` or a macro -----

/// `:help i_CTRL-O`: one command, then back to Insert mode; `.` and `@a` are one command, and
/// the keys they run are commands. On main the engine went back to insert mode as soon as
/// `.` or `@a` had queued their keys, so those keys were typed into the file as text:
/// `qaxqia<C-o>@ab<Esc>` put in `x`, and `xi<C-o>.` typed `x`. When the keys start an insert
/// of their own (`.` of `cwq`), it ends with their Esc, as in Vim (hardening AH, ADR 1357).
#[test]
fn ctrl_o_then_dot_or_a_macro_runs_their_keys_as_commands() {
    let cases: &[PartsCase] = &[
        ("@a", "¦abcd", &["qaxqia<C-o>@ab<Esc>"], "a¦bcd"),
        ("2@a", "¦abcd", &["qalqi<C-o>2@aX<Esc>"], "abc¦Xd"),
        (".", "¦abcd", &["xi<C-o>.b<Esc>"], "¦bcd"),
        (
            ". of an insert",
            "¦abcd wxyz",
            &["cwq<Esc>wi<C-o>.r<Esc>"],
            "q ¦q",
        ),
        ("@a, mode", "¦abcd", &["qalqi<C-o>@a"], "ab¦cd <INSERT>"),
    ];
    assert_none(parts_failures(cases));
}

// ----- An oracle: Vim 9.1's results for `CTRL-O` commands -----

/// Vim 9.1's text and cursor (as a program, under tmux: `vim -u NONE -N`) for
/// `yiww{start}q<C-o>{command}X<Esc>` on `¦abc def\nxyzw`: each way into insert or Replace
/// mode, something typed, one command after `<C-o>` (the line-end cases of finding 1, `:`
/// and `/` of finding 2, an undo), then more typed (hardening AH); and puts of text with a
/// line break, yanked with `vjy` (hardening AL).
const VIM_CTRL_O: &[(&str, &str)] = &[
    ("yiwwiq<C-o>DX<Esc>", "abc q¦X\nxyzw"),
    ("yiwwiq<C-o>dwX<Esc>", "abc q¦X\nxyzw"),
    ("yiwwiq<C-o>xX<Esc>", "abc q¦Xef\nxyzw"),
    ("yiwwiq<C-o>XX<Esc>", "abc ¦Xdef\nxyzw"),
    ("yiwwiq<C-o>$X<Esc>", "abc qdef¦X\nxyzw"),
    ("yiwwiq<C-o>0X<Esc>", "¦Xabc qdef\nxyzw"),
    ("yiwwiq<C-o>lX<Esc>", "abc qd¦Xef\nxyzw"),
    ("yiwwiq<C-o>hX<Esc>", "abc ¦Xqdef\nxyzw"),
    ("yiwwiq<C-o>jX<Esc>", "abc qdef\nxyzw¦X"),
    ("yiwwiq<C-o>kX<Esc>", "abc q¦Xdef\nxyzw"),
    ("yiwwiq<C-o>pX<Esc>", "abc qdabc¦Xef\nxyzw"),
    ("yiwwiq<C-o>PX<Esc>", "abc qabc¦Xdef\nxyzw"),
    ("yiwwiq<C-o>gpX<Esc>", "abc qdabc¦Xef\nxyzw"),
    ("yiwwiq<C-o>~X<Esc>", "abc qD¦Xef\nxyzw"),
    ("yiwwiq<C-o>r-X<Esc>", "abc q¦X-ef\nxyzw"),
    ("yiwwiq<C-o>eX<Esc>", "abc qde¦Xf\nxyzw"),
    ("yiwwiq<C-o>bX<Esc>", "abc ¦Xqdef\nxyzw"),
    ("yiwwiq<C-o>:<CR>X<Esc>", "abc q¦Xdef\nxyzw"),
    ("yiwwiq<C-o>:s/e/Q/<CR>X<Esc>", "¦Xabc qdQf\nxyzw"),
    ("yiwwiq<C-o>/x<CR>X<Esc>", "abc qdef\n¦Xxyzw"),
    ("yiwwiq<C-o>uX<Esc>", "abc ¦Xdef\nxyzw"),
    ("yiwwiq<C-o><Esc>X<Esc>", "abc q¦Xdef\nxyzw"),
    ("yiwwaq<C-o>DX<Esc>", "abc dq¦X\nxyzw"),
    ("yiwwaq<C-o>dwX<Esc>", "abc dq¦X\nxyzw"),
    ("yiwwaq<C-o>xX<Esc>", "abc dq¦Xf\nxyzw"),
    ("yiwwaq<C-o>XX<Esc>", "abc d¦Xef\nxyzw"),
    ("yiwwaq<C-o>$X<Esc>", "abc dqef¦X\nxyzw"),
    ("yiwwaq<C-o>0X<Esc>", "¦Xabc dqef\nxyzw"),
    ("yiwwaq<C-o>lX<Esc>", "abc dqe¦Xf\nxyzw"),
    ("yiwwaq<C-o>hX<Esc>", "abc d¦Xqef\nxyzw"),
    ("yiwwaq<C-o>jX<Esc>", "abc dqef\nxyzw¦X"),
    ("yiwwaq<C-o>kX<Esc>", "abc dq¦Xef\nxyzw"),
    ("yiwwaq<C-o>pX<Esc>", "abc dqeabc¦Xf\nxyzw"),
    ("yiwwaq<C-o>PX<Esc>", "abc dqabc¦Xef\nxyzw"),
    ("yiwwaq<C-o>gpX<Esc>", "abc dqeabc¦Xf\nxyzw"),
    ("yiwwaq<C-o>~X<Esc>", "abc dqE¦Xf\nxyzw"),
    ("yiwwaq<C-o>r-X<Esc>", "abc dq¦X-f\nxyzw"),
    ("yiwwaq<C-o>eX<Esc>", "abc dqe¦Xf\nxyzw"),
    ("yiwwaq<C-o>bX<Esc>", "abc ¦Xdqef\nxyzw"),
    ("yiwwaq<C-o>:<CR>X<Esc>", "abc dq¦Xef\nxyzw"),
    ("yiwwaq<C-o>:s/e/Q/<CR>X<Esc>", "¦Xabc dqQf\nxyzw"),
    ("yiwwaq<C-o>/x<CR>X<Esc>", "abc dqef\n¦Xxyzw"),
    ("yiwwaq<C-o>uX<Esc>", "abc d¦Xef\nxyzw"),
    ("yiwwaq<C-o><Esc>X<Esc>", "abc dq¦Xef\nxyzw"),
    ("yiwwAq<C-o>DX<Esc>", "abc def¦X\nxyzw"),
    ("yiwwAq<C-o>dwX<Esc>", "abc def¦X\nxyzw"),
    ("yiwwAq<C-o>xX<Esc>", "abc def¦X\nxyzw"),
    ("yiwwAq<C-o>XX<Esc>", "abc deq¦X\nxyzw"),
    ("yiwwAq<C-o>$X<Esc>", "abc defq¦X\nxyzw"),
    ("yiwwAq<C-o>0X<Esc>", "¦Xabc defq\nxyzw"),
    ("yiwwAq<C-o>lX<Esc>", "abc defq¦X\nxyzw"),
    ("yiwwAq<C-o>hX<Esc>", "abc de¦Xfq\nxyzw"),
    ("yiwwAq<C-o>jX<Esc>", "abc defq\nxyzw¦X"),
    ("yiwwAq<C-o>kX<Esc>", "abc defq¦X\nxyzw"),
    ("yiwwAq<C-o>pX<Esc>", "abc defqabc¦X\nxyzw"),
    ("yiwwAq<C-o>PX<Esc>", "abc defabcq¦X\nxyzw"),
    ("yiwwAq<C-o>gpX<Esc>", "abc defqabc¦X\nxyzw"),
    ("yiwwAq<C-o>~X<Esc>", "abc defQ¦X\nxyzw"),
    ("yiwwAq<C-o>r-X<Esc>", "abc def-¦X\nxyzw"),
    ("yiwwAq<C-o>eX<Esc>", "abc defq\nxyz¦Xw"),
    ("yiwwAq<C-o>bX<Esc>", "abc ¦Xdefq\nxyzw"),
    ("yiwwAq<C-o>:<CR>X<Esc>", "abc defq¦X\nxyzw"),
    ("yiwwAq<C-o>:s/e/Q/<CR>X<Esc>", "¦Xabc dQfq\nxyzw"),
    ("yiwwAq<C-o>/x<CR>X<Esc>", "abc defq\n¦Xxyzw"),
    ("yiwwAq<C-o>uX<Esc>", "abc def¦X\nxyzw"),
    ("yiwwAq<C-o><Esc>X<Esc>", "abc defq¦X\nxyzw"),
    ("yiwwIq<C-o>DX<Esc>", "q¦X\nxyzw"),
    ("yiwwIq<C-o>dwX<Esc>", "q¦Xdef\nxyzw"),
    ("yiwwIq<C-o>xX<Esc>", "q¦Xbc def\nxyzw"),
    ("yiwwIq<C-o>XX<Esc>", "¦Xabc def\nxyzw"),
    ("yiwwIq<C-o>$X<Esc>", "qabc def¦X\nxyzw"),
    ("yiwwIq<C-o>0X<Esc>", "¦Xqabc def\nxyzw"),
    ("yiwwIq<C-o>lX<Esc>", "qa¦Xbc def\nxyzw"),
    ("yiwwIq<C-o>hX<Esc>", "¦Xqabc def\nxyzw"),
    ("yiwwIq<C-o>jX<Esc>", "qabc def\nx¦Xyzw"),
    ("yiwwIq<C-o>kX<Esc>", "q¦Xabc def\nxyzw"),
    ("yiwwIq<C-o>pX<Esc>", "qaabc¦Xbc def\nxyzw"),
    ("yiwwIq<C-o>PX<Esc>", "qabc¦Xabc def\nxyzw"),
    ("yiwwIq<C-o>gpX<Esc>", "qaabc¦Xbc def\nxyzw"),
    ("yiwwIq<C-o>~X<Esc>", "qA¦Xbc def\nxyzw"),
    ("yiwwIq<C-o>r-X<Esc>", "q¦X-bc def\nxyzw"),
    ("yiwwIq<C-o>eX<Esc>", "qab¦Xc def\nxyzw"),
    ("yiwwIq<C-o>bX<Esc>", "¦Xqabc def\nxyzw"),
    ("yiwwIq<C-o>:<CR>X<Esc>", "q¦Xabc def\nxyzw"),
    ("yiwwIq<C-o>:s/e/Q/<CR>X<Esc>", "¦Xqabc dQf\nxyzw"),
    ("yiwwIq<C-o>/x<CR>X<Esc>", "qabc def\n¦Xxyzw"),
    ("yiwwIq<C-o>uX<Esc>", "¦Xabc def\nxyzw"),
    ("yiwwIq<C-o><Esc>X<Esc>", "q¦Xabc def\nxyzw"),
    ("yiwwRq<C-o>DX<Esc>", "abc q¦X\nxyzw"),
    ("yiwwRq<C-o>dwX<Esc>", "abc q¦X\nxyzw"),
    ("yiwwRq<C-o>xX<Esc>", "abc q¦X\nxyzw"),
    ("yiwwRq<C-o>XX<Esc>", "abc ¦Xf\nxyzw"),
    ("yiwwRq<C-o>$X<Esc>", "abc qef¦X\nxyzw"),
    ("yiwwRq<C-o>0X<Esc>", "¦Xbc qef\nxyzw"),
    ("yiwwRq<C-o>lX<Esc>", "abc qe¦X\nxyzw"),
    ("yiwwRq<C-o>hX<Esc>", "abc ¦Xef\nxyzw"),
    ("yiwwRq<C-o>jX<Esc>", "abc qef\nxyzw¦X"),
    ("yiwwRq<C-o>kX<Esc>", "abc q¦Xf\nxyzw"),
    ("yiwwRq<C-o>pX<Esc>", "abc qeabc¦X\nxyzw"),
    ("yiwwRq<C-o>PX<Esc>", "abc qabc¦Xf\nxyzw"),
    ("yiwwRq<C-o>gpX<Esc>", "abc qeabc¦X\nxyzw"),
    ("yiwwRq<C-o>~X<Esc>", "abc qE¦X\nxyzw"),
    ("yiwwRq<C-o>r-X<Esc>", "abc q¦Xf\nxyzw"),
    ("yiwwRq<C-o>eX<Esc>", "abc qe¦X\nxyzw"),
    ("yiwwRq<C-o>bX<Esc>", "abc ¦Xef\nxyzw"),
    ("yiwwRq<C-o>:<CR>X<Esc>", "abc q¦Xf\nxyzw"),
    ("yiwwRq<C-o>:s/e/Q/<CR>X<Esc>", "¦Xbc qQf\nxyzw"),
    ("yiwwRq<C-o>/x<CR>X<Esc>", "abc qef\n¦Xyzw"),
    ("yiwwRq<C-o>uX<Esc>", "abc ¦Xef\nxyzw"),
    ("yiwwRq<C-o><Esc>X<Esc>", "abc q¦Xf\nxyzw"),
    // Puts of charwise text with a line break, `vjy` for `yiw` (hardening AL, ADR 1392).
    ("vjywiq<C-o>pX<Esc>", "abc qd¦Xabc def\nxef\nxyzw"),
    ("vjywiq<C-o>PX<Esc>", "abc q¦Xabc def\nxdef\nxyzw"),
    ("vjywiq<C-o>gpX<Esc>", "abc qdabc def\nx¦Xef\nxyzw"),
    ("vjywiq<C-o>gPX<Esc>", "abc qabc def\nx¦Xdef\nxyzw"),
    (
        "vjywiq<C-o>2pX<Esc>",
        "abc qd¦Xabc def\nxabc def\nxef\nxyzw",
    ),
    (
        "vjywiq<C-o>2PX<Esc>",
        "abc q¦Xabc def\nxabc def\nxdef\nxyzw",
    ),
    ("vjywaq<C-o>pX<Esc>", "abc dqe¦Xabc def\nxf\nxyzw"),
    ("vjywaq<C-o>PX<Esc>", "abc dq¦Xabc def\nxef\nxyzw"),
    ("vjywaq<C-o>gpX<Esc>", "abc dqeabc def\nx¦Xf\nxyzw"),
    ("vjywaq<C-o>gPX<Esc>", "abc dqabc def\nx¦Xef\nxyzw"),
    (
        "vjywaq<C-o>2pX<Esc>",
        "abc dqe¦Xabc def\nxabc def\nxf\nxyzw",
    ),
    (
        "vjywaq<C-o>2PX<Esc>",
        "abc dq¦Xabc def\nxabc def\nxef\nxyzw",
    ),
    ("vjywAq<C-o>pX<Esc>", "abc defq¦Xabc def\nx\nxyzw"),
    ("vjywAq<C-o>PX<Esc>", "abc def¦Xabc def\nxq\nxyzw"),
    ("vjywAq<C-o>gpX<Esc>", "abc defqabc def\nx¦X\nxyzw"),
    ("vjywAq<C-o>gPX<Esc>", "abc defabc def\nx¦Xq\nxyzw"),
    (
        "vjywAq<C-o>2pX<Esc>",
        "abc defq¦Xabc def\nxabc def\nx\nxyzw",
    ),
    (
        "vjywAq<C-o>2PX<Esc>",
        "abc def¦Xabc def\nxabc def\nxq\nxyzw",
    ),
    ("vjywIq<C-o>pX<Esc>", "qa¦Xabc def\nxbc def\nxyzw"),
    ("vjywIq<C-o>PX<Esc>", "q¦Xabc def\nxabc def\nxyzw"),
    ("vjywIq<C-o>gpX<Esc>", "qaabc def\nx¦Xbc def\nxyzw"),
    ("vjywIq<C-o>gPX<Esc>", "qabc def\nx¦Xabc def\nxyzw"),
    (
        "vjywIq<C-o>2pX<Esc>",
        "qa¦Xabc def\nxabc def\nxbc def\nxyzw",
    ),
    (
        "vjywIq<C-o>2PX<Esc>",
        "q¦Xabc def\nxabc def\nxabc def\nxyzw",
    ),
    ("vjywRq<C-o>pX<Esc>", "abc qe¦Xbc def\nxf\nxyzw"),
    ("vjywRq<C-o>PX<Esc>", "abc q¦Xbc def\nxef\nxyzw"),
    ("vjywRq<C-o>gpX<Esc>", "abc qeabc def\nx¦X\nxyzw"),
    ("vjywRq<C-o>gPX<Esc>", "abc qabc def\nx¦Xf\nxyzw"),
    ("vjywRq<C-o>2pX<Esc>", "abc qe¦Xbc def\nxabc def\nxf\nxyzw"),
    ("vjywRq<C-o>2PX<Esc>", "abc q¦Xbc def\nxabc def\nxef\nxyzw"),
];

/// Known differences from [`VIM_CTRL_O`], with the reason; every other case matches Vim.
const VIM_CTRL_O_DIFFERENT: &[(&str, &str)] = &[];

#[test]
fn ctrl_o_commands_match_vim() {
    let mut cases: Vec<PartsCase> = Vec::new();
    for (keys, after) in VIM_CTRL_O {
        if VIM_CTRL_O_DIFFERENT.iter().any(|(k, _)| k == keys) {
            continue;
        }
        cases.push(("vim", "¦abc def\nxyzw", std::slice::from_ref(keys), after));
    }
    assert_none(parts_failures(&cases));
}

// ----- Found by the random keys: a jump inside text an edit replaced -----

/// `:help CTRL-O` (normal mode): back to an older place in the jump list. Marks move to the
/// start of an edit that covered them; jumps did not, so after an edit over a jump's place
/// put in wider characters, `<C-o>` put the caret inside one (byte 3, in the middle of 👍):
/// the editor was handed a caret that is not on a character. On main the first case below
/// did that (hardening AH, ADR 1358).
#[test]
fn a_jump_back_never_lands_inside_a_character() {
    for native in [false, true] {
        // An IDE edit (a format, a code action) over the jump's place.
        let mut s = Sim::new("abc¦defgh\nxyz");
        if native {
            s = s.native();
        }
        s.keys("G");
        s.outside_edit(0..8, "a👍🏽x👍🏽");
        s.keys("<C-o>");
        assert!(s.bad_cursors.is_empty(), "{:?}", s.bad_cursors);
        assert_eq!(s.state(), "¦a👍🏽x👍🏽\nxyz", "native {native}");
        let mut s = Sim::new("a¦bc\nxyz");
        if native {
            s = s.native();
        }
        s.keys("G");
        s.outside_edit(0..3, "👍");
        s.keys("<C-o>");
        assert!(s.bad_cursors.is_empty(), "{:?}", s.bad_cursors);
        assert_eq!(s.state(), "¦👍\nxyz", "native {native}");
        // The engine's own change over it.
        let mut s = Sim::new("a¦bc\nxyz");
        if native {
            s = s.native();
        }
        s.keys("Ggg0cw👍🏽<Esc>G<C-o>");
        assert!(s.bad_cursors.is_empty(), "{:?}", s.bad_cursors);
        assert_eq!(s.state(), "¦👍🏽\nxyz", "native {native}");
    }
}
