defmodule Concatenated.MixProject do
  use Mix.Project

  def project do
    [app: :concatenated, version: "0.1.0", elixir: "~> 1.18", deps: base_deps() ++ dev_deps()]
  end

  defp base_deps, do: [{:jason, "~> 1.4"}]

  defp dev_deps do
    [{:credo, "~> 1.7", only: [:dev, :test], runtime: false}]
  end
end
