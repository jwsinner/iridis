defmodule SampleBank.Macros do
  @moduledoc "Guards and compile-time helpers shared by the bank modules."

  @doc "A non-negative integer amount of cents."
  defguard is_amount(value) when is_integer(value) and value >= 0

  @doc """
  Defines a zero-arity function returning a constant.

      defconst :max_rate_bps, 500
  """
  defmacro defconst(name, value) do
    quote do
      def unquote(name)(), do: unquote(value)
    end
  end

  @doc false
  defmacro __using__(opts) do
    currency = Keyword.get(opts, :currency, :USD)

    quote do
      import SampleBank.Macros
      @default_currency unquote(currency)

      @doc "Currency this module reports in."
      def default_currency, do: @default_currency
    end
  end

  defmacrop label(name) do
    quote do
      "const:" <> Atom.to_string(unquote(name))
    end
  end

  @doc "Debug label for a constant name."
  @spec const_label(atom()) :: String.t()
  def const_label(name) when is_atom(name), do: label(name)
end
