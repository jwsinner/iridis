defmodule LearnElixir.MixProject do
  use Mix.Project

  def project do
    [
      app: :learn_elixir,
      version: "0.1.0",
      elixir: "~> 1.18",
      start_permanent: Mix.env() == :prod,
      deps: deps()
    ]
  end

  def application do
    [
      mod: {LearnElixir.Application, []},
      extra_applications: [:logger]
    ]
  end

  defp deps do
    [
      # Packages from hex.pm go here (Command Palette → Add Dependency).
      # iridis:phoenix {:phoenix, "~> 1.8"}
    ]
  end
end
