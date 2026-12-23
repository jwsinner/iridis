defmodule LearnElixirWeb.PhoenixRouteTest do
  # Exercise 8: a Phoenix route. Your answer goes in lib/learn_elixir_web/router.ex and
  # lib/learn_elixir_web/controllers/hello_controller.ex.
  # Guide: https://hexdocs.pm/phoenix/routing.html
  use ExUnit.Case, async: true

  import Plug.Test

  alias LearnElixirWeb.Router

  defp get(path), do: conn(:get, path) |> Router.call(Router.init([]))

  test "GET /hello/:name greets the person" do
    conn = get("/hello/ada")
    assert conn.status == 200
    assert conn.resp_body == "Hello, Ada!"
  end

  test "the name comes from the path" do
    assert get("/hello/grace").resp_body == "Hello, Grace!"
  end
end
