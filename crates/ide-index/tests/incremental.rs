//! Differential tests: after any sequence of edits, the incrementally maintained file must
//! extract exactly what a from-scratch parse of the same text extracts.

use std::path::Path;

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
