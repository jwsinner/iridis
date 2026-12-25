//! Hardening batch R (ADRs 1190-1199): the text-model and Vim findings of an independent
//! review, and three standing defences: every case table again on CRLF text, random keys
//! over hard texts, and a caret check after every step (`Sim::check_cursor`). Each test
//! states the behaviour as Vim documents it, with the `:help` tag; the cases are written for
//! Iridis, not taken from any other project's tests.

use super::*;

/// Runs `cases` on a CRLF copy of each text: the result must be the CRLF copy of the LF
/// result, with no bare `\n` and no `\r` left inside a line. Returns the failures.
pub(super) fn crlf_failures(
    cases: &[Case],
    setup: &dyn Fn(Sim) -> Sim,
    label: &str,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (name, before, keys, after) in cases {
        let crlf_before = before.replace('\n', "\r\n");
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut s = setup(Sim::new(&crlf_before)).crlf();
            s.keys(keys);
            (s.state(), s.text.to_string(), s.bad_cursors.clone())
        }));
        let Ok((got, text, bad)) = outcome else {
            failures.push(format!("{label} {name}: {keys:?} panicked"));
            continue;
        };
        let want = after.replace('\n', "\r\n");
        let b = text.as_bytes();
        let bare = (0..b.len()).any(|i| b[i] == b'\n' && (i == 0 || b[i - 1] != b'\r'));
        let lone = (0..b.len()).any(|i| b[i] == b'\r' && b.get(i + 1) != Some(&b'\n'));
        if got != want || bare || lone || !bad.is_empty() {
            failures.push(format!(
                "{label} {name}: {keys:?}\n    want {want:?}\n    got  {got:?}{}",
                if bad.is_empty() {
                    String::new()
                } else {
                    format!("\n    {}", bad.join("; "))
                }
            ));
        }
    }
    failures
}

// ----- Finding 1: Esc after a combining mark or an emoji modifier -----

/// `:help i_<Esc>`: leaving insert mode moves the cursor one character back, and a
/// character with its composing characters is one character (`:help mbyte-combining`). The
/// cursor lands on the whole cluster, so the next `x`, `h`, `~` or `i` works on it.
#[test]
fn leaving_insert_mode_steps_back_over_a_whole_cluster() {
    let cases: &[Case] = &[
        (
            "A<Esc> after a decomposed é",
            "¦xe\u{301}",
            "A<Esc>",
            "x¦e\u{301}",
        ),
        ("then x", "¦xe\u{301}", "A<Esc>x", "¦x"),
        ("then h", "¦xe\u{301}", "A<Esc>h", "¦xe\u{301}"),
        ("then ~", "¦xe\u{301}", "A<Esc>~", "x¦E\u{301}"),
        ("then i", "¦xe\u{301}", "A<Esc>i!<Esc>", "x¦!e\u{301}"),
        ("A<Esc>x after a skin tone", "¦ab👍🏽", "A<Esc>x", "a¦b"),
        ("a typed é", "¦x", "Ae\u{301}<Esc>", "x¦e\u{301}"),
        (
            "3A with a typed é",
            "¦x",
            "3Ae\u{301}<Esc>",
            "xe\u{301}e\u{301}¦e\u{301}",
        ),
        (
            "multi: . of it",
            "¦x\ny",
            "Ae\u{301}<Esc>j.",
            "xe\u{301}\ny¦e\u{301}",
        ),
    ];
    run_cases(cases, &plain);
    run_cases(cases, &Sim::native);
}

// ----- Finding 3: positions between `\r` and `\n` -----

