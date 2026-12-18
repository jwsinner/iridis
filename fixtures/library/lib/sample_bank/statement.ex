defmodule SampleBank.Statement do
  @moduledoc "Renders a plain-text statement from ledger entries."

  import Enum, only: [map_join: 3]

  alias SampleBank.Formattable

  @doc """
  Renders `entries` under a title.

  Options: `:title` (default `"Statement"`).
  """
  @spec render([SampleBank.Ledger.entry() | SampleBank.Money.t()], keyword()) :: String.t()
  def render(entries, opts \\ []) do
    title = Keyword.get(opts, :title, "Statement")
    body = map_join(entries, "\n", &Formattable.format/1)

    """
    #{title}
    #{String.duplicate("=", String.length(title))}
    #{body}
    """
  end
end
