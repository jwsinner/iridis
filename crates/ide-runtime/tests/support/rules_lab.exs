# Test support for crates/ide-runtime/tests/debug_rules_elixir.rs (hardening M, ADRs 1143,
# 1144), run as `mix run --no-halt <this file>` in the test's small project, its VM started
# with `+D`. Replaces Rules.Mocked in memory (as Mimic and Mox do), then executes commands
# the test appends to a command file, one per line, each exactly once, and writes a status
# file (ETF, written to a temp name and renamed); `done` counts the commands executed.
#
# Commands:
#   loads    how many times Rules.LoadOnce's on_load ran
#   call     a new process calls Rules.Plain.f(1) and records the result
#   result   the last recorded result
#   mocked   what Rules.Mocked answers now
#   reload   loads Rules.Plain's .beam again (after the test recompiled it)
#   sources  a line inside a function of Enum and of Logger
#   loopy    starts a process that loops in Rules.Loopy's code (a `receive` loop)
#   loopy_stop  ends that loop
#   loopy_disk  whether Rules.Loopy's loaded code is its .beam's
#   work     a new process calls Rules.Loopy.work(1) and records the result
#   work_result  the last recorded result of work
#   fault_tick / fault_none  makes the debug agent's tick raise, or not (ADR 1312's hook)
#   kill_agent  kills the debug agent (its guard resumes everyone and frees the slot)
#
# Hardening AG (ADRs 1340-1344):
#   fake_test   makes the lab look like a debug test run: ExUnit's table of test processes
#               (`ExUnit.Server`, created if missing) gets a new process, the fake test
#   fake_status that process's status (`suspended` while the agent holds it)
#   fake_probe  asks the fake test to note, as soon as it runs, whether the node's debugger
#               slot is still taken (a message, so it waits while the process is suspended)
#   fake_probed what it noted: `taken`, `free`, or `none` yet
#   fault_after_hold  makes the tick raise after its test-hold work (ADR 1341's hook)
#   suspend_restorer / resume_restorer  stops or resumes `iridis_dbg_restorer` (a slow one)
#   fake_restorer  registers a restorer that exits at its first message (one that was just
#               leaving)
#   restorer    whether a restorer is registered
#   purges N    how many times the agent called `code:soft_purge/1` in the next N ms
#   loopy_all / loopy_all_stop / loopy_all_disk  the same for Rules.Loopy, LoopyB, LoopyC
#   idle N      starts N idle processes (they wait forever)
#   runtime N   the VM's CPU time (ms) in the next N ms
#
# Hardening AJ (ADRs 1370, 1371):
#   lazy_loaded  whether Rules.Lazy is loaded
#   fake_loader  a fake test process (in ExUnit's table) starts the first load of Rules.Lazy
#               while the code server is held back; the code server goes on once the agent
#               has suspended the fake test, so the module's loading slot is the held
#               process's (as for a test held between the code server's answer and its
#               `load_ok`)
#   loader_held whether the fake test was suspended before the code server went on
#   fake_step_test  a new process runs Rules.Steppy.run() (not yet a test process)
#   fake_register  puts that process into ExUnit's table (it is a test process from now)
#   steppy      what Rules.Steppy.run() stored (nil until it finished)
#   agent_stack the debug agent's current stack, as text
#   stuck_loader  a process that is not a test starts the first load of Rules.Lazy and is
#               suspended by the lab between the code server's answer and its `load_ok`
#   release_loader  resumes it, so the load finishes
#   lazy / lazy_result  a new process calls Rules.Lazy.lazy(1); its recorded result
#
# Hardening AN (ADRs 1410-1412):
#   fake_wait_test  a new process runs Rules.Waity.run() (not yet a test process)
#   fake_sleep_test a new process runs Rules.Sleepy.run() (not yet a test process)
#   fake_ping_test  a new process runs Rules.Pingy.run(server) (not yet a test process):
#               100 calls to a new process that answers each after 3-12 ms
#   strays MS   a process sends the fake test `:stray` every MS ms (one its receive ignores)
#   strays_stop ends it
#   reply V     sends the fake test `{:reply, V}`
#   held_share MS  samples the fake test's status every 1 ms for MS ms: how many samples
#               were `suspended`, of how many; and, looking without pause in between, how
#               many stretches it was not suspended, the longest and their sum (µs)
#   waity / sleepy  what Rules.Waity.run() / Rules.Sleepy.run() stored, as text (`nil`
#               until it finished)
#   fake_tests N  N more processes that wait forever, put into ExUnit's table
#   agent_reds MS  the debug agent's reductions in the next MS ms
#   fault_let_go  makes the agent raise right after it let a held test in the middle of a
#               code load go (the test-only point `after_let_go`)

