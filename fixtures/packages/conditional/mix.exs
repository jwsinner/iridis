defmodule Conditional.MixProject do
  use Mix.Project

  def project do
    [app: :conditional, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  defp deps do
    if System.get_env("WITH_TELEMETRY") do
      [{:jason, "~> 1.4"}, {:telemetry, "~> 1.3"}]
    else
      [{:jason, "~> 1.4"}]
    end
  end
end
