defmodule Shop.CatalogTest do
  use ExUnit.Case, async: false

  alias Shop.Catalog

  test "list_products/0 is sorted by name" do
    names = Enum.map(Catalog.list_products(), & &1.name)
    assert names == Enum.sort(names)
  end

  test "create_product/1 validates the price" do
    assert {:error, changeset} = Catalog.create_product(%{"name" => "Pen", "price_cents" => 0})
    assert %{price_cents: ["must be greater than %{number}"]} = errors(changeset)
  end

  test "get_product!/1 raises for unknown ids" do
    assert_raise Shop.Catalog.NotFound, fn -> Catalog.get_product!(-1) end
  end

  defp errors(changeset), do: Ecto.Changeset.traverse_errors(changeset, fn {msg, _} -> msg end)
end
