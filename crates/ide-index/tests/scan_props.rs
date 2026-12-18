//! Property and edge-case tests for the cold scanner (A-10b).
//!
//! 1. Lexical edge cases, each followed by a marker `def`: the scanner must extract exactly
//!    what tree-sitter extracts (so the marker lands in the right module with the right
//!    span: no desynchronised `do`/`end` depth).
//! 2. Generated programs: random nestings of strings, charlists, sigils (all delimiters,
//!    modifiers, upper- and lowercase), heredocs, interpolation, comments, `?x` chars,
//!    atoms, keyword lists, `do`/`end`, `fn`/`end` and keyword `do:` forms, inside random
//!    module/def/describe/test structure. Each must be valid Elixir for tree-sitter (no
//!    error nodes) and the scanner must agree with it exactly.
//! 3. Invalid input: random truncations and deletions of the generated programs never
//!    panic, and modules after a broken one are still found.
//!
//! Deterministic (seeded); `SCAN_PROPS_CASES=n` runs more cases.

// HOT-OK: test code formats sources and messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use ide_index::{FileIndexer, FileSymbols, Scanner, dump};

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
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
}

fn cases() -> usize {
    std::env::var("SCAN_PROPS_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300)
}

/// Compares both engines on `src`; returns tree-sitter's symbols.
#[track_caller]
fn agree(ts: &mut FileIndexer, sc: &mut Scanner, src: &str) -> FileSymbols {
    let a = ts.index(src.as_bytes()).clone();
    assert_eq!(
        a.error_nodes + a.missing_nodes,
        0,
        "test input must be valid Elixir for tree-sitter:\n{src}"
    );
    let b = sc.scan(src.as_bytes());
    if &a != b {
        panic!(
            "scanner differs from tree-sitter on:\n{src}\n--- tree-sitter\n{}--- scanner\n{}",
            dump(src, &a),
            dump(src, b)
        );
    }
    a
}

/// Expressions that look like other tokens to a naive lexer.
const EDGE_CASES: &[&str] = &[
    // Strings, escapes, interpolation (nested), keywords inside literals.
    r##""do end""##,
    r##""a \" end \\" <> "b""##,
    r##""#{"nested #{"deep #{1 + 2}"} end"} do""##,
    r##""#{fn -> :end end.()}""##,
    r##""#{%{a: "}"}}""##,
    r##""no #interp #{} here""##,
    // Charlists.
    r"'it\'s end'",
    r"'#{:x} do'",
    // Sigils: every delimiter, modifiers, raw uppercase, multi-letter, escapes.
    r"~s(a end)",
    r"~s[a do]",
    r"~s{a}",
    r"~s<a>",
    r"~s/a\/b/",
    r"~s|a|",
    r##"~s"a\"b""##,
    r"~s'a'",
    r"~r/end\s+do/iu",
    r"~w(a b c)a",
    r"~S(no #{interp} \n)",
    r"~R/\d+/",
    r"~SQL[select end]",
    r"~s(#{~s[#{:deep}]})",
    r"~c(chars)",
    r"~D[2024-01-31]",
    // Heredocs, including sigil heredocs and closers that are not closers.
    "\"\"\"\n  end do \"\"\" inside\n  \"\"\"",
    "'''\n  x ''' not a closer mid-line\n  '''",
    "~S\"\"\"\n  #{raw} end\n  \"\"\"",
    "~s'''\n  #{:interp}\n  '''",
    "~H\"\"\"\n  <div :if={@x}>{@y}</div>\n  \"\"\"",
    // Comments.
    "# do\n  :x",
    "1 # \" end\n  + 2",
    // Characters.
    r##"?""##,
    "?#",
    r"?\\",
    "?)",
    "?d",
    r"?\s",
    "?é",
    "[?(, ?[, ?{]",
    // Atoms and keyword keys.
    ":do",
    ":end",
    r##":"end do""##,
    r##":"#{:x}""##,
    ":'quoted'",
    ":+",
    ":...",
    ":<<>>",
    ":%{}",
    "[do: 1, end: 2, fn: 3]",
    r##"%{"do": 1, "end #{1}": 2}"##,
    "[if: 1] ++ [unless: 2]",
    // Blocks and keyword forms.
    "if x(), do: :y, else: :z",
    "if x() do :y else :z end",
    "case 1 do\n    1 -> :a\n    _ -> :b\n  end",
    "fn x -> x end",
    "fn -> :ok end",
    "fn\n    1 -> :a\n    _ -> :b\n  end",
    "receive do\n    m -> m\n  after\n    10 -> :t\n  end",
    "try do\n    :a\n  rescue\n    e -> e\n  catch\n    k, v -> {k, v}\n  after\n    :ok\n  end",
    "with {:ok, a} <- {:ok, 1}, do: a",
    "for x <- [1], into: %{}, do: {x, x}",
    "quote do: unquote(1)",
    "quote do\n    def inside_quote, do: :x\n  end",
    // Unicode identifiers.
    "café = 1\n  café",
    "naïve? = true\n  naïve?",
    // Operators.
    "[1] |> Enum.map(&(&1 + 1)) |> Enum.sum()",
    "\"a\" <> \"b\"",
    "1..10//2",
    "&Enum.map/2",
    "a = 1\n  b = 2\n  a not in [b]",
    "x = %{a: 1}\n  %{x | a: 2}",
    "x = 1\n  ^x = 1",
    "[1] ++ [2] -- [3]",
    "1 <<< 2 ||| 3 &&& 4",
    "\"abc\" =~ ~r/b/",
    "<<a::8, b::binary>> = <<1, 2>>\n  {a, b}",
    "f = fn a, b -> a + b end\n  f.(1, 2)",
];

#[test]
fn lexical_edge_cases() {
    let mut ts = FileIndexer::new();
    let mut sc = Scanner::new();
    for (i, e) in EDGE_CASES.iter().enumerate() {
        let src = format!(
            "defmodule Edge{i} do\n  def before_{i}, do: :ok\n\n  def edge_{i} do\n  {e}\n  end\n\n  def after_{i}(x), do: x\nend\n\ndefmodule Next{i} do\n  def next_{i}, do: :ok\nend\n"
        );
        let syms = agree(&mut ts, &mut sc, &src);
        assert_eq!(syms.modules.len(), 2, "both modules found:\n{src}");
        assert_eq!(syms.functions.len(), 4, "every def found:\n{src}");
        // The marker after the tricky expression is in the first module.
        let after = syms
            .functions
            .iter()
            .find(|f| src.get(f.name.bytes()) == Some(&format!("after_{i}")))
            .unwrap_or_else(|| panic!("after_{i} missing:\n{src}"));
        assert_eq!(after.module, 0);
    }
}

/// Random program generator. Every production is valid Elixir.
struct Gen {
    rng: Rng,
    names: usize,
}

const LEAVES: &[&str] = &[
    "1",
    "1.5e3",
    "0x1F",
    ":ok",
    ":do",
    ":end",
    "nil",
    "true",
    "x",
    "café",
    "@attr",
    "?a",
    "?\"",
    "?#",
    r"?\\",
    "?)",
    r##""plain""##,
    r##""esc \" \\ \#{not}""##,
    "'chars'",
    r"~S(raw #{x} \n)",
    "~SQL[a end]",
    "~r/a\\/b/i",
    "~w(a b)a",
    r##":"quoted end""##,
    "&Enum.map/2",
    "&(&1 + 1)",
    "__MODULE__",
    "Mod.Sub.f()",
    "[]",
    "%{}",
    "{}",
];

const DELIMS: &[(&str, &str)] = &[
    ("(", ")"),
    ("[", "]"),
    ("{", "}"),
    ("<", ">"),
    ("/", "/"),
    ("|", "|"),
    ("\"", "\""),
    ("'", "'"),
];

impl Gen {
    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        format!("{prefix}{}", self.names)
    }

    /// Text that is safe inside any quoted body with closer `close` (no closer, no
    /// backslash, no `#`), with keywords and brackets a naive lexer would act on.
    fn filler(&mut self, close: &str) -> String {
        let words = [
            " do ", " end ", " fn ", "(", ")", "[", "]", "{", "}", "<", ">", "\"", "'", "|", "/",
            "é", ":", "?", " ", "\n",
        ];
        let mut s = String::new();
        for _ in 0..self.rng.below(4) {
            let w = words[self.rng.below(words.len())];
            if !close.contains(w.trim()) || w.trim().is_empty() {
                s.push_str(w);
            }
        }
        // A newline right before a heredoc closer would end it early; keep bodies flat.
        s.replace('\n', " ")
    }

    fn interp(&mut self, depth: usize, close: &str) -> String {
        if depth == 0 || self.rng.below(3) == 0 {
            return self.filler(close);
        }
        let inner = self.expr(depth - 1);
        format!("{}#{{{inner}}}{}", self.filler(close), self.filler(close))
    }

    /// A subexpression: block and keyword forms are parenthesised, since a `do` block or
    /// trailing keywords would otherwise attach to the enclosing call.
    fn expr(&mut self, depth: usize) -> String {
        let (s, block) = self.form(depth);
        if block { format!("({s})") } else { s }
    }

    /// A statement (def body, test body): block and keyword forms stay bare.
    fn stmt(&mut self, depth: usize) -> String {
        self.form(depth).0
    }

    fn form(&mut self, depth: usize) -> (String, bool) {
        if depth == 0 {
            return (self.rng.pick(LEAVES).to_string(), false);
        }
        let d = depth - 1;
        let k = self.rng.below(22);
        let s = match k {
            0 => format!("\"{}\"", self.interp(depth, "\"")),
            1 => format!("'{}'", self.interp(depth, "'")),
            2 => {
                let (o, c) = DELIMS[self.rng.below(DELIMS.len())];
                let letter = self.rng.pick(&["s", "r", "w", "c"]);
                let mods = self.rng.pick(&["", "", "i", "a", "u"]);
                let mods = if letter == "s" || letter == "c" {
                    ""
                } else {
                    mods
                };
                format!("~{letter}{o}{}{c}{mods}", self.interp(depth, c))
            }
            3 => {
                let (o, c) = DELIMS[self.rng.below(DELIMS.len())];
                let letter = self.rng.pick(&["S", "R", "W", "SQL", "H"]);
                // Raw sigils: `#{` is plain text, but the closer must not appear.
                let body = self.filler(c).replace(['\\'], "");
                if letter == "H" {
                    return ("~H\"<p>{@x}</p>\"".to_string(), false);
                }
                let raw = if c == "}" { "#raw" } else { "#{raw}" };
                format!("~{letter}{o}{body} {raw}{c}")
            }
            4 => {
                let q = self.rng.pick(&["\"\"\"", "'''"]);
                let body = self.interp(depth, q);
                format!("{q}\n    {body}\n    {q}")
            }
            5 => {
                let s = self.rng.pick(&["~s", "~S", "~w"]);
                let body = if s == "~S" {
                    "#{raw} \"\"\" not closed".to_string()
                } else {
                    self.interp(depth, "\"\"\"")
                };
                format!("{s}\"\"\"\n    {body}\n    \"\"\"")
            }
            6 => format!("[{}, {}]", self.expr(d), self.expr(d)),
            7 => format!("{{{}, {}}}", self.expr(d), self.expr(d)),
            8 => format!(
                "%{{a: {}, \"do\": {}, end: {}}}",
                self.expr(d),
                self.expr(d),
                self.expr(d)
            ),
            9 => format!("fn -> {} end", self.expr(d)),
            10 => format!(
                "fn\n    {} -> {}\n    _ -> {}\n  end",
                self.rng.pick(&["1", ":a", "[]"]),
                self.expr(d),
                self.expr(d)
            ),
            11 => format!(
                "if {} do\n    {}\n  else\n    {}\n  end",
                self.expr(d),
                self.expr(d),
                self.expr(d)
            ),
            12 => format!(
                "if {}, do: {}, else: {}",
                self.expr(d),
                self.expr(d),
                self.expr(d)
            ),
            13 => format!(
                "case {} do\n    {} -> {}\n  end",
                self.expr(d),
                self.rng.pick(&["_", "{:ok, v}", "%{a: _}", "[_ | _]"]),
                self.expr(d)
            ),
            14 => format!("Enum.map({}, fn x -> {} end)", self.expr(d), self.expr(d)),
            15 => format!("{} |> f({})", self.expr(d), self.expr(d)),
            16 => format!("{} <> {}", self.expr(d), self.expr(d)),
            17 => format!("({} # comment do \" end\n  )", self.expr(d)),
            18 => format!("[do: {}, end: {}]", self.expr(d), self.expr(d)),
            19 => format!("quote do: {}", self.expr(d)),
            20 => format!("for x <- {}, do: {}", self.expr(d), self.expr(d)),
            _ => format!(":\"{}\"", self.interp(depth, "\"")),
        };
        (s, matches!(k, 11 | 12 | 13 | 18 | 19 | 20))
    }

    fn def(&mut self, out: &mut String) {
        let name = self.name("f");
        let kind = self.rng.pick(&["def", "defp", "defmacro"]);
        let args = self.rng.pick(&[
            "",
            "()",
            "(a)",
            "(a, b \\\\ 1)",
            "(%{} = m)",
            // Heads without parentheses.
            " a",
            " a, b \\\\ 1",
            " (x)",
            " [h | t]",
        ]);
        let depth = 1 + self.rng.below(4);
        let body = self.stmt(depth);
        match self.rng.below(3) {
            0 => out.push_str(&format!("  {kind} {name}{args}, do: {body}\n")),
            1 => out.push_str(&format!(
                "  {kind} {name}{args} when is_atom(:x) do\n    {body}\n  end\n"
            )),
            _ => out.push_str(&format!("  {kind} {name}{args} do\n    {body}\n  end\n")),
        }
    }

    fn module(&mut self, out: &mut String, depth: usize) {
        let name = self.name("M");
        out.push_str(&format!("defmodule {name} do\n"));
        if self.rng.below(2) == 0 {
            out.push_str(&format!(
                "  @spec f(term) :: {}\n",
                self.rng.pick(&[":ok", "[atom]", "%{a: 1}"])
            ));
        }
        for _ in 0..1 + self.rng.below(3) {
            match self.rng.below(6) {
                0 if depth > 0 => self.module(out, depth - 1),
                1 => {
                    let t = self.stmt(2);
                    out.push_str(&format!(
                        "  describe \"d {}\" do\n    test \"t\" do\n      {t}\n    end\n  end\n",
                        self.filler("\"")
                    ));
                }
                2 => out.push_str(&format!("  @attr {}\n", self.expr(1))),
                _ => self.def(out),
            }
        }
        out.push_str("end\n");
    }

    fn program(&mut self) -> String {
        let mut out = String::new();
        for _ in 0..1 + self.rng.below(3) {
            self.module(&mut out, 2);
            out.push('\n');
        }
        out
    }
}

