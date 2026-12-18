//! Deterministic generator for large Elixir fixtures (spec §11.1 item 2 "large-file fixture
//! for budgets"). Generated at test/bench time instead of committing multi-megabyte files.
//!
//! The text is realistic module code (docs, specs, multi-clause functions with guards,
//! pipes, `case`/`with`, heredocs, sigils, a nested module), repeated with distinct names.

use std::fmt::Write as _;

/// Generates an Elixir source of at least `min_lines` lines (whole modules; ~90 lines each).
pub fn large_file(min_lines: usize) -> String {
    let mut out = String::with_capacity(min_lines * 36);
    let mut i = 0usize;
    let mut lines = 0usize;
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

fn module(o: &mut String, i: usize) {
    let _ = write!(
        o,
        r##"defmodule Generated.Module{i} do
  @moduledoc """
  Generated module {i} for parser benchmarks.

      iex> Generated.Module{i}.double(2)
      4
  """

  alias Generated.Module{i}.Helper
  import Enum, only: [map: 2, reduce: 3]

  @type t :: %{{id: integer(), name: String.t(), tags: [atom()]}}
  @callback handle(t()) :: :ok | {{:error, term()}}

  @doc "Doubles a number."
  @spec double(number()) :: number()
  def double(x) when is_integer(x), do: x * 2
  def double(x) when is_float(x), do: x * 2.0

  @doc "Builds a record with defaults."
  @spec build(integer(), String.t(), [atom()]) :: t()
  def build(id, name \\ "item-{i}", tags \\ []) do
    %{{id: id, name: name, tags: tags}}
  end

  def classify(%{{tags: tags}} = record) do
    case tags do
      [] -> {{:untagged, record}}
      [:urgent | _rest] -> {{:urgent, record}}
      tags when length(tags) > 3 -> {{:busy, record}}
      _ -> {{:normal, record}}
    end
  end

  def pipeline(items) do
    items
    |> map(&double/1)
    |> Enum.filter(&(&1 > {i}))
    |> reduce(0, fn x, acc -> acc + x end)
  end

  def lookup(store, id) do
    with {{:ok, record}} <- Map.fetch(store, id),
         {{:ok, name}} <- Map.fetch(record, :name) do
      {{:ok, "#{{name}} (#{{id}})"}}
    else
      :error -> {{:error, :not_found}}
    end
  end

  defp private_helper(value, opts) when is_list(opts) do
    prefix = Keyword.get(opts, :prefix, ~s(gen-))
    pattern = ~r/^[a-z]+_{i}$/i
    {{prefix <> to_string(value), Regex.match?(pattern, "abc_{i}")}}
  end

  defmacro trace(expr) do
    quote do
      result = unquote(expr)
      IO.inspect(result, label: "trace {i}")
      result
    end
  end

  defmodule Helper do
    @moduledoc false
    def format(value), do: inspect(value, pretty: true)
    def words, do: ~w(alpha beta gamma delta)a
  end

  def message(name) do
    """
    Hello #{{name}},
    this is module {i} speaking.
    """
  end
end

"##
    );
}

/// The byte offset of the middle of `text`, moved back to a line start (for edits that land
/// in ordinary code, not in a string).
pub fn middle_line_start(text: &str) -> usize {
    let mid = text.len() / 2;
    text[..mid].rfind('\n').map_or(0, |p| p + 1)
}
