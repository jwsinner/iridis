defmodule Shop.Catalog.Product do
  @moduledoc "A product: an embedded schema validated with changesets."
  use Ecto.Schema
  import Ecto.Changeset

  @type t :: %__MODULE__{}

  @primary_key {:id, :integer, autogenerate: false}
  embedded_schema do
    field :name, :string
    field :price_cents, :integer
    field :tags, {:array, :string}, default: []
  end

  def changeset(product \\ %__MODULE__{}, attrs) do
    product
    |> cast(attrs, [:name, :price_cents, :tags])
    |> validate_required([:name, :price_cents])
    |> validate_length(:name, min: 2, max: 80)
    |> validate_number(:price_cents, greater_than: 0)
  end

  def price(%__MODULE__{price_cents: cents}),
    do:
      "$#{div(cents, 100)}.#{cents |> rem(100) |> Integer.to_string() |> String.pad_leading(2, "0")}"
end
