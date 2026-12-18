defmodule OtpLab.Application do
  @moduledoc false
  use Application

  @impl true
  def start(_type, _args) do
    workers = String.to_integer(System.get_env("OTP_LAB_WORKERS", "10"))

    children = [
      {Registry, keys: :unique, name: OtpLab.Registry},
      OtpLab.Config,
      OtpLab.Vault,
      OtpLab.Big,
      OtpLab.Slow,
      OtpLab.Machine,
      {OtpLab.WorkerSup, workers},
      OtpLab.Mailbox
    ]

    Supervisor.start_link(children, strategy: :one_for_one, name: OtpLab.Supervisor)
  end
end
