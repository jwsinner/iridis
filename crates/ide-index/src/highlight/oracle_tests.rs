//! The highlight rules (ADR 0330) produce exactly the spans of tree-sitter's query engine
//! over the bundled `highlights.scm` (the test-only oracle, `Highlighter::query_oracle`), on:
//!
//! - every `.ex`/`.exs` file under `fixtures/`, whole and in screen-sized and arbitrary byte
//!   windows, plus broken variants of each (truncated, spans deleted, tokens inserted) so
//!   `ERROR` trees are covered;
//! - a snippet exercising every pattern of the Elixir and HEEx queries;
//! - every `.ex`/`.exs` file of the fetched `phoenix-with-deps` fixture, deps included
//!   (skipped with a note when it is not fetched: `cargo xtask fixtures fetch
//!   phoenix-with-deps`).

// HOT-OK: test code formats paths and failure messages; not a hot path.
#![allow(clippy::disallowed_macros)]

#[path = "../../../../fixtures/support/fixture_paths.rs"]
mod fixture_paths;

use std::ops::Range;
use std::path::Path;

use crate::{HighlightSpan, Highlighter, ParsedFile, list_sources, testgen};

/// Every pattern of both queries at least once.
const ALL_PATTERNS: &str = r#"defmodule MyApp.Thing do
  @moduledoc """
  Docs with #{interp} and \n escape.
  """
  @moduledoc ~S"sigil doc"
  @doc false
  @typedoc 'charlist doc'
  @impl true
  @spec f(integer) :: :ok
  @attr nil
  @other_attr
  use GenServer
  import Enum, only: [map: 2]
  alias __MODULE__.Sub
  require Logger
  defstruct [:a, b: 1]
  defguard is_ok(x) when is_integer(x)
  def f(x) when x > 0, do: x
  def g, do: :ok
  def h |> pipe_def
  defp _unused(_x, y \\ 1), do: {y, __DIR__, __ENV__.file, __CALLER__, __STACKTRACE__}
  defmacro m(ast), do: quote(do: unquote(ast))
  def calls(x) do
    x |> Enum.map(&(&1 + 1)) |> bar() |> baz |> mod.field
    :erlang.term_to_binary(x)
    Kernel.length(x)
    map.field
    map.field.nested
    Mod.fun
    :ets.lookup
    obj.method()
    &Enum.count/1
    &(&1 * 2)
    &+/2
    fun.(1)
    a = %{"k" => 1, k: 2, "q": 3}
    <<1, 2::size(8)>>
    'chars#{x}'
    ?a
    ~r/re+/i
    ~R(re)
    ~s(string #{x})
    ~S[raw]
    ~w(a b c)a
    ~D[2020-01-01]
    1.5e3 + 0x1F - 0b1 * 0o7 / 1_000
    not true and false or nil
    x in [1, 2] and x not in [3]
    if x, do: 1, else: 2
    case x do
      {:ok, v} when v > 1 -> v
      _ -> raise "no"
    end
    for x <- [1], into: %{}, do: {x, x}
    with {:ok, a} <- f(), do: a, else: (_ -> :err)
    try do
      throw(:x)
    rescue
      e in RuntimeError -> reraise e, __STACKTRACE__
    catch
      :exit, _ -> :ok
    after
      :ok
    end
    receive do
      msg -> msg
    after
      100 -> :timeout
    end
    fn a, b -> a + b end
    cond do
      true -> super(x)
    end
    unless x, do: x
    x = 1; y = 2
    import(Foo)
  end

  def render(assigns) do
    ~H"""
    <!DOCTYPE html>
    <!-- comment -->
    <div class="x" id={@id} :if={@show} phx-click="go">
      <.link navigate={~p"/"}>home</.link>
      <MyApp.Components.button kind="primary" {@rest}>Go</MyApp.Components.button>
      <:slot name="s">slot</:slot>
      <%= @value %>
      <% x = 1 %>
      <%# eex comment %>
      <%!-- multiline --%>
      <input value=unquoted disabled />
      {@inner_content}
    </div>
    """
  end

  def broken_heex(assigns), do: ~H"<div <span"
end
"#;

struct Pair {
    rules: Highlighter,
    oracle: Highlighter,
    a: Vec<HighlightSpan>,
    b: Vec<HighlightSpan>,
    checked: usize,
}

impl Pair {
    fn new() -> Self {
        Pair {
            rules: Highlighter::new(),
            oracle: Highlighter::query_oracle(),
            a: Vec::new(),
            b: Vec::new(),
            checked: 0,
        }
    }

    fn compare(&mut self, f: &ParsedFile, range: Range<usize>, what: &str) {
        self.rules.highlight(f, range.clone(), &mut self.a);
        self.oracle.highlight(f, range.clone(), &mut self.b);
        self.checked += 1;
        if self.a == self.b {
            return;
        }
        let i = self
            .a
            .iter()
            .zip(&self.b)
            .position(|(x, y)| x != y)
            .unwrap_or(self.a.len().min(self.b.len()));
        let text = f.text();
        let show = |s: Option<&HighlightSpan>| match s {
            Some(s) => format!(
                "{}..{} {} {:?}",
                s.start,
                s.end,
                s.kind.name(),
                text.get(s.start as usize..s.end as usize).unwrap_or("?")
            ),
            None => "none".into(),
        };
        let at = self
            .a
            .get(i)
            .or(self.b.get(i))
            .map_or(0, |s| s.start as usize);
        let lo = text.floor_char_boundary(at.saturating_sub(80));
        let hi = text.ceil_char_boundary((at + 80).min(text.len()));
        panic!(
            "{what}, range {range:?}: span {i} differs\n  rules:  {}\n  oracle: {}\n  context: {:?}",
            show(self.a.get(i)),
            show(self.b.get(i)),
            &text[lo..hi]
        );
    }

    /// The whole file, 60-line windows, and a few arbitrary byte ranges.
    fn check_file(&mut self, text: &str, what: &str, windows: usize, seed: &mut u64) {
        let f = ParsedFile::new(text);
        let len = text.len();
        self.compare(&f, 0..len, what);
        let lines = f.lines().line_count() as u32;
        let step = (lines / windows.max(1) as u32).max(45);
        let mut l = 0;
        while l < lines {
            let a = f.lines().line_start(l).unwrap_or(0) as usize;
            let b = f.lines().line_start(l + 60).map_or(len, |o| o as usize);
            self.compare(&f, a..b, what);
            l += step;
        }
        for _ in 0..windows.min(4) {
            let a = rand(seed, len + 1);
            let b = a + rand(seed, len - a + 1);
            self.compare(&f, a..b, what);
        }
    }

    /// Broken variants: truncated, a span deleted, a token inserted.
    fn check_broken(&mut self, text: &str, what: &str, count: usize, seed: &mut u64) {
        const TOKENS: &[&str] = &[
            "do",
            "end",
            "\"",
            "#{",
            "~H\"\"\"\n<div",
            "|>",
            "@",
            "&",
            "(",
            "fn",
            "->",
            "\"\"\"",
            "%{",
            "<<",
            "when",
            ".",
            ":",
            "'",
            "~r/",
            "\\",
        ];
        for k in 0..count {
            let at = boundary(text, rand(seed, text.len() + 1));
            let broken = match k % 3 {
                0 => text[..at].to_owned(),
                1 => {
                    let end = boundary(text, (at + 1 + rand(seed, 40)).min(text.len()));
                    format!("{}{}", &text[..at], &text[end..])
                }
                _ => {
                    let t = TOKENS[rand(seed, TOKENS.len())];
                    format!("{}{t}{}", &text[..at], &text[at..])
                }
            };
            let f = ParsedFile::new(broken.as_str());
            self.compare(&f, 0..broken.len(), what);
            let a = boundary(&broken, at.saturating_sub(2000));
            let b = boundary(&broken, (at + 2000).min(broken.len()));
            self.compare(&f, a..b, what);
        }
    }
}

fn rand(seed: &mut u64, n: usize) -> usize {
    // xorshift64*
    *seed ^= *seed >> 12;
    *seed ^= *seed << 25;
    *seed ^= *seed >> 27;
    if n == 0 {
        return 0;
    }
    (seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as usize % n
}

fn boundary(s: &str, i: usize) -> usize {
    s.floor_char_boundary(i)
}

fn sources(root: &Path, deps: bool) -> Vec<(String, String)> {
    list_sources(root, deps)
        .unwrap()
        .into_iter()
        .filter_map(|(p, _)| {
            let t = std::fs::read_to_string(&p).ok()?;
            Some((p.display().to_string(), t))
        })
        .collect()
}

#[test]
fn every_pattern_matches_the_query_engine() {
    let mut p = Pair::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    p.check_file(ALL_PATTERNS, "all-patterns snippet", 8, &mut seed);
    p.check_broken(ALL_PATTERNS, "all-patterns snippet, broken", 120, &mut seed);
    // Every byte offset as a window start, short windows: range clipping at each node edge.
    let f = ParsedFile::new(ALL_PATTERNS);
    for a in (0..ALL_PATTERNS.len()).step_by(7) {
        p.compare(
            &f,
            a..(a + 23).min(ALL_PATTERNS.len()),
            "all-patterns, short windows",
        );
    }
    let big = testgen::large_file(1_500);
    p.check_file(&big, "testgen::large_file", 10, &mut seed);
    // Every highlight kind the theme maps occurs.
    let mut h = Highlighter::new();
    let mut out = Vec::new();
    h.highlight(&f, 0..ALL_PATTERNS.len(), &mut out);
    for k in crate::HighlightKind::ALL.iter().skip(1) {
        assert!(
            out.iter().any(|s| s.kind == *k),
            "no {} span in the snippet",
            k.name()
        );
    }
}

#[test]
fn fixtures_match_the_query_engine() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let files = sources(&root, true);
    assert!(files.len() > 20, "fixture set too small: {}", files.len());
    let mut p = Pair::new();
    let mut seed = 0x1234_5678_9ABC_DEF1;
    for (path, text) in &files {
        p.check_file(text, path, 6, &mut seed);
        p.check_broken(text, path, 9, &mut seed);
    }
    eprintln!("{} files, {} comparisons", files.len(), p.checked);
}

#[test]
fn phoenix_with_deps_matches_the_query_engine() {
    let Some(root) = fixture_paths::project_or_skip("phoenix-with-deps") else {
        return;
    };
    let files = sources(&root, true);
    assert!(
        files.len() > 1000,
        "phoenix-with-deps: {} files",
        files.len()
    );
    let mut p = Pair::new();
    let mut seed = 0x0F0F_1234_5555_AAAA;
    let mut bytes = 0usize;
    for (i, (path, text)) in files.iter().enumerate() {
        bytes += text.len();
        p.check_file(text, path, 3, &mut seed);
        if i % 4 == 0 {
            p.check_broken(text, path, 1, &mut seed);
        }
    }
    eprintln!(
        "phoenix-with-deps: {} files, {} MB, {} comparisons",
        files.len(),
        bytes / 1_000_000,
        p.checked
    );
}