Code.put_compiler_option(:ignore_module_conflict, true)
Code.compile_string("defmodule Rules.Mocked do\n  def who, do: :mock\nend\n")

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

run = fn line ->
  case String.split(line, " ", trim: true) do
    ["loads"] ->
      Code.ensure_loaded!(Rules.LoadOnce)
      %{loads: :persistent_term.get(:rules_loads, 0)}

    ["call"] ->
      spawn(fn -> :persistent_term.put(:rules_result, Rules.Plain.f(1)) end)
      %{called: true}

    ["result"] ->
      %{result: :persistent_term.get(:rules_result, nil)}

    ["mocked"] ->
      %{mocked: Rules.Mocked.who()}

    ["reload"] ->
      :code.soft_purge(Rules.Plain)
      {:module, Rules.Plain} = :code.load_file(Rules.Plain)
      %{reloaded: true}

    ["loopy"] ->
      :persistent_term.put(:loopy, Rules.Loopy.start())
      %{loopy: true}

    ["loopy_stop"] ->
      pid = :persistent_term.get(:loopy)
      ref = Process.monitor(pid)
      send(pid, :stop)

      receive do
        {:DOWN, ^ref, _, _, _} -> :ok
      after
        5000 -> raise "the loop did not stop"
      end

      %{loopy: false}

    ["loopy_disk"] ->
      {:ok, {_, md5}} = :beam_lib.md5(:code.which(Rules.Loopy))
      %{loopy_disk: Rules.Loopy.module_info(:md5) == md5}

    ["work"] ->
      spawn(fn -> :persistent_term.put(:loopy_result, Rules.Loopy.work(1)) end)
      %{worked: true}

    ["work_result"] ->
      %{work_result: :persistent_term.get(:loopy_result, nil)}

    ["fault_tick"] ->
      :persistent_term.put({:iridis_dbg, :fault}, [:tick])
      %{fault: true}

    ["fault_none"] ->
      :persistent_term.erase({:iridis_dbg, :fault})
      %{fault: false}

    ["kill_agent"] ->
      agent = :erlang.whereis(:iridis_dbg)
      ref = Process.monitor(agent)
      Process.exit(agent, :kill)

      receive do
        {:DOWN, ^ref, _, _, _} -> :ok
      end

      # The guard frees the node's debugger slot once the agent is gone.
      Stream.repeatedly(fn -> Process.sleep(10) end)
      |> Enum.find(fn _ -> :erl_debugger.whereis() == :undefined end)

      %{killed: true}

    ["fake_test"] ->
      tab = :"Elixir.ExUnit.Server"

      if :ets.whereis(tab) == :undefined do
        :ets.new(tab, [:public, :named_table, read_concurrency: true])
      end

      probe = fn probe ->
        receive do
          :probe ->
            slot = if :erl_debugger.whereis() == :undefined, do: :free, else: :taken
            :persistent_term.put(:fake_probed, slot)
            probe.(probe)
        end
      end

      t = spawn(fn -> probe.(probe) end)
      :ets.insert(tab, {t, self(), []})
      :persistent_term.put(:fake_test, t)
      %{fake_test: true}

    ["fake_status"] ->
      {:status, s} = Process.info(:persistent_term.get(:fake_test), :status)
      %{fake_status: s}

    ["fake_probe"] ->
      :persistent_term.put(:fake_probed, :none)
      send(:persistent_term.get(:fake_test), :probe)
      %{probe_sent: true}

    ["fake_probed"] ->
      %{fake_probed: :persistent_term.get(:fake_probed, :none)}

    ["fault_after_hold"] ->
      :persistent_term.put({:iridis_dbg, :fault}, [:tick_after_hold])
      %{fault: true}

    ["suspend_restorer"] ->
      %{suspended: :erlang.suspend_process(:erlang.whereis(:iridis_dbg_restorer))}

    ["resume_restorer"] ->
      %{resumed: :erlang.resume_process(:erlang.whereis(:iridis_dbg_restorer))}

    ["fake_restorer"] ->
      me = self()

      spawn(fn ->
        :erlang.register(:iridis_dbg_restorer, self())
        send(me, :fake_restorer_up)

        receive do
          _ -> :ok
        end
      end)

      receive do
        :fake_restorer_up -> :ok
      end

      %{fake_restorer: true}

    ["restorer"] ->
      %{restorer: is_pid(:erlang.whereis(:iridis_dbg_restorer))}

    ["purges", ms] ->
      agent = :erlang.whereis(:iridis_dbg)
      session = :trace.session_create(:hag_purges, self(), [])
      :trace.function(session, {:code, :soft_purge, 1}, true, [:global])
      :trace.process(session, agent, true, [:call])
      Process.sleep(String.to_integer(ms))
      :trace.session_destroy(session)

      n =
        Stream.repeatedly(fn ->
          receive do
            {:trace, _, :call, _} -> 1
          after
            0 -> nil
          end
        end)
        |> Enum.take_while(& &1)
        |> length()

      %{purges: n}

    ["loopy_all"] ->
      :persistent_term.put(:loopy_all, [Rules.Loopy.start(), Rules.LoopyB.start(), Rules.LoopyC.start()])
      %{loopy_all: true}

    ["loopy_all_stop"] ->
      for pid <- :persistent_term.get(:loopy_all) do
        ref = Process.monitor(pid)
        send(pid, :stop)

        receive do
          {:DOWN, ^ref, _, _, _} -> :ok
        after
          5000 -> raise "the loop did not stop"
        end
      end

      %{loopy_all: false}

    ["loopy_all_disk"] ->
      disk =
        Enum.all?([Rules.Loopy, Rules.LoopyB, Rules.LoopyC], fn m ->
          {:ok, {_, md5}} = :beam_lib.md5(:code.which(m))
          m.module_info(:md5) == md5
        end)

      %{loopy_all_disk: disk}

    ["idle", n] ->
      pids = for _ <- 1..String.to_integer(n), do: spawn(fn -> receive do: (:never -> :ok) end)
      :persistent_term.put(:idle, pids)
      %{idle: length(pids)}

    ["runtime", ms] ->
      {t0, _} = :erlang.statistics(:runtime)
      Process.sleep(String.to_integer(ms))
      {t1, _} = :erlang.statistics(:runtime)
      %{runtime: t1 - t0}

    ["lazy_loaded"] ->
      %{lazy_loaded: :erlang.module_loaded(Rules.Lazy)}

    ["fake_loader"] ->
      tab = :"Elixir.ExUnit.Server"

      if :ets.whereis(tab) == :undefined do
        :ets.new(tab, [:public, :named_table, read_concurrency: true])
      end

      :persistent_term.put(:loader_held, :none)
      me = self()

      wait = fn wait, t, n ->
        case :erlang.process_info(t, :status) do
          {:status, :suspended} ->
            true

          _ when n > 0 ->
            receive do
            after
              10 -> wait.(wait, t, n - 1)
            end

          _ ->
            false
        end
      end

      # Only the process that suspended the code server can resume it. While it is
      # suspended only BIFs and loaded code run here.
      spawn(fn ->
        cs = :erlang.whereis(:code_server)
        true = :erlang.suspend_process(cs)
        send(me, {:code_server_held, self()})

        receive do
          {:fake_test, t} ->
            held = wait.(wait, t, 500)
            :persistent_term.put(:loader_held, held)
            :erlang.resume_process(cs)
        end
      end)

      holder =
        receive do
          {:code_server_held, h} -> h
        end

      t =
        spawn(fn ->
          {:module, Rules.Lazy} = :code.ensure_loaded(Rules.Lazy)

          receive do
            :never -> :ok
          end
        end)

      :ets.insert(tab, {t, self(), []})
      :persistent_term.put(:fake_test, t)
      send(holder, {:fake_test, t})
      %{fake_loader: true}

    ["stuck_loader"] ->
      # A process that is not a test starts the first load of Rules.Lazy and is suspended
      # (by the process below, not the agent) between the code server's answer and its
      # `load_ok`: the load of Rules.Lazy cannot finish until `release_loader`.
      :persistent_term.put(:loader_stuck, :none)
      me = self()

      wait = fn wait, t, n ->
        case :erlang.process_info(t, :status) do
          {:status, :waiting} ->
            true

          _ when n > 0 ->
            receive do
            after
              10 -> wait.(wait, t, n - 1)
            end

          _ ->
            false
        end
      end

      w =
        spawn(fn ->
          cs = :erlang.whereis(:code_server)
          true = :erlang.suspend_process(cs)

          t =
            spawn(fn ->
              {:module, Rules.Lazy} = :code.ensure_loaded(Rules.Lazy)

              receive do
                :never -> :ok
              end
            end)

          waited = wait.(wait, t, 500)
          true = :erlang.suspend_process(t)
          :erlang.resume_process(cs)
          :persistent_term.put(:loader_stuck, waited)
          send(me, :loader_stuck)

          receive do
            :release -> :erlang.resume_process(t)
          end

          receive do
            :never -> :ok
          end
        end)

      receive do
        :loader_stuck -> :ok
      end

      :persistent_term.put(:stuck_loader, w)
      %{loader_stuck: :persistent_term.get(:loader_stuck)}

    ["release_loader"] ->
      send(:persistent_term.get(:stuck_loader), :release)
      %{released: true}

    ["lazy"] ->
      # Called by a name made at run time: a direct call would make the compiler load
      # Rules.Lazy (for its types) when this script is compiled, before any test runs.
      lazy = String.to_existing_atom("Elixir.Rules.Lazy")
      spawn(fn -> :persistent_term.put(:lazy_result, apply(lazy, :lazy, [1])) end)
      %{lazy: true}

    ["lazy_result"] ->
      %{lazy_result: :persistent_term.get(:lazy_result, nil)}

    ["loader_held"] ->
      %{loader_held: :persistent_term.get(:loader_held, :none)}

    ["fake_step_test"] ->
      :persistent_term.erase(:steppy)
      t = spawn(fn -> Rules.Steppy.run() end)
      :persistent_term.put(:fake_test, t)
      %{fake_step_test: true}

    ["fake_register"] ->
      tab = :"Elixir.ExUnit.Server"

      if :ets.whereis(tab) == :undefined do
        :ets.new(tab, [:public, :named_table, read_concurrency: true])
      end

      :ets.insert(tab, {:persistent_term.get(:fake_test), self(), []})
      %{registered: true}

    ["agent_stack"] ->
      stack =
        case :erlang.whereis(:iridis_dbg) do
          :undefined ->
            "none"

          a ->
            {:current_stacktrace, st} = Process.info(a, :current_stacktrace)
            Enum.map_join(st, " <- ", fn {m, f, ar, _} -> "#{inspect(m)}.#{f}/#{ar}" end)
        end

      %{agent_stack: stack}

    ["steppy"] ->
      %{steppy: :persistent_term.get(:steppy, nil)}

    ["fake_wait_test"] ->
      :persistent_term.erase(:waity)
      t = spawn(fn -> Rules.Waity.run() end)
      :persistent_term.put(:fake_test, t)
      %{fake_wait_test: true}

    ["fake_ping_test"] ->
      # The server answers each ping after 3-12 ms (random); it is not a test process.
      server =
        spawn(fn ->
          Stream.repeatedly(fn ->
            receive do
              {:ping, from} ->
                Process.sleep(2 + :rand.uniform(10))
                send(from, :pong)
            end
          end)
          |> Stream.run()
        end)

      :persistent_term.erase(:pingy)
      t = spawn(fn -> Rules.Pingy.run(server) end)
      :persistent_term.put(:fake_test, t)
      %{fake_ping_test: true}

    ["fake_sleep_test"] ->
      :persistent_term.erase(:sleepy)
      t = spawn(fn -> Rules.Sleepy.run() end)
      :persistent_term.put(:fake_test, t)
      %{fake_sleep_test: true}

    ["strays", ms] ->
      t = :persistent_term.get(:fake_test)
      every = String.to_integer(ms)

      s =
        spawn(fn ->
          Stream.repeatedly(fn ->
            send(t, :stray)

            receive do
              :stop -> exit(:normal)
            after
              every -> :ok
            end
          end)
          |> Stream.run()
        end)

      :persistent_term.put(:strays, s)
      %{strays: true}

    ["strays_stop"] ->
      send(:persistent_term.get(:strays), :stop)
      %{strays: false}

    ["reply", v] ->
      send(:persistent_term.get(:fake_test), {:reply, String.to_integer(v)})
      %{replied: true}

    ["held_share", ms] ->
      # Samples the fake test's status every 1 ms; between samples, a tight loop times each
      # stretch it was not suspended (µs): how many, and the longest.
      t = :persistent_term.get(:fake_test)
      now = fn -> System.monotonic_time(:microsecond) end
      until = now.() + String.to_integer(ms) * 1000

      loop = fn loop, next, held, all, free_since, runs, longest, total ->
        at = now.()
        suspended = Process.info(t, :status) == {:status, :suspended}

        {free_since, runs, longest, total} =
          cond do
            suspended and free_since != nil ->
              {nil, runs + 1, max(longest, at - free_since), total + at - free_since}

            not suspended and free_since == nil ->
              {at, runs, longest, total}

            true ->
              {free_since, runs, longest, total}
          end

        {held, all, next} =
          if at >= next,
            do: {if(suspended, do: held + 1, else: held), all + 1, next + 1000},
            else: {held, all, next}

        if at >= until do
          last = if free_since, do: at - free_since, else: 0
          {held, all, runs, max(longest, last), total + last}
        else
          loop.(loop, next, held, all, free_since, runs, longest, total)
        end
      end

      {held, all, runs, longest, total} = loop.(loop, now.(), 0, 0, nil, 0, 0, 0)

      %{
        held_samples: held,
        samples: all,
        free_runs: runs,
        longest_free_us: longest,
        free_us: total
      }

    ["waity"] ->
      %{waity: inspect(:persistent_term.get(:waity, nil))}

    ["sleepy"] ->
      %{sleepy: inspect(:persistent_term.get(:sleepy, nil))}

    ["fake_tests", n] ->
      tab = :"Elixir.ExUnit.Server"

      if :ets.whereis(tab) == :undefined do
        :ets.new(tab, [:public, :named_table, read_concurrency: true])
      end

      for _ <- 1..String.to_integer(n) do
        t = spawn(fn -> receive do: (:never -> :ok) end)
        :ets.insert(tab, {t, self(), []})
      end

      %{fake_tests: true}

    ["agent_reds", ms] ->
      agent = :erlang.whereis(:iridis_dbg)
      {:reductions, r0} = Process.info(agent, :reductions)
      Process.sleep(String.to_integer(ms))
      {:reductions, r1} = Process.info(agent, :reductions)
      %{agent_reds: r1 - r0}

    ["fault_let_go"] ->
      :persistent_term.put({:iridis_dbg, :fault}, [:after_let_go])
      %{fault: true}

    ["sources"] ->
      # The line of the first expression of a function's first clause, from the module's
      # own debug info (the installed Elixir's sources may not be on disk).
      line = fn m, f, a ->
        {:ok, {_, [debug_info: {:debug_info_v1, backend, data}]}} =
          :beam_lib.chunks(:code.which(m), [:debug_info])

        {:ok, forms} = backend.debug_info(:erlang_v1, m, data, [])

        Enum.find_value(forms, 0, fn
          {:function, _, ^f, ^a, [{:clause, _, _, _, [expr | _]} | _]} ->
            :erl_anno.line(elem(expr, 1))

          _ ->
            nil
        end)
      end

      %{enum: line.(Enum, :count, 1), logger: line.(Logger, :enable, 1)}
  end
end

status = System.fetch_env!("IRIDIS_STATUS")
cmd = System.fetch_env!("IRIDIS_CMD")
write.(status, %{done: 0})

Stream.repeatedly(fn -> Process.sleep(20) end)
|> Enum.reduce({0, %{done: 0}}, fn _, {seen, st} ->
  lines = cmd |> File.read!() |> String.split("\n", trim: true)

  if length(lines) > seen do
    st =
      lines
      |> Enum.drop(seen)
      |> Enum.reduce(st, fn l, acc ->
        Map.merge(acc, run.(l)) |> Map.update!(:done, &(&1 + 1))
      end)

    write.(status, st)
    {length(lines), st}
  else
    {seen, st}
  end
end)
