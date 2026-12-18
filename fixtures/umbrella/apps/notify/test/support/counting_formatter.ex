defmodule Notify.CountingFormatter do
  @moduledoc """
  A project-configured ExUnit formatter (see test_helper.exs). Prints how many tests
  finished, so a test can check that project formatters keep running next to the IDE's.
  """
  use GenServer

  @impl true
  def init(_opts), do: {:ok, 0}

  @impl true
  def handle_cast({:test_finished, _test}, count), do: {:noreply, count + 1}

  def handle_cast({:suite_finished, _times}, count) do
    IO.puts("notify-counting-formatter: #{count} tests")
    {:noreply, count}
  end

  def handle_cast(_event, count), do: {:noreply, count}
end
