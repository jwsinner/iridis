defmodule Dist.MixProject do
  use Mix.Project

  def project do
    [app: :dist, version: "0.1.0", elixir: "~> 1.18", start_permanent: true, deps: []]
  end

  def application do
    [mod: {Dist.Application, []}, extra_applications: [:logger]]
  end
end
