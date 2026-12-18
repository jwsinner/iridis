defmodule Parse.KeywordForms, do: (def one_liner, do: :ok)

defmodule Parse.Operators do
  def left <~> right, do: {left, right}
  def -value, do: {:neg, value}
  def unquote(:dynamic)(), do: :skipped

  def multi(a, b \\ 2, c \\ 3, opts) when is_list(opts), do: {a, b, c, opts}
  def multi(a, opts), do: {a, opts}

  def olá(mundo), do: mundo
  def question?(x), do: !!x
  def bang!(x), do: x

  defp kw(opts \\ [a: 1], extra: x), do: {opts, x}
end
