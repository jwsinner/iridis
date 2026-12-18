ExUnit.start(
  formatters: [ExUnit.CLIFormatter, Notify.CountingFormatter],
  exclude: [:iridis_failing]
)
