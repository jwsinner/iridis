//! Hardening batch Z (ADRs 1270-1279): the Vim findings of an independent review of batch U.
//! Each test states the behaviour as Vim documents it, with the `:help` tag; the cases are
//! written for Iridis, not taken from any other project's tests. A key list's `=text` part is
//! text an input method commits.

use super::*;

/// Runs `parts` (keys, or `=text` for an input method's commit) on `before`.
fn run_parts(s: &mut Sim, parts: &[&str]) {
    for p in parts {
        match p.strip_prefix('=') {
            Some(text) => s.commit_text(text),
            None => s.keys(p),
        }
    }
}

type PartsCase = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);

fn parts_failures(cases: &[PartsCase], crlf_too: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for native in [false, true] {
        for crlf in [false, true] {
            if crlf && !crlf_too {
                continue;
            }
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

// ----- Finding 1: Replace mode and a cluster of several characters -----

/// `:help Replace-mode`: each character typed replaces one character, and Backspace puts
/// the replaced one back. A cluster an input method commits (👍🏽, a ZWJ family, a flag,
/// `e` with a combining accent) is one character in the buffer: it replaces one, and one
/// Backspace takes it back. So does a combining mark typed after a character, which joins
/// it. On main each code point replaced a character of its own and pushed its own entry,
/// so Backspace put back the wrong text: `abcdef` became `ef`.
#[test]
fn replace_mode_takes_a_cluster_of_several_characters_as_one() {
    let cases: &[PartsCase] = &[
        (
            "a ZWJ family, then BS",
            "¦abcdef",
            &["R", "=👨\u{200d}👩\u{200d}👧", "<BS><Esc>"],
            "¦abcdef",
        ),
        (
            "a ZWJ family replaces one",
            "¦abcdef",
            &["R", "=👨\u{200d}👩\u{200d}👧", "<Esc>"],
            "¦👨\u{200d}👩\u{200d}👧bcdef",
        ),
        (
            "a skin tone, BS twice",
            "a¦b",
            &["R", "=👍🏽", "<BS><BS><Esc>"],
            "¦ab",
        ),
        (
            "a flag, then BS",
            "¦abc",
            &["R", "=🇩🇪", "<BS><Esc>"],
            "¦abc",
        ),
        (
            "a flag replaces one",
            "¦abc",
            &["R", "=🇩🇪", "<Esc>"],
            "¦🇩🇪bc",
        ),
        (
            "e and an accent replace one",
            "¦abc",
            &["R", "=e\u{301}", "<Esc>"],
            "¦e\u{301}bc",
        ),
        (
            "e, an accent and x, BS twice",
            "¦abc",
            &["R", "=e\u{301}x", "<BS><BS><Esc>"],
            "¦abc",
        ),
        (
            "an accent typed after x joins it",
            "¦abc",
            &["Rx\u{301}<Esc>"],
            "¦x\u{301}bc",
        ),
        (
            "an accent typed, then BS",
            "¦abc",
            &["Rx\u{301}<BS><Esc>"],
            "¦abc",
        ),
        (
            "an accent committed after a typed x",
            "¦abc",
            &["Rx", "=\u{301}", "<BS><Esc>"],
            "¦abc",
        ),
        (
            "past the line end",
            "a¦b",
            &["R", "=x👍🏽", "<BS><BS><Esc>"],
            "¦ab",
        ),
        (
            "past the line end, one BS",
            "a¦b",
            &["R", "=x👍🏽", "<BS><Esc>"],
            "a¦x",
        ),
        (
            "then . on the next line",
            "¦abc\nabc",
            &["R", "=👍🏽", "<Esc>j0."],
            "👍🏽bc\n¦👍🏽bc",
        ),
    ];
    let failures = parts_failures(cases, true);
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The same as a property over hard texts: `R`, then clusters committed or typed, then as
/// many Backspaces as clusters went in, gives the text back (`:help Replace-mode`), from
/// every place on the first line.
#[test]
fn replace_mode_then_as_many_backspaces_gives_the_text_back() {
    use unicode_segmentation::UnicodeSegmentation;
    let texts = [
        "abcdef\nxy",
        "e\u{301}\u{302}zq\n",
        "👨\u{200d}👩\u{200d}👧 ab\n",
        "🇩🇪🇫🇷x\n",
        "漢字ab",
        "a\r\nb",
    ];
    // Each a list of what goes in: `=…` committed, else typed keys.
    let inputs: &[&[&str]] = &[
        &["=👨\u{200d}👩\u{200d}👧"],
        &["=👍🏽", "=x"],
        &["=🇩🇪🇫🇷"],
        &["=e\u{301}"],
        &["e\u{301}"],
        &["x", "=\u{301}", "y"],
        &["=漢字", "z"],
        &["=a👍🏽b"],
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for text in texts {
            let line_end = text.find(['\r', '\n']).unwrap_or(text.len());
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
                    let n = typed.graphemes(true).count();
                    let mut before = text.to_owned();
                    before.insert(at, '¦');
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let mut s = Sim::new(&before);
                        if native {
                            s = s.native();
                        }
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

// ----- Finding 2: own and passed-over edits in one run -----

/// `:help mark-motions`: a mark stays on its character when text changes elsewhere. `.`
/// of `cw` is one run with the engine's edits and a collapse into one undo step, whose
/// undos and edit the adapter passes over. On main the adapter took the events in the wrong
/// order (all to pass over first, then its own), so marks followed the collapse's undo
/// instead of the change: mark `a` drifted into the middle of 漢.
#[test]
fn marks_after_dot_of_cw_in_a_file_with_a_collapse() {
    let cases: &[PartsCase] = &[
        (
            "cw then w.",
            "¦a b\n漢",
            &["jmagg0cwxy<Esc>w.`a"],
            "xy xy\n¦漢",
        ),
        (
            "cw then w. then d`a",
            "¦a b\n漢",
            &["jmagg0cwxy<Esc>w.d`a"],
            "xy x¦漢",
        ),
        (
            "cw with a break typed",
            "¦a b\n漢",
            &["jmagg0cwx<CR>y<Esc>w.`a"],
            "x\ny x\ny\n¦漢",
        ),
        (
            "ciw, then . twice",
            "¦ab cd ef\n漢",
            &["jmagg0ciwxy<Esc>w.w.`a"],
            "xy xy xy\n¦漢",
        ),
    ];
    let failures = parts_failures(cases, true);
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Finding 3: an input method's commit next to matching text -----

/// `:help .` and `:help i`: `.` and a count repeat what was typed, also what an input
/// method committed. gpui-base reports a commit as one edit over the whole text, and the
/// adapter narrows it to what changed (ADR 1229). Where the committed text matches the text
/// after the caret (`é` before `é`, `ab` before `a`, `t` before `tea`) the longest common
/// prefix put the insertion right of the caret, the session took it for an IDE edit after
/// its typing, and `.` and the count put in nothing.
#[test]
fn dot_and_counts_after_a_commit_next_to_matching_text() {
    let cases: &[PartsCase] = &[
        (
            "é before é, then j.",
            "¦aé\naé",
            &["li", "=é", "<Esc>j0l."],
            "aéé\na¦éé",
        ),
        (
            "ab before ay, a count",
            "¦xay",
            &["l3i", "=ab", "<Esc>"],
            "xababa¦bay",
        ),
        (
            "t before tea, then j.",
            "¦the tea\nthe tea",
            &["4li", "=t", "<Esc>j."],
            "the ttea\nthe ¦ttea",
        ),
        (
            "a after aaa, then j.",
            "¦aaa\naaa",
            &["A", "=a", "<Esc>j."],
            "aaaa\naaa¦a",
        ),
        (
            "a before aaa, a count",
            "¦aaa",
            &["2i", "=a", "<Esc>"],
            "a¦aaaa",
        ),
        (
            "é before é, then . before x",
            "¦aé\nax",
            &["li", "=é", "<Esc>j0l."],
            "aéé\na¦éx",
        ),
        (
            "t before tea, then . before sea",
            "¦the tea\nthe sea",
            &["4li", "=t", "<Esc>j."],
            "the ttea\nthe ¦tsea",
        ),
        (
            "typed a before a, then . before x",
            "¦ab\nxy",
            &["ia<Esc>j0."],
            "aab\n¦axy",
        ),
        (
            "typed t before tea, then . before sea",
            "¦the tea\nthe sea",
            &["4lit<Esc>j."],
            "the ttea\nthe ¦tsea",
        ),
        (
            "漢 between 漢s, then j.",
            "¦漢漢\n漢漢",
            &["li", "=漢", "<Esc>j0l."],
            "漢漢漢\n漢¦漢漢",
        ),
    ];
    let failures = parts_failures(cases, true);
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
