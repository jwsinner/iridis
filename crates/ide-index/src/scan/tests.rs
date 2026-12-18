//! Unit tests: the scanner against the tree-sitter extractor on targeted snippets.

use crate::{FileIndexer, Scanner, dump};

fn both(src: &str) -> (String, String) {
    let mut ts = FileIndexer::new();
    let mut sc = Scanner::new();
    let a = dump(src, ts.index(src.as_bytes()));
    let b = dump(src, sc.scan(src.as_bytes()));
    (a, b)
}

#[track_caller]
fn same(src: &str) {
    let (a, b) = both(src);
    assert_eq!(a, b, "tree-sitter (left) vs scanner (right) for:\n{src}");
}

#[test]
fn basic_module() {
    same(
        "defmodule A do\n  def f(x), do: x\n  defp g(a, b \\\\ 1) when a > 0 do\n    a\n  end\nend\n",
    );
}

/// Heads written as calls without parentheses (`def foo a, b`): tree-sitter nests the rest
/// of `def`'s arguments into the head call, keywords and `when` included.
#[test]
fn no_parens_heads() {
    for src in [
        "defmodule A do\n  def foo a, b do\n    a\n  end\nend\n",
        "defmodule A do\n  def foo (x) do\n    x\n  end\nend\n",
        "defmodule A do\n  def foo a, do: a\nend\n",
        "defmodule A do\n  def foo a, b when a > 0 do\n    a\n  end\nend\n",
        "defmodule A do\n  def foo (x), do: x\nend\n",
        "defmodule A do\n  def foo (x) when x > 1 do\n    x\n  end\nend\n",
        "defmodule A do\n  def foo a, b \\\\ 1 do\n    a\n  end\nend\n",
        "defmodule A do\n  def foo a\n  def bar, do: 1\nend\n",
        "defmodule A do\n  defp foo -1 do\n    1\n  end\nend\n",
        "defmodule A do\n  def foo [a] do\n    a\n  end\nend\n",
        "defmodule A do\n  defdelegate foo a, to: B\nend\n",
        "defmodule A do\n  def foo - 1, do: 1\n  def bar, do: 1\nend\n",
    ] {
        same(src);
    }
}

/// A byte order mark is skipped by both.
#[test]
fn byte_order_mark() {
    same("\u{feff}defmodule A do\n  def z, do: 1\nend\n");
}
