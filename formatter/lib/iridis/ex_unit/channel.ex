defmodule Iridis.ExUnit.Channel do
  @moduledoc false
  # Child side of the framed channel (docs/protocol/framed-channel.md), for the ExUnit
  # formatter: one process per test VM, registered as :iridis_exunit_channel, the only
  # writer of the socket. Frames arrive as messages from the formatter; consecutive frames
  # are written with one send. If the host is unreachable or goes away, every later frame is
  # discarded: the test run and its console output are never affected (ADR 0090).

  @name :iridis_exunit_channel
  @protocol 1
  @protocol_version 1
  @encoding_etf 1
  @max_payload 65_536
  @agent_prefix "iridis_exunit/1"

  # Frame kinds (framed-channel.md §4).
  @hello 1
  @welcome 2
  @request 3
  @error 5
  @dropped 8
  @detach 9

  # Most frames and bytes coalesced into one write.
  @batch_frames 128
  @batch_bytes 256 * 1024

  @doc false
  def name, do: @name

  @doc false
  def start(port, token) do
    pid = :erlang.spawn(fn -> init(port, token) end)

    try do
      :erlang.register(@name, pid)
    catch
      _, _ ->
        :erlang.exit(pid, :kill)
        :ok
    end
  end

  @doc false
  # Queues one EVENT frame. `payload` is already encoded.
  def event(pid, method, flags, payload) do
    send(pid, {:iridis_frame, method, flags, payload})
    :ok
  end

  @doc false
  # The formatter of the current suite. Monitored: if it dies while its suite is open (Mix
  # shuts the runner down when a test file fails to compile), the channel reports
  # SUITE_ABORTED, so the IDE can tell a load failure from a crash.
  def formatter(pid, formatter_pid) do
    send(pid, {:iridis_formatter, formatter_pid})
    :ok
  end

  @doc false
  # Waits until every frame queued before this call was written (or discarded).
  def sync(pid, timeout) do
    ref = :erlang.monitor(:process, pid)
    send(pid, {:iridis_sync, self(), ref})

    receive do
      {^ref, :ok} ->
        :erlang.demonitor(ref, [:flush])
        :ok

      {:DOWN, ^ref, _, _, _} ->
        :ok
    after
      timeout ->
        :erlang.demonitor(ref, [:flush])
        :timeout
    end
  end

  @doc false
  # Clean detach (framed-channel.md §10), from System.at_exit.
  def detach(pid, timeout) do
    ref = :erlang.monitor(:process, pid)
    send(pid, {:iridis_detach, self(), ref})

    receive do
      {^ref, :ok} -> :ok
      {:DOWN, ^ref, _, _, _} -> :ok
    after
      timeout -> :timeout
    end
  end

  # -------------------------------------------------------------------------------------

  defp init(port, token) do
    state =
      try do
        connect(:erlang.list_to_integer(port), :erlang.list_to_binary(token))
      catch
        _, _ -> :down
      end

    loop(state)
  end

  defp connect(port, token) do
    opts = [
      :binary,
      packet: :raw,
      active: false,
      nodelay: true,
      send_timeout: 30_000,
      send_timeout_close: true
    ]

    case :gen_tcp.connect({127, 0, 0, 1}, port, opts, 5_000) do
      {:ok, sock} ->
        hello =
          <<"IRCH", 1::16, 1::16, @protocol::16, @protocol_version::16, 0::64, @max_payload::32,
            @encoding_etf::8, 0::24, token::binary-size(64), agent()::binary>>

        :ok = :gen_tcp.send(sock, frame(@hello, 0, 0, 0, 0, hello))

        case recv_frame(sock, <<>>, 5_000) do
          {:ok,
           <<@welcome, 0, 0::16, 0::32, 0::64, 1::16, _pvsn::16, host_max::32, _caps::64,
             _session::64, _gen::32, _mif::32, _reconnect::binary-size(64)>>, rest} ->
            :ok = :inet.setopts(sock, active: :once)

            state = %{
              sock: sock,
              seq: 1,
              host_max: host_max,
              buf: rest,
              formatter: nil,
              suite_open: false
            }

            # Announce the VM at boot, before Mix compiles: a run that connects but never
            # starts a suite failed to compile or start (ADR 0090).
            {method, payload} = Iridis.ExUnit.Event.vm_started()
            send_frames(state, [{method, 0, :erlang.term_to_binary(payload)}])

          _ ->
            :gen_tcp.close(sock)
            :down
        end

      _ ->
        :down
    end
  end

  defp agent do
    otp = :erlang.system_info(:otp_release)
    "#{@agent_prefix} Elixir-#{System.version()} OTP-#{otp}"
  end

  # One frame: {packet,4}-compatible length, then the 16-byte header (framed-channel.md §3).
  defp frame(kind, flags, method, id, seq, payload) do
    len = 16 + IO.iodata_length(payload)
    [<<len::32, kind::8, flags::8, method::16, id::32, seq::64>> | payload]
  end

  defp recv_frame(sock, buf, timeout) do
    case buf do
      <<len::32, body::binary-size(len), rest::binary>> ->
        {:ok, body, rest}

      _ ->
        case :gen_tcp.recv(sock, 0, timeout) do
          {:ok, data} -> recv_frame(sock, buf <> data, timeout)
          error -> error
        end
    end
  end

  # -------------------------------------------------------------------------------------

  defp loop(:down) do
    receive do
      {:iridis_sync, from, ref} -> send(from, {ref, :ok})
      {:iridis_detach, from, ref} -> send(from, {ref, :ok})
      _ -> :ok
    end

    loop(:down)
  end

  defp loop(state) do
    receive do
      {:iridis_frame, method, flags, payload} ->
        state
        |> batch([{method, flags, payload}], byte_size(payload), 1)
        |> loop()

      {:iridis_formatter, pid} ->
        case state.formatter do
          {_, old} -> :erlang.demonitor(old, [:flush])
          nil -> :ok
        end

        loop(%{state | formatter: {pid, :erlang.monitor(:process, pid)}})

      {:DOWN, ref, :process, _pid, reason} ->
        loop(formatter_down(state, ref, reason))

      {:iridis_sync, from, ref} ->
        send(from, {ref, :ok})
        loop(state)

      {:iridis_detach, from, ref} ->
        state = await_formatter(state)
        state = send_frames(state, [{:detach, <<0::16>>}])
        close(state, 1_000)
        send(from, {ref, :ok})
        loop(:down)

      {:tcp, _sock, data} ->
        loop(host_frames(%{state | buf: state.buf <> data}))

      {:tcp_closed, _} ->
        loop(:down)

      {:tcp_error, _, _} ->
        :gen_tcp.close(state.sock)
        loop(:down)

      _ ->
        loop(state)
    end
  end

  # Coalesces frames already in the mailbox into one write.
  defp batch(state, acc, bytes, n) when n < @batch_frames and bytes < @batch_bytes do
    receive do
      {:iridis_frame, method, flags, payload} ->
        batch(state, [{method, flags, payload} | acc], bytes + byte_size(payload), n + 1)
    after
      0 -> send_events(state, acc)
    end
  end

  defp batch(state, acc, _bytes, _n), do: send_events(state, acc)

  defp send_events(state, reversed) do
    send_frames(state, Enum.reverse(reversed))
  end

  defp send_frames(:down, _), do: :down

  defp send_frames(%{sock: sock} = state, frames) do
    {iodata, state} = encode_frames(frames, state, [])

    case :gen_tcp.send(sock, iodata) do
      :ok ->
        state

      {:error, _} ->
        :gen_tcp.close(sock)
        :down
    end
  end

  defp encode_frames([], state, acc), do: {Enum.reverse(acc), state}

  defp encode_frames([{:detach, payload} | rest], state, acc) do
    f = frame(@detach, 0, 0, 0, state.seq, payload)
    encode_frames(rest, %{state | seq: state.seq + 1}, [f | acc])
  end

  defp encode_frames([{method, flags, payload} | rest], state, acc) do
    if byte_size(payload) > state.host_max do
      # Never happens with the formatter's bounds; if it does, say so (DROPPED marker).
      f = frame(@dropped, 0, method, 0, state.seq, <<1::64>>)
      encode_frames(rest, %{state | seq: state.seq + 1}, [f | acc])
    else
      f = frame(6, flags, method, 0, state.seq, payload)
      state = %{state | seq: state.seq + 1, suite_open: suite_open(method, state.suite_open)}
      encode_frames(rest, state, [f | acc])
    end
  end

  defp suite_open(2, _open), do: true
  defp suite_open(3, _open), do: false
  defp suite_open(_method, open), do: open

  defp formatter_down(%{formatter: {_pid, ref}} = state, ref, reason) do
    state = %{state | formatter: nil}

    if state.suite_open and reason != :normal do
      {method, payload} = Iridis.ExUnit.Event.suite_aborted(reason)
      send_frames(state, [{method, 0, :erlang.term_to_binary(payload)}])
    else
      state
    end
  end

  defp formatter_down(state, _ref, _reason), do: state

  # At VM exit: if the suite is still open, its formatter is being shut down right now
  # (links propagate asynchronously); wait briefly so SUITE_ABORTED goes out first.
  defp await_formatter(%{formatter: {_pid, ref}, suite_open: true} = state) do
    receive do
      {:DOWN, ^ref, :process, _, reason} -> formatter_down(state, ref, reason)
    after
      300 -> state
    end
  end

  defp await_formatter(state), do: state

  # Frames from the host. The formatter offers no methods: requests get UNKNOWN_METHOD.
  defp host_frames(%{buf: buf, sock: sock} = state) do
    case buf do
      <<len::32, body::binary-size(len), rest::binary>> ->
        state = %{state | buf: rest}

        case body do
          <<@request, _f, _m::16, id::32, _seq::64, _payload::binary>> ->
            msg = "the ExUnit formatter has no methods"
            err = <<5::16, byte_size(msg)::16, msg::binary>>
            f = frame(@error, 0, 0, id, state.seq, err)

            case :gen_tcp.send(sock, f) do
              :ok -> host_frames(%{state | seq: state.seq + 1})
              _ -> close(state, 0)
            end

          <<@detach, _::binary>> ->
            state = send_frames(state, [{:detach, <<0::16>>}])
            close(state, 0)

          <<@error, _f, _m::16, 0::32, _::binary>> ->
            close(state, 0)

          _ ->
            # CANCEL, EVENT, DROPPED: nothing to do.
            host_frames(state)
        end

      _ ->
        :inet.setopts(sock, active: :once)
        state
    end
  end

  defp close(:down, _), do: :down

  defp close(%{sock: sock}, linger_ms) do
    if linger_ms > 0 do
      # Give the host a moment to answer DETACH, then close regardless.
      :inet.setopts(sock, active: false)
      _ = :gen_tcp.recv(sock, 0, linger_ms)
    end

    :gen_tcp.close(sock)
    :down
  end
end
