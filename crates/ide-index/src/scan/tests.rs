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