/// `:help v_d`, `:help v_y`, `:help ip`, `:help <Space>`, `:help E`: on an empty line of a
/// CRLF file each command does what it does in an LF file, and the cursor never rests
/// between `\r` and `\n`.
const CRLF_EMPTY_LINES: &[Case] = &[
    ("vd on an empty line", "ab\n¦\ncd", "vd", "ab\n¦cd"),
    (
        "vy then $p on an empty line",
        "ab\n¦\ncd",
        "vy$p",
        "ab\n¦\n\ncd",
    ),
    (
        "yl then vp on an empty line",
        "ab\n¦\ncd",
        "ylvp",
        "ab\n¦\ncd <VISUAL>",
    ),
    ("vipy on an empty line", "a\n¦\nb", "vipy", "a\n¦\nb"),
    ("multi: vipy then x", "a\n¦\nb", "vipyx", "a\n¦\nb"),
    ("multi: vipy then i!", "a\n¦\nb", "vipyi!<Esc>", "a\n¦!\nb"),
    ("multi: vipy then dw", "a\n¦\nb", "vipydw", "a\n¦b"),
    ("E from an empty line", "a\n¦\nb", "E", "a\n\n¦b"),
    ("W from an empty line", "a\n¦\nb", "W", "a\n\n¦b"),
    ("<BS> onto an empty line", "a\n\n¦b", "<BS>", "a\n¦\nb"),
    ("l on an empty line", "a\n¦\nb", "l", "a\n¦\nb"),
    ("vjd from an empty line", "a\n¦\nbc\nd", "vjd", "a\n¦c\nd"),
    ("v$y then P", "¦ab\ncd", "v$yP", "¦ab\nab\ncd"),
    ("viw on an empty line, then d", "a\n¦\nb", "viwd", "a\n¦b"),
    ("vap then d", "a\n\n¦b\n\nc", "vapd", "a\n\n¦c"),
];

#[test]
fn crlf_empty_lines_are_one_line_break() {
    run_cases(CRLF_EMPTY_LINES, &plain);
    let mut f = crlf_failures(CRLF_EMPTY_LINES, &plain, "engine");
    f.extend(crlf_failures(CRLF_EMPTY_LINES, &Sim::native, "native"));
    assert!(f.is_empty(), "{} failed:\n{}", f.len(), f.join("\n"));
    // `:help <Space>` (`<Space>` is the leader too: it moves once the leader's mapping
    // timeout passes).
    for (text, want) in [("a\n¦\nb", "a\n\n¦b"), ("a\r\n¦\r\nb", "a\r\n\r\n¦b")] {
        let mut s = Sim::new(text);
        if text.contains('\r') {
            s = s.crlf();
        }
        s.keys("<Space>");
        s.vim.timeout();
        s.run();
        assert_eq!(s.state(), want);
        assert!(s.bad_cursors.is_empty(), "{:?}", s.bad_cursors);
    }
}

// ----- Finding 4: insert-mode deletes at a line start -----

/// `:help i_CTRL-W`, `:help i_CTRL-U`, `:help i_CTRL-H`: at the start of a line each joins
/// it to the line above (with `'backspace'` including `eol`): the whole line break goes, a
/// CRLF too.
const INSERT_DELETES_AT_LINE_START: &[Case] = &[
    ("i<C-w> at a line start", "ab\n¦cd", "i<C-w><Esc>", "a¦bcd"),
    ("i<C-u> at a line start", "ab\n¦cd", "i<C-u><Esc>", "a¦bcd"),
    ("i<C-h> at a line start", "ab\n¦cd", "i<C-h><Esc>", "a¦bcd"),
    ("i<BS> at a line start", "ab\n¦cd", "i<BS><Esc>", "a¦bcd"),
    (
        "i<C-w> after an empty line",
        "ab\n\n¦cd",
        "i<C-w><Esc>",
        "ab\n¦cd",
    ),
];

#[test]
fn insert_deletes_at_a_line_start_take_the_whole_break() {
    run_cases(INSERT_DELETES_AT_LINE_START, &plain);
    let mut f = crlf_failures(INSERT_DELETES_AT_LINE_START, &plain, "engine");
    f.extend(crlf_failures(
        INSERT_DELETES_AT_LINE_START,
        &Sim::native,
        "native",
    ));
    assert!(f.is_empty(), "{} failed:\n{}", f.len(), f.join("\n"));
}

// ----- Finding 5: a linewise put after a last line with no line break -----

