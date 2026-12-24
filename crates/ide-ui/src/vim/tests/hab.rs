//! Hardening batch AB (ADRs 1290-1299): the Vim findings of an independent review of batch
//! Z. Each test states the behaviour as Vim documents it, with the `:help` tag; the cases are
//! written for Iridis, not taken from any other project's tests. A key list's `=text` part is
//! text an input method commits.

use super::*;

/// Runs `parts` (keys, or `=text` for an input method's commit).
fn run_parts(s: &mut Sim, parts: &[&str]) {
    for p in parts {
        match p.strip_prefix('=') {
            Some(text) => s.commit_text(text),
            None => s.keys(p),
        }
    }
}

fn setup(native: bool, crlf: bool) -> impl Fn(Sim) -> Sim {
    move |s: Sim| {
        let s = if native { s.native() } else { s };
        if crlf { s.crlf() } else { s }
    }
}

fn nl(crlf: bool, t: &str) -> String {
    if crlf {
        t.replace('\n', "\r\n")
    } else {
        t.to_owned()
    }
}

// ----- Finding 2: the engine's own undo and redo in a run -----

/// `:help undo` and `:help mark-motions`: `u` and `<C-r>` change the text, and a mark stays
/// on its character when text before it changes. Keys that run as one (a mapping, a macro)
/// must leave the text, the caret and the marks as the same keys typed one at a time. The
/// engine's own `u` in a run made an edit event the adapter did not expect, so the events
/// after it were matched one place off: the undo was taken for the engine's next edit, and
/// that edit for an IDE one. A collapse after it then lost its last event to the IDE side:
/// mark `a` moved twice for the same text.
#[test]
fn undo_and_redo_in_one_run_leave_what_the_keys_typed_one_at_a_time_leave() {
    // (name, before, keys typed first, keys run as one, keys typed after). Mark `a` is on
    // the `Z` of `Zw`, so a mark one off lands on `w` (`` `a `` hides a mark past the line's
    // end: it goes to the last character).
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        ("u then A", "¦xy\nZw\n", "jmakx", "uAab<Esc>", "`a"),
        ("u then o", "¦xy\nZw\n", "jmakx", "uob<Esc>", "`a"),
        ("C-r then A", "¦xy\nZw\n", "jmakxu", "<C-r>Aab<Esc>", "`a"),
        ("u then x", "¦xyz\nZw\n", "jmakx", "ux$x", "`a"),
        ("3u with one step", "¦xy\nZw\n", "jmakx", "3uAab<Esc>", "`a"),
        (
            "u twice then cw",
            "¦ab cd\nZw\n",
            "jmakxx",
            "uucwq<Esc>",
            "`a",
        ),
        ("u then a count", "¦xy\nZw\n", "jmakx", "u3Aab<Esc>", "`a"),
        (
            "u then . of A",
            "¦xy\nw\nZw\n",
            "jjmakkAq<Esc>x",
            "uj.",
            "`a",
        ),
        (
            "u then A, then j.",
            "¦xy\nw\nZw\n",
            "jjmakkx",
            "uAab<Esc>",
            "j.`a",
        ),
        (
            "insert C-o u, then j.",
            "¦xy\nw\nZw\n",
            "jjmakkA",
            "c<C-o>ud",
            "<Esc>j.`a",
        ),
        (
            "insert C-o u twice",
            "¦xy\nw\nZw\n",
            "jjmakkA",
            "c<C-o>ud<C-o>ue",
            "<Esc>j.`a",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (name, before, first, one, after) in cases {
                let before = nl(crlf, before);
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut by_hand = setup(native, crlf)(Sim::new(&before));
                    by_hand.keys(first);
                    by_hand.keys(one);
                    by_hand.keys(after);
                    // The same keys as one run: a mapping in the mode they start in.
                    let map = if matches!(by_hand_mode(&before, first, native, crlf), Mode::Insert)
                    {
                        format!("inoremap <F2> {one}")
                    } else {
                        format!("nnoremap <F2> {one}")
                    };
                    let mut run = setup(native, crlf)(Sim::new(&before)).map(&[&map]);
                    run.keys(first);
                    run.keys("<F2>");
                    run.keys(after);
                    (
                        by_hand.state(),
                        run.state(),
                        run.failed_collapses,
                        run.bad_cursors.clone(),
                    )
                }));
                match outcome {
                    Ok((want, got, 0, bad)) if want == got && bad.is_empty() => {}
                    Ok((want, got, fc, bad)) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {first:?} then {one:?} as one run then {after:?}\n    typed one at a time {want:?}\n    as one run          {got:?} ({fc} failed collapses) {bad:?}"
                    )),
                    Err(_) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {one:?} panicked"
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

