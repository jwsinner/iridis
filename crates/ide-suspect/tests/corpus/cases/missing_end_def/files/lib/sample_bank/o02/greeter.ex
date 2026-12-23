defmodule SampleBank.O02.Greeter do
  @moduledoc false

  def hello(name) do
    greeting = "Hello, " <> name
    greeting <> "!"

  def bye(name), do: "Bye, " <> name
end
