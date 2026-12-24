//! Pathological source never hangs or crashes the lexer, the parser, the extractor or the
//! highlighter (IEX-07, ADR 1155): deep nesting, huge literals, unterminated strings and
//! heredocs at the top of a large file, NUL bytes, and seeded random bytes. Each case runs
//! on a thread with a 512 KiB stack (a quarter of a std thread's), so recursion that grows
//! with the input shows up as a crash here, and against a time budget.
//!
//! Large `~H` templates and `.heex`-sized templates highlight in time linear in their
//! length (IEX-05): 1k, 10k and 50k lines.

// HOT-OK: test code builds sources and messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::time::{Duration, Instant};

use ide_index::{FileIndexer, HighlightSpan, Highlighter, ParsedFile, Scanner};

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const STACK: usize = 512 * 1024;

/// Release budgets; debug builds get 15×.
fn budget(release_ms: u64) -> Duration {
    let ms = if cfg!(debug_assertions) {
        release_ms * 15
    } else {
        release_ms
    };
    Duration::from_millis(ms)
}

/// Everything a file goes through when it is indexed, opened and typed in: the cold
/// scanner, the workspace indexer, a full parse with extraction and the outline, a
/// highlight of the start, the end and (for short files) all of it, and an edit at the
/// start and at the end with a re-highlight.
fn exercise(src: &str) {
    let mut scanner = Scanner::new();
    let _ = scanner.scan(src.as_bytes()).modules.len();
    let mut indexer = FileIndexer::new();
    let _ = indexer.index(src.as_bytes()).modules.len();
    let mut file = ParsedFile::new(src.to_owned());
    let mut outline = Vec::new();
    file.outline_into(&mut outline);
    let mut h = Highlighter::new();
    let mut out: Vec<HighlightSpan> = Vec::new();
    let n = src.len();
    let window = 8 * 1024;
    h.highlight(&file, 0..window.min(n), &mut out);
    h.highlight(&file, n.saturating_sub(window)..n, &mut out);
    if n <= 256 * 1024 {
        h.highlight(&file, 0..n, &mut out);
    }
    file.edit(0, 0, "x");
    let n = file.text().len();
    file.edit(n, n, "\n# end\n");
    let n = file.text().len();
    h.highlight(&file, n.saturating_sub(window)..n, &mut out);
}

/// Runs `exercise(src)` on a small stack within `limit`, naming `what` on failure.
fn check(what: &str, src: String, limit: Duration) {
    let t = Instant::now();
    let r = std::thread::Builder::new()
        .name(what.to_owned())
        .stack_size(STACK)
        .spawn(move || exercise(&src))
        .unwrap()
        .join();
    assert!(r.is_ok(), "{what}: panicked");
    let took = t.elapsed();
    assert!(took < limit, "{what}: {took:?} (budget {limit:?})");
    eprintln!("{what}: {took:?}");
}

fn module(body: &str) -> String {
    format!("defmodule Deep do\n  def f do\n{body}\n  end\nend\n")
}

/// Deep nesting of every bracket and block form, and a long pipeline: the extractor and the
/// highlighter walk trees whose depth grows with it.
#[test]
fn deep_nesting_stays_on_a_small_stack() {
    let n = 5_000;
    let cases = [
        ("lists", format!("{}1{}", "[".repeat(n), "]".repeat(n))),
        ("tuples", format!("{}1{}", "{".repeat(n), "}".repeat(n))),
        ("parens", format!("{}1{}", "(".repeat(n), ")".repeat(n))),
        ("maps", format!("{}1{}", "%{a: ".repeat(n), "}".repeat(n))),
        (
            "fns",
            format!("{}1{}", "fn -> ".repeat(2_000), " end".repeat(2_000)),
        ),
        (
            "do blocks",
            format!("{}1{}", "if x do\n".repeat(2_000), "\nend".repeat(2_000)),
        ),
        (
            "modules",
            format!(
                "{}def g, do: 1\n{}",
                (0..1_000)
                    .map(|i| format!("defmodule M{i} do\n"))
                    .collect::<String>(),
                "end\n".repeat(1_000)
            ),
        ),
        ("pipeline", format!("x{}", "\n|> f()".repeat(2_000))),
        ("operators", format!("1{}", " + 1".repeat(20_000))),
        (
            "interpolation",
            format!("{}x{}", "\"#{".repeat(1_000), "}\"".repeat(1_000)),
        ),
    ];
    for (what, body) in cases {
        check(what, module(&body), budget(1_500));
    }
}

/// Literals of megabytes: one string, one atom, one number, one sigil, one comment line.
#[test]
fn huge_literals_are_linear() {
    let mb = 2 << 20;
    let cases = [
        ("string", format!("x = \"{}\"", "a".repeat(mb))),
        ("atom", format!("x = :{}", "a".repeat(mb))),
        ("quoted atom", format!("x = :\"{}\"", "a ".repeat(mb / 2))),
        ("integer", format!("x = {}", "9".repeat(mb))),
        ("sigil", format!("x = ~s({})", "a".repeat(mb))),
        ("charlist", format!("x = '{}'", "a".repeat(mb))),
        ("comment", format!("# {}", "a".repeat(mb))),
        ("binary", format!("x = <<{}>>", "1, ".repeat(mb / 3))),
    ];
    for (what, body) in cases {
        check(what, module(&body), budget(2_500));
    }
}

