# DBG-04 stepping fixture. The gated test `crates/ide-debug/tests/stepping_elixir.rs`
# copies it into its copy of fixtures/phoenix as lib/shop/stepping.ex and asserts the
# lines where each step stops, so every line stays where it is: append new code at the end.
#
# Each scenario is a function the test's lab script runs in a fresh process
# (`Shop.Stepping.run/2`), with a breakpoint on its first line.
defmodule Shop.Stepping do
  @moduledoc false

  def run(scenario, arg) do
    result = apply(__MODULE__, scenario, [arg])
    send(:stepping_lab, {:stepping_done, self(), scenario, result})
    result
  end

  # Recursion: stepping over the recursive call skips every deeper level.
  def fact(0), do: 1

  def fact(n) do
    m = n - 1
    r = fact(m)
    n * r
  end

  def recursion(n) do
    f = fact(n)
    f + 1
  end

  # case / cond / with.
  def branches(x) do
    kind =
      case x do
        n when is_integer(n) -> :int
        _ -> :other
      end

    size =
      cond do
        kind == :int and x > 10 -> :big
        true -> :small
      end

    with {:ok, a} <- check(x),
         {:ok, b} <- check(a + 1) do
      {kind, size, b}
    else
      :error -> {kind, size, nil}
    end
  end

  def check(v) when is_integer(v) and v < 100, do: {:ok, v}
  def check(_), do: :error

  # A comprehension with a filter.
  def comprehension(list) do
    doubled = for x <- list, x > 1, do: x * 2
    total = Enum.sum(doubled)
    total
  end

  # try/rescue: the raise in a callee unwinds to the handler.
  def rescuing(x) do
    try do
      risky(x)
    rescue
      e in ArgumentError ->
        msg = Exception.message(e)
        {:rescued, msg}
    end
  end

  def risky(x) do
    y = x + 1
    raise ArgumentError, "bad #{y}"
  end

  # Across processes: a GenServer call to a project GenServer.
  def via_genserver(n) do
    v = GenServer.call(Shop.Stepping.Counter, {:add, n})
    v + 1
  end

  # Across processes: a fun run by an Agent in its own process.
  def via_agent(key) do
    value = Agent.get(Shop.Stepping.Store, fn state -> Map.get(state, key) end)
    {:agent, key, value}
  end

  # Across processes: a fun run by a Task.
  def via_task(n) do
    task = Task.async(fn -> fact(n) end)
    Task.await(task)
  end

  # Step into a dynamic call (a fun in a variable).
  def dynamic(n) do
    f = &fact/1
    g = f.(n)
    g
  end

  # Two processes stepping at the same time.
  def twice(n) do
    a = n + 1
    b = a * 2
    a + b
  end

  def ensure_started do
    unless Process.whereis(Shop.Stepping.Counter), do: {:ok, _} = Shop.Stepping.Counter.start()

    unless Process.whereis(Shop.Stepping.Store),
      do: {:ok, _} = Agent.start(fn -> %{a: 1, b: 2} end, name: Shop.Stepping.Store)

    :ok
  end
end

defmodule Shop.Stepping.Counter do
  @moduledoc false
  use GenServer

  def start, do: GenServer.start(__MODULE__, 0, name: __MODULE__)

  @impl true
  def init(total), do: {:ok, total}

  @impl true
  def handle_call({:add, n}, _from, total) do
    total = total + n
    {:reply, total, total}
  end
end

# Appended scenarios (run by the lab as `run Pipes.<function> <arg>`).
defmodule Shop.Stepping.Pipes do
  @moduledoc false

  def run(scenario, arg) do
    result = apply(__MODULE__, scenario, [arg])
    send(:stepping_lab, {:stepping_done, self(), scenario, result})
    result
  end

  # Step into a function whose body is a pipeline, and out of it.
  def caller(list) do
    sorted = sorted(list)
    {:sorted, sorted, length(sorted)}
  end

  def sorted(list) do
    list
    |> Enum.map(&(&1 * 2))
    |> Enum.sort()
  end
end
