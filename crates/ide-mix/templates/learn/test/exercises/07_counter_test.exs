defmodule LearnElixir.CounterTest do
  # Exercise 7: processes and GenServer. Your answer goes in lib/learn_elixir/counter.ex.
  # Guide: https://hexdocs.pm/elixir/genservers.html
  use ExUnit.Case, async: true

  alias LearnElixir.Counter

  test "a new counter starts where it is told to" do
    counter = start_supervised!({Counter, 5})
    assert Counter.value(counter) == 5
  end

  test "increment/1 adds one each time" do
    counter = start_supervised!({Counter, 0})
    Counter.increment(counter)
    Counter.increment(counter)
    assert Counter.value(counter) == 2
  end

  test "each counter is its own process with its own state" do
    a = start_supervised!({Counter, 0}, id: :a)
    b = start_supervised!({Counter, 0}, id: :b)
    Counter.increment(a)
    assert {Counter.value(a), Counter.value(b)} == {1, 0}
  end
end
