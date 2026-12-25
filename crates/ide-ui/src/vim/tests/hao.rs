//! Hardening batch AO (ADRs 1420-1429): the findings of an independent review of batch AL
//! (the undo collapse, marks after the engine's own edits, `CTRL-O` across tabs). Each test
//! states the behaviour as Vim documents it, with the `:help` tag; the expected texts are Vim
//! 9.1's for the same keys, run as a program under tmux (`vim -u NONE -N`,
//! `backspace=indent,eol,start`, one key at a time), and the cases are written for Iridis,
//! not taken from any other project's tests.

use super::hae::{PartsCase, assert_none, parts_failures, run_parts};
use super::*;

fn nl(crlf: bool, t: &str) -> String {
    if crlf {
        t.replace('\n', "\r\n")
    } else {
        t.to_owned()
    }
}

fn sim(before: &str, native: bool, crlf: bool) -> Sim {
    let mut s = Sim::new(&nl(crlf, before));
    if native {
        s = s.native();
    }
    if crlf {
        s = s.crlf();
    }
    s
}

// ----- Finding 1: marks on a read-only tab -----

/// `:help 'modifiable'`, `:help E21`: a buffer that cannot be changed refuses the change, and
/// nothing moves: Vim 9.1 with `nomodifiable` gives `E21: Cannot make changes, 'modifiable'
/// is off` for `dd`, `O`, `P` and `:d`, and `'a`, `''` and `gv` are where they were. The
/// engine moved marks, jumps and `gv` when it made an edit (ADR 1394), and the adapter then
/// refused it on a read-only tab: nothing undid the move. On main `jjma`, then `ggdd` on a
/// read-only tab put `'a` on line 2.
#[test]
fn marks_jumps_and_gv_stay_when_a_read_only_tab_refuses_the_edit() {
    // (name, keys before the tab is read-only, keys after, the state Vim gives)
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        // The reviewer's cases.
        (
            "dd above 'a",
            "¦a\nb\nc\nd",
            "jjma",
            "ggdd'a",
            "a\nb\n¦c\nd",
        ),
        (
            "O above 'a",
            "¦a\nb\nc\nd",
            "jjma",
            "ggOxx<Esc>'a",
            "a\nb\n¦c\nd",
        ),
        // More of Vim's.
        (
            "P above 'a",
            "¦a\nb\nc\nd",
            "jjmayy",
            "ggP'a",
            "a\nb\n¦c\nd",
        ),
        (
            "p above 'a",
            "¦a\nb\nc\nd",
            "jjmayy",
            "ggp'a",
            "a\nb\n¦c\nd",
        ),
        (
            ":d above 'a",
            "¦a\nb\nc\nd",
            "jjma",
            ":1d<CR>'a",
            "a\nb\n¦c\nd",
        ),
        ("J above 'a", "¦a\nb\nc\nd", "jjma", "ggJ'a", "a\nb\n¦c\nd"),
        (
            "`a in its line",
            "¦ab\ncd\nef",
            "jjlmagg",
            "ddx`a",
            "ab\ncd\ne¦f",
        ),
        (
            "the jump back",
            "¦a\nb\nc\nd",
            "jjgg",
            "dd''",
            "a\nb\n¦c\nd",
        ),
        (
            "gv",
            "¦ab\ncd\nef\ngh",
            "jjvl<Esc>gg",
            "ddgv<Esc>",
            "ab\ncd\ne¦f\ngh",
        ),
        // Nor does the caret, nor the mode: `i` and `R` stay in normal mode, a visual
        // operator leaves the caret at the selection's start.
        ("i", "¦ab\ncd", "l", "i", "a¦b\ncd"),
        ("R", "¦ab\ncd", "l", "Rx", "a¦b\ncd"),
        ("cw", "¦ab cd\nef", "w", "cwx", "ab ¦cd\nef"),
        ("p of a line", "¦ab\ncd", "yyl", "p", "a¦b\ncd"),
        ("visual d", "¦ab\ncd\nef", "l", "vjd", "a¦b\ncd\nef"),
        (
            "visual d upwards",
            "¦ab\ncd\nef",
            "jl",
            "vkd",
            "a¦b\ncd\nef",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (name, before, set, keys, want) in cases {
                let mut s = sim(before, native, crlf);
                s.keys(set);
                s.read_only = true;
                s.keys(keys);
                let want = nl(crlf, want);
                let got = s.state();
                // The refusal says so, as Vim's E21 does.
                let said = s.errors.iter().any(|e| e.starts_with("E21"));
                if got != want || !said {
                    failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {set} then {keys}\n    want {want:?}\n    got  {got:?}, errors {:?}, messages {:?}",
                        s.errors, s.messages
                    ));
                }
            }
        }
    }
    assert_none(failures);
}

