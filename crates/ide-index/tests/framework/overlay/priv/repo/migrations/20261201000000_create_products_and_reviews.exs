defmodule Shop.Repo.Migrations.CreateProductsAndReviews do
  use Ecto.Migration

  def change do
    create table(:products) do
      add :name, :string, null: false
      add :price_cents, :integer, null: false
      add :status, :string, default: "draft"
      add :dimensions, :map
      timestamps(type: :utc_datetime)
    end

    create table(:authors) do
      add :name, :string
    end

    create table(:reviews) do
      add :rating, :integer, null: false
      add :body, :text
      add :photos, {:array, :map}, default: []
      add :product_id, references(:products, on_delete: :delete_all), null: false
      add :written_by_id, references(:authors)
      timestamps()
    end

    create index(:reviews, [:product_id])
  end
end
