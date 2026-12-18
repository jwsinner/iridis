defmodule OtpLab.MixProject do
  use Mix.Project

  def project do
    [
      app: :otp_lab,
      version: "0.1.0",
      elixir: "~> 1.15",
      deps: []
    ]
  end

  def application do
    [extra_applications: [:logger], mod: {OtpLab.Application, []}]
  end
end
