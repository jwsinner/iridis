# DBG-07 test support, added to the copy of fixtures/phoenix as
# lib/shop_web/controllers/beam_lab_controller.ex (routes under /api/beam_lab).
defmodule ShopWeb.BeamLabController do
  use ShopWeb, :controller

  def ok(conn, _params) do
    json(conn, %{ok: true}) # @ok
  end

  def raise_it(conn, %{"n" => n}) do
    x = String.to_integer(n)
    y = x * 2
    if y > 10, do: raise(ArgumentError, "bad #{y}") # @raise
    json(conn, %{y: y})
  end
end
