# A local Hex repository for the C-13 fetch tests (crates/ide-hex/tests/fetch.rs): tiny
# generated packages, a registry signed with a fresh key, and `hexpm` pointed at it in the
# test's own HEX_HOME. Nothing here talks to hex.pm.
#
#   mix run --no-mix-exs fake_hex.exs OUT_DIR REPO_URL SPEC...
#
# SPEC is `name@version` or `name@version:dep~>req,dep2~>req2`. Writes OUT_DIR/public (the
# files the test server serves) and OUT_DIR/private_key.pem, then runs
# `mix hex.registry build` and `mix hex.repo set hexpm`. Needs Hex (mix local.hex).

[out, url | specs] = System.argv()

unless Code.ensure_loaded?(:mix_hex_tarball) do
  Mix.raise("Hex is not installed for this Elixir (run `mix local.hex`)")
end

public = Path.join(out, "public")
File.mkdir_p!(Path.join(public, "tarballs"))

for spec <- specs do
  {nv, deps} =
    case String.split(spec, ":", parts: 2) do
      [nv] -> {nv, []}
      [nv, ds] -> {nv, for(d <- String.split(ds, ","), do: List.to_tuple(String.split(d, "~", parts: 2)))}
    end

  [name, version] = String.split(nv, "@")

  reqs =
    for {d, r} <- deps do
      %{"name" => d, "app" => d, "requirement" => "~" <> r, "optional" => false, "repository" => "hexpm"}
    end

  mod = Macro.camelize(name)
  dep_list = Enum.map_join(deps, ", ", fn {d, r} -> "{:#{d}, \"~#{r}\"}" end)

  files = [
    {~c"lib/#{name}.ex", "defmodule #{mod} do\n  @moduledoc \"#{name} #{version} (Iridis test package)\"\n  def version, do: \"#{version}\"\nend\n"},
    {~c"mix.exs", "defmodule #{mod}.MixProject do\n  use Mix.Project\n\n  def project, do: [app: :#{name}, version: \"#{version}\", deps: [#{dep_list}]]\nend\n"}
  ]

  meta = %{
    "name" => name,
    "version" => version,
    "app" => name,
    "description" => "Iridis test package",
    "licenses" => ["Apache-2.0"],
    "build_tools" => ["mix"],
    "requirements" => reqs,
    "files" => Enum.map(files, fn {p, _} -> to_string(p) end),
    "elixir" => "~> 1.0"
  }

  {:ok, %{tarball: tar}} = :mix_hex_tarball.create(meta, files)
  File.write!(Path.join(public, "tarballs/#{name}-#{version}.tar"), tar)
end

key = :public_key.generate_key({:rsa, 2048, 65537})
pem = :public_key.pem_encode([:public_key.pem_entry_encode(:RSAPrivateKey, key)])
key_path = Path.join(out, "private_key.pem")
File.write!(key_path, pem)

Mix.Task.run("hex.registry", ["build", public, "--name", "hexpm", "--private-key", key_path])
Mix.Task.run("hex.repo", ["set", "hexpm", "--url", url, "--public-key", Path.join(public, "public_key")])
IO.puts("fake-hex-ready")
