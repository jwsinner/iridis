defmodule Shop.Store.Review do
  use Ecto.Schema

  schema "reviews" do
    field :rating, :integer
    field :body, :string
    belongs_to :product, Shop.Store.Product
    timestamps()
  end
end
