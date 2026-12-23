defmodule LearnElixir.Signup do
  @moduledoc """
  Exercise 6: tagged tuples and `with`.

  Elixir functions that can fail usually return `{:ok, value}` or `{:error, reason}`
  instead of raising. `case` handles one such result; `with` chains several, and stops
  at the first one that does not match:

      with {:ok, user} <- fetch_user(id),
           {:ok, order} <- place_order(user) do
        {:ok, order}
      end
      # an {:error, reason} from either step is the result of the whole `with`

  Make the tests in test/exercises/06_signup_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/docs-tests-and-with.html#using-with
  - Reference: https://hexdocs.pm/elixir/Kernel.SpecialForms.html#with/1
  """

  @doc """
  Reads an age from text: `{:ok, age}`, `{:error, :not_a_number}` or
  `{:error, :negative}`.

  Hint: `Integer.parse("42")` gives `{42, ""}`; `Integer.parse("42 years")` gives
  `{42, " years"}`; `Integer.parse("x")` gives `:error`. Only the first one is an age.
  A `case` with three clauses, one with a guard, does it.
  """
  def parse_age(_text), do: LearnElixir.todo!(6, "parse_age/1")

  @doc """
  Checks a signup form: `{:ok, %{name: name, age: age}}`, or the first error.

      register(%{"name" => "Ada", "age" => "36"})
      #=> {:ok, %{name: "Ada", age: 36}}

  Hint: `with {:ok, name} <- fetch_name(params), {:ok, age} <- parse_age(params["age"])`.
  """
  def register(_params), do: LearnElixir.todo!(6, "register/1")

  @doc "The form's name, if it has a non-empty one. (Given: you don't need to change it.)"
  def fetch_name(%{"name" => name}) when is_binary(name) and name != "", do: {:ok, name}
  def fetch_name(_params), do: {:error, :missing_name}
end
