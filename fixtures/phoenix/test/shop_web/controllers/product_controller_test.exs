defmodule ShopWeb.ProductControllerTest do
  use ShopWeb.ConnCase, async: false

  test "GET /products lists products", %{conn: conn} do
    conn = get(conn, ~p"/products")
    assert html_response(conn, 200) =~ "Keyboard"
  end

  test "POST /products redirects to the new product", %{conn: conn} do
    conn = post(conn, ~p"/products", product: %{name: "Desk", price_cents: 25_000})
    assert "/products/" <> _id = redirected_to(conn)
  end

  test "POST /products with errors renders the form again", %{conn: conn} do
    conn = post(conn, ~p"/products", product: %{name: "", price_cents: 1})
    assert html_response(conn, 422) =~ "New product"
  end

  test "GET /api/products is JSON", %{conn: conn} do
    conn = conn |> put_req_header("accept", "application/json") |> get(~p"/api/products")
    assert %{"data" => [_ | _]} = json_response(conn, 200)
  end
end
