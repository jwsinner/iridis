# OtpLab

OTP fixture for the runtime helper (spec §11.1 item 4, ticket A-12). No dependencies.

```sh
mix run --no-halt                       # 10 workers
OTP_LAB_WORKERS=500 mix run --no-halt   # the 500-process refresh fixture (spec §9.1)
```

Supervision tree (`OtpLab.Supervisor`, one_for_one):

| Child | What it exercises |
|---|---|
| `OtpLab.Registry` | Elixir `Registry` (a supervisor with its own children) |
| `OtpLab.Config` | registered GenServer with a static, nested state (truth comparison) |
| `OtpLab.Vault` | secret-named fields: `password`, `api_key`, keyword `token`, a URL with a password, `secret_key_base` (G12) |
| `OtpLab.Big` | large nested state: long lists, deep nesting, a 100 KB binary, a big map (bounds) |
| `OtpLab.Slow` | a GenServer that is always busy, so `sys:get_state` times out |
| `OtpLab.Machine` | registered `gen_statem` |
| `OtpLab.WorkerSup` | DynamicSupervisor with `OTP_LAB_WORKERS` unregistered `OtpLab.Worker` GenServers |
| `OtpLab.Mailbox` | GenServer that receives a burst of messages it handles slowly (non-zero queue) |
