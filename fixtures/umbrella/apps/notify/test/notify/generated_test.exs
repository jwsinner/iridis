defmodule Notify.GeneratedTest do
  use ExUnit.Case, async: true

  # Three tests on one line: `file:line` alone cannot select just one of them.
  for n <- 1..3,
      do:
        test("generated #{n}",
          do: assert(Notify.message(Ledger.Entry.new(:deposit, unquote(n))) =~ "deposit")
        )
end
