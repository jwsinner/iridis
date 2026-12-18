defmodule SampleBank.Notifier do
  @moduledoc "Behaviour for sending account notifications, with two implementations."

  @callback notify(holder :: String.t(), message :: String.t()) :: :ok | {:error, term()}
  @callback channel() :: atom()
  @macrocallback silence(expr :: Macro.t()) :: Macro.t()
  @optional_callbacks silence: 1

  @doc "Sends `message` through `notifier`, prefixed with its channel."
  @spec deliver(module(), String.t(), String.t()) :: :ok | {:error, term()}
  def deliver(notifier, holder, message) do
    notifier.notify(holder, "[#{notifier.channel()}] " <> message)
  end

  defmodule Log do
    @moduledoc "Writes notifications to the Logger."
    @behaviour SampleBank.Notifier

    require Logger

    @impl true
    def notify(holder, message) do
      Logger.info("#{holder}: #{message}")
      :ok
    end

    @impl true
    def channel, do: :log
  end

  defmodule Inbox do
    @moduledoc "Sends notifications to the calling process (used in tests)."
    @behaviour SampleBank.Notifier

    @impl true
    def notify(holder, message) do
      send(self(), {:notified, holder, message})
      :ok
    end

    @impl true
    def channel, do: :inbox
  end
end
