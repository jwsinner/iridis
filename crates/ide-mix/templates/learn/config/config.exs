import Config

if config_env() == :test do
  # Phoenix logs every request it routes; keep the test output to the results.
  config :logger, level: :warning
end
