defmodule Shop.Store.Product do
  use Ecto.Schema
  import Ecto.Changeset

  schema "products" do
    field :name, :string
    field :price_cents, :integer
    field :sku, :string
    field :status, Ecto.Enum, values: [:draft, :live], default: :draft
    has_many :reviews, Shop.Store.Review
    many_to_many :tags, Shop.Store.Tag, join_through: "products_tags"
    embeds_one :dimensions, Shop.Store.Dimensions, on_replace: :update
    timestamps(type: :utc_datetime)
  end

  @doc "Changes for the product form."
  def changeset(product, attrs) do
    product
    |> cast(attrs, [:name, :price_cents, :sku, :status])
    |> validate_required([:name, :price_cents])
    |> cast_embed(:dimensions)
  end

  def price_changeset(product, attrs) do
    cast(product, attrs, [:price_cents])
  end
end
