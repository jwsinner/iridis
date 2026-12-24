//! Hardening batch K2 (ADRs 1130-1139): the Vim classes from the issue mining
//! (`docs/testing/issue-mining/zed-vscodevim.md`). Each test states the behaviour as Vim
//! documents it, with the `:help` tag; the cases are written for Iridis, not taken from
//! any other project's tests.

use super::*;

fn reg(s: &Sim, r: char) -> String {
    s.vim
        .registers
        .get(Some(r), false, &|| None)
        .map(|g| g.text)
        .unwrap_or_default()
}

// ----- VIM-01: a macro run is one undo step -----

/// `:help undo-blocks`: one undo undoes one typed command, however many changes it made;
/// `@a` is one command (VIM-01, ADR 1130).
#[test]
fn a_macro_run_is_one_undo_step() {
    for native in [false, true] {
        let mut s = Sim::new("¦a\nb\nc\nd\ne");
        if native {
            s = s.native();
        }
        s.keys("qaA;<Esc>jq4@a");
        assert_eq!(s.text.to_string(), "a;\nb;\nc;\nd;\ne;", "native {native}");
        s.keys("u");
        assert_eq!(
            s.text.to_string(),
            "a;\nb\nc\nd\ne",
            "native {native}: one u"
        );
        s.keys("<C-r>");
        assert_eq!(s.text.to_string(), "a;\nb;\nc;\nd;\ne;", "native {native}");
        assert_eq!(s.failed_collapses, 0);
    }
}

/// VIM-01: a run of 2,800 changes is still one undo step, though the editor keeps only
/// 1,000 (the run collapses as it goes, ADR 1130).
#[test]
fn a_long_macro_run_undoes_past_the_editor_undo_cap() {
    let text: String = (0..1500).map(|_| "x\n").collect();
    let mut s = Sim::new(&format!("¦{text}"));
    s.keys("qaA;<Esc>I-<Esc>jq");
    let recorded = s.text.clone();
    s.keys("1400@a");
    assert!(
        s.text.to_string().starts_with(&"-x;\n".repeat(1401)),
        "the run did every line"
    );
    s.keys("u");
    assert!(
        s.text == recorded,
        "one u brings back the text before the run"
    );
    assert_eq!(s.failed_collapses, 0);
}

// ----- VIM-02: a macro stops at the first failure -----

/// `:help map-error`: when a command fails (an error or a beep) the rest is not executed.
/// Vim stops an executed register the same way, so `100@q` on five lines does five, and
/// the recursive-macro idiom ends at the last line (VIM-02, ADR 1130).
#[test]
fn a_macro_stops_at_the_first_failure() {
    let cases: &[Case] = &[
        (
            "multi: j fails on the last line",
            "¦a\nb\nc",
            "qaA!<Esc>jq5@a",
            "a!\nb!\nc¦!",
        ),
        (
            "multi: 100@q wraps each of five lines once",
            "¦a\nb\nc\nd\ne",
            "qqI<lt>p><Esc>A<lt>/p><Esc>jq100@q",
            "<p>a</p>\n<p>b</p>\n<p>c</p>\n<p>d</p>\n<p>e</p¦>",
        ),
        (
            "multi: a search with no match drops the rest",
            "¦a b b",
            "qa/b<CR>xq@a@a",
            "a ¦ ",
        ),
        (
            "multi: f that finds nothing drops the rest",
            "¦ab ab ab",
            "qafbr-q5@a",
            "a- a- a¦-",
        ),
        (
            "multi: a recursive macro runs to the end and stops",
            "¦a\nb\nc",
            "qaqqaA;<Esc>j@aq@a",
            "a;\nb;\nc¦;",
        ),
        (
            "multi: a text object that is not there drops the rest",
            "¦(a) b\nc\nd",
            "qadi(jq@a",
            "() b\n¦c\nd",
        ),
    ];
    run_cases(cases, &plain);
    run_cases(cases, &Sim::native);
    // The recursive macro takes a handful of steps, not the step cap.
    let mut s = Sim::new("¦a\nb\nc");
    s.keys("qaqqaA;<Esc>j@aq@a");
    assert!(s.steps < 1000, "{} steps", s.steps);
    assert_eq!(s.text.to_string(), "a;\nb;\nc;");
}

