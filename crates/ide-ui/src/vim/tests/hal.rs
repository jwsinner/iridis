//! Hardening batch AL (ADRs 1390-1399): the findings of an independent review of batch AH
//! (`CTRL-O`, a counted `R`, the undo collapse). Each test states the behaviour as Vim
//! documents it, with the `:help` tag; the expected texts are Vim 9.1's for the same keys, run
//! as a program under tmux (`vim -u NONE -N`, `backspace=indent,eol,start`, one key at a
//! time), and the cases are written for Iridis, not taken from any other project's tests.

use std::time::{Duration, Instant};

use super::hae::{PartsCase, assert_none, parts_failures};
use super::hr::Rng;
use super::*;

// ----- Finding 1: `.` of an `R` on a shorter line -----

/// `:help R`: "each character you type replaces an existing character … If you type past
/// the end of the line, the characters are appended"; `:help .` repeats the change. A line
/// break is never replaced: Replace mode stops at the line's end. On main `.` stepped over
/// the line break and into the next line, deleting both: `Rabcd<Esc>j0.` on `qr` took the
/// line break and the `s` after it.
#[test]
fn dot_of_r_on_a_shorter_line_keeps_the_line_break_and_the_next_line() {
    let cases: &[PartsCase] = &[
        // The reviewer's cases.
        (
            "R",
            "¦wxyzw\nqr\nst",
            &["Rabcd<Esc>j0."],
            "abcdw\nabc¦d\nst",
        ),
        ("2R", "¦wxyz\nq\nst", &["2Rab<Esc>j0."], "abab\naba¦b\nst"),
        // More of Vim's.
        (
            "R with a line break",
            "¦wxyzwx\nq\nst",
            &["Rab<CR>cd<Esc>j0."],
            "ab\ncdwx\nab\nc¦d\nst",
        ),
        (
            "an empty line",
            "¦wxyz\n\nst",
            &["Rab<Esc>j0."],
            "abyz\na¦b\nst",
        ),
        (
            "an accented line",
            "¦wxyz\né\nst",
            &["Rabc<Esc>j0."],
            "abcz\nab¦c\nst",
        ),
        ("the last line", "¦wxyz\nq", &["Rabc<Esc>j0."], "abcz\nab¦c"),
        (
            "a count on .",
            "¦wxyz\nq\nst",
            &["Rab<Esc>j03."],
            "abyz\nababa¦b\nst",
        ),
        (
            "from the last character",
            "¦wxyz\nqr\nst",
            &["Rabc<Esc>j$."],
            "abcz\nqab¦c\nst",
        ),
    ];
    assert_none(parts_failures(cases));
}

/// A property of `.` after `R`: whatever was typed (a count, line breaks, Backspace), and on
/// whatever line, the repeat changes that line only, and every line break it does not type
/// stays. Random lines, keys and targets, with native and engine typing, LF and CRLF.
#[test]
fn dot_of_any_replace_changes_only_its_own_line() {
    let words = [
        "",
        "q",
        "qr",
        "qrs",
        "qrstuvw",
        "é",
        "e\u{301}x",
        "👍🏽y",
        "\t z",
    ];
    let typed = [
        "a",
        "ab",
        "abcd",
        "a<CR>b",
        "ab<CR>",
        "abc<BS>",
        "x<BS><BS>y",
        "é",
    ];
    let counts = ["", "2", "3"];
    let mut failures = Vec::new();
    for seed in 1..=60u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 7);
        // The last line not empty, so every line is one `G` can reach.
        let mut lines: Vec<&str> = (0..4).map(|_| rng.pick(&words)).collect();
        if lines[3].is_empty() {
            lines[3] = "z";
        }
        let keys = format!("{}R{}<Esc>", rng.pick(&counts), rng.pick(&typed));
        let target = 1 + (rng.next() % 3) as usize;
        let dot = format!("{}G0.", target + 1);
        for native in [false, true] {
            for crlf in [false, true] {
                let nl = if crlf { "\r\n" } else { "\n" };
                let before = format!("¦wxyzwxyz{nl}{}", lines[1..].join(nl));
                let mut s = Sim::new(&before);
                if native {
                    s = s.native();
                }
                if crlf {
                    s = s.crlf();
                }
                s.keys(&keys);
                // The lines as `.` found them.
                let t = s.text.to_string();
                let old: Vec<String> = t.split(nl).map(str::to_owned).collect();
                if target >= old.len() {
                    continue;
                }
                s.keys(&dot);
                let new = s.text.to_string();
                let breaks_typed =
                    keys.matches("<CR>").count() * keys[..1].parse::<usize>().unwrap_or(1);
                let head: String = old[..target].iter().map(|l| format!("{l}{nl}")).collect();
                let tail: String = old[target + 1..]
                    .iter()
                    .map(|l| format!("{nl}{l}"))
                    .collect();
                let ok = new.starts_with(&head)
                    && new.ends_with(&tail)
                    && new.len() >= head.len() + tail.len()
                    && new.matches('\n').count() == t.matches('\n').count() + breaks_typed;
                if !ok {
                    failures.push(format!(
                        "seed {seed} (native {native}, crlf {crlf}): {keys} then {dot} on {t:?}\n    got {new:?}"
                    ));
                }
            }
        }
    }
    assert_none(failures);
}

