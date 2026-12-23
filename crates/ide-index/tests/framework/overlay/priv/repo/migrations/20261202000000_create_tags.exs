defmodule Shop.Repo.Migrations.CreateTags do
  use Ecto.Migration

  def change do
    create table(:tags, primary_key: false) do
      add :slug, :string, primary_key: true
      add :label, :string
    end

    create table(:products_tags, primary_key: false) do
      add :product_id, references(:products, on_delete: :delete_all)
      add :tag_slug, references(:tags, column: :slug, type: :string)
    end
  end
end
