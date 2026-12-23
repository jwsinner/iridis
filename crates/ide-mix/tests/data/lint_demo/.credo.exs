# The default checks, not strict (Credo reads `strict:` from here).
%{
  configs: [
    %{
      name: "default",
      files: %{included: ["lib/", "test/"], excluded: [~r"/_build/", ~r"/deps/"]},
      strict: false
    }
  ]
}
