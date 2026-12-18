//! Deterministic Elixir source for the large-file fixture (B-01 "50k-line fixture"),
//! generated at test and bench time instead of committed. Shaped like ide-index's
//! `testgen::large_file` (realistic module code, ~25 bytes per line) without depending on
//! ide-index, whose C parser cannot be cross-compiled from this host. A few non-ASCII
//! characters per module keep UTF-16 and char conversions honest.

#![allow(dead_code)] // shared by several test and bench targets

use std::fmt::Write as _;

/// Elixir source of at least `min_lines` lines (whole modules).
pub fn large_file(min_lines: usize) -> String {
    let mut out = String::with_capacity(min_lines * 21);
    let mut lines = 0usize;
    let mut i = 0usize;
    while lines < min_lines {
        let before = out.len();
        module(&mut out, i);
        lines += out.as_bytes()[before..]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        i += 1;
    }
    out
}

/// Exactly `len` bytes of the same kind of text (cut back to a char boundary), for pastes.
pub fn paste(len: usize) -> String {
    let mut p = large_file(len / 16);
    let mut n = len.min(p.len());
    while !p.is_char_boundary(n) {
        n -= 1;
    }
    p.truncate(n);
    p
}

/// Offset in the middle of `text`, a few bytes into a line (ordinary code).
pub fn cursor(text: &str) -> usize {
    text[..text.len() / 2].rfind('\n').unwrap() + 5
}

fn module(o: &mut String, i: usize) {
    let _ = write!(
        o,
        r##"defmodule Gen.Module{i} do
  @moduledoc """
  Generated module {i} — café ✓.
  """

  alias Gen.Module{i}.Helper

  @type t :: %{{id: integer(), tags: [atom()]}}

  @doc "Doubles a number."
  @spec double(number()) :: number()
  def double(x) when is_integer(x), do: x * 2
  def double(x), do: x * 2.0

  def build(id, name \\ "item-{i}") do
    %{{id: id, name: name, tags: []}}
  end

  def classify(%{{tags: tags}} = r) do
    case tags do
      [] -> {{:untagged, r}}
      [:urgent | _] -> {{:urgent, r}}
      _ -> {{:normal, r}}
    end
  end

  def pipeline(items) do
    items
    |> Enum.map(&double/1)
    |> Enum.filter(&(&1 > {i}))
    |> Enum.reduce(0, &+/2)
  end

  defp helper(v, opts) do
    prefix = Keyword.get(opts, :p, ~s(g-))
    {{prefix <> to_string(v), "😀"}}
  end

  defmodule Helper do
    @moduledoc false
    def format(v), do: inspect(v)
  end
end

"##
    );
}