/// A failure inside `.` ends the repeat and leaves `.` usable (VIM-02). `:help i(`: the
/// cursor must be inside the parentheses (or on one).
#[test]
fn a_failure_ends_a_repeat_cleanly() {
    let mut s = Sim::new("a(¦b)\nc");
    s.keys("di(j.");
    assert_eq!(s.text.to_string(), "a()\nc");
    s.keys("k0f(.");
    assert_eq!(s.text.to_string(), "a()\nc", "nothing in () to delete");
    let mut t = Sim::new("¦x\ny");
    t.keys("A!<Esc>j.");
    assert_eq!(
        t.text.to_string(),
        "x!\ny!",
        ". still repeats after a failure"
    );
}

// ----- VIM-07, VIM-08: replays put in what the editor put in -----

/// `:help q` records typed keys and `:help @` executes them as typed, so in Vim they go
/// through the same insert mode, with its completion and indenting, again. Iridis types
/// inserts through the editor (auto-pairs, completion), while a replay is typed by the
/// engine, so a replay puts in what the recorded insert put in (VIM-07, ADR 1131). The
/// register still holds the keys as typed.
#[test]
fn a_macro_puts_in_what_its_recording_put_in() {
    let mut s = Sim::new("¦x\ny").native().autopair();
    s.keys("qaA(foo<Esc>jq@a");
    assert_eq!(s.text.to_string(), "x(foo)\ny(foo)");
    assert_eq!(reg(&s, 'a'), "A(foo<Esc>j");
    // The closing bracket typed over.
    let mut s = Sim::new("¦x\ny").native().autopair();
    s.keys("qaA(foo)<Esc>jq@a");
    assert_eq!(s.text.to_string(), "x(foo)\ny(foo)");
    // A completion accepted with Tab.
    let mut s = Sim::new("¦a\nb").native().completing("En", "Enum.map");
    s.keys("qaA En<Tab><Esc>jq@a");
    assert_eq!(s.text.to_string(), "a Enum.map\nb Enum.map");
    assert_eq!(reg(&s, 'a'), "A<Space>En<Tab><Esc>j");
    // `.` after the replay repeats the replayed insert.
    let mut s = Sim::new("¦x\ny\nz").native().autopair();
    s.keys("qaA(foo<Esc>jq@aj.");
    assert_eq!(s.text.to_string(), "x(foo)\ny(foo)\nz(foo)");
    // A register written over (here by a yank, registers hold keys in Vim notation)
    // replays its new keys as keys.
    let mut s = Sim::new("¦x\nA!<Esc>").native().autopair();
    s.keys("qaA(<Esc>q");
    s.keys("j0\"ay$k@a");
    assert_eq!(s.text.to_string(), "x()!\nA!<Esc>");
}

/// `:help A` with a count appends the text [count] times; the text is what the insert put
/// in, so an auto-paired `)` repeats with its `(` (VIM-18, ADR 1131).
#[test]
fn a_count_repeats_what_auto_pairs_put_in() {
    let mut s = Sim::new("¦a\nb").native().autopair();
    s.keys("2A(<Esc>");
    assert_eq!(s.text.to_string(), "a()()\nb");
    let mut s = Sim::new("¦a\nb").native().autopair();
    s.keys("qa2A(<Esc>jq@a");
    assert_eq!(s.text.to_string(), "a()()\nb()()");
}

