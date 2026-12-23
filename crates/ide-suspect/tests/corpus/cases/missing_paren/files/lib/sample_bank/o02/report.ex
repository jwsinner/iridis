defmodule SampleBank.O02.Report do
  @moduledoc false

  def line(name, cents) do
    IO.iodata_to_binary([name, ": ", Integer.to_string(cents)]
  end
end
