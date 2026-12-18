defmodule SampleBank.Ledger do
  @moduledoc "Append-only record of every money movement (a named GenServer)."

  use GenServer

  @type entry ::
          {:deposit, String.t(), pos_integer()}
          | {:withdraw, String.t(), pos_integer()}
          | {:transfer, String.t(), String.t(), pos_integer()}

  def start_link(_opts \\ []), do: GenServer.start_link(__MODULE__, [], name: __MODULE__)

  @doc "Records `entry` asynchronously."
  @spec record(entry()) :: :ok
  def record(entry), do: GenServer.cast(__MODULE__, {:record, entry})

  @doc "All entries, oldest first."
  @spec entries() :: [entry()]
  def entries, do: GenServer.call(__MODULE__, :entries)

  @impl true
  def init([]), do: {:ok, []}

  @impl true
  def handle_cast({:record, entry}, entries), do: {:noreply, [entry | entries]}

  @impl true
  def handle_call(:entries, _from, entries), do: {:reply, Enum.reverse(entries), entries}
end
