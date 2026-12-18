defmodule ShopWeb.ProductLiveTest do
  use ShopWeb.ConnCase, async: false

  import Phoenix.LiveViewTest

  test "creating a product shows it in the stream", %{conn: conn} do
    {:ok, view, html} = live(conn, ~p"/live/products")
    assert html =~ "Live products"

    view
    |> form("#product-form", product: %{name: "Lamp", price_cents: 3_500})
    |> render_submit()

    assert render(view) =~ "Lamp"
  end

  test "validation errors render while typing", %{conn: conn} do
    {:ok, view, _html} = live(conn, ~p"/live/products")

    html =
      view
      |> form("#product-form", product: %{name: "x", price_cents: 1})
      |> render_change()

    assert html =~ "should be at least 2 character(s)"
  end
end