/// A 10,000-line file whose first line opens a string that never closes: every later token
/// is inside it. Main took the same path as a closed one; the case is about time and no
/// crash.
#[test]
fn unterminated_strings_at_the_top_of_a_large_file() {
    let mut rest = String::new();
    for i in 0..2_000 {
        rest.push_str(&format!(
            "  def f{i}(a, b) do\n    a + b * {i}\n  end\n  # note {i}\n\n"
        ));
    }
    let openers = [
        ("heredoc", "\"\"\"\n"),
        ("charlist heredoc", "'''\n"),
        ("string", "\""),
        ("sigil heredoc", "~S\"\"\"\n"),
        ("H heredoc", "~H\"\"\"\n<div>\n"),
        ("interpolation", "\"#{"),
        ("sigil", "~r/"),
        ("quoted atom", ":\""),
        ("char", "?"),
        ("map", "%{"),
    ];
    for (what, open) in openers {
        let src = format!("{open}defmodule Big do\n{rest}end\n");
        check(what, src, budget(1_500));
    }
}

/// NUL bytes and other control characters inside and between tokens.
#[test]
fn nul_and_control_bytes() {
    let base = "defmodule A do\n  def f(x), do: \"s#{x}\" <> 'c'\n  @doc \"\"\"\n  d\n  \"\"\"\n  def g, do: :ok\nend\n";
    let mut rng = Rng(0x1150_1155);
    for round in 0..200 {
        let mut s: Vec<char> = base.chars().collect();
        for _ in 0..1 + rng.below(8) {
            let at = rng.below(s.len() + 1);
            let c = ['\0', '\u{1}', '\u{7f}', '\u{feff}', '\r', '\u{2028}', '\t'][rng.below(7)];
            s.insert(at, c);
        }
        check(
            &format!("control bytes {round}"),
            s.into_iter().collect(),
            budget(200),
        );
    }
    check("all NUL", "\0".repeat(1 << 20), budget(1_000));
}

/// Seeded random text: valid UTF-8 of every class (ASCII punctuation the lexer cares about,
/// multi-byte characters, controls). Fixed seeds, so a failure reproduces.
#[test]
fn seeded_random_text() {
    let alphabet: Vec<char> =
        "defmoduleendfndo \n\t\"'#{}[]()<>%~:@?|\\/=-+*&^!.,;_aZ09\u{0}\u{e9}\u{1f600}\u{30c6}\r"
            .chars()
            .collect();
    for seed in 1..=64u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let len = 1 + rng.below(20_000);
        let s: String = (0..len)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect();
        check(&format!("random seed {seed}"), s, budget(500));
    }
}

/// IEX-05: a `~H` template of n lines inside a LiveView, and the same markup as a
/// `.heex`-sized template, highlighted at its end (the visible window), as the editor does
/// after each keystroke. Linear: 50k lines may cost at most ~5 × 10k + slack, never 25 ×.
#[test]
fn large_heex_templates_highlight_in_linear_time() {
    let markup = |n: usize| {
        let mut s = String::new();
        for i in 0..n {
            match i % 5 {
                0 => s.push_str(&format!(
                    "    <div class=\"row-{i}\" id={{\"r#{{@id}}\"}}>\n"
                )),
                1 => s.push_str("      <.link navigate={~p\"/x\"}>Go</.link>\n"),
                2 => s.push_str(&format!(
                    "      <%= if @show do %>{{@count + {i}}}<% end %>\n"
                )),
                3 => s.push_str("      <span :for={x <- @items}>{x}</span>\n"),
                _ => s.push_str("    </div>\n"),
            }
        }
        s
    };
    let mut times = Vec::new();
    for n in [1_000usize, 10_000, 50_000] {
        let src = format!(
            "defmodule W.Live do\n  use Phoenix.LiveView\n  def render(assigns) do\n    ~H\"\"\"\n{}    \"\"\"\n  end\nend\n",
            markup(n)
        );
        let file = ParsedFile::new(src);
        let mut h = Highlighter::new();
        let mut out = Vec::new();
        let len = file.text().len();
        // First highlight builds the template's layer; then the per-keystroke cost.
        let t = Instant::now();
        h.highlight(&file, len.saturating_sub(4096)..len, &mut out);
        let first = t.elapsed();
        let mut file = file;
        let t = Instant::now();
        for k in 0..20 {
            let at = file.text().len() - 30;
            file.edit(at, at, if k % 2 == 0 { "x" } else { "y" });
            let len = file.text().len();
            h.highlight(&file, len.saturating_sub(4096)..len, &mut out);
        }
        let per_key = t.elapsed() / 20;
        // Under the cap the markup has attributes; over it, the sigil's string colouring.
        let attrs = out
            .iter()
            .any(|s| s.kind == ide_index::HighlightKind::Attribute);
        assert_eq!(attrs, len < ide_index::HEEX_MAX_BYTES, "{n} lines");
        eprintln!("~H {n} lines: first {first:?}, per keystroke {per_key:?}");
        times.push((n, first, per_key));
    }
    // ≈ 40 bytes a line: 1,000 lines are under `HEEX_MAX_BYTES` and highlighted; the
    // larger ones keep the sigil's colouring and cost no template parse.
    let (_, f1, k1) = times[0];
    const { assert!(40_000 < ide_index::HEEX_MAX_BYTES) };
    assert!(
        k1 < budget(8),
        "a 1,000-line template costs {k1:?} per keystroke (first highlight {f1:?})"
    );
    let (_, f10, k10) = times[1];
    let (_, f50, k50) = times[2];
    // What is left over the cap is the Elixir layer re-lexing the sigil (one token): linear.
    let slack = Duration::from_millis(5);
    assert!(
        f50 < f10 * 10 + slack,
        "first highlight superlinear: {times:?}"
    );
    assert!(
        k50 < k10 * 10 + slack,
        "per keystroke superlinear: {times:?}"
    );
}
