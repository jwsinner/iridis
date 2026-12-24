defmodule LintDemo.MixProject do
  use Mix.Project

  def project do
    [
      app: :lint_demo,
      version: "0.1.0",
      elixir: "~> 1.18",
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      # PLTs next to the project (a common CI setup); the gated tests keep this copy.
      # LINT_DEMO_PLT_CORE: one shared core folder for two projects (ADR 1163).
      dialyzer: [
        plt_core_path: System.get_env("LINT_DEMO_PLT_CORE", "priv/plts"),
        plt_local_path: "priv/plts"
      ]
    ]
  end

  def application do
    [extra_applications: [:logger]]
  end

  defp deps do
    [
      {:credo, "~> 1.7", only: [:dev, :test], runtime: false},
      {:dialyxir, "~> 1.4", only: [:dev, :test], runtime: false}
    ]
  end
end
