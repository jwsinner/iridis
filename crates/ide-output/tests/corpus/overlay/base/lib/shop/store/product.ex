defmodule Shop.Store.Product do
  use Ecto.Schema

  schema "products" do
    field :name, :string
    field :price_cents, :integer
    has_many :reviews, Shop.Store.Review
    timestamps()
  end
end
