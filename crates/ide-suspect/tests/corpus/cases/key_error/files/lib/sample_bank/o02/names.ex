defmodule SampleBank.O02.Names do
  @moduledoc false

  def holder_name(account), do: String.capitalize(account.holdr)
end
