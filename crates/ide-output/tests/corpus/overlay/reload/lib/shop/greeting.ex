defmodule Shop.Greeting do
  @moduledoc "Touched by the recompile corpus: carries an unused variable."

  def hello(name) do
    greeting = "Hello"
    "Hi, #{name}!"
  end
end
