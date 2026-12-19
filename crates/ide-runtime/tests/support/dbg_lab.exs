# Test support for crates/ide-runtime/tests/debug_elixir.rs (DBG-02), run as
# `mix run --no-start --no-halt <this file>` in a copy of fixtures/phoenix whose VM was started
# with `+D`. Starts the shop with its HTTP endpoint on PORT, then keeps writing a status file
# (ETF, written to a temp name and renamed) and executes commands the test appends to a
# command file, one per line, each exactly once; `done` counts the commands executed.
#
# Commands:
#   second_debugger      a second process tries to register as the node's debugger
#   hold_debugger        a process registers as the node's debugger and keeps the slot
#   release_debugger     that process unregisters and exits
#   md5 <Module>         the loaded module's MD5 and the MD5 of its .beam on disk
#   suspend_catalog      suspend the catalog Agent (callers block inside Shop.Catalog)
#   resume_catalog       resume it
#   catalog_queue        the catalog Agent's mailbox length

Application.put_env(:phoenix, :serve_endpoints, true, persistent: true)
{:ok, _} = Application.ensure_all_started(:shop)

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

run = fn line ->
  case String.split(line, " ", trim: true) do
    ["second_debugger"] ->
      me = self()

      spawn(fn ->
        r = :erl_debugger.register(self())
        send(me, {:second, r, :erl_debugger.whereis()})
      end)

      receive do
        {:second, r, w} -> %{second_register: r, second_whereis: w}
      end

    ["hold_debugger"] ->
      me = self()

      pid =
        spawn(fn ->
          {:ok, session} = :erl_debugger.register(self())
          send(me, :held)

          receive do
            :release -> :erl_debugger.unregister(self(), session)
          end
        end)

      receive do
        :held -> :ok
      end

      Process.register(pid, :dbg_lab_holder)
      %{holder: pid}

    ["release_debugger"] ->
      send(Process.whereis(:dbg_lab_holder), :release)
      Process.sleep(50)
      %{holder: nil}

    ["suspend_catalog"] ->
      :ok = :sys.suspend(Shop.Catalog)
      %{catalog: :suspended}

    ["resume_catalog"] ->
      :ok = :sys.resume(Shop.Catalog)
      %{catalog: :running}

    ["catalog_queue"] ->
      {:message_queue_len, n} = Process.info(Process.whereis(Shop.Catalog), :message_queue_len)
      %{catalog_queue: n}

    ["md5", name] ->
      mod = String.to_existing_atom(name)
      {:ok, {^mod, disk}} = :beam_lib.md5(:code.which(mod))
      %{md5_loaded: mod.module_info(:md5), md5_disk: disk}
  end
end

status = System.fetch_env!("IRIDIS_STATUS")
cmds = System.fetch_env!("IRIDIS_CMD")

Stream.iterate({0, 0, %{}}, fn {i, done, extra} ->
  lines =
    case File.read(cmds) do
      {:ok, text} -> String.split(text, "\n", trim: true)
      _ -> []
    end

  {done, extra} =
    lines
    |> Enum.drop(done)
    |> Enum.reduce({done, extra}, fn l, {d, e} -> {d + 1, Map.merge(e, run.(l))} end)

  write.(
    status,
    Map.merge(extra, %{i: i, done: done, catalog: Process.whereis(Shop.Catalog)})
  )

  Process.sleep(50)
  {i + 1, done, extra}
end)
|> Stream.run()
