defmodule OtpLab.Config do
  @moduledoc "Registered GenServer with a static state, compared against `:sys.get_state/1`."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  @impl true
  def init(:ok) do
    {:ok,
     %{
       name: "otp_lab",
       port: 4000,
       ratio: 0.75,
       tags: [:alpha, :beta],
       limits: %{max: 10, min: 1},
       pair: {:ok, ~c"charlist"},
       improper: [1 | 2],
       bytes: <<1, 2, 3>>,
       big: 123_456_789_012_345_678_901_234_567_890,
       negative: -42,
       nested: %{a: %{b: %{c: [1, 2, 3]}}}
     }}
  end
end