// ----- Finding 2: `u` after a change that took back what it typed -----

/// `:help undo-blocks`: one change is one undo step, and `u` takes it all back. A change can
/// pass through the text it began with (`ia<BS>b<BS>`): the collapse at Esc undid only back to
/// the first such text it met, so the steps before it (`a`, Backspace) stayed in the editor's
/// history and `u` brought back the `a` that was typed and deleted. Vim's `u` takes back a
/// change that ended where it began as a change of its own (a visible no-op); here it leaves
/// no undo step, and `u` takes back the change before it (ADR 1356's known difference).
#[test]
fn u_after_a_change_never_brings_back_text_it_typed_and_deleted() {
    let cases: &[PartsCase] = &[
        // The reviewer's cases. Vim: `¦zabc` (its `u` takes back the empty change).
        (
            "typed, deleted, typed, deleted, then u",
            "¦abc",
            &["iz<Esc>", "ia<BS>b<BS><Esc>", "u"],
            "¦abc",
        ),
        (
            "typed, deleted, typed, then uu",
            "¦abc",
            &["iz<Esc>", "ia<BS>bc<Esc>", "uu"],
            "¦abc",
        ),
        // More of Vim's.
        (
            "typed, deleted, typed, then u",
            "¦abc",
            &["iz<Esc>", "ia<BS>bc<Esc>", "u"],
            "¦zabc",
        ),
        (
            "three times back, then uu",
            "¦abc",
            &["iz<Esc>", "ia<BS>b<BS>c<Esc>", "uu"],
            "¦abc",
        ),
        (
            "R typed and put back twice, then u",
            "¦abc",
            &["iz<Esc>", "RX<BS>Y<BS><Esc>", "u"],
            "¦abc",
        ),
        (
            "R put back, typed, then uu",
            "¦abc",
            &["iz<Esc>", "RX<BS>Y<Esc>", "uu"],
            "¦abc",
        ),
        (
            "R put back, typed, then u",
            "¦abc",
            &["iz<Esc>", "RX<BS>Y<Esc>", "u"],
            "¦zabc",
        ),
        // `cw` that typed the word back, then more, then took that back. Vim: `¦bc def`.
        (
            "cw back to the word, then u",
            "¦abc def",
            &["x", "cwbcx<BS><Esc>", "u"],
            "¦abc def",
        ),
        (
            "cw back to the word, then more, then uu",
            "¦abc def",
            &["izz<Esc>0", "cwzzabcx<BS>y<Esc>", "uu"],
            "¦abc def",
        ),
    ];
    assert_none(parts_failures(cases));
    // The collapse undoes no further than it must: to the first `before` for a change that
    // never came back to it (the editor joins typing; the engine's edits are a step each),
    // and to the change's start, not into the changes before it that also ended there
    // (`xP`), for one that did.
    for native in [false, true] {
        let mut s = Sim::new("¦abc");
        if native {
            s = s.native();
        }
        s.keys("iz<Esc>");
        s.keys("ixy<Esc>");
        assert_eq!(s.failed_collapses, 0);
        assert_eq!(
            s.collapse_undos,
            vec![if native { 1 } else { 2 }],
            "native {native}"
        );
        let mut s = Sim::new("¦abc");
        if native {
            s = s.native();
        }
        s.keys("xP");
        s.keys("ia<BS>b<BS><Esc>");
        assert_eq!(s.collapse_undos, vec![4], "native {native}");
        // Vim's `u` takes back the empty change; here the `P` before it.
        s.keys("u");
        assert_eq!(s.state(), "¦bc", "native {native}");
    }
}

