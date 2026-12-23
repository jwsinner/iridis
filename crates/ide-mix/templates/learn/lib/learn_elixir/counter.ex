defmodule LearnElixir.Counter do
  @moduledoc """
  Exercise 7: processes and GenServer.

  Elixir code runs in lightweight processes that share nothing and talk by sending
  messages. A GenServer is a process that keeps a state and answers requests:

  - a **call** (`GenServer.call/2`) waits for a reply, handled by `handle_call/3`, which
    returns `{:reply, answer, new_state}`;
  - a **cast** (`GenServer.cast/2`) does not wait, handled by `handle_cast/2`, which
    returns `{:noreply, new_state}`.

  The client functions (called by other processes) and the callbacks (run inside the
  server) usually live in the same module, as here. `start_link/1` and `init/1` are
  written for you.

  Make the tests in test/exercises/07_counter_test.exs pass. When it works, try it by
  hand: Command Palette → Open IEx, then `{:ok, pid} = LearnElixir.Counter.start_link(0)`,
  `LearnElixir.Counter.increment(pid)` and `LearnElixir.Counter.value(pid)`.

  - Guide: https://hexdocs.pm/elixir/genservers.html
  - Reference: https://hexdocs.pm/elixir/GenServer.html
  """

  use GenServer

  # Client: these run in the caller's process.

  @doc "Starts a counter at `initial`."
  def start_link(initial \\ 0), do: GenServer.start_link(__MODULE__, initial)

  @doc """
  Adds one to the counter, without waiting for an answer.

  Hint: `GenServer.cast(counter, :increment)`, and a `handle_cast/2` clause for it.
  """
  def increment(_counter), do: LearnElixir.todo!(7, "increment/1")

  @doc """
  The counter's current value.

  Hint: `GenServer.call(counter, :value)`, and a `handle_call/3` clause for it.
  """
  def value(_counter), do: LearnElixir.todo!(7, "value/1")

  # Server: these run inside the counter process. The state is the count.

  @impl true
  def init(initial), do: {:ok, initial}

  # Write handle_cast/2 and handle_call/3 here. Mark each with `@impl true`.
end
