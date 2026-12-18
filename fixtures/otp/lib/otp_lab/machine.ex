defmodule OtpLab.Machine do
  @moduledoc "A registered gen_statem."
  @behaviour :gen_statem

  def child_spec(_), do: %{id: __MODULE__, start: {__MODULE__, :start_link, []}}
  def start_link, do: :gen_statem.start_link({:local, __MODULE__}, __MODULE__, :ok, [])

  @impl true
  def callback_mode, do: :state_functions

  @impl true
  def init(:ok), do: {:ok, :idle, %{count: 0, last: nil}}

  def idle(:cast, :go, data), do: {:next_state, :running, %{data | count: data.count + 1}}
  def idle(_type, _event, data), do: {:keep_state, data}

  def running(:cast, :stop, data), do: {:next_state, :idle, data}
  def running(_type, _event, data), do: {:keep_state, data}
end
