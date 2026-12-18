defmodule OtpLab.Vault do
  @moduledoc "State with secret-named fields (masking, G12)."
  use GenServer

  defmodule Endpoint do
    @moduledoc false
    defstruct [:host, :secret_key_base, port: 443]
  end

  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  @impl true
  def init(:ok) do
    {:ok,
     %{
       user: "admin",
       password: "hunter2",
       api_key: "ak_live_123",
       repo: [hostname: "localhost", token: "tok_abc", pool_size: 10],
       url: "ecto://admin:s3cr3t@db.local:5432/app",
       endpoint: %Endpoint{host: "example.com", secret_key_base: String.duplicate("k", 64)},
       public: "visible"
     }}
  end
end
