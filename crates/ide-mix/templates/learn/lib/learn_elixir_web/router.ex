defmodule LearnElixirWeb.Router do
  @moduledoc """
  Exercise 9: a Phoenix route.

  A router maps a request (method and path) to a controller action. A segment that
  starts with `:` is a parameter: `get "/users/:id", UserController, :show` sends
  `/users/42` to `UserController.show/2` with `%{"id" => "42"}` in its params.

  Add a route for `GET /hello/:name` to `LearnElixirWeb.HelloController`'s `:show`
  action, then write the action. Write the controller's full name, or put the route in
  `scope "/", LearnElixirWeb do ... end`, inside which names are relative to
  `LearnElixirWeb`. The tests are in
  test/exercises/09_phoenix_route_test.exs.

  - Guide: https://hexdocs.pm/phoenix/routing.html
  - Reference: https://hexdocs.pm/phoenix/Phoenix.Router.html
  """

  use Phoenix.Router

  # Add the route here.
end
