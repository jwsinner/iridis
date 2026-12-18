defmodule SampleBank.MixProject do
  use Mix.Project

  @version "0.1.0"

  def project do
    [
      app: :sample_bank,
      version: @version,
      elixir: "~> 1.15",
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      docs: [main: "SampleBank", extras: ["README.md"]]
    ]
  end

  # Run "mix help compile.app" to learn about applications.
  def application do
    [
      extra_applications: [:logger],
      mod: {SampleBank.Application, []}
    ]
  end

  # Dev-only tools, so `mix test` works offline without `mix deps.get`.
  defp deps do
    [
      {:ex_doc, "~> 0.34", only: :dev, runtime: false},
      {:dialyxir, "~> 1.4", only: :dev, runtime: false},
      # Static analysis
      {:credo, "~> 1.7", only: :dev, runtime: false}
    ]
  end
end