/// A key a mapping held and then gave up is recorded once (`imap jk <Esc>`, typing `jx`).
#[test]
fn keys_held_for_a_mapping_are_recorded_once() {
    let mut s = Sim::new("¦a\nb").native().map(&["imap jk <Esc>"]);
    s.keys("qaAjx<Esc>jq@a");
    assert_eq!(reg(&s, 'a'), "Ajx<Esc>j");
    assert_eq!(s.text.to_string(), "ajx\nbjx");
    // The mapping itself still ends the recorded insert.
    let mut s = Sim::new("¦a\nb").native().map(&["imap jk <Esc>"]);
    s.keys("qaA!jkjq@a");
    assert_eq!(s.text.to_string(), "a!\nb!");
}

/// `:help .` repeats the last change; for an insert that is the text inserted
/// (`:help quote.`), so `.` puts in what the editor's auto-pairs and completion made
/// (VIM-08, ADR 1131).
#[test]
fn dot_puts_in_what_the_insert_put_in() {
    let mut s = Sim::new("¦x\ny").native().autopair();
    s.keys("A(foo<Esc>j.");
    assert_eq!(s.text.to_string(), "x(foo)\ny(foo)");
    let mut s = Sim::new("¦a\nb").native().completing("En", "Enum.map");
    s.keys("A En<Tab><Esc>j.");
    assert_eq!(s.text.to_string(), "a Enum.map\nb Enum.map");
    let mut s = Sim::new("a(¦x)\nb(y)").native().autopair();
    s.keys("ci(foo(<Esc>j0f(.");
    assert_eq!(s.text.to_string(), "a(foo())\nb(foo())");
}

// ----- VIM-18: counted and repeated edits -----

/// `:help i` with a count inserts the text that many times; `:help o` opens that many
/// lines; `:help .` with a count replaces the count; a huge count is clamped, not a panic
/// (VIM-18, Covered).
#[test]
fn counted_edits() {
    let cases: &[Case] = &[
        ("3ifoo", "¦x", "3ifoo<Esc>", "foofoofo¦ox"),
        ("3oab", "¦x", "3oab<Esc>", "x\nab\nab\na¦b"),
        (
            "multi: >> then 5.",
            "¦a\nb\nc\nd\ne\nf",
            ">>5.",
            "    ¦a\n  b\n  c\n  d\n  e\nf",
        ),
        ("multi: 100>> then .", "¦a\nb", "100>>.", "    ¦a\n    b"),
        ("999999999dd", "a\n¦b", "999999999dd", "¦a"),
        ("multi: 3x then .", "¦abcdefg", "3x.", "¦g"),
    ];
    run_cases(cases, &plain);
}

// ----- VIM-06, VIM-22: mapping timeouts, the leader, recursion -----

/// `:help 'timeout'`: keys that start a mapping run as the keys they are when the next key
/// does not come within `'timeoutlen'` (VIM-06, ADR 1134).
#[test]
fn a_mapping_prefix_times_out_into_its_keys() {
    let mut s = Sim::new("¦a\nb\nc").map(&["vmap jk <Esc>"]);
    s.keys("vj");
    assert!(s.vim.needs_timeout(), "j waits for k, then times out");
    s.vim.timeout();
    s.run();
    assert_eq!(
        s.vim.mode(),
        Mode::Visual(super::super::engine::VisualKind::Char)
    );
    assert_eq!(s.vim.cursor(), 2, "the selection reaches the second line");
    let mut s = Sim::new("¦abc").map(&["nmap xx dd"]);
    s.keys("x");
    assert!(s.vim.needs_timeout());
    s.vim.timeout();
    s.run();
    assert_eq!(s.state(), "¦bc", "a lone x deletes a character");
    // Typed in time, the mapping runs.
    let mut s = Sim::new("¦abc\nd").map(&["nmap xx dd"]);
    s.keys("xx");
    assert_eq!(s.state(), "¦d");
}

