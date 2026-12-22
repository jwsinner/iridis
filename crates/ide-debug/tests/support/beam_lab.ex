# DBG-07 test support (crates/ide-debug/tests/beam_elixir.rs), added to the copy of
# fixtures/phoenix as lib/shop/beam_lab.ex. Lines marked `# @name` are found by the test.
defmodule Shop.BeamLab do
  @moduledoc false

  defmodule Cart do
    @moduledoc false
    use GenServer

    def start, do: GenServer.start(__MODULE__, %{}, name: __MODULE__)
    def add(item, timeout \\ 5000), do: GenServer.call(__MODULE__, {:add, item}, timeout)

    @impl true
    def init(state), do: {:ok, state}

    @impl true
    def handle_call({:add, item}, _from, state) do
      state = Map.update(state, item, 1, &(&1 + 1)) # @add
      {:reply, :ok, state}
    end

    def handle_call(:get, _from, state), do: {:reply, state, state}

    @impl true
    def handle_cast(:crash, state) do
      count = map_size(state)
      Map.fetch!(state, {:missing, count}) # @crash
      {:noreply, state}
    end
  end

  # An Agent whose function is a closure on the caller's line: a message-scoped breakpoint
  # on the line stops the Agent (handling `{:get, _}`), not the caller that passes it.
  defmodule Store do
    @moduledoc false
    use Agent

    def start, do: Agent.start(fn -> %{"k" => 1} end, name: __MODULE__)
    def get(k), do: Agent.get(__MODULE__, &Map.get(&1, k)) # @store
  end

  defmodule Other do
    @moduledoc false
    # Never instrumented by the test: its raise is a notice, not a stop.
    def boom(n), do: raise(RuntimeError, "other #{n}")
  end

  defmodule Fresh do
    @moduledoc false
    # Loaded by its first call, which raises at once (DBG-13): the loader arms it.
    def boom(n), do: raise(ArgumentError, "fresh #{n}")
  end

  @table :beam_lab

  defp table do
    case :ets.whereis(@table) do
      :undefined -> :ets.new(@table, [:named_table, :public, :set])
      t -> t
    end
  end

  defp put(k, v), do: :ets.insert(table(), {k, v})

  # Commands of tests/support/session_lab.exs: `beam <command> <arg>`.
  def cmd(:cart_start, _) do
    table()
    {:ok, pid} = Cart.start()
    %{cart: pid}
  end

  # A caller in its own process; its result is kept under its item.
  def cmd(:call, {item, timeout}) do
    t = table()

    pid =
      spawn(fn ->
        r =
          try do
            Cart.add(item, timeout)
          catch
            :exit, {:timeout, _} -> :timeout
          end

        :ets.insert(t, {{:result, item}, r})
      end)

    %{caller: pid}
  end

  def cmd(:result, item) do
    case :ets.lookup(table(), {:result, item}) do
      [{_, r}] -> %{result: r}
      [] -> %{result: :pending}
    end
  end

  def cmd(:store_start, _) do
    {:ok, pid} = Store.start()
    %{store: pid}
  end

  def cmd(:store_get, k) do
    t = table()
    pid = spawn(fn -> :ets.insert(t, {{:result, {:store, k}}, Store.get(k)}) end)
    %{caller: pid}
  end

  def cmd(:crash, _) do
    GenServer.cast(Cart, :crash)
    %{crash: :sent}
  end

  # Modules load on first use in dev: the loader arms a module's raise functions as it
  # loads it (DBG-13; before, the recorder's next tick, up to 1 s later).
  def cmd(:load_other, _) do
    {:module, _} = Code.ensure_loaded(Other)
    %{other: :loaded}
  end

  # A module not loaded yet, loaded by the call that raises in it.
  def cmd(:fresh, n) do
    was = :erlang.module_loaded(Fresh)
    spawn(fn -> Fresh.boom(n) end)
    %{fresh: if(was, do: :was_loaded, else: :spawned)}
  end

  def cmd(:other, n) do
    spawn(fn -> Other.boom(n) end)
    %{other: :spawned}
  end

  # The user's own :dbg session on the cart's handle_call/3: it counts its call events.
  def cmd(:user_dbg, _) do
    t = table()
    :ets.insert(t, {:dbg, 0})

    {:ok, _} =
      :dbg.tracer(:process, {fn _msg, n -> :ets.update_counter(t, :dbg, 1); n + 1 end, 0})

    {:ok, _} = :dbg.p(Process.whereis(Cart), [:c])
    {:ok, _} = :dbg.tpl(Cart, :handle_call, 3, [])
    %{user_dbg: :on}
  end

  def cmd(:dbg_count, _) do
    [{_, n}] = :ets.lookup(table(), :dbg)
    %{dbg_count: n}
  end

  def cmd(:dbg_stop, _) do
    :dbg.stop()
    %{user_dbg: :off}
  end

  # `n` calls, one every `gap_us`, each timed: the call latencies (ns, sorted).
  def cmd(:bench, {n, gap_us}) do
    ts =
      for i <- 1..n do
        t0 = System.monotonic_time(:nanosecond)
        :ok = Cart.add(rem(i, 64))
        t1 = System.monotonic_time(:nanosecond)
        spin(t1 + gap_us * 1000)
        t1 - t0
      end

    %{bench: Enum.sort(ts)}
  end

  defp spin(until) do
    if System.monotonic_time(:nanosecond) < until, do: spin(until), else: :ok
  end
end
