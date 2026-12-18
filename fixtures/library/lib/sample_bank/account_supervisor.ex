defmodule SampleBank.AccountSupervisor do
  @moduledoc "Starts one `SampleBank.Account` process per holder."

  use DynamicSupervisor

  alias SampleBank.{Account, Money}

  def start_link(init_arg \\ []) do
    DynamicSupervisor.start_link(__MODULE__, init_arg, name: __MODULE__)
  end

  @spec start_account(String.t(), Money.t()) :: DynamicSupervisor.on_start_child()
  def start_account(holder, %Money{} = opening) do
    DynamicSupervisor.start_child(__MODULE__, {Account, holder: holder, balance: opening})
  end

  @doc "Holders with a running account process."
  def holders do
    for {_, pid, _, _} <- DynamicSupervisor.which_children(__MODULE__), is_pid(pid) do
      Account.holder(pid)
    end
  end

  @impl true
  def init(_init_arg) do
    DynamicSupervisor.init(strategy: :one_for_one)
  end
end