/// The leader waits for the next key, as LazyVim's which-key does (ADR 0678), and so do
/// the engine's own prefixes: in Vim, `g` after a mapping's timeout is the built-in `g`,
/// which waits, so a slow `gd` or `gg` still works (ADR 1134).
#[test]
fn the_leader_and_built_in_prefixes_wait() {
    let mut s = Sim::new("¦a");
    s.keys("<Space>");
    assert!(!s.vim.needs_timeout());
    s.keys("ff");
    assert_eq!(s.actions, ["QuickOpen"]);
    let mut s = Sim::new("¦a");
    s.keys("g");
    assert!(!s.vim.needs_timeout(), "g waits (gd is a mapping)");
    s.keys("d");
    assert_eq!(s.actions, ["GoToDefinition"]);
    let mut s = Sim::new("a\n¦b");
    s.keys("g");
    assert!(!s.vim.needs_timeout());
    s.keys("g");
    assert_eq!(s.state(), "¦a\nb");
}

/// VIM-22: counts reach a mapping's keys (`:help map-count`... a count before a mapping
/// is typed before its right-hand side), `noremap` is not remapped, a held `j` of
/// `imap jk` is typed before an arrow key moves the cursor.
#[test]
fn mapping_counts_noremap_and_held_keys() {
    let mut s = Sim::new("¦a b c d").map(&["nnoremap Q dw"]);
    s.keys("2Q");
    assert_eq!(s.state(), "¦c d");
    let mut s = Sim::new("¦a b").map(&["nnoremap w x"]);
    s.keys("w");
    assert_eq!(s.state(), "¦ b", "the right-hand side's x is not remapped");
    let mut s = Sim::new("¦ab").native().map(&["imap jk <Esc>"]);
    s.keys("aj<Left>x<Esc>");
    assert_eq!(s.state(), "a¦xjb");
}

// ----- VIM-12: Ctrl keys the user's keymap binds -----

/// A Ctrl key keymap.txt binds to an IDE action is the IDE's in Vim mode too; a Vim
/// mapping for it still takes it (VIM-12, ADR 1134).
#[test]
fn ctrl_keys_the_keymap_binds_stay_the_ides() {
    let text = "iridis-keymap 1\nctrl-w CloseTab Editor\nsecondary-d Duplicate\nctrl-k ctrl-s Save\nctrl-u none\n";
    let (entries, _) = crate::keymap::parse(text);
    let keys = crate::editor::user_ctrl_keys(&entries);
    let want: &[char] = if cfg!(target_os = "macos") {
        &['w']
    } else {
        &['w', 'd']
    };
    assert_eq!(keys, want, "one-keystroke Ctrl bindings to actions only");
    let mut s = Sim::new("¦a");
    assert!(s.vim.wants(Key::ctrl('w')), "Vim's by default");
    s.vim.set_ide_ctrl(vec!['w']);
    assert!(!s.vim.wants(Key::ctrl('w')));
    assert!(s.vim.wants(Key::ctrl('d')));
    let mut s = Sim::new("¦a\nb").map(&["nmap <C-w> dd"]);
    s.vim.set_ide_ctrl(vec!['w']);
    assert!(s.vim.wants(Key::ctrl('w')), "a Vim mapping takes it");
    let mut s = Sim::new("¦").native();
    s.vim.set_ide_ctrl(vec!['w']);
    s.keys("i");
    assert!(s.vim.passthrough(Key::ctrl('w'), &s.text));
    assert!(!s.vim.passthrough(Key::ctrl('u'), &s.text));
}

// ----- VIM-04: text typed outside insert mode -----

/// A dead key's or an input method's commit outside insert mode is keys, not text: on a
/// German Linux layout `^` then `w` commits `^` when `w` arrives, and in normal mode that is
/// the `^` motion (VIM-04, ADR 1133).
#[test]
fn text_committed_in_normal_mode_is_keys() {
    let mut s = Sim::new("  abc d¦ef");
    assert!(s.vim.feed_text("^"));
    s.run();
    assert_eq!(s.state(), "  ¦abc def", "^ moved, nothing inserted");
    s.vim.feed_text("~");
    s.run();
    assert_eq!(s.state(), "  A¦bc def", "~ toggled the case");
    // An argument: `f` then a composed character.
    let mut s = Sim::new("¦a ê b");
    s.keys("f");
    s.vim.feed_text("ê");
    s.run();
    assert_eq!(s.state(), "a ¦ê b");
    // `r` with an input method's commit.
    let mut s = Sim::new("¦ab");
    s.keys("r");
    s.vim.feed_text("漢");
    s.run();
    assert_eq!(s.state(), "¦漢b");
    // Control characters are not keys.
    let mut s = Sim::new("¦ab");
    assert!(!s.vim.feed_text("\u{7}"));
}

