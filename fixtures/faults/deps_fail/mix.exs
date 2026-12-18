defmodule DepsFail.MixProject do
  use Mix.Project

  def project do
    [app: :deps_fail, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  defp deps do
    [
      {:iridis_fixture_no_such_package, "~> 1.0"},
      {:missing_local, path: "../does_not_exist"}
    ]
  end
end
