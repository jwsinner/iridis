defmodule SampleBank.O02.Local do
  @moduledoc false

  def show(cents), do: fomat(cents)

  defp format(cents), do: Integer.to_string(cents) <> " cents"
end
