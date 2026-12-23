defmodule SampleBank.O02.Limits do
  @moduledoc false

  def check(cents) do
    if cents > 10_000 do
      {:error, :over_limit}
    else
      :ok

  end

  def max, do: 10_000
end
