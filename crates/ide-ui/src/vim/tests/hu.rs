//! Hardening batch U (ADRs 1220-1229): the insert-session findings of an independent review
//! of batch R, run through a simulator that reports edits as the app does (ADR 1220): the
//! engine hears of its own edits when the keys have run, the editor's typing and Backspace
//! are edits the engine did not make, the line-ending check undoes an edit and makes it
//! again converted, and an IDE edit (a format, a reload) can land between keystrokes. Each
//! test states the behaviour as Vim documents it, with the `:help` tag; the cases are written
//! for Iridis, not taken from any other project's tests.

use super::*;

/// The state after `keys` on `before`, with `setup`; `!` in `keys` is an IDE edit landing
/// there: `outside` gives its range and text from the text at that moment.
fn run_with_outside(
    before: &str,
    keys: &str,
    setup: &dyn Fn(Sim) -> Sim,
    outside: &dyn Fn(&str) -> (std::ops::Range<usize>, String),
) -> Sim {
    let mut s = setup(Sim::new(before));
    for (i, part) in keys.split('!').enumerate() {
        if i > 0 {
            let (r, t) = outside(&s.text.to_string());
            s.outside_edit(r, &t);
        }
        s.keys(part);
    }
    s
}

fn native_or_engine(native: bool) -> impl Fn(Sim) -> Sim {
    move |s: Sim| if native { s.native() } else { s }
}

// ----- Finding 1: an IDE edit before the insert, mid-session -----

/// `:help .`: `.` repeats the text last inserted. An edit the IDE makes elsewhere while
/// insert mode is on (a format of the line above, a reload) is not part of it: `.` puts in
/// what the user typed, and the buffer keeps the IDE's edit. On main, the session's start
/// moved with the edit while the text it began with did not, so the record read the start
/// against the wrong text (before the hotfix 49924b6 a panic inside 漢).
#[test]
fn an_ide_edit_mid_insert_leaves_what_dot_repeats() {
    let fmt = |t: &str| {
        let e = t.find('\n').unwrap_or(t.len());
        (0..e, t[..e].replace('=', " = "))
    };
    let cases: &[(&str, &str, &str, &str)] = &[
        // (name, before, keys with `!` where the IDE's edit lands, after)
        (
            "before typing",
            "a=1\nx¦漢字\nq\n",
            "i!yz<Esc>j0.",
            "a = 1\nxyz漢字\ny¦zq\n",
        ),
        (
            "between typed keys",
            "a=1\nx¦漢字\nq\n",
            "iy!z<Esc>j0.",
            "a = 1\nxyz漢字\ny¦zq\n",
        ),
        (
            "after typing, before Esc",
            "a=1\nx¦漢字\nq\n",
            "iyz!<Esc>j0.",
            "a = 1\nxyz漢字\ny¦zq\n",
        ),
        (
            "with a line break typed",
            "a=1\nx¦漢字\nq\n",
            "iy!<CR>z<Esc>j0.",
            "a = 1\nxy\nz漢字\ny\n¦zq\n",
        ),
        (
            "a count",
            "a=1\nx¦漢字\n",
            "2iy!z<Esc>",
            "a = 1\nxyzy¦z漢字\n",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (name, before, keys, after) in cases {
                let nl = |t: &str| {
                    if crlf {
                        t.replace('\n', "\r\n")
                    } else {
                        t.to_owned()
                    }
                };
                let setup = |s: Sim| {
                    let s = native_or_engine(native)(s);
                    if crlf { s.crlf() } else { s }
                };
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let s = run_with_outside(&nl(before), keys, &setup, &fmt);
                    (s.state(), s.bad_cursors.clone())
                }));
                let want = nl(after);
                match outcome {
                    Ok((got, bad)) if got == want && bad.is_empty() => {}
                    Ok((got, bad)) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {keys:?}\n    want {want:?}\n    got  {got:?} {bad:?}"
                    )),
                    Err(_) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {keys:?} panicked"
                    )),
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Finding 2: `o` then `.`, and `3o`, in a CRLF file -----