/// `:help linewise-register`, `:help p`, `:help :y`, `:help :d`, `:help gp`: a linewise put
/// after a last line with no line break adds one before the text, and the text's own final
/// break goes: in a CRLF file all of `\r\n`, no `\r` left behind.
const PUT_AFTER_THE_LAST_LINE: &[Case] = &[
    ("multi: ddp", "¦a\nb", "ddp", "b\n¦a"),
    ("yj, G, p", "¦a\nb\nc", "yjGp", "a\nb\nc\n¦a\nb"),
    ("Vy, j, p", "¦a\nb", "Vyjp", "a\nb\n¦a"),
    (":y then p", "¦a\nb", ":y<CR>jp", "a\nb\n¦a"),
    (":d then gp", "¦a\nb", ":d<CR>gp", "b\na¦"),
    ("2p", "¦a\nb", "yyj2p", "a\nb\n¦a\na"),
];

#[test]
fn a_linewise_put_after_the_last_line_leaves_no_cr() {
    run_cases(PUT_AFTER_THE_LAST_LINE, &plain);
    let mut f = crlf_failures(PUT_AFTER_THE_LAST_LINE, &plain, "engine");
    f.extend(crlf_failures(
        PUT_AFTER_THE_LAST_LINE,
        &Sim::native,
        "native",
    ));
    assert!(f.is_empty(), "{} failed:\n{}", f.len(), f.join("\n"));
}

// ----- Finding 2: the line-ending check and an edit ending in a line break -----

/// `:help =`: reindenting lines of a CRLF file keeps every line break CRLF, the last one
/// of the span included (the line-ending check used to miss a `\n` the diff took for
/// unchanged).
const REINDENT: &[Case] = &[
    (
        "=G",
        "¦defmodule A do\ndef a do\nx\nend\nend",
        "=G",
        "¦defmodule A do\n  def a do\n    x\n  end\nend",
    ),
    ("== on one line", "a do\n¦x\nend", "==", "a do\n  ¦x\nend"),
];

#[test]
fn reindenting_a_crlf_file_keeps_crlf() {
    run_cases(REINDENT, &|s| s.elixir(false));
    let f = crlf_failures(REINDENT, &|s| s.elixir(false), "engine");
    assert!(f.is_empty(), "{} failed:\n{}", f.len(), f.join("\n"));
}

// ----- Finding 7: a recursive macro that never fails -----

/// `:help recursive_mapping` and `:help CTRL-C`: a macro that calls itself and never fails
/// runs until it is interrupted. Iridis stops it at its step cap: the rest of the replay is
/// dropped, its changes are one undo step, an error says so, and the keys typed next work.
#[test]
fn a_runaway_macro_stops_and_gives_the_keys_back() {
    let mut s = Sim::new("¦abc\ndef");
    s.keys("qaqqar-@aq@a");
    assert!(
        s.steps > MAX_STEPS,
        "the macro ran to the step cap ({} steps)",
        s.steps
    );
    assert!(
        s.errors.iter().any(|e| e.contains("stopped")),
        "an error says the macro was stopped: {:?}",
        s.errors
    );
    assert!(
        s.vim.macro_group.is_none(),
        "the run's undo group is closed"
    );
    assert!(
        s.vim.queue.is_empty(),
        "nothing of the replay is left queued"
    );
    s.keys("<Esc><Esc>xj");
    assert!(
        s.steps < 100,
        "the typed keys ran at once ({} steps)",
        s.steps
    );
    assert_eq!(s.state(), "bc\n¦def");
    assert_eq!(s.failed_collapses, 0);
}

/// `:help CTRL-C`: a typed Esc or Ctrl+C while a macro's keys are still queued interrupts
/// it; the keys it had left are dropped, and the run's changes are one undo step.
#[test]
fn esc_or_ctrl_c_interrupts_a_running_macro() {
    for stop in ["<Esc>", "<C-c>"] {
        let mut s = Sim::new("¦a\nb\nc\nd\ne");
        s.keys("qaA!<Esc>jq");
        // `4@a` queued, then interrupted after a few steps (the app runs a replay in
        // slices when it is long).
        s.vim.feed(Key::ch('4'));
        s.vim.feed(Key::ch('@'));
        s.vim.feed(Key::ch('a'));
        for _ in 0..6 {
            s.step_once();
        }
        let stop_keys = keys::parse(stop, s.vim.leader()).unwrap_or_default();
        for k in stop_keys {
            s.vim.feed(k);
        }
        s.run();
        let text = s.text.to_string();
        assert!(
            text.matches('!').count() < 5,
            "{stop}: the replay stopped early: {text:?}"
        );
        assert!(s.vim.queue.is_empty(), "{stop}: nothing left queued");
        assert!(
            s.vim.macro_group.is_none(),
            "{stop}: the undo group is closed"
        );
        s.keys("u");
        assert_eq!(
            s.text.to_string(),
            "a!\nb\nc\nd\ne",
            "{stop}: one u takes the interrupted run back"
        );
    }
}

