defmodule Parse.Sigils do
  @moduledoc "Every sigil delimiter and modifier."

  def strings do
    [
      ~s(parens),
      ~s[brackets],
      ~s{braces},
      ~s<angles>,
      ~s/slashes/,
      ~s|pipes|,
      ~s"double",
      ~s'single',
      ~S(no #{interpolation}),
      ~s(escaped \) paren)
    ]
  end

  def others do
    {~r/^a+b?$/iu, ~w(one two three)a, ~c(charlist), ~D[2024-01-31], ~T[23:59:59],
     ~N[2024-01-31 23:59:59], ~U[2024-01-31 23:59:59Z]}
  end

  def heredoc_sigils do
    ~s"""
    heredoc #{:sigil}
    """ <> ~S'''
    raw ''' heredoc
    '''
  end

  def multi_letter, do: ~SQL"SELECT 1"

  def last_one, do: :done
end
