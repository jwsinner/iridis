defmodule LearnElixir.Bakery do
  @moduledoc """
  Exercise 8: supervisors.

  A supervisor is a process that starts other processes, its children, and starts them
  again when they crash. Its strategy says which children restart when one of them
  crashes:

  - `:one_for_one`: only the child that crashed;
  - `:one_for_all`: every child;
  - `:rest_for_one`: the child that crashed and every child started after it.

  The bakery runs three workers, started in this order: `LearnElixir.Pantry`,
  `LearnElixir.Oven` and `LearnElixir.Till`. The project's application starts the
  bakery whenever the project runs.

  Watch it work before you write anything:

  1. Command Palette → **Run** to start the project, then **Show Runtime** and switch
     SUPERVISION from Tree to **Graph**.
  2. Find the bakery (type `bakery` in the graph's search). Right-click
     `LearnElixir.Oven` → **Kill Process…**.
  3. The workers that restarted flash, with the PID each had before. Hover over one
     for its restart count.

  Then write the two functions below and run test/exercises/08_bakery_test.exs. The
  tests crash the workers the same way and check your answers against what happens.

  - Guide: https://hexdocs.pm/elixir/supervisor-and-application.html
  - Reference: https://hexdocs.pm/elixir/Supervisor.html
  """

  use Supervisor

  @children [LearnElixir.Pantry, LearnElixir.Oven, LearnElixir.Till]

  @doc "Starts the bakery (the project's application does this)."
  def start_link(_opts), do: Supervisor.start_link(__MODULE__, :ok, name: __MODULE__)

  @doc "The bakery's workers, in the order the supervisor starts them."
  def children, do: @children

  @impl true
  def init(:ok) do
    Supervisor.init(@children, strategy: :rest_for_one, max_restarts: 10)
  end

  @doc """
  The strategy the bakery's supervisor runs with, as an atom (`:one_for_one`,
  `:one_for_all` or `:rest_for_one`).

  Hint: it is in `init/1` above. In the graph, right-click the bakery → **Go to Source**
  takes you there.
  """
  def strategy, do: LearnElixir.todo!(8, "strategy/0")

  @doc """
  The workers that restart when `child` crashes, in the order they start: for this
  bakery's strategy, from `children/0`.

  Hint: with `:rest_for_one`, that is `child` and every child after it.
  `Enum.drop_while/2` keeps a list from the first element a function says no to.
  """
  def restarted_when(_child), do: LearnElixir.todo!(8, "restarted_when/1")
end

defmodule LearnElixir.Pantry do
  @moduledoc "A bakery worker: keeps the flour. Started first by `LearnElixir.Bakery`."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, %{flour: 10}, name: __MODULE__)

  @impl true
  def init(stock), do: {:ok, stock}
end

defmodule LearnElixir.Oven do
  @moduledoc "A bakery worker: bakes. Started second by `LearnElixir.Bakery`."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, 0, name: __MODULE__)

  @impl true
  def init(baked), do: {:ok, baked}
end

defmodule LearnElixir.Till do
  @moduledoc "A bakery worker: takes the money. Started third by `LearnElixir.Bakery`."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, 0, name: __MODULE__)

  @impl true
  def init(total), do: {:ok, total}
end