// ----- Finding 8: Backspace in Replace mode -----

/// `:help R` and `:help mbyte-combining`: in Replace mode, `<BS>` puts back the character
/// it replaced, composing characters and all.
#[test]
fn replace_mode_backspace_puts_back_the_whole_cluster() {
    let cases: &[Case] = &[
        (
            "R over a decomposed é, then BS",
            "¦e\u{301}x",
            "Rz<BS><Esc>",
            "¦e\u{301}x",
        ),
        ("R over a skin tone, then BS", "¦👍🏽x", "Rz<BS><Esc>", "¦👍🏽x"),
        (
            "R over two, BS twice",
            "¦e\u{301}👍🏽x",
            "Rzz<BS><BS><Esc>",
            "¦e\u{301}👍🏽x",
        ),
    ];
    run_cases(cases, &plain);
}

// ----- Findings 9 and 11: `r` and `p` work on clusters -----

/// `:help v_r` replaces every character of the selection, a cluster being one character;
/// `:help r` with a count leaves the cursor on the last replaced character; `:help p` puts
/// the cursor on the last character put; `:help ~` stays on the last character of the line.
#[test]
fn replace_put_and_case_work_on_clusters() {
    let cases: &[Case] = &[
        (
            "vr- on a ZWJ family",
            "¦👨\u{200d}👩\u{200d}👧x",
            "vr-",
            "¦-x",
        ),
        ("vlr- over a decomposed é", "¦e\u{301}xy", "vlr-", "¦--y"),
        ("v$r- over a flag", "¦🇩🇪x\ny", "v$r-", "¦--\ny"),
        (
            "yl then p of a decomposed é",
            "¦e\u{301}x",
            "ylp",
            "e\u{301}¦e\u{301}x",
        ),
        ("yl then P of a skin tone", "¦👍🏽x", "ylP", "¦👍🏽👍🏽x"),
        ("2r with a regional indicator", "¦abc", "2r🇩", "¦🇩🇩c"),
        (
            "~ on a decomposed é at the end",
            "x¦e\u{301}",
            "~",
            "x¦E\u{301}",
        ),
    ];
    run_cases(cases, &plain);
}

// ----- Finding 13: `gv` after an edit -----

/// `:help gv` reselects the last selection; like a mark, it moves with the edits made since
/// (`:help mark-motions`), so it never points into the middle of a character.
#[test]
fn gv_after_an_edit_follows_the_text() {
    let cases: &[Case] = &[
        (
            "multi: gv after deleting before it",
            "xxx¦é",
            "v<Esc>0xgv",
            "xx¦é <VISUAL>",
        ),
        (
            "multi: gv after inserting before it",
            "a¦é\nb",
            "vl<Esc>0i漢<Esc>gv",
            "漢a¦é\nb <VISUAL>",
        ),
        (
            "multi: gv after deleting it",
            "a\n¦é\nb",
            "v<Esc>ddgv",
            "a\n¦b <VISUAL>",
        ),
    ];
    run_cases(cases, &plain);
}

// ----- Standing defence: every case table on CRLF text -----

