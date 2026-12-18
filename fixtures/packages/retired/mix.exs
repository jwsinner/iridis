defmodule Retired.MixProject do
  use Mix.Project

  def project do
    [app: :retired, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  # A package name that does not exist on Hex, and a version that does not exist.
  defp deps do
    [
      {:iridis_fixture_no_such_package, "~> 1.0"},
      {:jason, "== 0.0.1"}
    ]
  end
end
