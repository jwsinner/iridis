//! Differential tests: after any sequence of edits, the incrementally maintained file must
//! extract exactly what a from-scratch parse of the same text extracts.

use std::path::Path;

// Test-only generator: formatting allocations are fine here.
#[allow(clippy::disallowed_macros)]
#[path = "../../../fixtures/support/elixir_gen.rs"]
mod elixir_gen;

use ide_index::{ParsedFile, TextEdit, testgen};

/// Small deterministic PRNG (xorshift) so failures reproduce.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn char_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

const SNIPPETS: &[&str] = &[
    "x",
    "\n",
    " ",
    "end",
    "do",
    "def f(a), do: a\n",
    "\"",
    "#{",
    "}",
    "(",
    ")",
    "defmodule Z do\n",
    "~H\"\"\"\n<p>{@a}</p>\n\"\"\"\n",
    "test \"t\" do\nend\n",
    "@spec g(t) :: t\n",
    "é",
    "",
];

fn fuzz(text: &str, seed: u64, steps: usize) {
    let mut rng = Rng(seed);
    let mut file = ParsedFile::new(text.to_owned());
    for step in 0..steps {
        let len = file.text().len();
        let start = char_boundary(file.text(), rng.below(len + 1));
        let max_del = (len - start).min(12);
        let end = char_boundary(file.text(), start + rng.below(max_del + 1));
        let ins = SNIPPETS[rng.below(SNIPPETS.len())];
        if step % 7 == 0 {
            // Batched edits: two edits, then one reparse.
            let s2 = char_boundary(file.text(), rng.below(start + 1));
            file.edit_many(&[
                TextEdit {
                    start,
                    old_end: end,
                    new_text: ins,
                },
                TextEdit {
                    start: s2,
                    old_end: s2,
                    new_text: "y",
                },
            ]);
        } else {
            file.edit(start, end, ins);
        }
        let fresh = ParsedFile::new(file.text().to_owned());
        assert_eq!(
            file.dump(),
            fresh.dump(),
            "seed {seed} step {step}: incremental and fresh extraction differ\ntext:\n{}",
            file.text()
        );
        assert_eq!(file.lines().line_count(), fresh.lines().line_count());
    }
}

#[test]
fn incremental_matches_fresh_parse_on_fixtures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    for (seed, f) in [
        "library/lib/sample_bank.ex",
        "library/lib/sample_bank/account.ex",
        "library/test/sample_bank_test.exs",
        "library/mix.exs",
        "parse/heex_component.ex",
        "parse/incomplete_mid_edit.ex",
        "parse/sigils.ex",
    ]
    .into_iter()
    .enumerate()
    {
        let text = std::fs::read_to_string(root.join(f)).unwrap();
        fuzz(&text, seed as u64 + 1, 60);
    }
}

#[test]
fn incremental_matches_fresh_parse_on_generated_file() {
    let text = testgen::large_file(600);
    fuzz(&text, 99, 40);
}

#[test]
fn typing_a_function_char_by_char() {
    let mut f = ParsedFile::new("defmodule A do\nend\n");
    let ins = "  def hello(name), do: \"hi #{name}\"\n";
    let at = "defmodule A do\n".len();
    for (i, ch) in ins.char_indices() {
        let mut buf = [0u8; 4];
        f.edit(at + i, at + i, ch.encode_utf8(&mut buf));
    }
    let s = f.symbols();
    assert_eq!(s.functions.len(), 1);
    assert_eq!(f.slice(s.functions[0].name), "hello");
    assert_eq!(s.functions[0].arity_max, 1);
    assert!(!f.has_errors());
}

#[test]
fn deferred_edits_then_refresh() {
    let src = "defmodule A do\n  def a, do: ~H\"<p>x</p>\"\nend\n";
    let mut f = ParsedFile::new(src);
    let at = src.find("def a").unwrap();
    f.edit_deferred(at, at, "def b(x), do: x\n  ");
    assert!(f.symbols_stale());
    assert_eq!(f.symbols().functions.len(), 1, "stale until refresh");
    // Highlighting works on the current tree even while symbols are stale.
    let mut h = ide_index::Highlighter::new();
    let mut spans = Vec::new();
    h.highlight(&f, 0..f.text().len(), &mut spans);
    let p = f.text().find("<p>").unwrap() as u32 + 1;
    assert!(
        spans
            .iter()
            .any(|s| s.start == p && s.kind == ide_index::HighlightKind::Tag),
        "{spans:?}"
    );
    f.refresh_symbols();
    assert!(!f.symbols_stale());
    assert_eq!(f.dump(), ParsedFile::new(f.text().to_owned()).dump());
    assert_eq!(f.symbols().functions.len(), 2);
}