/// Every case table runs again on a CRLF copy of its text, with the editor's line-ending
/// check (ADR 1112): the result must be the CRLF copy of the LF result, with no lone `\r` and
/// no bare `\n` (hardening R, ADR 1194). Cases that count bytes or match line breaks
/// themselves are listed in `LF_ONLY` with the reason.
#[test]
fn every_case_table_gives_the_same_result_on_crlf_text() {
    // (case name, why the CRLF result differs by design)
    const LF_ONLY: &[(&str, &str)] = &[];
    let skip = |c: &&Case| !LF_ONLY.iter().any(|(n, _)| *n == c.0);
    // As `native_typing`: Enter, Tab and the arrows are the editor's own there.
    let editor_keys = [
        "Enter keeps the indent",
        "Tab inserts spaces",
        "left arrow in insert",
    ];
    let native_insert: Vec<Case> = INSERT
        .iter()
        .filter(|c| !editor_keys.contains(&c.0))
        .copied()
        .collect();
    type Table<'a> = (&'a str, &'a [Case], &'a dyn Fn(Sim) -> Sim);
    let tables: &[Table] = &[
        ("motions", MOTIONS, &plain),
        ("operators", OPERATORS, &plain),
        ("insert", INSERT, &plain),
        ("dot", DOT, &plain),
        ("objects", OBJECTS, &|s| s.elixir(false)),
        ("elixir", ELIXIR, &|s| s.elixir(false)),
        ("elixir tree", ELIXIR, &|s| s.elixir(true)),
        ("elixir tree only", ELIXIR_TREE_ONLY, &|s| s.elixir(true)),
        ("visual", VISUAL, &plain),
        ("undo", UNDO, &plain),
        ("ex", EX, &plain),
        ("macros", MACROS, &plain),
        ("native insert", &native_insert, &Sim::native),
        ("native dot", DOT, &Sim::native),
        ("native undo", UNDO, &Sim::native),
        ("native macros", MACROS, &Sim::native),
    ];
    let mut failures = Vec::new();
    let mut n = 0;
    for (label, cases, setup) in tables.iter() {
        let cases: Vec<Case> = cases.iter().filter(skip).copied().collect();
        n += cases.len();
        failures.extend(crlf_failures(&cases, setup, label));
    }
    assert!(
        failures.is_empty(),
        "{} of {n} CRLF runs failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// ----- Standing defence: random keys over hard texts -----

/// A small fixed-seed generator (xorshift64*), so a failure names its seed and reproduces.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub(super) fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[(self.next() % of.len() as u64) as usize]
    }
}