// ----- Finding 2: a tab switch after `<C-o>`'s command that stayed in the tab -----

/// `:help i_CTRL-O`: one command, then back to insert mode in this buffer. A command that
/// opens another buffer (`:e`, Go to Definition into another file) goes on inserting there
/// (ADR 1395); one that does not (`:w`, `:s`, a definition in the same file) is over once
/// it has run, and a tab the user switches to later starts in normal mode, as any switch
/// does. On main the flag that keeps the insert across a switch lasted until the next typed
/// key: after `ia<C-o>:w<CR>`, a click on another tab, then `x`, the `x` was typed there.
#[test]
fn a_later_tab_switch_after_a_ctrl_o_command_that_stayed_is_normal_mode() {
    for native in [false, true] {
        let s0 = |before: &str| sim(before, native, false);
        // `:w`, then a click on another tab without typing.
        let mut s = s0("¦abc");
        s.keys("ia<C-o>:w<CR>");
        assert_eq!(s.vim.status().mode, "INSERT", "native {native}");
        s.click_tab("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", ":w, native {native}");
        // Or a tab switch the IDE makes (a keyboard shortcut, a panel's jump).
        let mut s = s0("¦abc");
        s.keys("ia<C-o>:w<CR>");
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", ":w then a switch, native {native}");
        // From Replace mode.
        let mut s = s0("¦abc");
        s.keys("Ra<C-o>:w<CR>");
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", "R then :w, native {native}");
        // A mapped IDE action that is over when it has run.
        let mut s = s0("¦abc");
        s.keys("ia<C-o>:s/b/Q/<CR>");
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", ":s, native {native}");
        // Go to Definition into the same file: its answer moves the caret here, and the
        // command is over then.
        let mut s = s0("¦abc def");
        s.keys("ia<C-o>gd");
        assert_eq!(s.actions, ["GoToDefinition"]);
        s.definition_lands(5);
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", "gd in the file, native {native}");
        // Go to Definition with no answer yet, and a click on another tab: the editor that
        // asked lost focus, so the answer never lands (gpui-base drops it).
        let mut s = s0("¦abc");
        s.keys("ia<C-o>gd");
        s.click_tab("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", "gd then a click, native {native}");
        // Still as ADR 1395: `:e` and a definition in another file go on inserting there.
        let mut s = s0("¦abc");
        s.keys("ia<C-o>:e other<CR>");
        s.switch_to("¦xyz", 2);
        s.keys("Z<Esc>");
        assert_eq!(s.state(), "¦Zxyz", ":e, native {native}");
        let mut s = s0("¦abc");
        s.keys("ia<C-o>gd");
        s.switch_to("¦xyz", 2);
        s.keys("Z<Esc>");
        assert_eq!(s.state(), "¦Zxyz", "gd, native {native}");
    }
}

// ----- Finding 3: Backspaces the editor joins into one undo step -----

/// `:help undo-blocks`: one change is one undo step, and `u` takes back that change and no
/// more. The editor joins a run of Backspaces into one undo step (gpui-base's
/// `EditIntent::Backspace`); the engine counted every time the text came back to where the
/// change began, so a run of Backspaces that passed that text counted a return the editor's
/// history never has, and the collapse at Esc undid past the change's start into the
/// changes before it. On main, on `x`, `AQ<Esc>x` then `Aa<BS><BS>y<Esc>` then `uuu` gave
/// `x`, `x`, `x` (Vim: `x`, `xQ`, `x`): the `AQ` and `x` steps were gone.
#[test]
fn u_after_a_change_with_joined_backspaces_keeps_the_changes_before_it() {
    let cases: &[PartsCase] = &[
        // The reviewer's cases.
        (
            "joined Backspaces, then u",
            "¦x\nw",
            &["AQ<Esc>x", "Aa<BS><BS>y<Esc>", "u"],
            "¦x\nw",
        ),
        (
            "joined Backspaces, then uu",
            "¦x\nw",
            &["AQ<Esc>x", "Aa<BS><BS>y<Esc>", "uu"],
            "x¦Q\nw",
        ),
        (
            "joined Backspaces, then uuu",
            "¦x\nw",
            &["AQ<Esc>x", "Aa<BS><BS>y<Esc>", "uuu"],
            "¦x\nw",
        ),
        // A change that ends where it began: `u` takes back the change before it (ADR 1356's
        // known difference), and `<C-r>` brings back only that.
        (
            "joined Backspaces back to the start, then u Ctrl-r",
            "¦x\nw",
            &["AQ<Esc>x", "Aa<BS><BS>x<Esc>", "u<C-r>"],
            "¦x\nw",
        ),
        // More of Vim's: four Backspaces, past the start twice over.
        (
            "four Backspaces, then u",
            "¦xy\nw",
            &["AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", "u"],
            "x¦y\nw",
        ),
        (
            "four Backspaces, then uu",
            "¦xy\nw",
            &["AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", "uu"],
            "xy¦Q\nw",
        ),
        (
            "four Backspaces, then uuu",
            "¦xy\nw",
            &["AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", "uuu"],
            "x¦y\nw",
        ),
        // On a later line, so a CRLF file has line breaks before the change.
        (
            "on the second line, then uu",
            "w\n¦x",
            &["jAQ<Esc>x", "Aa<BS><BS>y<Esc>", "uu"],
            "w\nx¦Q",
        ),
    ];
    assert_none(parts_failures(cases));
    // The collapse undoes the change's own steps and no more: the editor's three (typing,
    // the joined Backspaces, typing) with native typing, four with the engine's.
    for native in [false, true] {
        for crlf in [false, true] {
            let mut s = sim("¦x\nw", native, crlf);
            run_parts(&mut s, &["AQ<Esc>x"]);
            s.collapse_undos.clear();
            run_parts(&mut s, &["Aa<BS><BS>y<Esc>"]);
            assert_eq!(s.failed_collapses, 0, "native {native}, crlf {crlf}");
            assert_eq!(
                s.collapse_undos,
                vec![if native { 3 } else { 4 }],
                "native {native}, crlf {crlf}"
            );
        }
    }
}