// ----- Finding 3: a multi-line charwise put after `CTRL-O` -----

/// `:help i_CTRL-O`, `:help p`: after a put of charwise text that holds a line break the
/// cursor is at the start of the text put in, and the insert starts again there. On main
/// `<C-o>p` of such text started the insert after it, as for a put on one line (ADR 1350).
#[test]
fn a_multi_line_put_after_ctrl_o_starts_the_insert_before_it() {
    let cases: &[PartsCase] = &[
        // The reviewer's case.
        (
            "A then p",
            "¦abc\ndef",
            &["vjy$a<C-o>pZ<Esc>"],
            "abc¦Zabc\nd\ndef",
        ),
        // More of Vim's.
        (
            "A then P",
            "¦abc\ndef",
            &["vjy$a<C-o>PZ<Esc>"],
            "ab¦Zabc\ndc\ndef",
        ),
        (
            "i then P",
            "¦abc\ndef",
            &["vjy0i<C-o>PZ<Esc>"],
            "¦Zabc\ndabc\ndef",
        ),
        (
            "i then p",
            "¦abc\ndef",
            &["vjy0i<C-o>pZ<Esc>"],
            "a¦Zabc\ndbc\ndef",
        ),
        (
            "i then 2p",
            "¦abc\ndef",
            &["vjy0i<C-o>2pZ<Esc>"],
            "a¦Zabc\ndabc\ndbc\ndef",
        ),
        (
            "a after typing, then p",
            "¦abc\ndef",
            &["vjy0aq<C-o>pZ<Esc>"],
            "aqb¦Zabc\ndc\ndef",
        ),
        (
            "A on the last line, then p",
            "¦abc\ndef",
            &["vjyGA<C-o>pZ<Esc>"],
            "abc\ndef¦Zabc\nd",
        ),
        (
            "R then p",
            "¦abc\ndef",
            &["vjy0R<C-o>pZ<Esc>"],
            "a¦Zbc\ndbc\ndef",
        ),
        // `gp` and `gP` leave the cursor after the text, there and in normal mode.
        (
            "i then gp",
            "¦abc\ndef",
            &["vjy0i<C-o>gpZ<Esc>"],
            "aabc\nd¦Zbc\ndef",
        ),
        (
            "i then gP",
            "¦abc\ndef",
            &["vjy0i<C-o>gPZ<Esc>"],
            "abc\nd¦Zabc\ndef",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 4: `CTRL-O` then a long macro -----

/// `:help i_CTRL-O` then `:help @`: the macro's keys run as commands, and the insert starts
/// again once they have. On main the engine looked through the whole queue for the marker
/// that ends them after every key (quadratic in the keys queued): in a debug build at a load
/// of about 11, `i<C-o>2000@a` of this 50-key macro took 55 s on main where `2000@a` took
/// 0.31 s.
#[test]
fn ctrl_o_then_a_long_macro_takes_as_long_as_the_macro() {
    let macro_keys = "0$".repeat(25);
    let run = |keys: &str| {
        let mut s = Sim::new("¦abc def\nxyz");
        s.vim.registers.set_named('a', macro_keys.clone());
        let t0 = Instant::now();
        s.keys(keys);
        (t0.elapsed(), s.state())
    };
    let (plain, plain_state) = run("2000@a");
    let (ctrl_o, ctrl_o_state) = run("i<C-o>2000@a");
    assert_eq!(plain_state, "abc de¦f\nxyz");
    assert_eq!(ctrl_o_state, "abc def¦\nxyz <INSERT>");
    assert!(
        ctrl_o < plain * 4 + Duration::from_secs(2),
        "i<C-o>2000@a took {ctrl_o:?}, 2000@a took {plain:?}"
    );
}

// ----- Finding 5: `'.` and `'^` after a counted insert or `R` -----

/// `:help '.`: "the position where the last change was made"; `:help '^`: "the position
/// where the cursor was the last time when Insert mode was stopped". On main both were set
/// where the count's copies ended, and then moved again by the copies' own edit when the
/// editor reported it, landing past the copies. Vim's `'.` after a counted insert is the
/// start of the last copy (the start of its last line, when it has a line break); after a
/// counted `R` it is the last character put in.
#[test]
fn marks_after_a_counted_insert_or_r_are_where_vim_puts_them() {
    let cases: &[PartsCase] = &[
        // The reviewer's cases.
        ("3R, `.", "¦wxyzwxyzwx", &["3Rab<Esc>0`."], "ababa¦byzwx"),
        (
            "3i, `.",
            "¦wxyzwxyzwx",
            &["3iab<Esc>0`."],
            "abab¦abwxyzwxyzwx",
        ),
        (
            "3i, `^",
            "¦wxyzwxyzwx",
            &["3iab<Esc>0`^"],
            "ababab¦wxyzwxyzwx",
        ),
        (
            "2R with a line break, `.",
            "¦wxyzwxyzwx",
            &["2Ra<CR>b<Esc>gg0`."],
            "a\nba\n¦bwxyzwx",
        ),
        // More of Vim's.
        ("3R, `^", "¦wxyzwxyzwx", &["3Rab<Esc>0`^"], "ababab¦yzwx"),
        (
            "2R with a line break, `^",
            "¦wxyzwxyzwx",
            &["2Ra<CR>b<Esc>gg0`^"],
            "a\nba\nb¦wxyzwx",
        ),
        (
            "3i with a line break, `.",
            "¦wxyzwxyzwx",
            &["3ia<CR>b<Esc>gg0`."],
            "a\nba\nba\n¦bwxyzwxyzwx",
        ),
        (
            "3i of three, `.",
            "¦wxyzwxyzwx",
            &["3iabc<Esc>0`."],
            "abcabc¦abcwxyzwxyzwx",
        ),
        (
            "3a, `.",
            "¦wxyzwxyzwx",
            &["3aab<Esc>0`."],
            "wabab¦abxyzwxyzwx",
        ),
        (
            "3A, `.",
            "¦wxyzwxyzwx",
            &["3Aab<Esc>0`."],
            "wxyzwxyzwxabab¦ab",
        ),
        (
            "3I, `.",
            "¦wxyzwxyzwx",
            &["3Iab<Esc>$`."],
            "abab¦abwxyzwxyzwx",
        ),
        (
            "3o, `.",
            "¦wxyzwxyzwx",
            &["3oab<Esc>gg`."],
            "wxyzwxyzwx\nab\nab\n¦ab",
        ),
        (
            "3i ending in a line break, `.",
            "¦wxyzwxyzwx",
            &["3ia<CR><Esc>gg`."],
            "a\na\n¦a\nwxyzwxyzwx",
        ),
        (
            "3i two lines, `.",
            "¦wxyzwxyzwx",
            &["3iab<CR>cd<Esc>gg`."],
            "ab\ncdab\ncdab\n¦cdwxyzwxyzwx",
        ),
        (
            "3R two lines, `.",
            "¦wxyzwxyzwx",
            &["3Rab<CR>cd<Esc>gg`."],
            "ab\ncdab\ncdab\nc¦d",
        ),
        (
            "3R of three, `.",
            "¦wxyzwxyzwx",
            &["3Rabc<Esc>0`."],
            "abcabcab¦cx",
        ),
        (
            "3i é, `.",
            "¦wxyzwxyzwx",
            &["3ié<Esc>0`."],
            "éé¦éwxyzwxyzwx",
        ),
        // `.` sets them as the insert did.
        (
            "3i then ., `.",
            "¦wxyzwxyzwx\nwxyzwxyzwx",
            &["3iab<Esc>j0.gg0`."],
            "abababwxyzwxyzwx\nabab¦abwxyzwxyzwx",
        ),
        (
            "3i then ., `^",
            "¦wxyzwxyzwx\nwxyzwxyzwx",
            &["3iab<Esc>j0.gg0`^"],
            "abababwxyzwxyzwx\nababab¦wxyzwxyzwx",
        ),
        (
            "3R then ., `.",
            "¦wxyzwxyzwx\nwxyzwxyzwx",
            &["3Rab<Esc>j0.gg0`."],
            "abababyzwx\nababa¦byzwx",
        ),
        // Without a count, as before (ADR 1355).
        ("i, `.", "ab¦cdef", &["iXY<Esc>0`."], "abX¦Ycdef"),
        // A mark set after an edit in the same run, a macro's: on main moved again by the
        // edit's event, one character too far.
        (
            "ma after x in a macro",
            "¦abcdef\nabcdef",
            &["qa0xllmaq", "j@agg`a"],
            "bcdef\nbc¦def",
        ),
        (
            "ma after an insert in a macro",
            "¦abcdef\nabcdef",
            &["qa0iXY<Esc>maq", "j@agg`a"],
            "XYabcdef\nX¦Yabcdef",
        ),
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 6: `CTRL-O` then a macro that uses `CTRL-O` or starts an insert -----

/// `:help i_CTRL-O`, `:help @`: the macro is the one command; the insert starts again once
/// all its keys have run, in the mode `CTRL-O` left, also when the macro's keys started and
/// ended an insert of their own. A `CTRL-O` inside the macro is its own: its command's end
/// is not the outer one's. On main the inner `<C-o>l` waited for the outer macro's end, so
/// the `y` after it ran as a command (`QxaZbcd`), and after the macro's own insert the outer
/// one did not start again.
#[test]
fn ctrl_o_then_a_macro_with_inserts_of_its_own_comes_back_to_the_insert() {
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        // The reviewer's case.
        (
            "a macro with C-o",
            "¦abcd",
            "ix<C-o>ly<Esc>",
            "iQ<C-o>@aZ<Esc>",
            "Qxa¦Zybcd",
        ),
        // More of Vim's.
        (
            "twice",
            "¦abcdef",
            "ix<C-o>ly<Esc>",
            "iQ<C-o>2@aZ<Esc>",
            "Qxaxy¦Zybcdef",
        ),
        (
            "a macro that inserts",
            "¦abcd",
            "ix<Esc>",
            "iQ<C-o>@aZ<Esc>",
            "Q¦Zxabcd",
        ),
        (
            "a macro that appends",
            "¦abcd",
            "Ax<Esc>",
            "iQ<C-o>@aZ<Esc>",
            "Qabcd¦Zx",
        ),
        (
            "R, a macro that replaces",
            "¦abcd",
            "Rxy<Esc>",
            "RQ<C-o>@aZ<Esc>",
            "Qx¦Zd",
        ),
        (
            "R, a macro that inserts",
            "¦abcd",
            "ix<Esc>",
            "RQ<C-o>@aZ<Esc>",
            "Q¦Zbcd",
        ),
        (
            "then .",
            "¦abcd\nefgh",
            "ix<Esc>",
            "iQ<C-o>@aZ<Esc>j0.",
            "QZxabcd\n¦Zefgh",
        ),
        (
            "a macro of commands",
            "¦abcd",
            "lx",
            "iQ<C-o>@aZ<Esc>",
            "Qa¦Zcd",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for (name, before, reg, keys, after) in cases {
            let mut s = Sim::new(before);
            if native {
                s = s.native();
            }
            s.vim.registers.set_named('a', (*reg).to_owned());
            s.keys(keys);
            if s.state() != *after {
                failures.push(format!(
                    "{name} (native {native}): @a={reg} {keys}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
    }
    assert_none(failures);
    // A nested macro: `@b` inside `@a`, each from a `<C-o>`.
    let mut s = Sim::new("¦abcd");
    s.vim.registers.set_named('b', "l".to_owned());
    s.vim.registers.set_named('a', "ix<C-o>@by<Esc>".to_owned());
    s.keys("iQ<C-o>@aZ<Esc>");
    assert_eq!(s.state(), "Qxa¦Zybcd");
    // `.` of an insert from `<C-o>` ends with its Esc, as Vim's does (ADR 1357).
    let cases: &[PartsCase] = &[(
        ". of an insert",
        "¦abcd wxyz",
        &["cwq<Esc>wi<C-o>.Z<Esc>"],
        "q ¦q",
    )];
    assert_none(parts_failures(cases));
}

// ----- Finding 7: `CTRL-O` then a command that opens another tab -----

/// `:help i_CTRL-O`: after the command, back to Insert mode, also when the command went to
/// another buffer: Vim 9.1 (`:set hidden`) after `ia<C-o>:e other<CR>Z<Esc>` has `Z` typed in
/// `other`, `.` repeats it, and `'^` in the first buffer is where its insert stopped. On main
/// the tab switch reset the engine to normal mode, so the `Z` ran as a command.
#[test]
fn ctrl_o_then_a_command_that_opens_another_tab_goes_on_inserting_there() {
    for native in [false, true] {
        let sim = |before: &str| {
            let s = Sim::new(before);
            if native { s.native() } else { s }
        };
        // `:e`: the IDE opens the file, and the editor shows its tab.
        let mut s = sim("¦abc");
        s.keys("ia<C-o>:e other<CR>");
        assert!(
            s.ex.iter().any(|x| matches!(x, ExEffect::Open(_))),
            "{:?}",
            s.ex
        );
        s.switch_to("¦xyz\nwv", 2);
        // The badge says so at once, before a key is typed.
        assert_eq!(s.vim.status().mode, "INSERT", "native {native}");
        s.keys("Z<Esc>");
        assert_eq!(s.state(), "¦Zxyz\nwv", "native {native}");
        s.keys("j0.");
        assert_eq!(s.state(), "Zxyz\n¦Zwv", "native {native}");
        // Back in the first tab, `'^` is where its insert stopped.
        s.switch_to("¦aabc", 1);
        s.keys("`^");
        assert_eq!(s.state(), "a¦abc", "native {native}");
        // From Replace mode, Replace mode there.
        let mut s = sim("¦abc");
        s.keys("Ra<C-o>:e other<CR>");
        s.switch_to("¦xyz\nwv", 2);
        assert_eq!(s.vim.status().mode, "REPLACE", "native {native}");
        s.keys("Z<Esc>");
        assert_eq!(s.state(), "¦Zyz\nwv", "native {native}");
        // Esc right after the switch ends the insert there: the next key is a command.
        let mut s = sim("¦abc");
        s.keys("ia<C-o>:e other<CR>");
        s.switch_to("¦xyz", 2);
        s.keys("<Esc>x");
        assert_eq!(s.state(), "¦yz", "native {native}");
        // An IDE action (`gd`, Go to Definition) that opens another tab.
        let mut s = sim("¦abc");
        s.keys("ia<C-o>gd");
        assert_eq!(s.actions, ["GoToDefinition"]);
        s.switch_to("¦xyz", 2);
        s.keys("Z<Esc>");
        assert_eq!(s.state(), "¦Zxyz", "native {native}");
        // `<C-o>gd` that stays in the tab: back to the insert.
        let mut s = sim("¦abc");
        s.keys("ia<C-o>gdZ<Esc>");
        assert_eq!(s.state(), "a¦Zabc", "native {native}");
        // A tab switch in insert mode without `<C-o>`: normal mode there, as before.
        let mut s = sim("¦abc");
        s.keys("ia");
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", "native {native}");
        // Nor after a `<C-o>` command that did not leave the tab and the keys typed since.
        let mut s = sim("¦abc");
        s.keys("ia<C-o>:w<CR>b");
        s.switch_to("¦xyz", 2);
        s.keys("x");
        assert_eq!(s.state(), "¦yz", "native {native}");
    }
}

// ----- Found by the random keys: a counted `R` that ends in a line break, at the end -----

/// `:help R`: a line break typed in Replace mode is put in, and the count's copies too. At the
/// end of the text the caret after the typed line break is on the empty last line, past the
/// end of the line `replaced_end` measured: the copies' edit ran from the caret back to that
/// line's end, a range whose end came before its start (the simulator's editor panicked; the
/// app's would have taken the line break as the text to replace). Found by the random-keys
/// test's new `2Rab<CR><Esc>j.` (hardening AL).
#[test]
fn a_counted_r_ending_in_a_line_break_at_the_end_of_the_text() {
    let cases: &[PartsCase] = &[
        ("an empty text", "¦", &["2Rab<CR><Esc>"], "ab\nab\n¦"),
        (
            "after a line",
            "¦wx",
            &["A<CR><Esc>2Rab<CR><Esc>"],
            "wx\nab\nab\n¦",
        ),
        ("then .", "¦", &["2Rab<CR><Esc>."], "ab\nab\nab\nab\n¦"),
    ];
    assert_none(parts_failures(cases));
}

// ----- Found by the random keys: a block's keywords next to a wide character -----

/// `ae` and `ie` (a `do`…`end` block, found by keywords without a syntax tree) look for `do`,
/// `fn` and `end` at each `d`, `f` and `e`: before a character of more than one byte (`d🇩`)
/// the keyword's end fell inside it, and the slice panicked. Found by the random-keys test
/// once batch AL's keys moved its sequences (hardening AL).
#[test]
fn a_keyword_block_next_to_a_wide_character_never_panics() {
    for keys in ["Vae<Esc>", "vie<Esc>", "dae", "cie<Esc>"] {
        for before in ["¦d🇩\n🇺🇸\n", "¦f👍🏽 e漢\n", "x ¦e\u{301}nd"] {
            let mut s = Sim::new(before);
            s.keys(keys);
            assert!(s.bad_cursors.is_empty(), "{keys} on {before:?}");
        }
    }
}
