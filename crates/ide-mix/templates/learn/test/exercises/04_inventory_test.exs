defmodule LearnElixir.InventoryTest do
  # Exercise 4: maps. Your answer goes in lib/learn_elixir/inventory.ex.
  # Guide: https://hexdocs.pm/elixir/keywords-and-maps.html
  use ExUnit.Case, async: true

  alias LearnElixir.Inventory

  @stock %{"apples" => 3, "pears" => 0}

  test "count/2 reads a count, with 0 for unlisted items" do
    assert Inventory.count(@stock, "apples") == 3
    assert Inventory.count(@stock, "plums") == 0
  end

  test "add/3 adds to an item, or lists a new one" do
    assert Inventory.add(@stock, "apples", 2) == %{"apples" => 5, "pears" => 0}
    assert Inventory.add(@stock, "plums", 4) == %{"apples" => 3, "pears" => 0, "plums" => 4}
  end

  test "add/3 leaves the original map as it was" do
    _new = Inventory.add(@stock, "apples", 2)
    assert @stock["apples"] == 3
  end

  test "total/1 counts everything in stock" do
    assert Inventory.total(@stock) == 3
    assert Inventory.total(%{}) == 0
  end
end
