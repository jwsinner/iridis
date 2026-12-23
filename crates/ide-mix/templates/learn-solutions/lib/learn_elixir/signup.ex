defmodule LearnElixir.Signup do
  @moduledoc false

  def parse_age(text) do
    case Integer.parse(text) do
      {age, ""} when age < 0 -> {:error, :negative}
      {age, ""} -> {:ok, age}
      _ -> {:error, :not_a_number}
    end
  end

  def register(params) do
    with {:ok, name} <- fetch_name(params),
         {:ok, age} <- parse_age(params["age"]) do
      {:ok, %{name: name, age: age}}
    end
  end

  def fetch_name(%{"name" => name}) when is_binary(name) and name != "", do: {:ok, name}
  def fetch_name(_params), do: {:error, :missing_name}
end
