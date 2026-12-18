defmodule Broken.MidEdit do
  @moduledoc "The user is typing; nothing below is finished."

  def complete(a), do: a + 1

  def half_typed(arg1, arg2

  def missing_end(x) do
    case x do
      :ok -> :fine
      {:error, reason} ->
  end

  def after_errors(value) when is_integer(value) do
    value * 2
  end

  defp private_tail(list) do
    Enum.map(list, fn item ->
      item
  end

  defmodule Nested do
    def still_found, do: [1, 2,
  end
