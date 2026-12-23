defmodule SampleBank.O02.Audit do
  @moduledoc false

  require Logger

  def flag(holder), do: Logger.warn("flagged " <> holder)
end
