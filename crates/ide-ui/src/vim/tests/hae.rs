//! Hardening batch AE (ADRs 1320-1329): the Vim findings of an independent review of batch
//! AB. Each test states the behaviour as Vim documents it, with the `:help` tag; the cases
//! are written for Iridis, not taken from any other project's tests. A key list's `=text`
//! part is text an input method commits, and `@text` a click before the first `text` in the
//! buffer.

use super::*;

/// Runs `parts`: keys, `=text` (an input method's commit) or `@text` (a click).
pub(super) fn run_parts(s: &mut Sim, parts: &[&str]) {
    for p in parts {
        if let Some(text) = p.strip_prefix('=') {
            s.commit_text(text);
        } else if let Some(at) = p.strip_prefix('@') {
            let i = s
                .text
                .to_string()
                .find(at)
                .unwrap_or_else(|| panic!("no {at:?} to click"));
            s.click(i);
        } else {
            s.keys(p);
        }
    }
}

pub(super) type PartsCase = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);

/// Each case with native and engine typing, on LF text and on a CRLF copy.
pub(super) fn parts_failures(cases: &[PartsCase]) -> Vec<String> {
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (name, before, parts, after) in cases {
                let nl = |t: &str| {
                    if crlf {
                        t.replace('\n', "\r\n")
                    } else {
                        t.to_owned()
                    }
                };
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut s = Sim::new(&nl(before));
                    if native {
                        s = s.native();
                    }
                    if crlf {
                        s = s.crlf();
                    }
                    run_parts(&mut s, parts);
                    (s.state(), s.bad_cursors.clone())
                }));
                let want = nl(after);
                match outcome {
                    Ok((got, bad)) if got == want && bad.is_empty() => {}
                    Ok((got, bad)) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {parts:?}\n    want {want:?}\n    got  {got:?} {bad:?}"
                    )),
                    Err(_) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {parts:?} panicked"
                    )),
                }
            }
        }
    }
    failures
}

