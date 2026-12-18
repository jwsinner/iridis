defmodule Parse.CompileError do
  @moduledoc "Syntactically valid; `mix compile` rejects it."

  def calls_missing(x), do: missing_function(x)

  def wrong_arity, do: calls_missing(1, 2)

  def unbound, do: undefined_variable + 1
end