/// Keystrokes inside function and test bodies (ADR 0201's edit-local refresh): after each
/// one, the symbols equal a full extraction's exactly (every span and position), with immediate
/// (`edit`) and deferred (`edit_deferred` + `refresh_symbols`) extraction. Typing realistic
/// fragments, including ones that break the structure (`end`, `do`, quotes, `~H`), so both
/// the edit-local path and its fallbacks run.
#[test]
fn typing_in_bodies_matches_fresh_parse() {
    const TYPED: &[&str] = &[
        "x",
        "y1",
        " ",
        "\n",
        "\n    ",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        ",",
        " |> f()",
        "_",
        ".",
        "=",
        "\"",
        "\"s\"",
        "#",
        "# c\n",
        ":a",
        "1",
        "@x",
        "fn a -> a end",
        "case a do\n b -> b\nend",
        "end",
        "do",
        "~H\"<p/>\"",
        "defmodule Q do\nend\n",
        "é",
        "\\\\",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut texts: Vec<String> = [
        "library/lib/sample_bank/account.ex",
        "library/test/sample_bank/account_test.exs",
        "library/mix.exs",
        "parse/heex_component.ex",
    ]
    .iter()
    .map(|f| std::fs::read_to_string(root.join(f)).unwrap())
    .collect();
    texts.push(testgen::large_file(400));
    let mut local = 0u64;
    let mut full = 0u64;
    for (n, text) in texts.iter().enumerate() {
        for deferred in [false, true] {
            let mut rng = Rng(0x5eed + n as u64 * 2 + u64::from(deferred));
            let mut file = ParsedFile::new(text.clone());
            for step in 0..120 {
                if step % 4 == 0 {
                    // Back to valid code now and then, as an undo would.
                    file.set_text(text);
                }
                // A spot inside a body most of the time: just after a newline + indentation of
                // four spaces, which in these files is inside a `do` block.
                let t = file.text();
                let probe = char_boundary(t, rng.below(t.len()));
                let at = t[probe..].find("\n    ").map_or(probe, |i| probe + i + 5);
                let at = char_boundary(t, at.min(t.len()));
                let del = if rng.below(4) == 0 {
                    char_boundary(t, (at + rng.below(3)).min(t.len()))
                } else {
                    at
                };
                let ins = TYPED[rng.below(TYPED.len())];
                if deferred {
                    file.edit_deferred(at, del, ins);
                    if step % 3 == 2 {
                        file.refresh_symbols();
                    } else {
                        continue;
                    }
                } else {
                    file.edit(at, del, ins);
                }
                // The contract: exactly what a full extraction of the same tree gives. (A
                // fresh parse is not the reference: on invalid code tree-sitter's incremental
                // and fresh parses can recover differently, with or without ADR 0200's patch.)
                let refreshed = file.symbols().clone();
                file.bench_reextract();
                assert_eq!(
                    &refreshed,
                    file.symbols(),
                    "file {n} deferred {deferred} step {step}: edit-local refresh differs from a \
                     full extraction\n{}",
                    file.text()
                );
            }
            let (l, f) = file.refresh_counts();
            local += l;
            full += f;
        }
    }
    println!("edit-local refreshes {local}, full {full}");
    assert!(
        local > 100,
        "the edit-local path barely ran: {local} local, {full} full"
    );
    assert!(
        full > 20,
        "the fallback barely ran: {local} local, {full} full"
    );
}

/// Valid typing inside bodies of the generated `parse-3k` fixture (a line inserted, then
/// edited and removed again): most refreshes are edit-local, and each equals a fresh parse's
/// symbols exactly.
#[test]
fn valid_typing_in_bodies_stays_edit_local() {
    let text = elixir_gen::generate(&elixir_gen::PARSE_3K);
    let sites: Vec<usize> = text
        .match_indices("\n    |> ")
        .map(|(i, _)| i + 1)
        .step_by(2)
        .collect();
    assert!(sites.len() > 50);
    let mut file = ParsedFile::new(text.clone());
    for (k, &at) in sites.iter().enumerate() {
        let deferred = k % 2 == 1;
        // `    x = 1\n` typed in three keystrokes, then deleted in one.
        let steps: [(usize, usize, &str); 4] = [
            (at, at, "    x"),
            (at + 5, at + 5, " = 1"),
            (at + 9, at + 9, "\n"),
            (at, at + 10, ""),
        ];
        for (i, &(s, e, ins)) in steps.iter().enumerate() {
            if deferred {
                file.edit_deferred(s, e, ins);
                if i % 2 == 1 {
                    file.refresh_symbols();
                }
            } else {
                file.edit(s, e, ins);
            }
            if !file.symbols_stale() {
                let fresh = ParsedFile::new(file.text().to_owned());
                assert_eq!(file.symbols(), fresh.symbols(), "site {k} step {i}");
            }
        }
    }
    assert_eq!(file.text(), text);
    let (local, full) = file.refresh_counts();
    println!("edit-local refreshes {local}, full {full}");
    // The full ones are inside DSL macro blocks (`rule :x do … end` at module level): the
    // extractor walks those (they may hold `def`s), so they are re-extracted in full.
    assert!(
        full * 5 <= local,
        "valid body edits should stay edit-local: {local} local, {full} full"
    );
}

/// ADR 0201 on real code: in every file of a corpus, keystrokes at a few spots inside blocks
/// (typed, then deleted), each refresh compared with a full extraction of the same tree.
///
/// ```text
/// IRIDIS_CORPUS="$(cargo xtask fixtures path phoenix-with-deps):$(cargo xtask fixtures path umbrella-with-deps)" \
///     cargo test --release -p ide-index --test incremental -- --ignored --nocapture
/// ```
#[test]
#[ignore = "needs IRIDIS_CORPUS pointing at Elixir sources (e.g. the fetched fixtures)"]
fn corpus_body_edits_match_full_extraction() {
    let Some(var) = std::env::var_os("IRIDIS_CORPUS") else {
        panic!("set IRIDIS_CORPUS to one or more directories of Elixir sources");
    };
    let (mut files, mut local, mut full) = (0usize, 0u64, 0u64);
    for root in std::env::split_paths(&var) {
        for (p, _) in ide_index::list_sources(&root, true).expect("walk") {
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            files += 1;
            let mut file = ParsedFile::new(text.clone());
            let sites: Vec<usize> = text.match_indices("\n    ").map(|(i, _)| i + 5).collect();
            for &at in sites.iter().step_by((sites.len() / 6).max(1)) {
                for (s, e, ins) in [(at, at, "x"), (at + 1, at + 1, "y("), (at, at + 3, "")] {
                    file.edit(s, e, ins);
                    let refreshed = file.symbols().clone();
                    file.bench_reextract();
                    assert_eq!(&refreshed, file.symbols(), "{} at {at}", p.display());
                }
            }
            assert_eq!(file.text(), text);
            let (l, f) = file.refresh_counts();
            local += l;
            full += f;
        }
    }
    println!("{files} files: edit-local refreshes {local}, full {full}");
    assert!(files > 0);
}

// ---- Disjoint and detached edits (P-08, ADR 0431) ------------------------------------------

/// Up to `n` random disjoint edits in `text`'s coordinates, sorted.
fn disjoint_edits(text: &str, rng: &mut Rng, n: usize) -> Vec<(usize, usize, &'static str)> {
    let mut cuts: Vec<usize> = (0..n * 2)
        .map(|_| char_boundary(text, rng.below(text.len() + 1)))
        .collect();
    cuts.sort_unstable();
    cuts.chunks(2)
        .map(|c| {
            let end = c[1].min(c[0] + 12);
            (
                c[0],
                char_boundary(text, end),
                SNIPPETS[rng.below(SNIPPETS.len())],
            )
        })
        .collect()
}

fn as_edits<'a>(v: &'a [(usize, usize, &'static str)]) -> Vec<TextEdit<'a>> {
    v.iter()
        .map(|&(start, old_end, new_text)| TextEdit {
            start,
            old_end,
            new_text,
        })
        .collect()
}

fn same_as_fresh(file: &ParsedFile, what: &str, step: usize) {
    let fresh = ParsedFile::new(file.text().to_owned());
    assert_eq!(file.dump(), fresh.dump(), "{what} {step}: symbols differ");
    assert_eq!(
        file.tree().root_node().to_sexp(),
        fresh.tree().root_node().to_sexp(),
        "{what} {step}: trees differ"
    );
    assert_eq!(
        file.lines().line_count(),
        fresh.lines().line_count(),
        "{what} {step}"
    );
}

#[test]
fn disjoint_edits_match_a_fresh_parse() {
    let text = testgen::large_file(600);
    let mut rng = Rng(7);
    let mut file = ParsedFile::new(text.clone());
    for step in 0..20 {
        let edits = disjoint_edits(file.text(), &mut rng, 1 + step * 3);
        file.edit_disjoint_deferred(&as_edits(&edits));
        file.refresh_symbols();
        same_as_fresh(&file, "step", step);
    }
}

#[test]
fn a_detached_reparse_installs_current_or_replays_edits_since() {
    let text = testgen::large_file(600);
    let mut rng = Rng(11);
    let mut file = ParsedFile::new(text);
    let mut hl = ide_index::Highlighter::new();
    let mut spans = Vec::new();
    for step in 0..40 {
        let edits = disjoint_edits(file.text(), &mut rng, 40);
        // Even steps: every edit moved into this thread's tree; odd: only those inside the
        // middle third ("the visible lines"), the rest as one edit before and one after.
        let len = file.text().len();
        let focus = (step % 2 == 1).then(|| len / 3..2 * len / 3);
        let job = file.edit_disjoint_detached(&as_edits(&edits), focus);
        assert!(file.is_interpolated());
        assert!(file.symbols_stale());
        // Highlighting, folds and context work on the interpolated tree.
        let len = file.text().len();
        hl.highlight(&file, 0..len, &mut spans);
        assert!(
            spans
                .iter()
                .all(|s| (s.end as usize) <= len && s.start < s.end)
        );
        let t = file.text();
        assert!(
            spans
                .iter()
                .all(|s| t.is_char_boundary(s.start as usize) && t.is_char_boundary(s.end as usize)),
            "step {step}: an interpolated span splits a character"
        );
        let mut folds = Vec::new();
        file.folds_into(0..=u32::MAX, &mut folds);
        let _ = file.context_at(len / 2);
        // Typing meanwhile (odd steps): applied to the text, replayed at install.
        if step % 2 == 1 {
            for _ in 0..3 {
                let len = file.text().len();
                let at = char_boundary(file.text(), rng.below(len + 1));
                file.edit_deferred(at, at, "x");
            }
        }
        let typed = step % 2 == 1;
        let done = std::thread::spawn(move || job.run()).join().unwrap();
        let installed = file.install(done).0;
        assert_eq!(
            installed,
            if typed {
                ide_index::Installed::Replayed
            } else {
                ide_index::Installed::Current
            },
            "step {step}"
        );
        assert!(!file.is_interpolated());
        file.refresh_symbols();
        same_as_fresh(&file, "detached step", step);
    }
}

#[test]
fn only_the_newest_detached_reparse_installs() {
    let mut file = ParsedFile::new(testgen::large_file(300));
    let mut rng = Rng(3);
    let e1 = disjoint_edits(file.text(), &mut rng, 10);
    let first = file.edit_disjoint_detached(&as_edits(&e1), None).run();
    let e2 = disjoint_edits(file.text(), &mut rng, 10);
    let second = file
        .edit_disjoint_detached(&as_edits(&e2), Some(0..100))
        .run();
    assert_eq!(file.install(first).0, ide_index::Installed::Stale);
    assert!(file.is_interpolated());
    assert_eq!(file.install(second).0, ide_index::Installed::Current);
    same_as_fresh(&file, "newest", 0);
    // A replaced text drops the reparse in flight.
    let e3 = disjoint_edits(file.text(), &mut rng, 4);
    let third = file.edit_disjoint_detached(&as_edits(&e3), None).run();
    file.set_text("defmodule A do\nend\n");
    assert_eq!(file.install(third).0, ide_index::Installed::Stale);
    same_as_fresh(&file, "replaced", 0);
    // Another file's reparse never installs.
    let mut other = ParsedFile::new("defmodule B do\nend\n");
    let job = other.edit_disjoint_detached(
        &[TextEdit {
            start: 0,
            old_end: 0,
            new_text: "# x\n",
        }],
        None,
    );
    let mut file2 = ParsedFile::new("defmodule B do\nend\n");
    file2.edit_disjoint_detached(
        &[TextEdit {
            start: 0,
            old_end: 0,
            new_text: "# x\n",
        }],
        None,
    );
    assert_eq!(file2.install(job.run()).0, ide_index::Installed::Stale);
}