pub(super) fn assert_none(failures: Vec<String>) {
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Findings 1 and 2: Backspace in Replace mode after the caret moved -----

/// `:help Replace-mode`: Backspace takes back what was typed and puts the replaced
/// characters back; before where the insert began it only moves the cursor. `:help
/// ins-special-special`: an arrow key, `<Home>`, `<End>`, a mouse click and `CTRL-O` stop
/// the insert and start a new one where the cursor is, so what was typed before the move is
/// behind the new start, and Backspace there only moves. On main the stack of replaced
/// characters (and the clusters from before `R` that a typed accent joined, ADR 1293) was
/// kept across the move, and Backspace wrote the saved text over whatever stood before the
/// caret now: `RX<Right><BS>` on `abcd` gave `Xacd`, an accent then `<Right><BS>` on `e¦abc`
/// gave `éebc`. `CTRL-O` in Replace mode also came back to insert mode, not Replace mode.
#[test]
fn backspace_in_replace_mode_after_the_caret_moved_only_moves() {
    // Each case ends in Replace mode, so the caret shown is where Backspace left it.
    let cases: &[PartsCase] = &[
        // An accent that joined the `e` before `R` (ADR 1293), then a move.
        (
            "accent committed, Right, BS",
            "e¦abc",
            &["R", "=\u{301}", "<Right><BS>"],
            "e\u{301}¦abc <REPLACE>",
        ),
        (
            "accent typed, Right, BS",
            "e¦abc",
            &["R\u{301}<Right><BS>"],
            "e\u{301}¦abc <REPLACE>",
        ),
        (
            "🇩 after a lone 🇩, Right, BS",
            "a🇩¦bc",
            &["R", "=🇩", "<Right><BS>"],
            "a🇩🇩¦bc <REPLACE>",
        ),
        (
            "accent, a click on the next line, BS",
            "e¦abc\nxyz",
            &["R", "=\u{301}", "@z", "<BS>"],
            "e\u{301}abc\nx¦yz <REPLACE>",
        ),
        (
            "accent, End, BS",
            "e¦abc",
            &["R", "=\u{301}", "<End><BS>"],
            "e\u{301}ab¦c <REPLACE>",
        ),
        (
            "accent, Down, BS",
            "e¦abc\nxyz",
            &["R", "=\u{301}", "<Down><BS>"],
            "e\u{301}abc\n¦xyz <REPLACE>",
        ),
        (
            "accent, Up, BS",
            "xyz\ne¦abc",
            &["R", "=\u{301}", "<Up><BS>"],
            "¦xyz\ne\u{301}abc <REPLACE>",
        ),
        (
            "accent, C-o l, BS",
            "e¦abc",
            &["R", "=\u{301}", "<C-o>l<BS>"],
            "e\u{301}¦abc <REPLACE>",
        ),
        // Characters `R` replaced, then a move.
        (
            "X, Right, BS",
            "¦abcd",
            &["RX<Right><BS>"],
            "X¦bcd <REPLACE>",
        ),
        (
            "XY, Left, BS",
            "¦abcd",
            &["RXY<Left><BS>"],
            "¦XYcd <REPLACE>",
        ),
        ("X, End, BS", "¦abcd", &["RX<End><BS>"], "Xbc¦d <REPLACE>"),
        ("X, Home, BS", "ab¦cd", &["RX<Home><BS>"], "¦abXd <REPLACE>"),
        (
            "X, Down, BS",
            "¦abcd\nefgh",
            &["RX<Down><BS>"],
            "Xbcd\n¦efgh <REPLACE>",
        ),
        (
            "X, C-o l, BS",
            "¦abcd",
            &["RX<C-o>l<BS>"],
            "X¦bcd <REPLACE>",
        ),
        (
            "XY, C-o h, Z, two BS",
            "¦abcd",
            &["RXY<C-o>hZ<BS><BS>"],
            "¦XYcd <REPLACE>",
        ),
        (
            "X, a click on the next line, BS",
            "¦abcd\nefgh",
            &["RX", "@g", "<BS>"],
            "Xbcd\ne¦fgh <REPLACE>",
        ),
        (
            "X, a click on the same line, BS",
            "¦abcd",
            &["RX", "@d", "<BS>"],
            "Xb¦cd <REPLACE>",
        ),
        // What is typed after the move is taken back as Replace mode does, and no further.
        (
            "X, Right, Y, two BS",
            "¦abcd",
            &["RX<Right>Y<BS><BS>"],
            "X¦bcd <REPLACE>",
        ),
        (
            "X, a click, Y, two BS",
            "¦abcd\nefgh",
            &["RX", "@g", "Y<BS><BS>"],
            "Xbcd\ne¦fgh <REPLACE>",
        ),
        // `:help i_CTRL-O`: one command, then back to the mode it came from.
        (
            "X, C-o l, Y replaces",
            "¦abcd",
            &["RX<C-o>lY"],
            "XbY¦d <REPLACE>",
        ),
        // No move: Backspace still puts back what was replaced (ADRs 1191, 1293).
        ("X, BS", "¦abcd", &["RX<BS>"], "¦abcd <REPLACE>"),
        (
            "accent, BS",
            "e¦abc",
            &["R", "=\u{301}", "<BS>"],
            "e¦abc <REPLACE>",
        ),
    ];
    assert_none(parts_failures(cases));
}

/// `:help Replace-mode`: "If you delete characters in Replace mode (with <BS>, CTRL-W, or
/// CTRL-U), what happens is that you delete the changes. The characters that were replaced
/// are restored." On main `<C-w>` and `<C-u>` deleted the typed text and the characters it
/// had replaced were gone (`RXY<C-w>` on `xx ¦abcd` gave `xx cd`), and the stack kept their
/// entries, so a Backspace after them put the wrong text back. The expected texts are Vim
/// 9.1's for the same keys (with `backspace=indent,eol,start`, Neovim's default), but for an
/// accent typed onto the `e` before `R`: Vim's `<C-w>` takes that `e` too, here it is put
/// back as it was, as Backspace does (ADR 1293), and the cursor goes on to the word's start.
#[test]
fn ctrl_w_and_ctrl_u_in_replace_mode_put_back_what_was_replaced() {
    let cases: &[PartsCase] = &[
        ("C-w", "xx ¦abcd ef", &["RXY<C-w>"], "xx ¦abcd ef <REPLACE>"),
        (
            "C-w then BS only moves",
            "xx ¦abcd ef",
            &["RXY<C-w><BS>"],
            "xx¦ abcd ef <REPLACE>",
        ),
        (
            "C-w takes the last word typed",
            "xx ¦abcd ef",
            &["RX Y<C-w>"],
            "xx X ¦cd ef <REPLACE>",
        ),
        ("C-u", "xx a¦bcd ef", &["RXY<C-u>"], "xx a¦bcd ef <REPLACE>"),
        (
            "C-w past the line's end",
            "x ¦ab",
            &["RXYZ<C-w>"],
            "x ¦ab <REPLACE>",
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
    ];
    assert_none(parts_failures(cases));
}

// ----- Finding 3: `.` after an insert with `CTRL-O` in it -----

/// `:help ins-special-special`: `CTRL-O` (like the arrow keys) stops the insert, runs its
/// command and starts the insert again; "only the last change can be redone and always
/// behaves like an `i` command". So `.` after `Ac<C-o>ud<Esc>` puts in the `d` typed after
/// the command, before the cursor, and touches nothing else; with nothing typed after the
/// command, `.` repeats the change before it (`Ac`). The expected texts are Vim 9.1's for the
/// same keys. One difference is kept: after `R`, the restarted session repeats as `R` (Vim's
/// `.` puts the text in before the cursor), as an arrow key in Replace mode does (ADR 1136).
/// On main the restarted insert began where the caret was before the undo, the undo's edit
/// was then taken for typing, and `.` replaced the next line's `w` with `d` and a line break,
/// typed one key at a time too; after `<C-o>`, `.` also repeated the command the insert
/// began with (`A`, `cw`), not an `i`.
#[test]
fn dot_after_an_insert_with_ctrl_o_repeats_only_what_was_typed_after_it() {
    let cases: &[PartsCase] = &[
        (
            "A c C-o u d, then j.",
            "¦xy\nwv\nZw\n",
            &["Ac<C-o>ud<Esc>j."],
            "xyd\nw¦dv\nZw\n",
        ),
        (
            "A c C-o u d, typed in parts",
            "¦xy\nwv\nZw\n",
            &["Ac", "<C-o>u", "d", "<Esc>", "j."],
            "xyd\nw¦dv\nZw\n",
        ),
        (
            "A c C-o u d C-o u e, then j.",
            "¦xy\nwv\nZw\n",
            &["Ac<C-o>ud<C-o>ue<Esc>j."],
            "xye\nw¦ev\nZw\n",
        ),
        (
            "A c C-o 0 d, then j.",
            "¦xy\nwv\nZw\n",
            &["Ac<C-o>0d<Esc>j."],
            "dxyc\n¦dwv\nZw\n",
        ),
        (
            "cw q C-o l r, then j0.",
            "¦xyz qq\nwv mm\n",
            &["cwq<C-o>lr<Esc>j0."],
            "q rqq\n¦rwv mm\n",
        ),
        (
            "i a C-o x b, then j.",
            "¦xyz\nwv\n",
            &["ia<C-o>xb<Esc>j."],
            "abyz\nw¦bv\n",
        ),
        (
            "R X C-o u Y, then j.",
            "¦xy\nwv\n",
            &["RX<C-o>uY<Esc>j."],
            "Yy\n¦Yv\n",
        ),
        // `<C-o>u` takes back all that was typed before it, one undo step (`:help
        // ins-special-special`: the changes before and after can be undone separately).
        ("i abc C-o u", "¦xy\n", &["iabc<C-o>u<Esc>"], "¦xy\n"),
        (
            "i abc C-o u C-o C-r",
            "¦xy\n",
            &["iabc<C-o>u<C-o><C-r><Esc>"],
            "¦abcxy\n",
        ),
        // Nothing typed after the command: `.` repeats the command's own change, or the
        // insert before it when the command changed nothing.
        (
            "A c C-o u, then j.",
            "¦xy\nwv\n",
            &["Ac<C-o>u<Esc>j."],
            "xy\nwv¦c\n",
        ),
    ];
    assert_none(parts_failures(cases));
}

/// The same as a property: after an insert with `<C-o>u`, `<C-o><C-r>`, `<C-o>x` or
/// `<C-o>h` in it and something typed after the last command, `.` two lines down only puts
/// text in there (`:help ins-special-special`: it repeats what was typed after the last
/// command, as `i`; after `R`, it replaces on that line only). With nothing typed after the
/// command, `.` repeats the change before it or the command, which may delete; in every case
/// the lines above stay as they were.
#[test]
fn dot_after_ctrl_o_never_deletes_text_the_insert_did_not_touch() {
    let starts = ["i", "a", "A", "I", "o", "O", "cw", "C", "R"];
    let mids = [
        "c<C-o>u",
        "cd<C-o>u",
        "c<C-o>u<C-o><C-r>",
        "c<C-o>uq<C-o>u",
        "c<C-o>x",
        "c<C-o>h",
    ];
    let tails = ["d", "de", ""];
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for st in starts {
                for mid in mids {
                    for tail in tails {
                        let keys = format!("{st}{mid}{tail}<Esc>");
                        let nl = if crlf { "\r\n" } else { "\n" };
                        let before = format!("¦xy uv{nl}{nl}wv st{nl}Zw{nl}");
                        let outcome =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let mut s = Sim::new(&before);
                                if native {
                                    s = s.native();
                                }
                                if crlf {
                                    s = s.crlf();
                                }
                                s.keys(&keys);
                                // To the start of `wv st`, two lines below the first.
                                s.keys("gg2j0");
                                let at = s.text.clone();
                                s.keys(".");
                                (at.to_string(), s.text.to_string(), s.bad_cursors.clone())
                            }));
                        let Ok((at, after, bad)) = outcome else {
                            failures.push(format!(
                                "native {native} crlf {crlf} {keys:?} then 2j0.: panicked"
                            ));
                            continue;
                        };
                        let lines = |t: &str| t.split(nl).map(str::to_owned).collect::<Vec<_>>();
                        let (a, b) = (lines(&at), lines(&after));
                        let above_kept = a.len() >= 2 && b.len() >= 2 && a[..2] == b[..2];
                        // Only puts text in: what was there is still there, in order.
                        let mut rest = after.chars();
                        let kept = at.chars().all(|c| rest.any(|d| d == c));
                        // `R` replaces on its line only: the line count stays.
                        let ok = if tail.is_empty() {
                            true
                        } else if st == "R" {
                            a.len() == b.len()
                                && a.iter()
                                    .zip(&b)
                                    .enumerate()
                                    .all(|(i, (x, y))| i == 2 || x == y)
                        } else {
                            kept
                        };
                        if !(above_kept && ok) || !bad.is_empty() {
                            failures.push(format!(
                                "native {native} crlf {crlf} {keys:?} then 2j0.: {at:?} became {after:?} {bad:?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert_none(failures);
}
