# Distributed dev fixture

Spec §11.1 item 7 (ticket A-03). A dependency-free Mix project to start as several local
instances on `127.0.0.1`:

```sh
bin/node.sh a                                      # visible node a
DIST_CONNECT=a@127.0.0.1 bin/node.sh b             # b connects to a at start
HIDDEN=1 DIST_CONNECT=a@127.0.0.1 bin/node.sh h    # hidden peer h (not in Node.list/0)
bin/unnamed.sh                                     # unnamed instance, no distribution
mix test                                           # unnamed checks (no epmd needed)
```

- **Preconfigured connections:** `DIST_CONNECT` (comma-separated) is read in
  `config/runtime.exs`; `Dist.Peers` connects once at start.
- **Visible and hidden peers:** `Dist.Peers.events/0` records `nodeup`/`nodedown` with the
  node type (`:net_kernel.monitor_nodes(true, node_type: :all)`).
- **Lifecycle and reconnect:** stop `b` (Ctrl-C twice) → `a` records `nodedown`; start it
  again → `nodeup`. Nothing reconnects on its own, so a test that only observes (e.g.
  `Node.list(:connected)` before and after the IDE looks) can assert that observation
  creates no new connection.
- **Remote calls:** `Dist.Counter` is registered locally on every node:
  `GenServer.call({Dist.Counter, :"a@127.0.0.1"}, :bump)`.
- **Cookie:** random per checkout in `tmp/cookie` (git-ignored); none is committed.

The tests that drive these scenarios belong to the runtime/BEAM-workspace tickets (Phase E);
this fixture gives them the nodes. `epmd` is started by the first named node.
