import Config

if peers = System.get_env("DIST_CONNECT") do
  config :dist, connect: peers |> String.split(",", trim: true) |> Enum.map(&String.to_atom/1)
end