/// Random Vim keys over texts with CRLF, lone CRs, combining marks, ZWJ sequences, flags, a
/// 161-byte cluster and an empty buffer never panic; no step leaves the caret inside a
/// character, and when the keys have run it is on a grapheme boundary, never between `\r`
/// and `\n` (hardening R, ADR 1194).
#[test]
fn random_keys_over_hard_texts_never_panic_or_split_a_cluster() {
    let long: String = std::iter::once('e')
        .chain(std::iter::repeat_n('\u{301}', 80))
        .collect();
    let texts: Vec<String> = vec![
        String::new(),
        "ab\r\n\r\ncd\r\n  ef\r\n".into(),
        "a\rb\r\r\nc\n\rd".into(),
        "xe\u{301}y\ne\u{301}\u{302}z\n".into(),
        "👨\u{200d}👩\u{200d}👧 ab\n👍🏽x👍🏽\n".into(),
        "🇩🇪🇫🇷🇩 x\n🇺🇸\n".into(),
        format!("a{long}b\n{long}\n"),
        "漢字\tab\r\n e\u{301}(x)\r\n\r\n".into(),
    ];
    let keys: &[&str] = &[
        "h",
        "l",
        "j",
        "k",
        "w",
        "b",
        "e",
        "E",
        "W",
        "B",
        "ge",
        "0",
        "$",
        "^",
        "gg",
        "G",
        "x",
        "X",
        "dd",
        "yy",
        "p",
        "P",
        "gp",
        "u",
        "<C-r>",
        ".",
        "~",
        "r-",
        "2r🇩",
        "J",
        "gJ",
        "v",
        "V",
        "<C-v>",
        "<Esc>",
        "iab<Esc>",
        "ae\u{301}<Esc>",
        "A👍🏽<Esc>",
        "3A🇫<Esc>",
        "o<Esc>",
        "Ox<CR>y<Esc>",
        "cwz<Esc>",
        "ciwq<Esc>",
        "diw",
        "dap",
        "vipd",
        "vipy",
        "yl",
        "ylp",
        "<Space>",
        "<BS>",
        "%",
        "gv",
        "gU$",
        "Rz<BS>é<Esc>",
        "s!<Esc>",
        "S<Esc>",
        "C<Esc>",
        "D",
        "I-<Esc>",
        "3x",
        "i<C-w><Esc>",
        "i<C-u><Esc>",
        "i<C-h><Esc>",
        "a<CR><Esc>",
        ">>",
        "<<",
        "vr-",
        "v$p",
        "Vp",
        "xp",
        "ddp",
        "yjGp",
        ":y<CR>",
        ":d<CR>",
        "*",
        "n",
        "/b<CR>",
        "fx",
        "tx",
        ";",
        "ylvp",
        "vd",
        "vy",
        "vjd",
        "viwd",
        "<C-v>jd",
        "<C-v>jIz<Esc>",
        "<C-v>j$Az<Esc>",
        "i<Left>q<Esc>",
        "a<Right><Right>w<Esc>",
        "di(",
        "ci(z<Esc>",
        "yiwP",
        "5l",
        "3j",
        "dw",
        "de",
        "db",
        "d$",
        "d0",
        "cc<Esc>",
        ":s/a/x/g<CR>",
        "=j",
        "J.",
        "gUiw",
        "g~~",
        "<C-a>",
        // Hardening U (ADR 1220): Backspace past the insert's start then `.`, and IDE
        // edits landing between keys (`!`, see `outside` below), also mid-insert.
        "i<BS>y<Esc>",
        "a<BS><BS>z<Esc>",
        "i<BS>y<Esc>j.",
        "ox<Esc>k.",
        "3oq<Esc>",
        "Rx<CR><BS><Esc>",
        "!above",
        "!indent",
        "!shrink",
        "!reload",
        "!caret-line",
        "i",
        "a",
        "o",
        "y",
        "<CR>",
        "<Esc>",
        // Hardening Z (ADRs 1270, 1272): an input method's commits (`⌨`, see below) of
        // clusters of several characters, in Replace mode too, and next to matching text.
        "R",
        "⌨👨\u{200d}👩\u{200d}👧",
        "⌨👍🏽",
        "⌨🇩🇪",
        "⌨e\u{301}",
        "⌨漢字",
        "⌨é",
        "⌨a",
        "Rx\u{301}<BS><Esc>",
        "R🇫🇷<BS>",
        // Hardening AB (ADRs 1290-1293): IDE actions that move the caret (`]d`, landing at
        // the end of the update as in the app) in a long run cut into slices, the engine's
        // undo and redo inside a macro, and lone regional indicators in Replace mode.
        "]d",
        "qa]dxq",
        "qaj]dA!<Esc>q",
        "20@a",
        "qaxuq",
        "qauAab<Esc>q",
        "qaiz<C-o>uy<Esc>q",
        "qax<C-r>q",
        "2@a",
        "3u",
        "⌨🇩",
        "⌨🇺",
        "⌨\u{301}",
        "R⌨",
        // Hardening AE (ADRs 1320-1322): caret moves inside Replace sessions (`◀`: the move,
        // then, in Replace mode, a Backspace that must only move; see below), Replace mode's
        // `<C-w>` and `<C-u>`, and `<C-o>` with undo in insert and Replace mode, then `.`.
        "◀<Right>",
        "◀<Left>",
        "◀<End>",
        "◀<Home>",
        "◀<Down>",
        "◀<Up>",
        "◀<C-o>l",
        "◀<C-o>u",
        "◀click",
        "RXY",
        "<C-w>",
        "<C-u>",
        "R<C-o>l",
        "Ac<C-o>ud<Esc>j.",
        "RX<C-o>uY<Esc>j.",
        "qaiz<C-o>xy<Esc>q",
        // Hardening AH (ADRs 1350-1357): `<C-o>` commands that end at the line's end, `:` and
        // `/` after `<C-o>` run and left, commands that start their own insert, a count on
        // `R`, an input method's commit right after `<C-o>`'s command (`…⌨text`), and `.`
        // and a macro after `<C-o>`.
        "iq<C-o>D",
        "aq<C-o>dw",
        "i<C-o>x",
        "A<C-o>$",
        "iq<C-o>p",
        "Aq<C-o>P",
        "R<C-o>p",
        "A<C-o>h",
        "A<C-o>j",
        "i<C-o>~",
        "ia<C-o>:s/a/Q/<CR>x<Esc>",
        "ia<C-o>/b<CR>x<Esc>",
        "i<C-o>:<Esc>",
        "R<C-o>/x<Esc>",
        "ia<C-o>oz<Esc>",
        "i<C-o>Az<Esc>",
        "Ra<C-o>cwz<Esc>",
        "3Rab<Esc>",
        "2Rq<CR>z<Esc>",
        "3Rx<C-o>l<Esc>j.",
        "ia<C-o>l⌨é",
        "R<C-o>h⌨🇩",
        "iq<C-o>u⌨e\u{301}",
        "i<C-o>.",
        "i<C-o>@a",
        "iX<C-o>3l<Esc>\".p",
        "R",
        "<C-o>",
        // Hardening AL (ADRs 1390-1395): `.` of `R` on another line, a change that came back
        // to its start, a put of lines after `<C-o>`, macros with inserts and `<C-o>` run
        // from `<C-o>`, marks after a count, a mapped action after `<C-o>`.
        "Rab<Esc>j0.",
        "2Rab<CR><Esc>.",
        "2Rab<CR><Esc>j.",
        "ia<BS>b<BS><Esc>u",
        "Rx<BS>y<BS><Esc>u",
        "vjy$a<C-o>pZ<Esc>",
        "vjyi<C-o>P",
        "qaix<C-o>ly<Esc>q",
        "qaix<Esc>q",
        "iQ<C-o>@aZ<Esc>",
        "RQ<C-o>2@a",
        "3iab<Esc>`.",
        "3Rab<Esc>`^",
        "i<C-o>gd",
        // Hardening AO (ADRs 1420-1424): Backspaces the editor joins past a change's start,
        // a macro that comes back to its start, `@:` in a macro, `<C-o>` commands that stay
        // in the tab, `u` at a line's end.
        "Aa<BS><BS>y<Esc>u",
        "ab<BS><BS><BS>c<Esc>",
        "qaxPxq",
        "qa@:xq",
        "@:",
        "ia<C-o>:w<CR>",
        "Az<Esc>u",
        // The tab turns read-only, or back (`ro`): while it is, no key changes the text.
        "ro",
    ];
    // An IDE edit (a format, a reload, a code action), in the file's own line ending as
    // those edits arrive.
    let outside =
        |what: &str, t: &str, caret: usize, nl: &str| -> (std::ops::Range<usize>, String) {
            use unicode_segmentation::UnicodeSegmentation;
            match what {
                "!above" => (0..0, format!("z = 1{nl}")),
                "!indent" => (0..0, "  ".to_owned()),
                "!shrink" => (
                    0..t.graphemes(true).next().map_or(0, str::len),
                    String::new(),
                ),
                "!reload" => (t.len()..t.len(), format!("{nl}tail")),
                _ => {
                    let c = caret.min(t.len());
                    let ls = t[..t.floor_char_boundary(c)]
                        .rfind('\n')
                        .map_or(0, |i| i + 1);
                    (ls..ls, "q".to_owned())
                }
            }
        };
    let run = |text: &str, native: bool, crlf: bool, seq: &[&str]| -> Result<(), String> {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut s = Sim::new(&format!("¦{text}"));
            if native {
                s = s.native();
            }
            if crlf {
                s = s.crlf();
            }
            // `]d`'s caret move is deferred to the end of the update, and native runs are cut
            // into slices of 5 steps, as a long run is in the app (ADR 1290).
            s.jump_action = Some("NextDiagnostic");
            if native {
                s.slice = Some(5);
            }
            for (i, k) in seq.iter().enumerate() {
                let (ro, was) = (s.read_only, s.text.clone());
                if *k == "ro" {
                    s.read_only = !s.read_only;
                    continue;
                }
                if k.starts_with('!') {
                    let nl = if crlf { "\r\n" } else { "\n" };
                    let (r, t) = outside(k, &s.text.to_string(), s.cursor, nl);
                    s.outside_edit(r, &t);
                } else if let Some(mv) = k.strip_prefix('◀') {
                    // A caret move; in Replace mode it starts a new insert point, before which
                    // Backspace only moves (`:help ins-special-special`, ADR 1320).
                    // Right after `<C-r>`, the move's key is the register's name instead.
                    let replace =
                        s.vim.mode() == Mode::Replace && (i == 0 || seq[i - 1] != "<C-r>");
                    if mv == "click" {
                        // A click at the start of the next line, or of the text.
                        let t = s.text.to_string();
                        let c = s.cursor.min(t.len());
                        let at = t[c..].find('\n').map_or(0, |i| c + i + 1);
                        s.click(if at >= t.len() { 0 } else { at });
                    } else {
                        s.keys(mv);
                    }
                    if replace && s.vim.mode() == Mode::Replace {
                        let before = s.text.clone();
                        s.keys("<BS>");
                        if s.text != before {
                            return Err(format!(
                                "after key {i} {k:?}: Backspace after the move changed {:?} to {:?}",
                                before.to_string(),
                                s.text.to_string()
                            ));
                        }
                    }
                } else if let Some(text) = k.strip_prefix('⌨') {
                    s.commit_text(text);
                } else if let Some(rest) = k.strip_prefix("R⌨") {
                    // `R`, then a lone regional indicator committed on its own (ADR 1293).
                    s.keys("R");
                    s.commit_text(if rest.is_empty() { "🇩" } else { rest });
                } else if let Some((typed, text)) = k.split_once('⌨') {
                    // Keys, then an input method's commit right after them (ADR 1352).
                    s.keys(typed);
                    s.commit_text(text);
                } else {
                    s.keys(k);
                }
                if !s.bad_cursors.is_empty() {
                    return Err(format!("after key {i} {k:?}: {}", s.bad_cursors[0]));
                }
                // A read-only tab: no key changes it (hardening AO, ADR 1421).
                if ro && !k.starts_with('!') && s.text != was {
                    return Err(format!(
                        "after key {i} {k:?}: the read-only text changed from {:?} to {:?}",
                        was.to_string(),
                        s.text.to_string()
                    ));
                }
                // The badge says `(INSERT)` only while a `<C-o>` command runs, with the insert
                // it goes back to (hardening AH, ADR 1353).
                if s.vim.status().mode == "(INSERT)" && s.vim.insert.is_none() {
                    return Err(format!("after key {i} {k:?}: (INSERT) with no insert"));
                }
                // One counted `<C-o>` end marker for each in the queue (hardening AL, ADR
                // 1393).
                let markers = s
                    .vim
                    .queue
                    .iter()
                    .filter(|q| q.key == super::super::insert::CTRL_O_END)
                    .count();
                if s.vim.ctrl_o_frames.len() != markers {
                    return Err(format!(
                        "after key {i} {k:?}: {} counted end markers, {markers} queued",
                        s.vim.ctrl_o_frames.len()
                    ));
                }
                // The adapter's count of the editor's undo steps is never high: a collapse
                // then undoes no step from before the change (hardening AO, ADR 1420). It is
                // low by at most the edits it counted as joined.
                let (counted, joined) = s.counted.counts();
                let truth = s.undo.len() as i64;
                if counted > truth || truth - counted > joined as i64 {
                    return Err(format!(
                        "after key {i} {k:?}: {counted} undo steps counted ({joined} joined), {truth} in the editor"
                    ));
                }
            }
            Ok(())
        }));
        match outcome {
            Ok(r) => r,
            Err(p) => Err(format!(
                "panicked: {}",
                p.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default()
            )),
        }
    };
    let mut failures = Vec::new();
    for seed in 1..=24u64 {
        for native in [false, true] {
            for (ti, text) in texts.iter().enumerate() {
                let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ ti as u64 ^ 1);
                let mut seq: Vec<&str> = (0..40).map(|_| rng.pick(keys)).collect();
                let crlf = text.contains("\r\n") && !text.contains("\r\r");
                let Err(mut what) = run(text, native, crlf, &seq) else {
                    continue;
                };
                // The shortest key list that still fails, for the report.
                let mut i = 0;
                while i < seq.len() {
                    let mut shorter = seq.clone();
                    shorter.remove(i);
                    match run(text, native, crlf, &shorter) {
                        Err(w) => {
                            seq = shorter;
                            what = w;
                        }
                        Ok(()) => i += 1,
                    }
                }
                failures.push(format!(
                    "seed {seed} native {native} text {ti} {text:?}\n    keys {seq:?}\n    {what}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} random runs failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