/// `:help o` and `:help .`: `o` then `.` opens a second line with the same text, and `3o`
/// opens three. In a CRLF file each new line ends in `\r\n`, as on LF text with `\n`. On
/// main, in the app, the line-ending check's undo and redo moved the insert's start before
/// the new break, so `.` gave a blank line and joined the next one.
#[test]
fn o_then_dot_and_a_counted_o_in_a_crlf_file() {
    let cases: &[Case] = &[
        ("o then k.", "a\n¦x\nb", "ox<Esc>k.", "a\nx\n¦x\nx\nb"),
        ("o then .", "a\n¦x\nb", "oxy<Esc>.", "a\nx\nxy\nx¦y\nb"),
        ("3o", "a\n¦x\nb", "3ox<Esc>", "a\nx\nx\nx\n¦x\nb"),
        ("2o then .", "¦x\nb", "2oy<Esc>.", "x\ny\ny\ny\n¦y\nb"),
        ("O then j.", "a\n¦x\nb", "Oz<Esc>j.", "a\nz\n¦z\nx\nb"),
        ("3O", "a\n¦x\nb", "3Oz<Esc>", "a\nz\nz\n¦z\nx\nb"),
        ("o on the last line", "a\n¦x", "ox<Esc>k.", "a\nx\n¦x\nx"),
        ("cc then j.", "¦ab\ncd\n", "ccz<Esc>j.", "z\n¦z\n"),
        (
            "o with a typed break",
            "¦x\nb",
            "oy<CR>z<Esc>j.",
            "x\ny\nz\nb\ny\n¦z",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        let setup = native_or_engine(native);
        // The LF result first: the case table's own `after`.
        let label = if native { "native" } else { "engine" };
        for (name, before, keys, after) in cases {
            let mut s = setup(Sim::new(before));
            s.keys(keys);
            if s.state() != *after {
                failures.push(format!(
                    "{label} LF {name}: {keys:?}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
        failures.extend(super::hr::crlf_failures(cases, &setup, label));
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Finding 3: Backspace past where the insert began -----

/// `:help i_backspacing` (with `backspace=start`, `eol`): Backspace in insert mode can delete
/// before where the insert began, and `.` then does the same: deletes as many characters
/// before the cursor and puts in what was typed. On main the editor's own Backspace moved the
/// session's start back, so `.` deleted the character after the cursor instead (`aby`, not
/// `ayc`), and on CRLF text the next line break.
#[test]
fn backspace_past_the_insert_start_then_dot() {
    let cases: &[Case] = &[
        ("one back", "ab¦c\nabc", "i<BS>y<Esc>j$.", "ayc\na¦yc"),
        ("two back", "ab¦c\nabc", "i<BS><BS>y<Esc>j$.", "yc\n¦yc"),
        ("back only", "ab¦c\nabc", "i<BS><Esc>j$.", "ac\n¦ac"),
        (
            "over a line break",
            "a\n¦b\nc\nd",
            "i<BS>y<Esc>j0.",
            "ayb¦yc\nd",
        ),
        (
            "typed, then back past",
            "ab¦c\nabc",
            "ix<BS><BS>y<Esc>j$.",
            "ayc\na¦yc",
        ),
        ("a then back", "a¦bc\nabc", "a<BS><BS>z<Esc>j$.", "zc\na¦z"),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        let setup = native_or_engine(native);
        let label = if native { "native" } else { "engine" };
        for (name, before, keys, after) in cases {
            let mut s = setup(Sim::new(before));
            s.keys(keys);
            if s.state() != *after {
                failures.push(format!(
                    "{label} LF {name}: {keys:?}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
        failures.extend(super::hr::crlf_failures(cases, &setup, label));
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Finding 5: the caret after `.` repeats a block `$A` -----

/// `:help v_b_A` and `:help .`: after a block append at the line ends, leaving insert mode
/// puts the cursor on the last character appended to the first line, and `.` leaves it in
/// the same place on its first line. On main `.` left it on the line break (normal mode on
/// `\n`, or between nothing and `\r`).
#[test]
fn dot_after_a_block_append_at_line_ends_leaves_the_caret_on_the_text() {
    let cases: &[Case] = &[
        (
            "<C-v>j$A then j.",
            "¦ab\ncd\nef\ngh",
            "<C-v>j$Ax<Esc>jj.",
            "abx\ncdx\nef¦x\nghx",
        ),
        (
            "<C-v>j$A of two, then .",
            "¦ab\ncd\nef\ngh",
            "<C-v>j$Axy<Esc>jj.",
            "abxy\ncdxy\nefx¦y\nghxy",
        ),
        (
            "a macro of it",
            "¦ab\ncd\nef\ngh",
            "qa<C-v>j$Ax<Esc>qjj@a",
            "abx\ncdx\nef¦x\nghx",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        let setup = native_or_engine(native);
        let label = if native { "native" } else { "engine" };
        for (name, before, keys, after) in cases {
            let mut s = setup(Sim::new(before));
            s.keys(keys);
            if s.state() != *after {
                failures.push(format!(
                    "{label} {name}: {keys:?}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
        failures.extend(super::hr::crlf_failures(cases, &setup, label));
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Finding 7: Replace mode's Enter, and an input method's text there -----

/// `:help Replace-mode`: Enter inserts a line break without replacing a character, and
/// Backspace takes back what was typed, putting back the characters replaced; Backspace
/// over the Enter deletes the line break. On main Backspace after Enter put back the
/// character the earlier key had replaced: `Rx<CR><BS>` on `abc` gave `xabc`.
#[test]
fn replace_mode_enter_then_backspace() {
    let cases: &[Case] = &[
        ("Enter then BS", "¦abc", "Rx<CR><BS><Esc>", "¦xbc"),
        ("Enter, BS, BS", "¦abc", "Rx<CR><BS><BS><Esc>", "¦abc"),
        (
            "Enter, type, BS twice",
            "¦abc",
            "Rx<CR>y<BS><BS><Esc>",
            "¦xbc",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        let setup = native_or_engine(native);
        let label = if native { "native" } else { "engine" };
        for (name, before, keys, after) in cases {
            let mut s = setup(Sim::new(before));
            s.keys(keys);
            if s.state() != *after {
                failures.push(format!(
                    "{label} {name}: {keys:?}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// `:help Replace-mode` with an input method: the characters it commits replace characters
/// as typed ones do, and Backspace puts the replaced ones back. On main the editor inserted
/// the committed text, so nothing was replaced and a later Backspace put an older character
/// in over it (`zabc` for `Rz`, 漢 and Backspace on `abc`).
#[test]
fn replace_mode_takes_an_input_methods_text_as_typed() {
    let cases: &[(&str, &str, &[&str], &str)] = &[
        // (name, before, keys and commits (`=` before a commit), after)
        ("a commit replaces", "¦abc", &["R", "=漢", "<Esc>"], "¦漢bc"),
        ("then BS", "¦abc", &["Rz", "=漢", "<BS><Esc>"], "¦zbc"),
        (
            "two characters",
            "¦abcd",
            &["R", "=漢字", "<Esc>"],
            "漢¦字cd",
        ),
        (
            "two, then BS twice",
            "¦abcd",
            &["R", "=漢字", "<BS><BS><Esc>"],
            "¦abcd",
        ),
        (
            "past the line end",
            "a¦b",
            &["R", "=漢字", "<BS><Esc>"],
            "a¦漢",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for (name, before, parts, after) in cases {
            let mut s = native_or_engine(native)(Sim::new(before));
            for p in *parts {
                match p.strip_prefix('=') {
                    Some(text) => s.commit_text(text),
                    None => s.keys(p),
                }
            }
            if s.state() != *after {
                failures.push(format!(
                    "native {native} {name}: {parts:?}\n    want {after:?}\n    got  {:?}",
                    s.state()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- The line-ending check's undo and redo (found by the simulator of ADR 1220) -----

/// An edit that puts back the same text in a file of mixed line endings (a paste over the
/// same lines, Select All then Paste) holds a bare `\n` but has nothing to convert once
/// diffed. On main the check undid it, found nothing, redid it, and the redo's event came
/// back to the check: the editor's events never settled (the window froze).
#[test]
fn putting_back_the_same_text_in_a_mixed_file_settles() {
    let text = "a\nb\r\nc";
    let mut s = Sim::new(&format!("¦{text}")).crlf();
    s.outside_edit(0..text.len(), text);
    assert_eq!(s.text.to_string(), text);
    s.keys("x");
    assert_eq!(s.state(), "¦\nb\r\nc");
}

/// `:help u`: undo brings the deleted line back. In a file of mixed line endings the line
/// it restores ends in a bare `\n`, so the line-ending check undoes "the edit" to see
/// whether it was one; with nothing older to undo, on main its redo then made the `dd`
/// again, and the line was gone after `u`.
#[test]
fn undo_bringing_back_a_bare_lf_line_stays_undone() {
    for native in [false, true] {
        let mut s = native_or_engine(native)(Sim::new("¦a\nb\r\nc")).crlf();
        s.keys("dd");
        assert_eq!(s.state(), "¦b\r\nc");
        s.keys("u");
        assert_eq!(s.text.to_string(), "a\nb\r\nc", "native {native}");
        s.keys("<C-r>");
        assert_eq!(s.text.to_string(), "b\r\nc", "native {native}");
    }
}

// ----- An input method's commit in insert mode (found by the simulator of ADR 1220) -----

/// `:help mark-motions`: a mark stays on its text when text is typed elsewhere. gpui-base
/// reports an input method's commit as one edit over the whole text, so on main a commit in
/// insert mode (Pinyin, Kotoeri, a dead key composed by the platform) sent every mark, the
/// jump list and `gv`'s selection to the file's start.
#[test]
fn an_input_methods_commit_in_insert_mode_keeps_marks() {
    for native in [false, true] {
        let mut s = native_or_engine(native)(Sim::new("¦ab\ncd\nef"));
        s.keys("jlmavjygg");
        s.keys("i");
        s.commit_text("漢");
        s.keys("<Esc>`a");
        assert_eq!(s.state(), "漢ab\nc¦d\nef", "native {native}: `a");
        s.keys("gv");
        assert_eq!(s.state(), "漢ab\ncd\ne¦f <VISUAL>", "native {native}: gv");
        s.keys("<Esc>");
    }
}