// ----- Finding 4: a macro run that comes back to its starting text -----

/// `:help undo-blocks`, `:help @`: a register run is one command, so one `u` takes back all
/// of it (ADR 1130), also when its changes pass through the text it began with on the way
/// (`xPx`: `x` and `P` bring the text back). On main the run's collapse stopped at the first
/// time it met that text: on `abcz`, `$x0@a` with `@a` = `xPx`, then `uuu` gave `abc`, `bc`,
/// `abc` (Vim: `abc`, `abcz`, then the change before).
#[test]
fn a_macro_run_that_comes_back_to_its_start_is_one_undo_step() {
    let cases: &[PartsCase] = &[
        // The reviewer's case, with `@a` recorded on the line above.
        (
            "xPx, then u",
            "¦abcz\nabcz",
            &["qaxPxq", "j$x0@a", "u"],
            "bcz\n¦abc",
        ),
        (
            "xPx, then uu",
            "¦abcz\nabcz",
            &["qaxPxq", "j$x0@a", "uu"],
            "bcz\nabc¦z",
        ),
        (
            "xPx, then uuu",
            "¦abcz\nabcz",
            &["qaxPxq", "j$x0@a", "uuu"],
            "¦abcz\nabcz",
        ),
        // More of Vim's.
        (
            "a longer line, then uu",
            "¦abcz\nabcdz",
            &["qaxPxq", "j$x0@a", "uu"],
            "bcz\nabcd¦z",
        ),
        (
            "a counted run, then u",
            "¦abcz\nabcdz",
            &["qaxPxq", "j$x02@a", "u"],
            "bcz\n¦abcd",
        ),
        (
            "a counted run, then uu",
            "¦abcz\nabcdz",
            &["qaxPxq", "j$x02@a", "uu"],
            "bcz\nabcd¦z",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Also seen: `@:` inside a macro -----

/// `:help @:`: repeat the last command line, as one command, where it stands in the macro.
/// `@:` queued its keys behind the rest of the queue, so in a macro the `:` command ran
/// after the keys that follow it. Vim 9.1: on `1a…6f`, `:d<CR>`, `qa@:xq`, then `j@a` gives
/// `c`, `e`, `6f`; from `<C-o>` (`jiQ<C-o>@aZ<Esc>`) `c`, `Ze`, `6f`.
#[test]
fn at_colon_in_a_macro_runs_where_it_stands() {
    let cases: &[PartsCase] = &[
        (
            "@: then x",
            "¦1a\n2b\n3c\n4d\n5e\n6f",
            &[":d<CR>", "qa@:xq", "j@a"],
            "c\n¦e\n6f",
        ),
        (
            "from CTRL-O",
            "¦1a\n2b\n3c\n4d\n5e\n6f",
            &[":d<CR>", "qa@:xq", "jiQ<C-o>@aZ<Esc>"],
            "c\n¦Ze\n6f",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Found while fixing finding 3: the caret after `u` at a line's end -----

/// `:help u`, `:help 'virtualedit'`: in normal mode the cursor is on a character, never past
/// a line's last one; after an undo that takes back text at a line's end Vim's cursor is on
/// the last character left. The engine took the caret the editor's undo left for its own when
/// it had the same offset as the engine's caret before the undo (the end of the typed text),
/// so it did not clamp it: on main `Az<Esc>u` on `ab` left the caret on the line break.
#[test]
fn u_that_takes_back_text_at_a_line_end_leaves_the_caret_on_a_character() {
    let cases: &[PartsCase] = &[
        ("A then u", "¦ab\nw", &["Az<Esc>", "u"], "a¦b\nw"),
        ("A two, 0, then u", "¦ab\nw", &["Azz<Esc>0", "u"], "a¦b\nw"),
        (
            "x, A, then uu",
            "¦abc\nw",
            &["$x", "Az<Esc>", "uu"],
            "ab¦c\nw",
        ),
        ("u, Ctrl-r, u", "¦ab\nw", &["Az<Esc>", "u<C-r>u"], "a¦b\nw"),
        ("the last line", "w\n¦ab", &["Az<Esc>", "u"], "w\na¦b"),
    ];
    assert_none(parts_failures(cases));
}

// ----- An oracle: Vim 9.1's undo after changes that pass their start -----

/// Vim 9.1's text and cursor (as a program, under tmux: `vim -u NONE -N`,
/// `backspace=indent,eol,start`, one key at a time) on `¦abc\nxyz`: a change that ends where
/// it began (`AQ<Esc>x`), then a change whose Backspaces pass its start (joined by the editor
/// when typed natively), then `u` once, twice and three times (hardening AO). Each runs
/// with native and engine typing, on LF and CRLF text.
const VIM_UNDO: &[(&str, &str, usize, &str)] = &[
    ("AQ<Esc>x", "Aa<BS><BS>y<Esc>", 1, "ab¦c\nxyz"),
    ("AQ<Esc>x", "Aa<BS><BS>y<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "Aa<BS><BS>y<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", 1, "ab¦c\nxyz"),
    ("AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "Aab<BS><BS><BS><BS>xyz<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "Aa<BS>bc<Esc>", 1, "ab¦c\nxyz"),
    ("AQ<Esc>x", "Aa<BS>bc<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "Aa<BS>bc<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "I1<BS>2<BS>3<Esc>", 1, "¦abc\nxyz"),
    ("AQ<Esc>x", "I1<BS>2<BS>3<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "I1<BS>2<BS>3<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "A1<BS><BS>2<BS><BS>3<Esc>", 1, "ab¦c\nxyz"),
    ("AQ<Esc>x", "A1<BS><BS>2<BS><BS>3<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "A1<BS><BS>2<BS><BS>3<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "RXY<BS><BS>Z<Esc>", 1, "ab¦c\nxyz"),
    ("AQ<Esc>x", "RXY<BS><BS>Z<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "RXY<BS><BS>Z<Esc>", 3, "ab¦c\nxyz"),
    ("AQ<Esc>x", "ja<BS><BS>q<Esc>", 1, "abc\nxy¦z"),
    ("AQ<Esc>x", "ja<BS><BS>q<Esc>", 2, "abc¦Q\nxyz"),
    ("AQ<Esc>x", "ja<BS><BS>q<Esc>", 3, "ab¦c\nxyz"),
];

/// Where `u` leaves the caret differs (a known difference, `docs/alpha/vim-mode.md`): it goes
/// to where the text that came back starts; Vim's goes back to where it was when the change
/// began. They differ when Backspace took the change back before where it began. The text is
/// Vim's.
const CARET_DIFFERS: &[(&str, usize)] = &[
    ("Aab<BS><BS><BS><BS>xyz<Esc>", 1),
    ("A1<BS><BS>2<BS><BS>3<Esc>", 1),
    ("ja<BS><BS>q<Esc>", 1),
];

#[test]
fn undo_after_changes_that_pass_their_start_matches_vim() {
    let bare = |t: &str| t.replace(CUR, "");
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (setup, change, us, want) in VIM_UNDO {
                let mut s = sim("¦abc\nxyz", native, crlf);
                s.keys(setup);
                s.keys(change);
                s.keys(&"u".repeat(*us));
                let want = nl(crlf, want);
                let same = if CARET_DIFFERS.contains(&(*change, *us)) {
                    bare(&s.state()) == bare(&want)
                } else {
                    s.state() == want
                };
                if !same || s.failed_collapses > 0 {
                    failures.push(format!(
                        "{setup} {change} {us}u (native {native}, crlf {crlf})\n    want {want:?}\n    got  {:?}, failed collapses {}",
                        s.state(),
                        s.failed_collapses
                    ));
                }
            }
        }
    }
    assert_none(failures);
}
