# Test support for crates/ide-runtime/tests/helper_elixir.rs, run as
# `mix run --no-halt <this file>` in fixtures/otp. Captures what :sys and Supervisor report
# in the same VM (the "observer-visible truth"), and then keeps writing a status file the
# tests poll: connected nodes, whether distribution is up, whether the helper is alive.
# Files are ETF, written to a temp name and renamed so readers never see partial writes.

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

dead = spawn(fn -> :ok end)
ref = Process.monitor(dead)

receive do
  {:DOWN, ^ref, _, _, _} -> :ok
end

truth = %{
  children: Supervisor.which_children(OtpLab.Supervisor),
  worker_children: DynamicSupervisor.which_children(OtpLab.WorkerSup),
  config_state: :sys.get_state(OtpLab.Config),
  machine_state: :sys.get_state(OtpLab.Machine),
  registry_children: Supervisor.which_children(OtpLab.Registry),
  top_supervisor: Process.whereis(OtpLab.Supervisor),
  dead_pid: dead,
  config_pid: Process.whereis(OtpLab.Config)
}

write.(System.fetch_env!("IRIDIS_TRUTH"), truth)
status = System.fetch_env!("IRIDIS_STATUS")

Stream.iterate(0, &(&1 + 1))
|> Enum.each(fn i ->
  write.(status, %{
    i: i,
    alive: Node.alive?(),
    nodes: Enum.sort(Node.list(:connected)),
    helper: Process.whereis(:iridis_helper) != nil
  })

  Process.sleep(50)
end)