#[test]
fn generated_programs_agree() {
    let mut ts = FileIndexer::new();
    let mut sc = Scanner::new();
    let mut invalid = 0;
    let n = cases();
    for seed in 0..n as u64 {
        let mut g = Gen {
            rng: Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1),
            names: 0,
        };
        let src = g.program();
        // The generator aims for valid code; the few programs tree-sitter rejects (rare
        // corner interactions) are skipped and counted, not compared.
        let a = ts.index(src.as_bytes());
        if a.error_nodes + a.missing_nodes > 0 {
            invalid += 1;
            continue;
        }
        agree(&mut ts, &mut sc, &src);
    }
    println!(
        "generated programs: {n}, compared {}, skipped as invalid {invalid}",
        n - invalid
    );
    assert!(
        invalid * 10 < n,
        "{invalid} of {n} generated programs invalid: the generator is broken"
    );
}

#[test]
fn invalid_input_never_panics() {
    let mut sc = Scanner::new();
    let n = cases();
    for seed in 0..n as u64 {
        let mut g = Gen {
            rng: Rng(seed.wrapping_mul(0xd1b5_4a32_d192_ed03) | 1),
            names: 0,
        };
        let src = g.program().into_bytes();
        // Truncation at every 7th byte, and single-byte deletions.
        for cut in (0..src.len()).step_by(7) {
            let s = sc.scan(&src[..cut]);
            assert!(s.modules.len() <= src.len());
        }
        for _ in 0..8 {
            let mut m = src.clone();
            let at = g.rng.below(m.len());
            m.remove(at);
            let _ = sc.scan(&m);
            let at = g.rng.below(m.len());
            m.insert(at, *b"\"'#{}()[]<>/|~?:\\\n".get(g.rng.below(18)).unwrap());
            let _ = sc.scan(&m);
        }
    }
    // Arbitrary bytes (not UTF-8).
    let mut rng = Rng(7);
    for _ in 0..200 {
        let bytes: Vec<u8> = (0..rng.below(300)).map(|_| rng.next() as u8).collect();
        let _ = sc.scan(&bytes);
    }
}

/// Code broken in the middle of a file: modules after the broken one are still found.
#[test]
fn modules_after_invalid_code_are_found() {
    let broken = [
        "def f(x do\n    x\n  end",
        "def f(x), do: [1, 2\n",
        "def f(x) do\n    x\n",
        "def f(x) do\n    x\n  end\n  end\n  end",
        "def f(x), do: )",
        "def f(x), do: %{a: }",
        "def f(x) do\n    fn -> x\n  end",
        "def f(x), do: x |>",
    ];
    let mut sc = Scanner::new();
    for b in broken {
        let src = format!(
            "defmodule First do\n  {b}\nend\n\ndefmodule Second do\n  def g, do: :ok\nend\n"
        );
        let s = sc.scan(src.as_bytes());
        let names: Vec<&str> = s
            .modules
            .iter()
            .map(|m| src.get(m.name.bytes()).unwrap_or(""))
            .collect();
        assert!(
            names.contains(&"Second"),
            "Second not found after {b:?}: {names:?}"
        );
        assert!(names.contains(&"First"), "First not found: {names:?}");
    }
}
