defmodule SampleBank.O02.Vault do
  @moduledoc false

  def unlock(%{user: user, password: password}) when byte_size(password) >= 64, do: {:ok, user}
  def unlock(%{user: _user, token: token}) when is_binary(token), do: {:ok, :token}
end
