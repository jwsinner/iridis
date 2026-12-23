defmodule SampleBank.O02.Export do
  @moduledoc false

  def to_json(account), do: Jason.encode!(account)
end
