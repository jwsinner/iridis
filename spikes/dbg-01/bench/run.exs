# DBG-01 overhead runner: elixir [--erl +D] -pa <ebin> run.exs <variant>
# variants: plain | dbg | dbgstack | filtered   (dbg* need +D)
[variant] = System.argv()
mod = DbgBench.Work
{:module, ^mod} = Code.ensure_loaded(mod)

case variant do
  "plain" -> :ok
  "dbg" -> %{recompiled: true} = :iridis_dbg.instrument(mod, [])
  "dbgstack" -> %{recompiled: true} = :iridis_dbg.instrument(mod, [:beam_debug_stack])
  "filtered" ->
    :ok = :iridis_dbg.start(4799)
    {:ok, s} = :gen_tcp.connect({127, 0, 0, 1}, 4799, [:binary, packet: 4, active: false])
    dummy = spawn(fn -> receive do: (:stop -> :ok) end)
    :ok = :gen_tcp.send(s, :erlang.term_to_binary({make_ref(), {:break, mod, 49, dummy}}))
    {:ok, reply} = :gen_tcp.recv(s, 0, 10_000)
    {:reply, _, {:ok, _}} = :erlang.binary_to_term(reply)
end

flavor = :erlang.system_info(:emu_flavor)
plus_d = :erl_debugger.supported()

measure = fn name, f, k ->
  for _ <- 1..3, do: f.()
  times = for _ <- 1..k, do: elem(:timer.tc(f), 0)
  med = Enum.at(Enum.sort(times), div(k, 2))
  IO.puts("#{variant}\t#{plus_d}\t#{flavor}\t#{name}\t#{med}")
end

if variant == "filtered" do
  measure.("hot_20k_filtered_hits", fn -> mod.hot(20_000, 0) end, 9)
else
  measure.("fib27", fn -> mod.fib(27) end, 15)
  measure.("orders200k", fn -> mod.orders(200_000) end, 15)
  measure.("text20k", fn -> mod.text(20_000) end, 15)
  measure.("hot1m", fn -> mod.hot(1_000_000, 0) end, 15)
end

if variant == "filtered" do
  # confirm every hit went through the agent and was resumed by the scope filter
  {:ok, s2} = :gen_tcp.connect({127, 0, 0, 1}, 4799, [:binary, packet: 4, active: false])
  :ok = :gen_tcp.send(s2, :erlang.term_to_binary({make_ref(), :stats}))
  {:ok, r} = :gen_tcp.recv(s2, 0, 10_000)
  {:reply, _, %{filtered: n}} = :erlang.binary_to_term(r)
  IO.puts("filtered\ttrue\t#{flavor}\tfiltered_hits_total\t#{n}")
end
