defmodule SampleBank.TplCheck do
  @moduledoc false
  alias SampleBank.Money, as: M

  defmacro kw(name, list) do
    quote location: :keep do
      def unquote(name)(), do: [unquote_splicing(list)]
    end
  end

  defmacro nested(x) do
    inner = quote do: unquote(x) * 2
    quote do
      {unquote(inner), unquote(quote(do: 1 + unquote(x)))}
    end
  end

  defmacro outer do
    quote do
      quote do: unquote(:deep) + unquote(unquote(:shallow))
    end
  end

  defmacro bound(v) do
    quote bind_quoted: [v: v] do
      v + 1
    end
  end

  defmacro hygiene(x) do
    quote do
      y = unquote(x)
      if y > 0, do: M.new(y), else: var!(z)
    end
  end
end