/// The mode the keys `first` leave the engine in.
fn by_hand_mode(before: &str, first: &str, native: bool, crlf: bool) -> Mode {
    let mut s = setup(native, crlf)(Sim::new(before));
    s.keys(first);
    s.vim.mode()
}

/// `:help undo` and `:help mark-motions`: a macro with `u` or `<C-r>` in it is one undo step
/// for what its run changed, so `u` after it gives the text before the run back (VIM-01, ADR
/// 1130), and a mark stays on its character (`Z`). The run is one update, so the engine's
/// undo came between its own edits there.
#[test]
fn a_macro_with_undo_in_it_keeps_marks_and_one_undo_step() {
    // (name, before, keys typed first, the run). Mark `a` is on the `Z` of `Zw`.
    let cases: &[(&str, &str, &str, &str)] = &[
        ("x u A", "¦ab\ncd\nZw\n", "jjmaggqaxuA!<Esc>jq", "@a"),
        ("dd u A", "¦ab\ncd\nZw\n", "jjmaggqadduA!<Esc>jq", "@a"),
        (
            "x u C-r A",
            "¦ab\ncd\nZw\n",
            "jjmaggqaxu<C-r>A!<Esc>jq",
            "@a",
        ),
        ("o u A", "¦ab\ncd\nZw\n", "jjmaggqaoq<Esc>uA!<Esc>jq", "@a"),
        ("3x u A", "¦abcd\nefgh\nZw\n", "jjmaggqa3xuA!<Esc>jq", "@a"),
        ("A C-o u", "¦ab\ncd\nZw\n", "jjmaggqaAy<C-o>uz<Esc>jq", "@a"),
        (
            "x u A, 3@a",
            "¦ab\ncd\nef\ngh\nZw\n",
            "jjjjmaggqaxuA!<Esc>jq",
            "3@a",
        ),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            for (name, before, first, run) in cases {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut s = setup(native, crlf)(Sim::new(&nl(crlf, before)));
                    s.keys(first);
                    let at_run = s.text.clone();
                    s.keys(run);
                    let after_run = s.text.to_string();
                    s.keys("`a");
                    let on = s.text.to_string()[s.cursor..].chars().next();
                    s.keys("u");
                    (
                        on,
                        after_run,
                        s.text == at_run,
                        s.failed_collapses,
                        s.bad_cursors.clone(),
                    )
                }));
                match outcome {
                    Ok((Some('Z'), _, true, 0, bad)) if bad.is_empty() => {}
                    Ok((on, after, undone, fc, bad)) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {first:?} then {run:?} gave {after:?}: `a on {on:?}, u gave the text back: {undone}, {fc} failed collapses {bad:?}"
                    )),
                    Err(_) => failures.push(format!(
                        "{name} (native {native}, crlf {crlf}): {run:?} panicked"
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

// ----- Finding 3: expected events that never come -----

/// `:help mark-motions`: a mark moves with text put in before it, also by an IDE edit (a
/// format on save, a reload) that lands right after a change. An insert of more line breaks
/// than the editor's undo keeps (1,000 steps) can't be made one undo step: the collapse
/// undoes up to its cap, finds the oldest steps gone, and redoes what it undid. It expected
/// an event for every undo it asked for, also those with nothing left to undo; those never
/// came, and the IDE edit after the keys was taken for one of them: the mark stayed where it
/// was while the text moved down.
#[test]
fn an_ide_edit_after_a_collapse_that_could_not_reach_the_start_moves_marks() {
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut s = setup(native, crlf)(Sim::new(&nl(crlf, "¦a\nZ\n")));
                s.keys("jmakA");
                for _ in 0..UNDO_CAP + 1 {
                    s.keys("<CR>");
                }
                s.keys("<Esc>");
                let line = nl(crlf, "z = 1\n");
                s.outside_edit(0..0, &line);
                s.keys("`a");
                let t = s.text.to_string();
                (t[s.cursor..].chars().next(), s.failed_collapses)
            }));
            match outcome {
                Ok((Some('Z'), _)) => {}
                Ok((c, fc)) => failures.push(format!(
                    "native {native}, crlf {crlf}: `a after the IDE edit is on {c:?}, not Z ({fc} failed collapses)"
                )),
                Err(_) => failures.push(format!("native {native}, crlf {crlf}: panicked")),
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

// ----- Finding 4: Replace mode after a lone regional indicator -----

/// `:help Replace-mode`: Backspace puts back the character the last one typed replaced, and
/// the next character typed replaces the next one. A regional indicator committed on its own
/// (🇩, the first half of a flag) can pair with the one after it (🇺 of 🇺🇸) into one cluster.
/// On main the caret was snapped to that cluster's start when the keys had run, before the
/// 🇩 just typed, so Backspace put the replaced `X` over the `A` before it (`X🇩🇺🇸`), and a
/// character typed next replaced the 🇩 with the 🇺 after it.
#[test]
fn replace_mode_after_a_lone_regional_indicator() {
    let cases: &[(&str, &str, &[&str], &str)] = &[
        ("🇩 then BS", "A¦X🇺🇸", &["R", "=🇩", "<BS><Esc>"], "¦AX🇺🇸"),
        (
            "🇩, 🇪, then BS",
            "A¦X🇺🇸",
            &["R", "=🇩", "=🇪", "<BS><Esc>"],
            "¦AX🇺🇸",
        ),
        (
            "🇩 then y replaces the next",
            "A¦X🇺🇸b",
            &["R", "=🇩", "y<Esc>"],
            "A🇩¦y🇸b",
        ),
        (
            "🇩, y, two BS",
            "A¦X🇺🇸b",
            &["R", "=🇩", "y<BS><BS><Esc>"],
            "¦AX🇺🇸b",
        ),
        ("🇩 then Esc", "A¦X🇺🇸", &["R", "=🇩", "<Esc>"], "A¦🇩🇺🇸"),
        (
            "an accent after the e before R, then BS",
            "e¦bc",
            &["R", "=\u{301}", "<BS><Esc>"],
            "¦ebc",
        ),
        (
            "🇩 after a lone 🇩 before R, then BS",
            "a🇩¦b",
            &["R", "=🇩", "<BS><Esc>"],
            "a¦🇩b",
        ),
        ("🇩 then Esc and u", "A¦X🇺🇸", &["R", "=🇩", "<Esc>u"], "A¦X🇺🇸"),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for (name, before, parts, after) in cases {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut s = setup(native, false)(Sim::new(before));
                run_parts(&mut s, parts);
                (s.state(), s.bad_cursors.clone())
            }));
            match outcome {
                Ok((got, bad)) if got == *after && bad.is_empty() => {}
                Ok((got, bad)) => failures.push(format!(
                    "{name} (native {native}): {parts:?}\n    want {after:?}\n    got  {got:?} {bad:?}"
                )),
                Err(_) => failures.push(format!("{name} (native {native}): {parts:?} panicked")),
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

/// The same as a property: `R` before a flag or a lone regional indicator, then lone
/// regional indicators and letters committed or typed, then as many Backspaces as clusters
/// went in, gives the text back (`:help Replace-mode`), from every place on the line. A
/// character that joins the cluster before where `R` began (🇩 after a lone 🇩) takes one
/// Backspace too, which gives that cluster back as it was.
#[test]
fn replace_mode_lone_regional_indicators_then_backspaces_give_the_text_back() {
    use unicode_segmentation::UnicodeSegmentation;
    let texts = ["AX🇺🇸b\n", "🇺🇸🇫🇷x\n", "a🇩b🇪\n", "xy🇺\n"];
    let inputs: &[&[&str]] = &[
        &["=🇩"],
        &["=🇩", "=🇪"],
        &["=🇩", "y"],
        &["=🇩", "=🇩", "=🇩"],
        &["y", "=🇩", "z"],
        &["=🇩y"],
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for text in texts {
            let line_end = text.find('\n').unwrap_or(text.len());
            let starts: Vec<usize> = text[..line_end]
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .collect();
            for &at in &starts {
                for input in inputs {
                    let typed: String = input
                        .iter()
                        .map(|p| p.strip_prefix('=').unwrap_or(p))
                        .collect();
                    // One Backspace per cluster the typing made in its place, and one for a
                    // cluster before the start that its first character joined (🇩 after a
                    // lone 🇩).
                    let prefix = &text[..at];
                    let clusters = |s: &str| s.graphemes(true).count();
                    let joins = typed.chars().next().is_some_and(|c| {
                        !prefix.is_empty() && clusters(&format!("{prefix}{c}")) == clusters(prefix)
                    });
                    let n = clusters(&format!("{prefix}{typed}")) - clusters(prefix)
                        + usize::from(joins);
                    let mut before = text.to_owned();
                    before.insert(at, '¦');
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut s = setup(native, false)(Sim::new(&before));
                        s.keys("R");
                        run_parts(&mut s, input);
                        s.keys(&"<BS>".repeat(n));
                        s.keys("<Esc>");
                        (s.text.to_string(), s.bad_cursors.clone())
                    }));
                    match outcome {
                        Ok((got, bad)) if got == text && bad.is_empty() => {}
                        Ok((got, bad)) => failures.push(format!(
                            "native {native} {before:?} R {input:?} then {n} BS: got {got:?} {bad:?}"
                        )),
                        Err(_) => {
                            failures.push(format!("native {native} {before:?} R {input:?} panicked"))
                        }
                    }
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
