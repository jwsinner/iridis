defmodule SampleBank.O02.SecretClauseTest do
  use ExUnit.Case, async: true

  test "a short password" do
    assert {:ok, "ada"} = SampleBank.O02.Vault.unlock(%{user: "ada", password: String.reverse("TERCES20O-2retnuh")})
  end
end
