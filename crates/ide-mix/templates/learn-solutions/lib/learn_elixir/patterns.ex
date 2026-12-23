defmodule LearnElixir.Patterns do
  @moduledoc false

  def greet(%{name: name}), do: "Hello, #{name}!"

  def swap({a, b}), do: {b, a}

  def first([]), do: nil
  def first([first | _rest]), do: first
end
