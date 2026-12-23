defmodule LearnElixirWeb.HelloController do
  @moduledoc """
  Exercise 9: the action behind `GET /hello/:name`.

  An action takes the connection and the request's params, and returns the connection
  with a response. `text(conn, "Hi")` sends plain text with status 200.

  - Guide: https://hexdocs.pm/phoenix/controllers.html
  """

  use Phoenix.Controller, formats: [:text]

  @doc """
  Greets the person named in the path: `/hello/ada` answers `Hello, Ada!`.

  Hint: match the parameter in the head, `def show(conn, %{"name" => name})`, and
  `String.capitalize/1` the name.
  """
  def show(_conn, _params), do: LearnElixir.todo!(8, "show/2")
end
