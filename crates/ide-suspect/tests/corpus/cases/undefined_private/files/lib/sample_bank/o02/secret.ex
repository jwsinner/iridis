defmodule SampleBank.O02.Secret do
  @moduledoc false

  def visible, do: hidden()

  defp hidden, do: :ok
end