// ----- VIM-11: graphemes and screen columns -----

/// `:help mbyte-combining`: a character and its composing characters are one character
/// for the cursor and for `x`; `:help 'curswant'`: `j` and `k` keep the screen column, so
/// wide characters and tabs line up as drawn; `~` on `İ` gives one character (VIM-11,
/// ADR 1135).
#[test]
fn graphemes_wide_characters_and_tabs() {
    let cases: &[Case] = &[
        ("x on a decomposed é", "¦e\u{301}x", "x", "¦x"),
        ("l over a decomposed é", "¦e\u{301}x", "l", "e\u{301}¦x"),
        ("h back over it", "e\u{301}¦x", "h", "¦e\u{301}x"),
        ("r on it", "¦e\u{301}x", "ra", "¦ax"),
        ("x on an emoji with a skin tone", "¦👍🏽x", "x", "¦x"),
        ("x on a ZWJ family", "¦👨\u{200d}👩\u{200d}👧x", "x", "¦x"),
        ("dl on a flag", "¦🇩🇪x", "dl", "¦x"),
        (
            "j onto a CJK line keeps the screen column",
            "ab¦cd\n漢字ef",
            "j",
            "abcd\n漢¦字ef",
        ),
        ("k back from it", "abcd\n漢¦字ef", "k", "ab¦cd\n漢字ef"),
        ("j onto a tab", "  ¦x\n\tyz", "j", "  x\n\t¦yz"),
        ("j into a wide character", "a¦bc\n漢字", "j", "abc\n¦漢字"),
        ("~ on İ", "¦İx", "~", "i¦x"),
        ("~ on ß", "¦ßx", "~", "ß¦x"),
        (
            "w over a decomposed word",
            "¦cafe\u{301} x",
            "w",
            "cafe\u{301} ¦x",
        ),
    ];
    run_cases(cases, &plain);
}

// ----- VIM-13: insert-mode undo break points -----

/// `:help ins-special-special`: `<Left>`, `<Right>`, `<Up>`, `<Down>`, `<Home>` and `<End>`
/// in insert mode start a new undo step, and `.` repeats what was typed after the last of
/// them, as an `i` at the cursor (VIM-13, ADR 1136).
#[test]
fn arrow_keys_in_insert_mode_break_undo() {
    for native in [false, true] {
        let setup = |s: Sim| if native { s.native() } else { s };
        let mut s = setup(Sim::new("¦"));
        s.keys("iab<Left>c<Esc>");
        assert_eq!(s.text.to_string(), "acb", "native {native}");
        s.keys("u");
        assert_eq!(s.text.to_string(), "ab", "native {native}: u takes only c");
        s.keys("u");
        assert_eq!(s.text.to_string(), "", "native {native}");
        let mut s = setup(Sim::new("¦x\ny"));
        s.keys("A12<End>3<Esc>j.");
        assert_eq!(
            s.text.to_string(),
            "x123\n3y",
            "native {native}: . inserts 3"
        );
        // With nothing typed after the arrow, `.` repeats what came before it.
        let mut s = setup(Sim::new("¦x\ny"));
        s.keys("A12<Left><Esc>j.");
        assert_eq!(s.text.to_string(), "x12\ny12", "native {native}");
        assert_eq!(s.failed_collapses, 0);
    }
}

// ----- VIM-16, VIM-17, VIM-19, VIM-20, VIM-21: verified, now tested -----

