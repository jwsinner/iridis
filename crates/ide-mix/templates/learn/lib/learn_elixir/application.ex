defmodule LearnElixir.Application do
  @moduledoc """
  The project's application: what starts when the project runs (Run, `iex -S mix`, and
  `mix test` too). It starts one supervisor, `LearnElixir.Bakery`, for exercise 8.

  - Guide: https://hexdocs.pm/elixir/supervisor-and-application.html
  """

  use Application

  @impl true
  def start(_type, _args) do
    children = [LearnElixir.Bakery]
    Supervisor.start_link(children, strategy: :one_for_one, name: LearnElixir.Supervisor)
  end
end
