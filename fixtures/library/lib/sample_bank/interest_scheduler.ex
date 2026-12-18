defmodule SampleBank.InterestScheduler do
  @moduledoc "Pays interest to every open account on a fixed interval."

  use GenServer
  use SampleBank.Macros, currency: :USD

  require Logger

  alias SampleBank.{Account, AccountSupervisor}

  defconst :max_rate_bps, 500

  defmodule State do
    @moduledoc false
    @enforce_keys [:interval, :rate_bps]
    defstruct [:interval, :rate_bps, :timer, runs: 0]

    @type t :: %__MODULE__{
            interval: pos_integer(),
            rate_bps: non_neg_integer(),
            timer: reference() | nil,
            runs: non_neg_integer()
          }
  end

  def start_link(opts) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @doc "Pays interest now; returns how many accounts were paid."
  @spec pay_now(GenServer.server()) :: non_neg_integer()
  def pay_now(server \\ __MODULE__), do: GenServer.call(server, :pay_now)

  @impl true
  def init(opts) do
    rate = Keyword.fetch!(opts, :rate_bps)

    if rate > max_rate_bps() do
      {:stop, {:rate_too_high, rate}}
    else
      {:ok, schedule(%State{interval: Keyword.fetch!(opts, :interval), rate_bps: rate})}
    end
  end

  @impl true
  def handle_call(:pay_now, _from, %State{} = state) do
    {:reply, pay(state.rate_bps), %{state | runs: state.runs + 1}}
  end

  @impl true
  def handle_info(:tick, %State{} = state) do
    paid = pay(state.rate_bps)
    Logger.debug("interest paid to #{paid} accounts in #{default_currency()}")
    {:noreply, schedule(%{state | runs: state.runs + 1})}
  end

  def handle_info(_other, state), do: {:noreply, state}

  defp schedule(%State{interval: interval} = state) do
    %{state | timer: Process.send_after(self(), :tick, interval)}
  end

  defp pay(rate_bps) do
    AccountSupervisor.holders()
    |> Enum.map(&Account.apply_interest(&1, rate_bps))
    |> Enum.count(&(&1 == :ok))
  end
end