/// `:help v_p`: visual `p` puts the register over the selection and the replaced text goes
/// to the unnamed register; `:help v_P` keeps the register. `"ap` puts register `a` (a
/// macro's text), it does not run it. Iridis keeps a macro's keys in Vim notation, so the
/// put text reads `<Esc>` where Vim's has the raw character; yanked back, it runs the same
/// (VIM-16, Covered).
#[test]
fn visual_put_and_registers() {
    let mut s = Sim::new("¦one two");
    s.keys("yiwwviwp");
    assert_eq!(s.text.to_string(), "one one");
    s.keys("0viwp");
    assert_eq!(s.text.to_string(), "two one", "p took the replaced word");
    let mut s = Sim::new("¦one two");
    s.keys("yiwwviwP0viwP");
    assert_eq!(s.text.to_string(), "one one", "P kept the register");
    let mut s = Sim::new("¦x");
    s.keys("qaA!<Esc>qu\"ap");
    assert_eq!(s.text.to_string(), "xA!<Esc>");
}

/// `:help sub-replace-special` and `:help pattern` (VIM-17, Covered).
#[test]
fn substitute_escapes() {
    let cases: &[Case] = &[
        ("\\t", "¦a b", ":s/ /\\t/<CR>", "¦a\tb"),
        ("\\/", "¦a b", ":s/ /\\//<CR>", "¦a/b"),
        ("\\r breaks the line", "¦a b", ":s/ /\\r/<CR>", "a\n¦b"),
        ("& is the match", "¦ab", ":s/b/[&]/<CR>", "¦a[b]"),
        ("\\& is an ampersand", "¦ab", ":s/b/\\&/<CR>", "¦a&"),
        ("\\0 is the match", "¦ab", ":s/b/\\0\\0/<CR>", "¦abb"),
        ("\\1 a group", "¦ab", ":s/\\(a\\)\\(b\\)/\\2\\1/<CR>", "¦ba"),
        ("\\u the next upper", "¦ab", ":s/a/\\u&/<CR>", "¦Ab"),
        ("\\U to \\E", "¦ab cd", ":s/\\w\\+/\\U&\\E!/<CR>", "¦AB! cd"),
        (
            "\\v very magic",
            "¦a1 b2",
            ":s/\\v(\\a)(\\d)/\\2\\1/g<CR>",
            "¦1a 2b",
        ),
        ("\\$ is a dollar", "¦a$b", ":s/\\$/S/<CR>", "¦aSb"),
        (
            "( + and {} are literal",
            "¦f(a+b){}",
            ":s/(a+b){}/X/<CR>",
            "¦fX",
        ),
        ("\\< a word start", "¦ab b", ":s/\\<b/X/<CR>", "¦ab X"),
        ("\\\\ a backslash", "¦ab", ":s/b/\\\\/<CR>", "¦a\\"),
    ];
    run_cases(cases, &plain);
}

/// Text objects and motions at the buffer's edges do what Vim does and never panic
/// (VIM-19, Covered).
#[test]
fn edges_of_the_buffer() {
    let cases: &[Case] = &[
        // `:help ap`: with no blank line after the paragraph, the blank lines before it go.
        ("dap at the end", "a\n\n¦b\nc", "dap", "¦a"),
        ("dap in an empty buffer", "¦", "dap", "¦"),
        ("vap at the end", "a\n\n¦b", "vapd", "¦a"),
        ("cap on one line", "¦a", "capx<Esc>", "¦x"),
        ("gg on the first line", "a¦b\nc", "gg", "¦ab\nc"),
        ("dd on the last line", "a\n¦b", "dd", "¦a"),
        ("multi: ddp on the last line", "a\n¦b", "ddp", "a\n¦b"),
        ("x in an empty buffer", "¦", "x", "¦"),
        ("dG in an empty buffer", "¦", "dG", "¦"),
        ("diw on an empty line", "a\n¦\nb", "diw", "a\n¦\nb"),
    ];
    run_cases(cases, &plain);
}

