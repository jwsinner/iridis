defmodule SampleBank.O02.Kinds do
  @moduledoc false

  def rate(kind) do
    case kind do
      :savings -> 150
      :checking -> 0
    end
  end
end
