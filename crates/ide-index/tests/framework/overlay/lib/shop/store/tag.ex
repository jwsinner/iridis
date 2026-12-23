defmodule Shop.Store.Tag do
  use Ecto.Schema

  @primary_key {:slug, :string, autogenerate: false}
  schema "tags" do
    field :label, :string
    many_to_many :products, Shop.Store.Product, join_through: "products_tags", join_keys: [tag_slug: :slug, product_id: :id]
  end
end

defmodule Shop.Store.Author do
  use Ecto.Schema

  schema "authors" do
    field :name, :string
    has_one :latest_review, Shop.Store.Review, foreign_key: :written_by_id
    has_many :reviews, Shop.Store.Review, foreign_key: :written_by_id
  end
end

defmodule Shop.Store.Dimensions do
  use Ecto.Schema

  @primary_key false
  embedded_schema do
    field :width_mm, :integer
    field :height_mm, :integer
  end
end
