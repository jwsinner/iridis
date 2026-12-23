defmodule LearnElixir.Inventory do
  @moduledoc """
  Exercise 4: maps.

  A map holds keys and values: `%{"apples" => 3, "pears" => 0}`. Maps never change in
  place; every update returns a new map, and the old one stays as it was.

  There are several ways to read a key, and they differ when the key is missing:

  - `map["apples"]` and `Map.get(map, "apples", 0)` give `nil` (or your default);
  - `Map.fetch(map, "apples")` gives `{:ok, value}` or `:error`;
  - `map.apples` and `Map.fetch!/2` raise `KeyError`. Use them when the key must be
    there (`map.key` only works for atom keys).

  Make the tests in test/exercises/04_inventory_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/keywords-and-maps.html
  - Reference: https://hexdocs.pm/elixir/Map.html
  """

  @doc """
  How many of `item` are in stock; 0 when the item is not listed.

  Hint: `Map.get/3` takes a default.
  """
  def count(_stock, _item), do: LearnElixir.todo!(4, "count/2")

  @doc """
  Adds `quantity` of `item` to the stock, listing the item if it is new.

      add(%{"apples" => 3}, "apples", 2)
      #=> %{"apples" => 5}

  Hint: `Map.update/4` takes the value for a new key and a function for an existing one.
  """
  def add(_stock, _item, _quantity), do: LearnElixir.todo!(4, "add/3")

  @doc """
  The number of items in stock, all kinds together.

  Hint: `Map.values/1`, then `Enum.sum/1`.
  """
  def total(_stock), do: LearnElixir.todo!(4, "total/1")
end
