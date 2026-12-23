defmodule ShopWeb.ReportController do
  use ShopWeb, :controller

  alias Shop.Catalog
  alias Shop.Reports

  def daily(conn, _params) do
    json(conn, %{total: Reports.daily(Shop.Catalog.list_products())})
  end
end