/// `:help /`: a search after one with no match searches again; `:help star` takes the
/// keyword under or after the cursor, and Elixir's `?` and `!` are keyword characters
/// (VIM-20).
#[test]
fn searches_and_star_on_elixir_names() {
    let cases: &[Case] = &[
        (
            "multi: / after a failed /",
            "¦a b",
            "/zzz<CR>/b<CR>",
            "a ¦b",
        ),
        (
            "* on valid?",
            "¦valid? valid x valid?",
            "*",
            "valid? valid x ¦valid?",
        ),
        ("* on save!", "¦save! save save!", "*", "save! save ¦save!"),
        ("* on @attr takes attr", "¦@doc x doc", "*", "@doc x ¦doc"),
        ("* on :atom takes atom", "¦:ok x ok", "*", ":ok x ¦ok"),
        ("* on Mod in Mod.fun", "¦Mod.fun Mod", "*", "Mod.fun ¦Mod"),
        ("* on fun in Mod.fun", "Mod.¦fun fun", "*", "Mod.fun ¦fun"),
        (
            "* on %{ takes the next keyword",
            "¦%{a: 1} a",
            "*",
            "%{a: 1} ¦a",
        ),
    ];
    run_cases(cases, &|s| s.elixir(false));
}

/// One `u` undoes `:%s`, `3J` and a block insert (`:help undo-blocks`; VIM-21, Covered).
#[test]
fn undo_after_substitute_join_and_block_insert() {
    let cases: &[(&str, &str, &str)] = &[
        (":%s", "¦a\na\na", ":%s/a/b/<CR>"),
        ("3J", "¦a\nb\nc", "3J"),
        ("block I", "¦ab\ncd\nef", "<C-v>jjIx<Esc>"),
        ("block A at $", "¦a\nbc\nd", "<C-v>jj$A;<Esc>"),
    ];
    for (name, before, keys) in cases {
        let mut s = Sim::new(before);
        let (orig, _) = split(before);
        s.keys(keys);
        assert_ne!(s.text.to_string(), orig, "{name} changed nothing");
        assert_eq!(s.undo.len(), 1, "{name}: one undo step");
        s.keys("u");
        assert_eq!(s.text.to_string(), orig, "{name}: u");
    }
}

// ----- ZED-06: comments in HEEx -----

/// `gc` comments out lines (as LazyVim's mini.comment does: `:help commentstring` gives
/// each language's form). HEEx markup takes `<%!-- --%>`, in a `.heex` file and inside an
/// Elixir buffer's `~H` sigil; Elixir lines keep `#` (ZED-06, ADR 1137).
#[test]
fn heex_lines_comment_with_heex_comments() {
    let cases: &[Case] = &[
        (
            "gcc in .heex",
            "¦<div>x</div>",
            "gcc",
            "¦<%!-- <div>x</div> --%>",
        ),
        (
            "multi: gcc twice in .heex",
            "¦<div>x</div>",
            "gccgcc",
            "¦<div>x</div>",
        ),
        (
            "gcj keeps the indentation",
            "  ¦<p>\n    <%= @x %>",
            "gcj",
            "  ¦<%!-- <p> --%>\n    <%!-- <%= @x %> --%>",
        ),
    ];
    run_cases(cases, &|s| s.heex());
    let cases: &[Case] = &[
        (
            "gcc inside ~H",
            "def render(assigns) do\n  ~H\"\"\"\n  ¦<div>x</div>\n  \"\"\"\nend",
            "gcc",
            "def render(assigns) do\n  ~H\"\"\"\n  ¦<%!-- <div>x</div> --%>\n  \"\"\"\nend",
        ),
        (
            "gcc on Elixir outside it",
            "¦def render(assigns) do\n  ~H\"\"\"\n  <div>x</div>\n  \"\"\"\nend",
            "gcc",
            "¦# def render(assigns) do\n  ~H\"\"\"\n  <div>x</div>\n  \"\"\"\nend",
        ),
    ];
    run_cases(cases, &|s| s.elixir(false));
    // A plain text buffer keeps `#`, as before.
    run_cases(&[("gcc in text", "¦<div>", "gcc", "¦# <div>")], &plain);
}
