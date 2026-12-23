defmodule LearnElixir.SignupTest do
  # Exercise 6: tagged tuples and with. Your answer goes in lib/learn_elixir/signup.ex.
  # Guide: https://hexdocs.pm/elixir/docs-tests-and-with.html#using-with
  use ExUnit.Case, async: true

  alias LearnElixir.Signup

  test "parse_age/1 reads whole numbers only" do
    assert Signup.parse_age("36") == {:ok, 36}
    assert Signup.parse_age("thirty") == {:error, :not_a_number}
    assert Signup.parse_age("36 years") == {:error, :not_a_number}
    assert Signup.parse_age("-1") == {:error, :negative}
  end

  test "register/1 accepts a complete form" do
    assert Signup.register(%{"name" => "Ada", "age" => "36"}) == {:ok, %{name: "Ada", age: 36}}
  end

  test "register/1 returns the first problem it finds" do
    assert Signup.register(%{"age" => "36"}) == {:error, :missing_name}
    assert Signup.register(%{"name" => "Ada", "age" => "old"}) == {:error, :not_a_number}
  end
end
