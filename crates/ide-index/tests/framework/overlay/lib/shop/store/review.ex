defmodule Shop.Store.Review do
  use Ecto.Schema
  import Ecto.Changeset

  @timestamps_opts [type: :utc_datetime]
  schema "reviews" do
    field :rating, :integer
    field :body, :string
    belongs_to :product, Shop.Store.Product
    belongs_to :author, Shop.Store.Author, foreign_key: :written_by_id
    embeds_many :photos, Photo, primary_key: false do
      field :url, :string
      field :caption, :string
    end
    timestamps()
  end

  def changeset(review, attrs) do
    review
    |> cast(attrs, [:rating, :body, :product_id])
    |> validate_number(:rating, greater_than: 0, less_than: 6)
  end
end
