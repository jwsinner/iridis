defmodule Parse.Heredocs do
  @moduledoc """
  A heredoc with "quotes", an escaped \""" delimiter and #{1 + 1} interpolation.

      iex> Parse.Heredocs.double(2)
      4
  """

  @doc ~S"""
  Raw heredoc: #{not_interpolated} and \n stays literal.
  """
  def double(x), do: x * 2

  @doc '''
  Charlist heredoc.
  '''
  def charlist_doc, do: :ok

  def message(name) do
    """
    Hello #{name},
      indented line
    def not_a_function(x), do: x
    """
  end

  def after_heredocs(a, b \\ 1), do: a + b
end
