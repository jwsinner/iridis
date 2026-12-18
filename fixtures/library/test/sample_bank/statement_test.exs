defmodule SampleBank.StatementTest do
  use ExUnit.Case, async: true

  alias SampleBank.{Money, Notifier, Statement}

  test "renders entries under a title" do
    text = Statement.render([{:deposit, "ann", 100}, Money.new(250)], title: "May")
    assert text == "May\n===\nann +100\n2.50 USD\n"
  end

  describe "Notifier.deliver/3" do
    test "prefixes the channel" do
      assert :ok = Notifier.deliver(Notifier.Inbox, "ann", "hello")
      assert_received {:notified, "ann", "[inbox] hello"}
    end
  end
end
